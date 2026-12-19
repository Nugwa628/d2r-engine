//! Client-side presentation ragdoll and world physics solver.
//!
//! Inspired by **4Spartah**'s original **D2R Ragdoll Physics Mod**
//! (<https://www.nexusmods.com/diablo2resurrected/mods/1402>).
//!
//! Operates strictly on visual presentation transforms (monster skeleton bone palettes,
//! living hit-lean recoil, and non-structural world prop matrices) without altering server
//! simulation, wire traffic, or server-authoritative corpse tiles.
//!
//! When disabled (default), [`is_enabled`] short-circuits via a single relaxed atomic load
//! so unmodded runs incur zero overhead and zero visual change.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use d2r_animation::{Matrix, multiply};
pub use d2r_animation::Pose;
use d2r_assets::skeleton::Skeleton;
use glam::{Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

/// Global fast-path toggle for presentation ragdoll and world physics.
static PHYSICS_ENABLED: AtomicBool = AtomicBool::new(false);

/// Process-wide presentation physics world shared between the mod runtime and renderer hooks.
static GLOBAL_WORLD: OnceLock<Mutex<PhysicsWorld>> = OnceLock::new();

/// Fast-path check indicating whether an external mod orchestrator (e.g. Wasm plugin bridge)
/// is registered to receive gameplay physics events.
static HAS_EVENT_CALLBACK: AtomicBool = AtomicBool::new(false);

/// Registered external event callback receiving gameplay physics events for Wasm/mod dispatch.
static EVENT_CALLBACK: OnceLock<Mutex<Option<PhysicsEventCallback>>> = OnceLock::new();

/// Gameplay event forwarded from the world host to an external physics mod orchestrator.
#[derive(Clone, Debug)]
pub enum PhysicsWorldEvent<'a> {
    Reset,
    UnitHit {
        unit_id: u64,
        unit_pos: [f32; 3],
        unit_facing: f32,
        attacker_pos: Option<[f32; 3]>,
        strength: f32,
    },
    SkillCast {
        skill_id: u32,
        caster_pos: [f32; 3],
        target_pos: [f32; 3],
        caster_unit: Option<u32>,
        peer_serial: u32,
        delay_override_s: Option<f32>,
        leap_grace: bool,
    },
    LeapLanding {
        skill_id: u32,
        landing_pos: [f32; 3],
        caster_unit: Option<u32>,
    },
    ClearSustainedVortex {
        owner_unit: u32,
        skill_id: u32,
    },
    CorpsesSettled {
        settled: &'a [(u32, f32, f32)],
    },
    FrameTick {
        dt: f32,
        hero_pos: Option<[f32; 3]>,
        plan_origin_hd: Option<[f32; 2]>,
        casters: &'a [(u32, [f32; 3])],
        sustained_vortices: &'a [(u32, u32, [f32; 3])],
        missile_vortices: &'a [(u64, u32, u32, [f32; 3])],
        peer_casts: &'a [(u32, u32, u32, [f32; 3], [f32; 3])],
    },
}

/// Callback invoked by world-host ragdoll dispatch points when an external mod orchestrator
/// (such as the `ragdoll-physics` WebAssembly plugin) owns skill rules and vortex scheduling.
pub type PhysicsEventCallback = Arc<dyn for<'a> Fn(&PhysicsWorldEvent<'a>) + Send + Sync>;

fn event_callback_slot() -> &'static Mutex<Option<PhysicsEventCallback>> {
    EVENT_CALLBACK.get_or_init(|| Mutex::new(None))
}

/// Installs or clears the global external physics event orchestrator callback.
pub fn set_event_callback(callback: Option<PhysicsEventCallback>) {
    let has = callback.is_some();
    if let Ok(mut slot) = event_callback_slot().lock() {
        *slot = callback;
    }
    HAS_EVENT_CALLBACK.store(has, Ordering::Release);
}

/// Returns `true` when an external physics mod orchestrator callback is installed.
#[inline]
pub fn has_event_callback() -> bool {
    HAS_EVENT_CALLBACK.load(Ordering::Acquire)
}

fn dispatch_event_callback(event: &PhysicsWorldEvent<'_>) -> bool {
    if !has_event_callback() {
        return false;
    }
    let cb = event_callback_slot()
        .lock()
        .ok()
        .and_then(|slot| slot.clone());
    if let Some(cb) = cb {
        cb(event);
        true
    } else {
        false
    }
}

/// Notifies the active physics orchestrator (or resets the native world directly) on scene reset.
pub fn notify_scene_reset() {
    if !dispatch_event_callback(&PhysicsWorldEvent::Reset) {
        reset_global();
    }
}

/// Notifies the active physics orchestrator (or records directly) on a living monster hit.
pub fn notify_unit_hit(
    unit_id: u64,
    unit_pos: [f32; 3],
    unit_facing: f32,
    attacker_pos: Option<[f32; 3]>,
    strength: f32,
) {
    if !is_enabled() {
        return;
    }
    if !dispatch_event_callback(&PhysicsWorldEvent::UnitHit {
        unit_id,
        unit_pos,
        unit_facing,
        attacker_pos,
        strength,
    }) {
        record_global_unit_hit(unit_id, unit_pos, unit_facing, attacker_pos, strength);
    }
}

/// Notifies the active physics orchestrator (or emits directly) on a local/peer skill cast.
#[allow(clippy::too_many_arguments)]
pub fn notify_skill_cast(
    skill_id: u32,
    caster_pos: [f32; 3],
    target_pos: [f32; 3],
    caster_unit: Option<u32>,
    peer_serial: u32,
    delay_override_s: Option<f32>,
    leap_grace: bool,
) {
    if !is_enabled() {
        return;
    }
    if !dispatch_event_callback(&PhysicsWorldEvent::SkillCast {
        skill_id,
        caster_pos,
        target_pos,
        caster_unit,
        peer_serial,
        delay_override_s,
        leap_grace,
    }) {
        let effective_delay = delay_override_s.or_else(|| {
            (leap_grace && matches!(skill_id, 132 | 143))
                .then(|| leap_flight_land_delay_s(caster_pos, target_pos) + 0.08)
        });
        emit_global_skill_cast_with_delay(
            skill_id,
            caster_pos,
            target_pos,
            caster_unit,
            effective_delay,
        );
    }
}

/// Notifies the active physics orchestrator (or triggers directly) on a Leap / Leap Attack touchdown.
pub fn notify_leap_landing(skill_id: u32, landing_pos: [f32; 3], caster_unit: Option<u32>) {
    if !is_enabled() {
        return;
    }
    if !dispatch_event_callback(&PhysicsWorldEvent::LeapLanding {
        skill_id,
        landing_pos,
        caster_unit,
    }) {
        trigger_global_leap_landing(skill_id, landing_pos, caster_unit);
    }
}

/// Notifies the active physics orchestrator (or clears directly) when a sustained vortex state ends.
pub fn notify_clear_sustained_vortex(owner_unit: u32, skill_id: u32) {
    if !is_enabled() {
        return;
    }
    if !dispatch_event_callback(&PhysicsWorldEvent::ClearSustainedVortex {
        owner_unit,
        skill_id,
    }) {
        clear_global_sustained_vortex(owner_unit, skill_id);
    }
}

/// Notifies the active physics orchestrator when blasted or vortex-released corpses have
/// finished sliding to rest, carrying `(corpse_id, act_subtile_x, act_subtile_y)` triples.
pub fn notify_corpses_settled(settled: &[(u32, f32, f32)]) {
    if !is_enabled() || settled.is_empty() {
        return;
    }
    let _ = dispatch_event_callback(&PhysicsWorldEvent::CorpsesSettled { settled });
}

/// Notifies the active physics orchestrator for one frame tick; returns `true` when handled by
/// the external callback (caller still advances the native bone solver via `step_global_world`).
#[allow(clippy::too_many_arguments)]
pub fn notify_frame_tick(
    dt: f32,
    hero_pos: Option<[f32; 3]>,
    plan_origin_hd: Option<[f32; 2]>,
    casters: &[(u32, [f32; 3])],
    sustained_vortices: &[(u32, u32, [f32; 3])],
    missile_vortices: &[(u64, u32, u32, [f32; 3])],
    peer_casts: &[(u32, u32, u32, [f32; 3], [f32; 3])],
) -> bool {
    if !is_enabled() {
        return false;
    }
    dispatch_event_callback(&PhysicsWorldEvent::FrameTick {
        dt,
        hero_pos,
        plan_origin_hd,
        casters,
        sustained_vortices,
        missile_vortices,
        peer_casts,
    })
}

fn global_mutex() -> &'static Mutex<PhysicsWorld> {
    GLOBAL_WORLD.get_or_init(|| Mutex::new(PhysicsWorld::new(PhysicsConfig::default())))
}

/// Returns `true` when presentation ragdoll and world physics are active.
///
/// Single relaxed atomic load on the hot path so disabled runs pay zero locking or allocation cost.
#[inline]
pub fn is_enabled() -> bool {
    PHYSICS_ENABLED.load(Ordering::Relaxed)
}

/// Enables or disables global presentation physics.
///
/// Turning physics off immediately resets all transient ragdolls, hit recoils, force fields,
/// and prop offsets so normal animations and static scenery restore cleanly on the next frame.
pub fn set_enabled(enabled: bool) {
    PHYSICS_ENABLED.store(enabled, Ordering::Relaxed);
    if !enabled {
        reset_global();
    }
}

/// Resets all simulation bodies, impulses, vortices, and prop offsets in the global world
/// while preserving the active [`PhysicsConfig`].
pub fn reset_global() {
    if let Ok(mut world) = global_mutex().lock() {
        world.clear_scene();
    }
}

/// Runs `f` with read access to the global [`PhysicsWorld`].
pub fn with_global_world<R>(f: impl FnOnce(&PhysicsWorld) -> R) -> R {
    let guard = global_mutex().lock().unwrap_or_else(|e| e.into_inner());
    f(&guard)
}

/// Runs `f` with mutable access to the global [`PhysicsWorld`].
pub fn with_global_world_mut<R>(f: impl FnOnce(&mut PhysicsWorld) -> R) -> R {
    let mut guard = global_mutex().lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

/// Replaces the active [`PhysicsConfig`] on the global [`PhysicsWorld`].
pub fn set_global_config(config: PhysicsConfig) {
    with_global_world_mut(|w| w.set_config(config.sanitized()));
}

/// Returns a copy of the active [`PhysicsConfig`].
pub fn global_config() -> PhysicsConfig {
    with_global_world(|w| w.config().clone())
}

/// Pushes an [`ImpulseEvent`] onto the global force-field bus (ignored if physics is disabled).
pub fn push_global_impulse(event: ImpulseEvent) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| w.push_impulse(event));
}

/// Spawns or refreshes a [`VortexField`] on the global force-field bus (ignored if disabled).
pub fn push_global_vortex(field: VortexField) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| w.push_vortex(field));
}

/// Removes an active [`VortexField`] by ID from the global force-field bus.
pub fn remove_global_vortex(id: u64) -> bool {
    if !is_enabled() {
        return false;
    }
    with_global_world_mut(|w| w.remove_vortex(id))
}

/// Removes a tracked ragdoll body by unit ID from the global world.
pub fn remove_global_ragdoll(unit_id: u64) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| w.remove_ragdoll(unit_id));
}

/// Emits skill blast/vortex force fields for a cast onto the global bus (no-op if disabled).
pub fn emit_global_skill_cast(
    skill_id: u32,
    caster_pos: [f32; 3],
    target_pos: [f32; 3],
    caster_unit: Option<u32>,
) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| w.emit_skill_cast(skill_id, caster_pos, target_pos, caster_unit));
}

/// Emits skill blast/vortex force fields onto the global bus with an optional explicit impact
/// delay override in seconds (e.g. FCR-scaled cast action frame or leap fallback timer).
pub fn emit_global_skill_cast_with_delay(
    skill_id: u32,
    caster_pos: [f32; 3],
    target_pos: [f32; 3],
    caster_unit: Option<u32>,
    delay_override_s: Option<f32>,
) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| {
        w.emit_skill_cast_with_delay(skill_id, caster_pos, target_pos, caster_unit, delay_override_s)
    });
}

/// Triggers a Leap (`132`) or Leap Attack (`143`) touchdown stomp radial blast at `landing_pos`
/// on the global bus and cancels any pending fallback timer for the same caster.
pub fn trigger_global_leap_landing(
    skill_id: u32,
    landing_pos: [f32; 3],
    caster_unit: Option<u32>,
) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| w.trigger_leap_landing(skill_id, landing_pos, caster_unit));
}

/// Synchronizes all active sustained caster-anchored vortices (Hurricane state `144`, Whirlwind
/// state `174` / active channel) on the global bus for this frame.
pub fn sync_global_sustained_vortices(active: &[(u32, u32, [f32; 3])]) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| w.sync_active_sustained_vortices(active));
}

/// Synchronizes all active live travelling missile vortices (e.g. Tornado `245`, Twister `240`)
/// keyed by unique missile serial and live world position `[x, y, z]`.
pub fn sync_global_missile_vortices(active: &[(u64, u32, [f32; 3])], dt: f32) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| w.sync_active_missile_vortices(active, dt));
}

/// Synchronizes all active live travelling missile vortices keyed by
/// `(missile_serial, caster_id, skill_id, live_world_pos)` so each Tornado/Twister missile
/// holds an exclusive [`GrabOwner::MissileVortex`] identity.
pub fn sync_global_missile_vortices_with_caster(
    active: &[(u64, u32, u32, [f32; 3])],
    dt: f32,
) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| w.sync_active_missile_vortices_with_caster(active, dt));
}

/// Updates the active generated-plan origin offset in HD coordinates (`plan_origin_tiles * hd_per_tile`)
/// so authoritative act-space server coordinates convert cleanly into plan-HD world coordinates.
pub fn set_global_plan_origin_hd(origin_hd: [f32; 2]) {
    with_global_world_mut(|w| w.set_plan_origin_hd(origin_hd));
}

/// Converts act-space HD ground coordinates `[x, z]` into the active plan-HD frame.
pub fn act_hd_to_plan_hd(act_hd: [f32; 2]) -> [f32; 2] {
    with_global_world(|w| w.act_hd_to_plan_hd(act_hd))
}

/// Converts plan-HD ground coordinates `[x, z]` back into act-space HD coordinates.
pub fn plan_hd_to_act_hd(plan_hd: [f32; 2]) -> [f32; 2] {
    with_global_world(|w| w.plan_hd_to_act_hd(plan_hd))
}

/// Drains settled corpse landing reports `(corpse_id, act_subtile_x, act_subtile_y)` from the global world.
pub fn drain_global_settled_corpses() -> Vec<(u32, f32, f32)> {
    if !is_enabled() {
        return Vec::new();
    }
    with_global_world_mut(|w| w.drain_settled_corpses())
}

/// Immediately clears a sustained caster-anchored vortex `(owner_unit, skill_id)` on the global bus.
pub fn clear_global_sustained_vortex(owner_unit: u32, skill_id: u32) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| w.clear_sustained_vortex(owner_unit, skill_id));
}

/// Records a living monster hit event on the global bus (no-op if disabled).
pub fn record_global_unit_hit(
    unit_id: u64,
    unit_pos: [f32; 3],
    unit_facing: f32,
    attacker_pos: Option<[f32; 3]>,
    strength: f32,
) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| w.record_unit_hit(unit_id, unit_pos, unit_facing, attacker_pos, strength));
}

/// Updates hero position for footstep/proximity push on the global bus (no-op if disabled).
pub fn update_global_hero_motion(pos: [f32; 3], dt: f32) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| w.update_hero_motion(pos, dt));
}

/// Advances the global [`PhysicsWorld`] by one frame against `terrain` (no-op if disabled).
pub fn step_global_world(dt: f32, terrain: &dyn TerrainQuery) {
    if !is_enabled() {
        return;
    }
    with_global_world_mut(|w| w.step(dt, terrain));
}

/// Returns lightweight diagnostic counters for the global [`PhysicsWorld`].
pub fn global_stats() -> PhysicsStats {
    with_global_world(|w| w.stats())
}

/// Returns `true` while a simulated ragdoll corpse is airborne or actively swirled in flight
/// so client hover/pick ignores it until touch-down or server landing confirmation.
#[inline]
pub fn is_corpse_airborne(unit_id: u64) -> bool {
    if !is_enabled() {
        return false;
    }
    with_global_world(|w| w.is_corpse_airborne(unit_id))
}

/// Marks a ragdoll corpse airborne from an authoritative server transport notice
/// (`impulse_kind`: `1 = Whirlwind`, `2 = Tornado`, `3 = Blast`; `flight_ticks` in 25 Hz ticks).
pub fn mark_corpse_airborne(unit_id: u64, impulse_kind: u8, flight_ticks: u16) -> bool {
    if !is_enabled() {
        return false;
    }
    with_global_world_mut(|w| w.mark_corpse_airborne(unit_id, impulse_kind, flight_ticks))
}

/// Smoothly converges a ragdoll corpse onto the server's authoritative landing ground coordinates
/// `(world_x, world_y)` (mapped to the world XZ ground plane) and marks it grounded and targetable.
pub fn apply_server_corpse_landing(unit_id: u64, world_x: f32, world_y: f32) -> bool {
    if !is_enabled() {
        return false;
    }
    with_global_world_mut(|w| w.apply_server_corpse_landing(unit_id, world_x, world_y))
}

/// Locks exclusive [`GrabOwner`] attachment on a ragdoll corpse in response to an authoritative
/// S2C `0xEC` `CorpseGrab` (`0x01`) broadcast and marks it airborne (unclickable while carried).
pub fn apply_server_corpse_grab(
    corpse_id: u64,
    caster_id: u32,
    skill_id: u16,
    missile_id: u32,
) -> bool {
    if !is_enabled() {
        return false;
    }
    with_global_world_mut(|w| {
        w.apply_server_corpse_grab(corpse_id, caster_id, skill_id, missile_id)
    })
}

/// Triggers a synchronized blast launch on a ragdoll corpse in response to an authoritative
/// S2C `0xEC` `CorpseLaunch` (`0x02`) broadcast and marks it airborne.
pub fn apply_server_corpse_launch(
    corpse_id: u64,
    origin_x: f32,
    origin_y: f32,
    skill_id: u16,
) -> bool {
    if !is_enabled() {
        return false;
    }
    with_global_world_mut(|w| w.apply_server_corpse_launch(corpse_id, origin_x, origin_y, skill_id))
}

/// Triggers a synchronized blast launch on a ragdoll corpse with explicit blast parameters
/// supplied by the Wasm mod skill table and marks it airborne.
pub fn apply_global_server_corpse_launch_with_params(
    corpse_id: u64,
    origin_x: f32,
    origin_y: f32,
    base_radius: f32,
    strength: f32,
    upward_lift: f32,
) -> bool {
    if !is_enabled() {
        return false;
    }
    with_global_world_mut(|w| {
        w.apply_server_corpse_launch_with_params(
            corpse_id,
            origin_x,
            origin_y,
            base_radius,
            strength,
            upward_lift,
        )
    })
}

/// Releases exclusive [`GrabOwner`] attachment on a ragdoll corpse (e.g. S2C `0xEC` `0x04`
/// `GrabRelease`) so it flings out tangentially and lands naturally.
pub fn release_global_corpse_grab(corpse_id: u64) -> bool {
    if !is_enabled() {
        return false;
    }
    with_global_world_mut(|w| w.release_corpse_grab(corpse_id))
}

/// Alias for [`PhysicsWorld`] for callers referring to the presentation ragdoll world.
pub type RagdollWorld = PhysicsWorld;

/// Builds the bind/rest [`Pose`] for `skeleton` directly from its bone local transforms.
pub fn build_rest_pose(skeleton: &Skeleton) -> Pose {
    let parents: Vec<i32> = skeleton.bones.iter().map(|b| b.parent).collect();
    let inverses: Vec<Matrix> = skeleton.bones.iter().map(|b| b.inverse).collect();
    let locals: Vec<Matrix> = skeleton
        .bones
        .iter()
        .map(|b| d2r_animation::compose(&b.local).unwrap_or_else(|_| d2r_animation::identity()))
        .collect();
    d2r_animation::build_pose(&parents, &inverses, &locals).unwrap_or_else(|_| Pose {
        local: locals.clone(),
        world: locals,
        skin: vec![d2r_animation::identity(); skeleton.bones.len()],
    })
}

// ---------------------------------------------------------------------------
// Configuration & Force-Field Bus Types
// ---------------------------------------------------------------------------

/// Tunable parameters for the client presentation physics solver.
///
/// Units follow D2R HD world coordinates (`+Y` up, 2.0 HD units per subtile).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhysicsConfig {
    /// Downward gravitational acceleration in HD units/s^2 (negative Y).
    pub gravity: f32,
    /// Global multiplier for killing-blow, blast, and vortex impulses.
    pub impulse_scale: f32,
    /// Velocity retention per 60 Hz equivalent step in air (`0.90..=0.999`).
    pub air_damping: f32,
    /// Bounce coefficient when bones strike the ground (`0.0..=0.8`).
    pub ground_restitution: f32,
    /// Tangential velocity damping on ground contact (`0.0..=1.0`).
    pub ground_friction: f32,
    /// Horizontal reflection bounce coefficient against unwalkable walls (`0.0..=0.9`).
    pub wall_restitution: f32,
    /// Maximum horizontal visual drift of a ragdoll corpse from its server anchor (HD units).
    /// Keeps corpses visually dynamic while preserving Necromancer/Barbarian corpse targeting.
    pub max_corpse_drift_hd: f32,
    /// Kinetic energy threshold below which a ragdoll begins its sleep settle countdown.
    pub sleep_energy_threshold: f32,
    /// Continuous seconds below `sleep_energy_threshold` before a ragdoll sleeps.
    pub sleep_delay_s: f32,
    /// Maximum number of simultaneously simulated ragdoll corpses (oldest sleeping evicted first).
    pub max_active_ragdolls: usize,
    /// Multiplier for living monster hit-lean spring recoil.
    pub hit_recoil_scale: f32,
    /// Multiplier for reactive world scenery/prop sway, tilt, and scatter.
    pub prop_reaction_scale: f32,
    /// Environmental wind gust strength for swayable foliage and hanging props.
    pub wind_strength: f32,
    /// Integration substeps per frame (`1..=6`).
    pub substeps: u32,
    /// Bone distance-constraint solver iterations per substep (`1..=24`).
    pub constraint_iterations: u32,
}

impl Default for PhysicsConfig {
    fn default() -> Self {
        Self {
            gravity: -34.0,
            impulse_scale: 1.0,
            air_damping: 0.990,
            ground_restitution: 0.25,
            ground_friction: 0.33,
            wall_restitution: 0.55,
            max_corpse_drift_hd: 64.0,
            sleep_energy_threshold: 0.35,
            sleep_delay_s: 0.35,
            max_active_ragdolls: 96,
            hit_recoil_scale: 1.0,
            prop_reaction_scale: 1.0,
            wind_strength: 1.0,
            substeps: 3,
            constraint_iterations: 10,
        }
    }
}

impl PhysicsConfig {
    /// Clamps all numeric fields to safe, finite simulation bounds.
    pub fn sanitized(mut self) -> Self {
        let def = Self::default();
        let finite_or = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
        self.gravity = finite_or(self.gravity, def.gravity).clamp(-120.0, -1.0);
        self.impulse_scale = finite_or(self.impulse_scale, def.impulse_scale).clamp(0.0, 4.0);
        self.air_damping = finite_or(self.air_damping, def.air_damping).clamp(0.80, 0.999);
        self.ground_restitution =
            finite_or(self.ground_restitution, def.ground_restitution).clamp(0.0, 0.85);
        self.ground_friction = finite_or(self.ground_friction, def.ground_friction).clamp(0.0, 1.0);
        self.wall_restitution =
            finite_or(self.wall_restitution, def.wall_restitution).clamp(0.0, 0.9);
        self.max_corpse_drift_hd =
            finite_or(self.max_corpse_drift_hd, def.max_corpse_drift_hd).clamp(1.0, 128.0);
        self.sleep_energy_threshold =
            finite_or(self.sleep_energy_threshold, def.sleep_energy_threshold).clamp(0.01, 10.0);
        self.sleep_delay_s = finite_or(self.sleep_delay_s, def.sleep_delay_s).clamp(0.05, 5.0);
        self.max_active_ragdolls = self.max_active_ragdolls.clamp(8, 256);
        self.hit_recoil_scale =
            finite_or(self.hit_recoil_scale, def.hit_recoil_scale).clamp(0.0, 3.0);
        self.prop_reaction_scale =
            finite_or(self.prop_reaction_scale, def.prop_reaction_scale).clamp(0.0, 3.0);
        self.wind_strength = finite_or(self.wind_strength, def.wind_strength).clamp(0.0, 3.0);
        self.substeps = self.substeps.clamp(1, 6);
        self.constraint_iterations = self.constraint_iterations.clamp(1, 24);
        self
    }
}

/// Radial or directional impulse event emitted onto the presentation physics bus.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImpulseEvent {
    /// World-space blast epicenter `[x, y, z]`.
    pub origin: [f32; 3],
    /// Optional directional bias vector (e.g. killing blow, wave, or cone push).
    #[serde(default)]
    pub direction: Option<[f32; 3]>,
    /// Effective falloff radius in HD world units.
    pub radius: f32,
    /// Peak linear velocity kick in HD units/s at the epicenter.
    pub strength: f32,
    /// Peak upward velocity kick (+Y) in HD units/s.
    #[serde(default)]
    pub upward_lift: f32,
    /// Rotational tumble torque / angular velocity scale.
    #[serde(default)]
    pub torque: f32,
    /// Remaining lifetime in seconds (`<= 0.0` means single-frame instantaneous pulse).
    #[serde(default)]
    pub ttl_s: f32,
}

impl ImpulseEvent {
    /// Creates an instantaneous radial explosion impulse.
    pub fn radial(origin: [f32; 3], radius: f32, strength: f32, upward_lift: f32) -> Self {
        Self {
            origin,
            direction: None,
            radius: radius.max(0.5),
            strength,
            upward_lift,
            torque: strength * 0.45,
            ttl_s: 0.0,
        }
    }

    /// Creates a directional shockwave or killing-blow blast impulse.
    pub fn directional(
        origin: [f32; 3],
        direction: [f32; 3],
        radius: f32,
        strength: f32,
        upward_lift: f32,
    ) -> Self {
        Self {
            origin,
            direction: Some(direction),
            radius: radius.max(0.5),
            strength,
            upward_lift,
            torque: strength * 0.5,
            ttl_s: 0.0,
        }
    }

    fn is_valid(&self) -> bool {
        self.origin.iter().all(|v| v.is_finite())
            && self.radius.is_finite()
            && self.radius > 0.0
            && self.strength.is_finite()
            && self.upward_lift.is_finite()
            && self.torque.is_finite()
            && self.ttl_s.is_finite()
            && self
                .direction
                .is_none_or(|d| d.iter().all(|v| v.is_finite()))
    }
}

/// Exclusive vortex grab owner attached to a ragdoll corpse while carried by a skill effect.
///
/// While a corpse holds `Some(GrabOwner)`, only that exact caster skill or specific missile
/// applies orbital/carry forces to it; no other Tornado, Whirlwind, or Hurricane may steal it
/// until the owning skill/missile ends or the server releases/lands the corpse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GrabOwner {
    /// Caster-centered sustained vortex (Hurricane `250`, Whirlwind `151`).
    CasterVortex { caster_id: u32, skill_id: u32 },
    /// Specific travelling missile vortex (Tornado `245`, Twister `240`).
    MissileVortex {
        caster_id: u32,
        skill_id: u32,
        missile_id: u32,
    },
}

/// Hurricane (`250`) visual wind/debris ring angular speed in radians/s.
///
/// Matches `d2r-render-skills` Hurricane `CltDoFn60` orbit (`Vel = 18`, stored velocity
/// `(18 << 8) * 75 / 100 = 3456`, `0.84375` subtiles per 25 Hz tick = `21.09375` subtiles/s
/// around the 7–8 subtile debris ring -> `~2.85 rad/s` in the `(d.z, 0, -d.x)` direction).
pub const HURRICANE_ORBIT_OMEGA_RAD_S: f32 = 2.85;

/// Continuous tangential swirl + inward pull + upward lift vortex field
/// (Whirlwind, Hurricane, Tornado, Twister, Abyss, Blessed Hammer).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VortexField {
    /// Stable field ID (0 auto-assigns a fresh ID on push).
    #[serde(default)]
    pub id: u64,
    /// Current world-space center `[x, y, z]`.
    pub origin: [f32; 3],
    /// Travelling velocity in HD units/s (e.g. moving Tornado or Twister).
    #[serde(default)]
    pub velocity: [f32; 3],
    /// Effective radius in HD world units.
    pub radius: f32,
    /// Tangential swirl acceleration in HD units/s^2 (positive = counter-clockwise around +Y).
    pub swirl_strength: f32,
    /// Radial inward suction acceleration in HD units/s^2 (negative pushes outward).
    #[serde(default)]
    pub inward_pull: f32,
    /// Upward lift acceleration in HD units/s^2.
    #[serde(default)]
    pub upward_lift: f32,
    /// Remaining duration in seconds.
    pub remaining_s: f32,
    /// Optional owning player/caster unit ID so caster-centered vortices follow the caster.
    #[serde(default)]
    pub owner_unit: Option<u32>,
    /// Optional originating D2 skill ID (`151` Whirlwind, `250` Hurricane, etc.) for sustained refresh.
    #[serde(default)]
    pub skill_id: Option<u32>,
    /// Optional unique missile ID for travelling missile vortices (`245` Tornado, `240` Twister).
    #[serde(default)]
    pub missile_id: Option<u32>,
    /// Optional authoritative server missile GUID bridged onto a live client-tracked missile vortex.
    #[serde(default)]
    pub server_missile_id: Option<u32>,
}

impl VortexField {
    fn is_valid(&self) -> bool {
        self.origin.iter().all(|v| v.is_finite())
            && self.velocity.iter().all(|v| v.is_finite())
            && self.radius.is_finite()
            && self.radius > 0.0
            && self.swirl_strength.is_finite()
            && self.inward_pull.is_finite()
            && self.upward_lift.is_finite()
            && self.remaining_s.is_finite()
            && self.remaining_s > 0.0
    }

    /// Returns the exclusive [`GrabOwner`] identity for this vortex if it grabs and carries corpses.
    ///
    /// Outward-push fields (e.g. Blessed Hammer with `inward_pull < 0.0`) nudge corpses without
    /// grabbing exclusive ownership.
    pub fn grab_owner(&self) -> Option<GrabOwner> {
        if self.inward_pull < 0.0 {
            return None;
        }
        if let Some(missile_id) = self.missile_id {
            return Some(GrabOwner::MissileVortex {
                caster_id: self.owner_unit.unwrap_or(0),
                skill_id: self.skill_id.unwrap_or(0),
                missile_id,
            });
        }
        if let (Some(caster_id), Some(skill_id)) = (self.owner_unit, self.skill_id) {
            return Some(GrabOwner::CasterVortex {
                caster_id,
                skill_id,
            });
        }
        self.skill_id.map(|skill_id| GrabOwner::MissileVortex {
            caster_id: 0,
            skill_id,
            missile_id: (self.id as u32).max(1),
        })
    }

    /// Returns `true` when this vortex matches an active [`GrabOwner`] attachment.
    pub fn matches_grab_owner(&self, owner: GrabOwner) -> bool {
        if self.remaining_s <= 0.0 || self.inward_pull < 0.0 {
            return false;
        }
        if self.grab_owner() == Some(owner) {
            return true;
        }
        match owner {
            GrabOwner::CasterVortex {
                caster_id,
                skill_id,
            } => {
                self.missile_id.is_none()
                    && self.owner_unit == Some(caster_id)
                    && self.skill_id == Some(skill_id)
            }
            GrabOwner::MissileVortex {
                caster_id,
                skill_id,
                missile_id,
            } => {
                self.skill_id == Some(skill_id)
                    && (self.missile_id == Some(missile_id)
                        || self.server_missile_id == Some(missile_id))
                    && (caster_id == 0 || self.owner_unit.unwrap_or(0) == 0 || self.owner_unit == Some(caster_id))
            }
        }
    }
}

/// Summary counters for testing and diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhysicsStats {
    pub active_ragdolls: usize,
    pub sleeping_ragdolls: usize,
    pub active_recoils: usize,
    pub active_vortices: usize,
    pub queued_impulses: usize,
    pub tracked_props: usize,
}

/// Terrain height and walkability query interface used by the solver.
pub trait TerrainQuery {
    /// Ground floor height Y at world `(x, z)` in HD units.
    fn ground_y(&self, x: f32, z: f32) -> f32;

    /// Returns `true` when world `(x, z)` is walkable (false = solid wall / barrier).
    fn is_walkable(&self, x: f32, z: f32) -> bool {
        let _ = (x, z);
        true
    }

    /// Estimates the terrain surface unit normal at `(x, z)` via central differences.
    fn ground_normal(&self, x: f32, z: f32) -> Vec3 {
        let eps = 0.5;
        let hx0 = self.ground_y(x - eps, z);
        let hx1 = self.ground_y(x + eps, z);
        let hz0 = self.ground_y(x, z - eps);
        let hz1 = self.ground_y(x, z + eps);
        let dx = hx1 - hx0;
        let dz = hz1 - hz0;
        let n = Vec3::new(-dx, 2.0 * eps, -dz);
        if n.length_squared() > 1e-8 && n.is_finite() {
            n.normalize()
        } else {
            Vec3::Y
        }
    }
}

/// Simple flat ground plane terrain for deterministic tests and fallbacks.
#[derive(Clone, Copy, Debug)]
pub struct FlatTerrain {
    pub floor_y: f32,
}

impl Default for FlatTerrain {
    fn default() -> Self {
        Self { floor_y: 0.0 }
    }
}

impl TerrainQuery for FlatTerrain {
    fn ground_y(&self, _x: f32, _z: f32) -> f32 {
        self.floor_y
    }
}

/// Closure-backed [`TerrainQuery`] adapter for live world-host floor & collision grids.
pub struct ClosureTerrain<F, W> {
    pub height_fn: F,
    pub walkable_fn: W,
}

impl<F, W> TerrainQuery for ClosureTerrain<F, W>
where
    F: Fn(f32, f32) -> f32,
    W: Fn(f32, f32) -> bool,
{
    fn ground_y(&self, x: f32, z: f32) -> f32 {
        let y = (self.height_fn)(x, z);
        if y.is_finite() { y } else { 0.0 }
    }

    fn is_walkable(&self, x: f32, z: f32) -> bool {
        (self.walkable_fn)(x, z)
    }
}

// ---------------------------------------------------------------------------
// Row-Vector / glam Matrix Helpers
// ---------------------------------------------------------------------------

/// Converts a row-vector `d2r_animation::Matrix` into an equivalent column-vector `glam::Mat4`.
///
/// Row-vector `p * M` equals column-vector `Mat4::from_cols_array(&M) * p`, so composing
/// `d2r_animation::multiply(&a, &b)` equals `(mat4_from_row(&b) * mat4_from_row(&a)).to_cols_array()`.
#[inline]
pub(crate) fn mat4_from_row(m: &Matrix) -> Mat4 {
    Mat4::from_cols_array(m)
}

#[inline]
pub(crate) fn row_from_mat4(m: Mat4) -> Matrix {
    m.to_cols_array()
}

/// Extracts world-space translation, orthonormal rotation, and column scales from an affine `Mat4`.
fn decompose_affine(m: Mat4) -> (Vec3, Quat, Vec3) {
    let pos = m.w_axis.truncate();
    let cx = m.x_axis.truncate();
    let cy = m.y_axis.truncate();
    let cz = m.z_axis.truncate();
    let mut sx = cx.length();
    let mut sy = cy.length();
    let mut sz = cz.length();
    if !sx.is_finite() || sx < 1e-5 {
        sx = 1.0;
    }
    if !sy.is_finite() || sy < 1e-5 {
        sy = 1.0;
    }
    if !sz.is_finite() || sz < 1e-5 {
        sz = 1.0;
    }
    let mut rx = cx / sx;
    let mut ry = cy / sy;
    let rz = cz / sz;
    if !rx.is_finite() || !ry.is_finite() || !rz.is_finite() {
        return (if pos.is_finite() { pos } else { Vec3::ZERO }, Quat::IDENTITY, Vec3::ONE);
    }
    // Preserve right-handed basis for quaternion extraction if mirrored.
    let det = rx.cross(ry).dot(rz);
    if det < 0.0 {
        sz = -sz;
    }
    // Gram-Schmidt re-orthonormalization for clean rotation extraction.
    rx = rx.normalize_or_zero();
    ry = (ry - rx * ry.dot(rx)).normalize_or_zero();
    let rz = rx.cross(ry).normalize_or_zero();
    if rx.length_squared() < 0.5 || ry.length_squared() < 0.5 || rz.length_squared() < 0.5 {
        return (if pos.is_finite() { pos } else { Vec3::ZERO }, Quat::IDENTITY, Vec3::new(sx, sy, sz));
    }
    let rot = Quat::from_mat3(&Mat3::from_cols(rx, ry, rz)).normalize();
    (
        if pos.is_finite() { pos } else { Vec3::ZERO },
        if rot.is_finite() { rot } else { Quat::IDENTITY },
        Vec3::new(sx, sy, sz),
    )
}

fn compose_affine(pos: Vec3, rot: Quat, scale: Vec3) -> Mat4 {
    let r = Mat3::from_quat(if rot.is_finite() && rot.length_squared() > 1e-6 {
        rot.normalize()
    } else {
        Quat::IDENTITY
    });
    let x = r.x_axis * scale.x;
    let y = r.y_axis * scale.y;
    let z = r.z_axis * scale.z;
    Mat4::from_cols(
        x.extend(0.0),
        y.extend(0.0),
        z.extend(0.0),
        pos.extend(1.0),
    )
}

fn safe_normalize_xz(v: Vec3, fallback: Vec3) -> Vec3 {
    let flat = Vec3::new(v.x, 0.0, v.z);
    if flat.length_squared() > 1e-6 && flat.is_finite() {
        flat.normalize()
    } else {
        fallback
    }
}

// ---------------------------------------------------------------------------
// Rigid-Core + Articulated-Limb FK Death Ragdoll Solver
// ---------------------------------------------------------------------------

/// Dynamic 3-DOF angular ragdoll spring on an appendage joint (limbs, head/neck, tail, wings).
///
/// Rotating around the exact parent joint pivot via forward kinematics preserves authored
/// parent-child bone lengths identically (`0.0%` stretching at any impulse intensity).
#[derive(Clone, Debug)]
struct ArticulatedJoint {
    /// Current dynamic local swing rotation around the parent joint pivot (`Quat::IDENTITY` at death).
    flex_rot: Quat,
    /// Angular velocity in parent-local radians/s.
    ang_vel: Vec3,
    /// Maximum anatomical cone swing angle in radians.
    max_swing_rad: f32,
    /// Angular spring stiffness toward the relaxed joint angle.
    stiffness: f32,
    /// Angular velocity damping.
    damping: f32,
    /// Inertial whip coupling from core linear acceleration / blast kicks.
    inertia_gain: f32,
    /// Gravity pendulum droop coupling.
    gravity_gain: f32,
    /// Unit direction along the limb segment in parent-local rest coordinates.
    local_limb_dir: Vec3,
}

#[derive(Clone, Debug)]
struct RagdollBone {
    parent: i32,
    /// True when this bone has no valid parent in `0..n` (root bone).
    is_root: bool,
    /// True for physical body bones sampled for COM, ground contact, and wall bounds.
    is_body_contact: bool,
    /// Initial offset from body COM in initial world space (anchors every root bone rigidly).
    core_local_pos: Vec3,
    /// Initial world rotation (used by root bones).
    core_local_rot: Quat,
    /// Exact authored parent-local translation (`init_rot[pi].inv() * (init_pos[i] - init_pos[pi])`).
    local_rest_offset: Vec3,
    /// Exact authored parent-local rotation (`(init_rot[pi].inv() * init_rot[i]).normalize()`).
    local_rest_rot: Quat,
    /// Initial world scale (preserves any mirrored bone reflection).
    init_scale: Vec3,
    /// Exact authored parent-child rest distance (`local_rest_offset.length()`).
    rest_len: f32,
    /// Collision sphere radius for ground clearance checks.
    radius: f32,
    /// Optional articulated appendage joint spring.
    joint: Option<ArticulatedJoint>,
    /// Current world-space joint position computed by strict parent-first FK.
    world_pos: Vec3,
    /// Current world-space joint rotation computed by strict parent-first FK.
    world_rot: Quat,
}

/// Rigid-core 6-DOF + articulated-limb FK death ragdoll body.
///
/// The torso/pelvis/chest core (and any multiple roots or helper sockets) moves as a single
/// 6-DOF rigid body while articulated appendages (arms, legs, head/neck, tail/wings) swing via
/// cone-clamped angular springs. Every bone position in the skeleton is reconstructed by strict
/// forward kinematics from root to leaf, mathematically guaranteeing exact authored bone lengths
/// (`< 0.01%` strain) on every frame under any impulse intensity.
#[derive(Clone, Debug)]
pub struct SkeletonRagdoll {
    server_anchor: Vec3,
    com: Vec3,
    vel: Vec3,
    rot: Quat,
    ang_vel: Vec3,
    core_radius: f32,
    rigid_fallback: bool,
    bones: Vec<RagdollBone>,
    topo_order: Vec<usize>,
    sleeping: bool,
    airborne: bool,
    airborne_hold_s: f32,
    pending_landing: Option<[f32; 2]>,
    low_energy_time: f32,
    age_s: f32,
    last_seen_frame: u64,
    bound_radius: f32,
    vortex_phase: f32,
    local_spine_axis: Vec3,
    started_prone: bool,
    just_launched: bool,
    grab_owner: Option<GrabOwner>,
    grab_locked_by_server: bool,
    grab_orphan_s: f32,
    was_vortex_carried: bool,
    post_land_cooldown_s: f32,
    locally_launched_or_released: bool,
    needs_landing_report: bool,
    last_vortex_origin: Option<Vec3>,
    last_vortex_skill_id: Option<u32>,
    last_released_owner: Option<(GrabOwner, f32)>,
    last_sampled_unit_pos: [f32; 3],
    last_blast_age_s: f32,
    last_blast_origin: [f32; 2],
}

impl SkeletonRagdoll {
    /// Initializes a ragdoll from the live animated skeleton pose on the death frame so there is zero pop.
    ///
    /// `initial_pose_world` holds actor-local bone world matrices (`Pose::world`), and `actor_world`
    /// is the monster's row-vector world matrix (`actor_world(root_rot, facing, pos)`).
    pub fn from_death_pose(
        skeleton: &Skeleton,
        initial_pose_world: &[Matrix],
        actor_world: &Matrix,
        launch_dir: Vec3,
        launch_speed: f32,
        launch_lift: f32,
        launch_spin: f32,
        floor_y: f32,
    ) -> Self {
        let actor_m = mat4_from_row(actor_world);
        let server_anchor = actor_m.w_axis.truncate();
        let n = skeleton.bones.len().min(initial_pose_world.len());

        let mut init_pos = Vec::with_capacity(n);
        let mut init_rot = Vec::with_capacity(n);
        let mut init_scale = Vec::with_capacity(n);
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];

        for i in 0..n {
            let bw = actor_m * mat4_from_row(&initial_pose_world[i]);
            let (p, r, s) = decompose_affine(bw);
            init_pos.push(p);
            init_rot.push(r);
            init_scale.push(s);
            let parent = skeleton.bones[i].parent;
            if parent >= 0 && (parent as usize) < n {
                children[parent as usize].push(i);
            }
        }

        // Compute parent-before-child topological evaluation order (supports arbitrary GR2 ordering).
        let mut topo_order = Vec::with_capacity(n);
        let mut visited = vec![false; n];
        for i in 0..n {
            let p = skeleton.bones[i].parent;
            if p < 0 || (p as usize) >= n {
                let mut stack = vec![i];
                while let Some(cur) = stack.pop() {
                    if visited[cur] {
                        continue;
                    }
                    visited[cur] = true;
                    topo_order.push(cur);
                    for &c in children[cur].iter().rev() {
                        stack.push(c);
                    }
                }
            }
        }
        for i in 0..n {
            if !visited[i] {
                topo_order.push(i);
            }
        }

        // Measure vertical extent to size collision radii proportionally.
        let (mut min_y, mut max_y) = (f32::MAX, f32::MIN);
        for p in &init_pos {
            min_y = min_y.min(p.y);
            max_y = max_y.max(p.y);
        }
        let height_span = if n > 0 && max_y > min_y {
            (max_y - min_y).clamp(0.6, 12.0)
        } else {
            2.5
        };
        let base_radius = (height_span * 0.065).clamp(0.14, 0.36);

        // Identify physical body contact bones (exclude ground-origin root helpers and detail sockets).
        const MIN_BONE_LEN: f32 = 0.04;
        let mut is_body_contact = vec![false; n];
        let mut structural_count = 0usize;
        for i in 0..n {
            let b = &skeleton.bones[i];
            let p_idx = if b.parent >= 0 && (b.parent as usize) < n {
                Some(b.parent as usize)
            } else {
                None
            };
            let dist_to_parent = p_idx
                .map(|pi| init_pos[i].distance(init_pos[pi]))
                .unwrap_or(0.0);
            let is_tiny_detail = is_detail_bone_name(&b.name);
            let is_structural = if p_idx.is_none() {
                true
            } else {
                dist_to_parent >= MIN_BONE_LEN && !is_tiny_detail
            };
            if is_structural {
                structural_count += 1;
            }
            let is_ground_root_helper = p_idx.is_none()
                && n >= 4
                && init_pos[i].y <= floor_y + 0.35
                && (max_y - init_pos[i].y) > 0.65;
            if is_structural && !is_ground_root_helper {
                is_body_contact[i] = true;
            }
        }
        if !is_body_contact.iter().any(|&v| v) {
            is_body_contact.fill(true);
        }

        // Compute true physical body center of mass so corpses tumble around their torso.
        let mut com_sum = Vec3::ZERO;
        let mut com_count = 0u32;
        for i in 0..n {
            if is_body_contact[i] {
                com_sum += init_pos[i];
                com_count += 1;
            }
        }
        let com = if com_count > 0 {
            com_sum / (com_count as f32)
        } else {
            server_anchor
        };

        let mut bound_radius = base_radius * 2.0;
        for i in 0..n {
            if is_body_contact[i] {
                bound_radius = bound_radius.max(init_pos[i].distance(com));
            }
        }
        bound_radius = bound_radius.clamp(0.5, 8.0);
        let rigid_fallback = structural_count < 4;

        let dir = safe_normalize_xz(launch_dir, Vec3::X);
        let speed = launch_speed.clamp(0.0, 48.0);
        let lift = launch_lift.clamp(0.0, 30.0);
        let base_vel = dir * speed + Vec3::Y * lift;
        let spin_axis = Vec3::Y.cross(dir).normalize_or_zero();
        let spin_vec = if spin_axis.length_squared() > 0.5 {
            spin_axis * launch_spin.clamp(-14.0, 14.0)
        } else {
            Vec3::X * launch_spin.clamp(-14.0, 14.0)
        };

        let mut bones = Vec::with_capacity(n);
        for i in 0..n {
            let b = &skeleton.bones[i];
            let p_idx = if b.parent >= 0 && (b.parent as usize) < n {
                Some(b.parent as usize)
            } else {
                None
            };
            let is_root = p_idx.is_none();
            let (local_rest_offset, local_rest_rot, rest_len) = if let Some(pi) = p_idx {
                let parent_inv = init_rot[pi].inverse();
                let off = parent_inv * (init_pos[i] - init_pos[pi]);
                let rot = (parent_inv * init_rot[i]).normalize();
                (off, rot, off.length())
            } else {
                (Vec3::ZERO, Quat::IDENTITY, 0.0)
            };

            let radius = if is_root || is_torso_bone_name(&b.name) {
                base_radius * 1.2
            } else {
                base_radius
            };

            let joint = if !rigid_fallback && !is_root && !is_detail_bone_name(&b.name) {
                let pi = p_idx.unwrap();
                let child_dir_world = children[i]
                    .iter()
                    .copied()
                    .filter(|&c| !is_detail_bone_name(&skeleton.bones[c].name))
                    .max_by(|&a, &b| {
                        init_pos[a]
                            .distance_squared(init_pos[i])
                            .total_cmp(&init_pos[b].distance_squared(init_pos[i]))
                    })
                    .map(|c| init_pos[c] - init_pos[i])
                    .filter(|v| v.length_squared() > 1e-4)
                    .unwrap_or_else(|| init_pos[i] - init_pos[pi]);
                let local_limb_dir = (init_rot[pi].inverse() * child_dir_world).normalize_or_zero();
                let local_limb_dir = if local_limb_dir.length_squared() > 0.5 {
                    local_limb_dir
                } else {
                    Vec3::Y
                };
                classify_articulated_joint(&b.name, local_limb_dir).map(|mut j| {
                    // Seed gentle initial angular whip without altering frame-0 `flex_rot` (zero pop).
                    let whip_axis = (init_rot[pi].inverse() * spin_axis).normalize_or_zero();
                    if whip_axis.length_squared() > 0.5 {
                        j.ang_vel = whip_axis * (launch_spin * 0.35 * j.inertia_gain);
                    }
                    j
                })
            } else {
                None
            };

            bones.push(RagdollBone {
                parent: b.parent,
                is_root,
                is_body_contact: is_body_contact[i],
                core_local_pos: init_pos[i] - com,
                core_local_rot: init_rot[i],
                local_rest_offset,
                local_rest_rot,
                init_scale: init_scale[i],
                rest_len,
                radius,
                joint,
                world_pos: init_pos[i],
                world_rot: init_rot[i],
            });
        }

        let core_radius = if rigid_fallback {
            (height_span * 0.35).clamp(0.35, 2.2)
        } else {
            (height_span * 0.18).clamp(0.24, 0.9)
        };
        let airborne = speed > 2.5 || lift > 1.5;
        let phase_hash = (server_anchor.x * 1.73 + server_anchor.z * 2.91).fract().abs();
        let vortex_phase = phase_hash * std::f32::consts::TAU;

        // Measure the corpse's longest physical body axis on frame 0 (head-to-feet for both
        // upright-dying monsters and already-prone corpses) so ground flattening always tips
        // the body naturally horizontal and never freezes vertically on head/shoulders.
        let mut best_pair = (com, com);
        let mut best_dist_sq = 0.0f32;
        for i in 0..n {
            if !is_body_contact[i] {
                continue;
            }
            for j in (i + 1)..n {
                if !is_body_contact[j] {
                    continue;
                }
                let d_sq = init_pos[i].distance_squared(init_pos[j]);
                if d_sq > best_dist_sq {
                    best_dist_sq = d_sq;
                    best_pair = if init_pos[i].y >= init_pos[j].y {
                        (init_pos[i], init_pos[j])
                    } else {
                        (init_pos[j], init_pos[i])
                    };
                }
            }
        }
        let span_vec = best_pair.0 - best_pair.1;
        let local_spine_axis = if best_dist_sq > 0.09 {
            span_vec.normalize()
        } else {
            Vec3::Y
        };
        let started_prone = local_spine_axis.y.abs() < 0.45;

        let mut ragdoll = Self {
            server_anchor,
            com,
            vel: base_vel,
            rot: Quat::IDENTITY,
            ang_vel: spin_vec + Vec3::Y * (launch_spin * 0.25),
            core_radius,
            rigid_fallback,
            bones,
            topo_order,
            sleeping: false,
            airborne,
            airborne_hold_s: 0.0,
            pending_landing: None,
            low_energy_time: 0.0,
            age_s: 0.0,
            last_seen_frame: 0,
            bound_radius,
            vortex_phase,
            local_spine_axis,
            started_prone,
            just_launched: lift > 1.0,
            grab_owner: None,
            grab_locked_by_server: false,
            grab_orphan_s: 0.0,
            was_vortex_carried: false,
            post_land_cooldown_s: 0.0,
            locally_launched_or_released: airborne,
            needs_landing_report: false,
            last_vortex_origin: None,
            last_vortex_skill_id: None,
            last_released_owner: None,
            last_sampled_unit_pos: server_anchor.to_array(),
            last_blast_age_s: -10.0,
            last_blast_origin: [0.0, 0.0],
        };
        ragdoll.update_fk();
        ragdoll
    }

    /// Recomputes every bone's world position and orientation via strict parent-first forward
    /// kinematics, guaranteeing exact authored bone lengths for every bone in the skeleton.
    fn update_fk(&mut self) {
        let com = self.com;
        let core_rot = if self.rot.is_finite() && self.rot.length_squared() > 1e-6 {
            self.rot.normalize()
        } else {
            Quat::IDENTITY
        };
        for idx in 0..self.topo_order.len() {
            let i = self.topo_order[idx];
            let (pos, rot) = if self.bones[i].is_root {
                let p = com + core_rot * self.bones[i].core_local_pos;
                let r = (core_rot * self.bones[i].core_local_rot).normalize();
                (p, r)
            } else {
                let pi = self.bones[i].parent as usize;
                let parent_pos = self.bones[pi].world_pos;
                let parent_rot = self.bones[pi].world_rot;
                let p = parent_pos + parent_rot * self.bones[i].local_rest_offset;
                let flex = self.bones[i]
                    .joint
                    .as_ref()
                    .map_or(Quat::IDENTITY, |j| j.flex_rot);
                let r = (parent_rot * flex * self.bones[i].local_rest_rot).normalize();
                (p, r)
            };
            self.bones[i].world_pos = if pos.is_finite() { pos } else { com };
            self.bones[i].world_rot = if rot.is_finite() && rot.length_squared() > 1e-6 {
                rot
            } else {
                Quat::IDENTITY
            };
        }
    }

    /// Returns `true` if this ragdoll uses the few-bone rigid-tumble fallback.
    pub fn is_rigid_fallback(&self) -> bool {
        self.rigid_fallback
    }

    /// Returns `true` when the ragdoll has settled and is sleeping at near-zero CPU cost.
    pub fn is_sleeping(&self) -> bool {
        self.sleeping
    }

    /// Returns `true` while the corpse is airborne or actively swept by a vortex.
    pub fn is_airborne(&self) -> bool {
        self.airborne
    }

    /// Returns the exclusive [`GrabOwner`] currently carrying this corpse, if any.
    pub fn grab_owner(&self) -> Option<GrabOwner> {
        self.grab_owner
    }

    /// Returns `|world_spine.y|` in `[0.0, 1.0]` (`0.0` = lying flat on floor, `1.0` = vertical/upside-down).
    pub fn world_spine_verticality(&self) -> f32 {
        (self.rot * self.local_spine_axis).y.abs()
    }

    /// Returns `(self.rot * Vec3::Y).y` in `[-1.0, 1.0]` (`+1.0` = back-up flat pose, `-1.0` = inverted).
    pub fn world_up_y(&self) -> f32 {
        (self.rot * Vec3::Y).y
    }

    /// Returns the current linear velocity vector of the rigid core in HD units/s.
    pub fn velocity(&self) -> Vec3 {
        self.vel
    }

    /// Locks exclusive [`GrabOwner`] attachment on this corpse from an authoritative server
    /// `0xEC` `CorpseGrab` (`0x01`) notice and marks it airborne (unclickable while carried).
    pub fn apply_server_grab(&mut self, owner: GrabOwner) {
        self.grab_owner = Some(owner);
        self.grab_locked_by_server = true;
        self.grab_orphan_s = 0.0;
        self.was_vortex_carried = true;
        self.post_land_cooldown_s = 0.0;
        self.last_released_owner = None;
        self.airborne = true;
        self.airborne_hold_s = 0.0;
        self.pending_landing = None;
        self.sleeping = false;
        self.low_energy_time = 0.0;
        self.just_launched = true;
        self.locally_launched_or_released = true;
        self.com.y += 0.16;
        self.vel.y = self.vel.y.max(5.0);
    }

    /// Releases any active [`GrabOwner`] attachment cleanly, preserving live tangential orbital
    /// velocity and adding a gentle outward radial fan with slight per-corpse variation so packs
    /// scatter in a graceful spiral arc, bounce lightly, and slide smoothly along the ground.
    fn release_grab(&mut self, vortex_origin: Option<Vec3>) {
        let Some(old_owner) = self.grab_owner.take() else {
            return;
        };
        self.grab_locked_by_server = false;
        self.grab_orphan_s = 0.0;
        self.last_released_owner = Some((old_owner, 0.6));
        self.locally_launched_or_released = true;
        self.needs_landing_report = true;
        self.airborne = true;
        self.sleeping = false;
        self.low_energy_time = 0.0;

        let origin = vortex_origin
            .or(self.last_vortex_origin)
            .unwrap_or(self.server_anchor);
        let d_xz = Vec3::new(self.com.x - origin.x, 0.0, self.com.z - origin.z);
        let dist_xz = if d_xz.is_finite() { d_xz.length() } else { 0.0 };
        let (ps, pc) = self.vortex_phase.sin_cos();
        let phase_radial = Vec3::new(pc, 0.0, ps);
        let phase_frac = (self.vortex_phase / std::f32::consts::TAU).clamp(0.0, 1.0);
        let tight_funnel = dist_xz < 3.0;

        let radial = if tight_funnel {
            // Tight funnel (Tornado/Twister): blend deterministic 360-degree `vortex_phase` outward
            // direction with `d_xz` so tightly packed corpses fan out into a spiral rather than
            // clumping on one side.
            let d_dir = if dist_xz > 1e-2 {
                d_xz / dist_xz
            } else {
                phase_radial
            };
            let d_weight = (dist_xz / 3.0).clamp(0.0, 1.0) * 0.35;
            let blended = phase_radial * (1.0 - d_weight) + d_dir * d_weight;
            if blended.length_squared() > 1e-4 && blended.is_finite() {
                blended.normalize()
            } else {
                phase_radial
            }
        } else {
            d_xz / dist_xz
        };
        let tangent = Vec3::new(-radial.z, 0.0, radial.x);
        let spin_dir = match self.last_vortex_skill_id {
            Some(250) => -tangent,
            _ => tangent,
        };

        let mut horiz = Vec3::new(self.vel.x, 0.0, self.vel.z);
        if tight_funnel {
            // Seed a smooth tangential floor around each corpse's spiral arm plus an outward
            // radial fan so a tight funnel pack arcs outward 360 degrees before bouncing and
            // sliding across the grass, without cancelling pre-release orbital/funnel momentum.
            let pre_hlen = if horiz.is_finite() { horiz.length() } else { 0.0 };
            let cur_tang = horiz.dot(spin_dir);
            let tang_floor = 7.0 + phase_frac * 3.5;
            if cur_tang < tang_floor {
                horiz += spin_dir * (tang_floor - cur_tang);
            }
            let fan_speed = 4.8 + phase_frac * 3.7;
            horiz += radial * fan_speed;
            let min_speed = pre_hlen.max(tang_floor.hypot(fan_speed)).max(12.0);
            let cur_len = horiz.length();
            if cur_len > 1e-4 && cur_len < min_speed {
                horiz *= min_speed / cur_len;
            }
        } else {
            // Wide orbit (Hurricane / Whirlwind): preserve live tangential orbital velocity vector;
            // if barely moving at release, seed a smooth tangential speed matching the vortex spin.
            if horiz.length() < 4.0 {
                horiz += spin_dir * (7.5 + phase_frac * 3.5);
            }
            let fan_speed = 3.5 + phase_frac * 3.0;
            let angle_jitter = (self.vortex_phase * 2.0).sin() * 0.16;
            let (ja_s, ja_c) = angle_jitter.sin_cos();
            let fan_dir = Vec3::new(
                radial.x * ja_c - radial.z * ja_s,
                0.0,
                radial.x * ja_s + radial.z * ja_c,
            );
            horiz += fan_dir * fan_speed;
        }

        const MAX_RELEASE_HORIZ: f32 = 26.0;
        let hlen = horiz.length();
        if hlen > MAX_RELEASE_HORIZ && hlen.is_finite() {
            horiz *= MAX_RELEASE_HORIZ / hlen;
        }
        self.vel.x = horiz.x;
        self.vel.z = horiz.z;
        // Preserve gentle parabolic glide instead of slamming downward.
        let min_arc_y = if tight_funnel {
            4.0 + phase_frac * 2.5
        } else {
            2.5 + phase_frac * 1.5
        };
        self.vel.y = self.vel.y.clamp(-5.0, 9.5).max(min_arc_y);
    }

    /// Marks the corpse airborne in response to an authoritative server transport event
    /// (`impulse_kind`: `1 = Whirlwind`, `2 = Tornado`, `3 = Blast`; `flight_ticks` in 25 Hz ticks).
    pub fn mark_airborne(&mut self, impulse_kind: u8, flight_ticks: u16) {
        self.airborne = true;
        self.airborne_hold_s = (f32::from(flight_ticks) * 0.04).clamp(0.08, 6.0);
        self.pending_landing = None;
        self.sleeping = false;
        self.low_energy_time = 0.0;
        self.just_launched = true;
        self.locally_launched_or_released = true;
        self.needs_landing_report = true;

        let (lift, spin) = match impulse_kind {
            1 => (8.5, 9.0),   // Whirlwind swirl
            2 => (13.0, 11.5), // Tornado lift
            3 => (10.5, 7.0),  // Radial blast
            _ => (6.5, 4.5),
        };
        self.vel.y = self.vel.y.max(lift);
        self.ang_vel += Vec3::Y * spin;
        self.kick_limb_joints(Vec3::Y * lift, spin);
    }

    /// Records the server's authoritative landing coordinates `(world_x, world_y)` (XZ ground plane)
    /// and updates `server_anchor` without ever tractor-beaming an airborne or sliding corpse in mid-air.
    ///
    /// If the corpse is still flying or sliding, it stores `pending_landing` and lets the natural
    /// ballistic arc and ground slide finish first; once grounded and nearly stopped, small walkable-tile
    /// snaps (`<= 4.0` HD) or remote peer corpses ease gently along the ground.
    pub fn apply_server_landing(&mut self, world_x: f32, world_y: f32) {
        if !world_x.is_finite() || !world_y.is_finite() {
            return;
        }
        if self.grab_owner.is_some() {
            self.release_grab(None);
        }
        self.was_vortex_carried = false;
        self.post_land_cooldown_s = 0.20;
        self.server_anchor.x = world_x;
        self.server_anchor.z = world_y;
        self.pending_landing = Some([world_x, world_y]);
        self.airborne_hold_s = 0.0;
        self.sleeping = false;
        self.low_energy_time = 0.0;
    }

    /// Returns and consumes the resting plan-HD `(x, z)` coordinates once a blasted or
    /// vortex-released corpse has finished sliding to rest so the client can report it via C2S `0x04`.
    fn take_settled_report(&mut self, terrain: &dyn TerrainQuery) -> Option<[f32; 2]> {
        if !self.needs_landing_report || self.grab_owner.is_some() || self.airborne_hold_s > 0.0 {
            return None;
        }
        let clearance = self.min_body_clearance(terrain);
        let speed_h = self.vel.x.hypot(self.vel.z);
        let rested = self.sleeping
            || (!self.airborne && clearance <= 0.35 && speed_h <= 0.6 && self.vel.y.abs() <= 0.6);
        if !rested {
            return None;
        }
        self.needs_landing_report = false;
        self.server_anchor.x = self.com.x;
        self.server_anchor.z = self.com.z;
        Some([self.com.x, self.com.z])
    }

    /// Returns the world-space center of mass of the ragdoll.
    pub fn center_of_mass(&self) -> Vec3 {
        self.com
    }

    /// Returns the server-authoritative corpse anchor in world space.
    pub fn server_anchor(&self) -> Vec3 {
        self.server_anchor
    }

    /// Returns current world-space positions of all bones (useful for diagnostics and tests).
    pub fn bone_positions(&self) -> Vec<Vec3> {
        self.bones.iter().map(|b| b.world_pos).collect()
    }

    /// Returns maximum absolute parent-child length error across ALL bones in the skeleton.
    pub fn max_bone_length_error(&self) -> f32 {
        let n = self.bones.len();
        let mut max_err = 0.0f32;
        for b in &self.bones {
            if b.is_root || b.parent < 0 || (b.parent as usize) >= n {
                continue;
            }
            let d = b.world_pos.distance(self.bones[b.parent as usize].world_pos);
            max_err = max_err.max((d - b.rest_len).abs());
        }
        max_err
    }

    /// Returns maximum relative strain (`|length - rest_len| / rest_len`) across ALL bones.
    pub fn max_bone_strain_ratio(&self) -> f32 {
        let n = self.bones.len();
        let mut max_strain = 0.0f32;
        for b in &self.bones {
            if b.is_root || b.parent < 0 || (b.parent as usize) >= n || b.rest_len <= 1e-4 {
                continue;
            }
            let d = b.world_pos.distance(self.bones[b.parent as usize].world_pos);
            max_strain = max_strain.max((d - b.rest_len).abs() / b.rest_len);
        }
        max_strain
    }

    /// Injects impulsive angular whip into articulated limb joints when a blast or hit lands.
    fn kick_limb_joints(&mut self, world_dv: Vec3, spin_mag: f32) {
        let n = self.bones.len();
        for i in 0..n {
            if self.bones[i].joint.is_none() || self.bones[i].is_root {
                continue;
            }
            let pi = self.bones[i].parent as usize;
            let parent_rot_inv = self.bones[pi].world_rot.inverse();
            let local_dv = parent_rot_inv * (-world_dv);
            if let Some(j) = &mut self.bones[i].joint {
                let torque = j.local_limb_dir.cross(local_dv) * (0.18 * j.inertia_gain);
                let twist = Vec3::new(
                    (i as f32 * 1.7).sin(),
                    (i as f32 * 2.3).cos(),
                    (i as f32 * 3.1).sin(),
                ) * (spin_mag * 0.14 * j.inertia_gain);
                j.ang_vel = (j.ang_vel + torque + twist).clamp_length_max(14.0);
            }
        }
    }

    /// Wakes the ragdoll immediately and applies an instant strictly radial (or directional) launch.
    pub fn apply_impulse(&mut self, event: &ImpulseEvent, impulse_scale: f32, _nominal_dt: f32) {
        if !event.is_valid() || impulse_scale <= 0.0 || self.grab_owner.is_some() {
            return;
        }
        let origin = Vec3::from(event.origin);
        let com = self.com;
        let d_xz = Vec3::new(com.x - origin.x, 0.0, com.z - origin.z);
        let dist_xz = d_xz.length();
        let effective_radius = event.radius + self.bound_radius;
        if dist_xz > effective_radius || !dist_xz.is_finite() {
            return;
        }

        // Smooth, punchy radial falloff: strong across the inner blast core and tapering cleanly to 0 at edge.
        let t = (dist_xz / effective_radius).clamp(0.0, 1.0);
        let falloff = (1.0 - 0.55 * t) * (1.0 - t).powf(0.5);
        if falloff <= 1e-3 {
            return;
        }

        // Deduplicate simultaneous local predicted blast + server `CorpseLaunch` echo from the
        // same epicenter within 0.35 s so Corpse Explosion never double-stacks launch velocity.
        if event.direction.is_none()
            && event.ttl_s <= 0.0
            && (self.age_s - self.last_blast_age_s) < 0.35
            && (origin.x - self.last_blast_origin[0]).hypot(origin.z - self.last_blast_origin[1])
                < 4.0
        {
            self.airborne = true;
            self.pending_landing = None;
            self.locally_launched_or_released = true;
            self.needs_landing_report = true;
            return;
        }

        self.sleeping = false;
        self.low_energy_time = 0.0;

        // Strictly radial outward vector from impact epicenter -> corpse COM (deterministic 360-deg scatter if stacked at epicenter).
        let radial_dir = if dist_xz > 1e-3 {
            d_xz / dist_xz
        } else {
            let (s, c) = self.vortex_phase.sin_cos();
            Vec3::new(c, 0.0, s)
        };
        let push_dir = match event.direction {
            Some(d) => {
                let dv = safe_normalize_xz(Vec3::from(d), radial_dir);
                let mixed = (dv * 0.65 + radial_dir * 0.35).normalize_or_zero();
                if mixed.length_squared() > 0.5 { mixed } else { radial_dir }
            }
            None => radial_dir,
        };

        let mut dv = (push_dir * (event.strength * falloff) + Vec3::Y * (event.upward_lift * falloff))
            * impulse_scale;
        let dv_len = dv.length();
        const MAX_IMPULSE_DV: f32 = 58.0;
        if dv_len > MAX_IMPULSE_DV && dv_len.is_finite() {
            dv *= MAX_IMPULSE_DV / dv_len;
        }

        if dv.y > 1.2 || dv.x.hypot(dv.z) > 3.5 {
            self.airborne = true;
            self.pending_landing = None;
            self.just_launched = true;
            self.locally_launched_or_released = true;
            self.needs_landing_report = true;
            if event.direction.is_none() && event.ttl_s <= 0.0 {
                self.last_blast_age_s = self.age_s;
                self.last_blast_origin = [origin.x, origin.z];
            }
            // Clear ground contact slightly so tangential ground friction never steals frame-0 blast launch speed.
            self.com.y += 0.14;
        }

        let spin_axis = Vec3::Y.cross(push_dir).normalize_or_zero();
        let spin_mag = (event.torque * falloff * impulse_scale * 0.52).clamp(-16.0, 16.0);
        let spin = if spin_axis.length_squared() > 0.5 {
            spin_axis * spin_mag
        } else {
            Vec3::X * spin_mag
        };
        let yaw_spin = ((self.vortex_phase - std::f32::consts::PI) * 0.5) * falloff * impulse_scale;

        // Replace stale opposite horizontal sliding velocity on direct radial blasts so launch direction is crisp.
        if event.direction.is_none() && dv.x.hypot(dv.z) > 4.0 {
            let cur_along = self.vel.x * push_dir.x + self.vel.z * push_dir.z;
            if cur_along < 0.0 {
                self.vel.x -= push_dir.x * cur_along * 0.85;
                self.vel.z -= push_dir.z * cur_along * 0.85;
            }
        }

        self.vel += dv;
        self.vel.y = self.vel.y.max(dv.y * 0.92);
        self.ang_vel += spin + Vec3::Y * yaw_spin;
        self.kick_limb_joints(dv, spin_mag);
        self.update_fk();
    }

    /// Advances the ragdoll by `dt` seconds against terrain, active vortices, and hero footstep push.
    pub fn step(
        &mut self,
        dt: f32,
        terrain: &dyn TerrainQuery,
        vortices: &[VortexField],
        hero_push: Option<(Vec3, Vec3)>,
        config: &PhysicsConfig,
    ) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let dt = dt.min(0.05);
        self.age_s += dt;
        if self.post_land_cooldown_s > 0.0 {
            self.post_land_cooldown_s = (self.post_land_cooldown_s - dt).max(0.0);
        }
        if let Some((owner, rem)) = self.last_released_owner {
            let next = rem - dt;
            if next <= 0.0 {
                self.last_released_owner = None;
            } else {
                self.last_released_owner = Some((owner, next));
            }
        }

        // Reconcile exclusive GrabOwner against currently active vortices:
        // - If already grabbed, ONLY the owning vortex may act on this corpse (never stolen!).
        // - If the owning vortex has expired/ended locally, release cleanly with tangential spiral fling.
        // - If ungrabbed (and not converging to a server landing), acquire the nearest overlapping
        //   grabbing vortex exclusively (never re-acquiring a vortex we just released).
        let mut active_grab_vortex_idx: Option<usize> = None;
        if let Some(owner) = self.grab_owner {
            if let Some(idx) = vortices.iter().position(|v| v.matches_grab_owner(owner)) {
                active_grab_vortex_idx = Some(idx);
                self.grab_orphan_s = 0.0;
                self.last_vortex_origin = Some(Vec3::from(vortices[idx].origin));
                self.last_vortex_skill_id = vortices[idx].skill_id;
                if self.sleeping {
                    self.sleeping = false;
                    self.low_energy_time = 0.0;
                    self.com.y += 0.16;
                    self.vel.y = self.vel.y.max(4.5);
                    self.airborne = true;
                    self.just_launched = true;
                }
            } else if !self.grab_locked_by_server {
                self.release_grab(None);
            } else {
                self.grab_orphan_s += dt;
                if self.grab_orphan_s > 0.35 {
                    self.release_grab(None);
                }
            }
        }
        if self.grab_owner.is_none()
            && self.pending_landing.is_none()
            && self.post_land_cooldown_s <= 0.0
        {
            let com = self.com;
            let mut best: Option<(usize, f32, GrabOwner)> = None;
            for (idx, v) in vortices.iter().enumerate() {
                let Some(owner) = v.grab_owner() else {
                    continue;
                };
                if v.remaining_s <= 0.0 {
                    continue;
                }
                if self
                    .last_released_owner
                    .is_some_and(|(rel, _)| rel == owner || v.matches_grab_owner(rel))
                {
                    continue;
                }
                let d_xz = (com.x - v.origin[0]).hypot(com.z - v.origin[2]);
                let capture_r = v.radius + self.bound_radius * 0.65;
                if d_xz.is_finite() && d_xz <= capture_r && best.is_none_or(|b| d_xz < b.1) {
                    best = Some((idx, d_xz, owner));
                }
            }
            if let Some((idx, _, owner)) = best {
                self.grab_owner = Some(owner);
                self.grab_orphan_s = 0.0;
                self.was_vortex_carried = true;
                self.last_vortex_origin = Some(Vec3::from(vortices[idx].origin));
                self.last_vortex_skill_id = vortices[idx].skill_id;
                active_grab_vortex_idx = Some(idx);
                self.airborne = true;
                if self.sleeping {
                    self.sleeping = false;
                    self.low_energy_time = 0.0;
                    self.com.y += 0.16;
                    self.vel.y = self.vel.y.max(4.5);
                    self.just_launched = true;
                }
            }
        }

        // Check wake triggers for sleeping ragdolls so idle corpses stay zero-cost.
        if self.sleeping {
            let com = self.com;
            let non_grab_vortex_hits = vortices.iter().any(|v| {
                v.grab_owner().is_none()
                    && v.remaining_s > 0.0
                    && (com.x - v.origin[0]).hypot(com.z - v.origin[2])
                        <= v.radius + self.bound_radius * 0.75
            });
            let hero_hits = hero_push.is_some_and(|(hpos, hvel)| {
                hvel.length_squared() > 1.0
                    && Vec3::new(com.x - hpos.x, 0.0, com.z - hpos.z).length()
                        <= 2.2 + self.bound_radius * 0.6
            });
            if !non_grab_vortex_hits && !hero_hits && self.grab_owner.is_none() {
                return;
            }
            self.sleeping = false;
            self.low_energy_time = 0.0;
            if non_grab_vortex_hits {
                self.com.y += 0.16;
                self.vel.y = self.vel.y.max(4.5);
                self.airborne = true;
                self.just_launched = true;
            }
        }

        let substeps = config.substeps.max(1);
        let sub_dt = dt / (substeps as f32);

        for _ in 0..substeps {
            self.step_substep(
                sub_dt,
                terrain,
                vortices,
                active_grab_vortex_idx,
                hero_push,
                config,
            );
        }

        self.update_fk();
        self.update_landing_and_airborne(dt, terrain, vortices);
        self.update_fk();
    }

    /// Returns the lowest vertical clearance above the ground across all physical body bones.
    fn min_body_clearance(&self, terrain: &dyn TerrainQuery) -> f32 {
        let mut min_clear = self.com.y - (terrain.ground_y(self.com.x, self.com.z) + self.core_radius);
        for b in &self.bones {
            if !b.is_body_contact {
                continue;
            }
            let floor_y = terrain.ground_y(b.world_pos.x, b.world_pos.z) + b.radius;
            min_clear = min_clear.min(b.world_pos.y - floor_y);
        }
        min_clear
    }

    fn step_substep(
        &mut self,
        dt: f32,
        terrain: &dyn TerrainQuery,
        vortices: &[VortexField],
        active_grab_vortex_idx: Option<usize>,
        hero_push: Option<(Vec3, Vec3)>,
        config: &PhysicsConfig,
    ) {
        let damp = config.air_damping.powf(dt * 60.0);
        let air_drag_ff = (-60.0 * config.air_damping.ln()).clamp(0.0, 2.0);
        let mut accel = Vec3::new(0.0, config.gravity, 0.0);
        let mut torque = Vec3::ZERO;
        let mut in_vortex = false;
        let mut vortex_lifting = false;

        if let Some(idx) = active_grab_vortex_idx
            && let Some(v) = vortices.get(idx)
        {
            // Exclusive GrabOwner: ONLY the owning vortex drives this corpse!
            let (va, vt, captured) = eval_vortex_body_forces(
                self.com,
                self.vel,
                v,
                config.impulse_scale,
                air_drag_ff,
                self.age_s,
                self.vortex_phase,
                self.bound_radius,
                true,
            );
            if captured {
                in_vortex = true;
                self.last_vortex_origin = Some(Vec3::from(v.origin));
                self.last_vortex_skill_id = v.skill_id;
                if v.upward_lift > 1.0 {
                    vortex_lifting = true;
                }
                accel += va;
                torque += vt;
            }
        } else if self.grab_owner.is_none() {
            // Only non-grabbing fields (e.g. Blessed Hammer outward swirl) act on ungrabbed corpses.
            for v in vortices {
                if v.grab_owner().is_some() {
                    continue;
                }
                let (va, vt, captured) = eval_vortex_body_forces(
                    self.com,
                    self.vel,
                    v,
                    config.impulse_scale,
                    air_drag_ff,
                    self.age_s,
                    self.vortex_phase,
                    self.bound_radius,
                    false,
                );
                if captured {
                    in_vortex = true;
                    if v.upward_lift > 1.0 {
                        vortex_lifting = true;
                    }
                    accel += va;
                    torque += vt;
                }
            }
        }
        if self.grab_owner.is_none()
            && let Some((hpos, hvel)) = hero_push
        {
            accel += eval_hero_push_accel(self.com, hpos, hvel) * config.impulse_scale;
        }

        let prev_com = self.com;
        self.vel = (self.vel + accel * dt) * damp;
        let speed = self.vel.length();
        const MAX_SPEED: f32 = 65.0;
        if speed > MAX_SPEED && speed.is_finite() {
            self.vel *= MAX_SPEED / speed;
        } else if !self.vel.is_finite() {
            self.vel = Vec3::ZERO;
        }
        self.com += self.vel * dt;
        if !self.com.is_finite() {
            self.com = self.server_anchor;
            self.vel = Vec3::ZERO;
        }

        self.ang_vel = (self.ang_vel + torque * dt) * damp;
        let ang_speed = self.ang_vel.length();
        const MAX_ANG_SPEED: f32 = 22.0;
        if ang_speed > MAX_ANG_SPEED && ang_speed.is_finite() {
            self.ang_vel *= MAX_ANG_SPEED / ang_speed;
        } else if !self.ang_vel.is_finite() {
            self.ang_vel = Vec3::ZERO;
        }
        let cur_ang_speed = self.ang_vel.length();
        if cur_ang_speed > 1e-5 && cur_ang_speed.is_finite() {
            let dq = Quat::from_axis_angle(self.ang_vel / cur_ang_speed, cur_ang_speed * dt);
            self.rot = (dq * self.rot).normalize();
        }

        // Step articulated appendage joints with inertial whip, gravity droop, and strict cone swing limits.
        self.step_articulated_joints(dt, accel, in_vortex);

        // Wall collision & ricochet before ground contact so corpses never tunnel through walls.
        let mut wall_hit = false;
        if !terrain.is_walkable(self.com.x, self.com.z) && terrain.is_walkable(prev_com.x, prev_com.z) {
            wall_hit = true;
            let wall_n = estimate_wall_normal(prev_com, self.com, terrain);
            let mut lo = 0.0f32;
            let mut hi = 1.0f32;
            for _ in 0..6 {
                let mid = 0.5 * (lo + hi);
                let tx = prev_com.x + (self.com.x - prev_com.x) * mid;
                let tz = prev_com.z + (self.com.z - prev_com.z) * mid;
                if terrain.is_walkable(tx, tz) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            self.com.x = prev_com.x + (self.com.x - prev_com.x) * lo;
            self.com.z = prev_com.z + (self.com.z - prev_com.z) * lo;
            let vn = self.vel.x * wall_n.x + self.vel.z * wall_n.z;
            if vn < 0.0 {
                let reflect = (1.0 + config.wall_restitution) * vn;
                self.vel.x -= reflect * wall_n.x;
                self.vel.z -= reflect * wall_n.z;
                self.ang_vel += Vec3::Y * (vn.abs() * 0.35);
                self.kick_limb_joints(wall_n * (-vn * 0.5), vn.abs() * 0.4);
            }
        }
        let _ = wall_hit;

        // Recompute exact FK bone positions to test every physical body bone against terrain height.
        self.update_fk();

        // Ground collision: keep every physical body bone above floor, bounce cleanly, and tip flat to rest.
        let mut max_pen = 0.0f32;
        let mut contact_sum = Vec3::ZERO;
        let mut contact_count = 0u32;
        for b in &mut self.bones {
            if !b.is_body_contact {
                continue;
            }
            let floor_y = terrain.ground_y(b.world_pos.x, b.world_pos.z) + b.radius;
            let pen = floor_y - b.world_pos.y;
            if pen > 0.0 {
                if pen > max_pen {
                    max_pen = pen;
                }
                contact_sum += b.world_pos;
                contact_count += 1;
                if let Some(j) = &mut b.joint {
                    j.ang_vel *= 0.72;
                }
            }
        }
        let com_min_y = terrain.ground_y(self.com.x, self.com.z) + self.core_radius;
        let com_pen = com_min_y - self.com.y;
        if com_pen > max_pen {
            max_pen = com_pen;
        }

        if max_pen > 0.0 {
            self.com.y += max_pen;
            if !self.just_launched {
                let n = terrain.ground_normal(self.com.x, self.com.z);
                let vn = self.vel.dot(n);
                if vn < 0.0 && (!vortex_lifting || vn < -1.5) {
                    let vt = self.vel - n * vn;
                    let speed_t = vt.length();
                    let bounce = if -vn > 2.0 {
                        -vn * config.ground_restitution
                    } else {
                        0.0
                    };
                    // Smooth Coulomb kinetic ground friction + light drag so corpses bounce
                    // naturally once and visibly slide/skitter across the floor before stopping.
                    let new_vt = if speed_t > 1e-4 && speed_t.is_finite() {
                        let dir_t = vt / speed_t;
                        let mu = config.ground_friction;
                        let g_mag = config.gravity.abs();
                        let next_speed = if bounce > 0.0 {
                            (speed_t - mu * (-vn) * 0.40).max(speed_t * 0.65)
                        } else {
                            let drag = (-0.65 * dt).exp();
                            (speed_t * drag - mu * g_mag * dt).max(0.0)
                        };
                        dir_t * next_speed
                    } else {
                        Vec3::ZERO
                    };
                    self.vel = new_vt + n * bounce;
                    let ang_fric = (-4.2 * dt).exp().clamp(0.0, 1.0);
                    self.ang_vel *= ang_fric;
                    // Roll torque from tangential ground sliding velocity.
                    let roll = n.cross(new_vt) * 0.16;
                    self.ang_vel += roll * (dt * 10.0);
                    // Contact lever tipping torque when hitting on an edge/limb.
                    if contact_count > 0 && bounce > 0.0 {
                        let contact_pt = contact_sum / (contact_count as f32);
                        let lever = contact_pt - self.com;
                        let tip = lever.cross(n * (-vn).min(12.0)) * 0.30;
                        self.ang_vel += tip * dt * 8.0;
                    }
                }
            }
        }
        // Smooth physical righting/flattening torque whenever near or on the ground so corpses
        // tumble naturally onto their backs/fronts/sides and NEVER freeze upside-down on heads.
        let clearance_now = if max_pen > 0.0 {
            0.0
        } else {
            self.min_body_clearance(terrain)
        };
        if !in_vortex && !self.just_launched && clearance_now <= 0.55 && self.vel.y.abs() < 4.0 {
            if self.started_prone {
                let world_up = self.rot * Vec3::Y;
                if world_up.y < 0.92 {
                    let cross = world_up.cross(Vec3::Y);
                    let right_axis = if cross.length_squared() > 1e-4 && cross.is_finite() {
                        cross.normalize()
                    } else {
                        let world_spine = self.rot * self.local_spine_axis;
                        let spine_horiz = Vec3::new(world_spine.x, 0.0, world_spine.z);
                        if spine_horiz.length_squared() > 1e-4 && spine_horiz.is_finite() {
                            spine_horiz.normalize()
                        } else {
                            Vec3::X
                        }
                    };
                    let tilt_angle = world_up.y.clamp(-1.0, 1.0).acos();
                    let target_rate = (tilt_angle * 9.0).clamp(1.6, 8.0);
                    let cur_rate = self.ang_vel.dot(right_axis);
                    self.ang_vel += right_axis * ((target_rate - cur_rate) * (14.0 * dt).min(1.0));
                }
            } else {
                let world_spine = self.rot * self.local_spine_axis;
                if world_spine.y.abs() > 0.14 {
                    let horiz = Vec3::new(world_spine.x, 0.0, world_spine.z);
                    let s_horiz = if horiz.length_squared() > 1e-4 && horiz.is_finite() {
                        horiz.normalize()
                    } else {
                        let (s, c) = self.vortex_phase.sin_cos();
                        Vec3::new(c, 0.0, s)
                    };
                    // `world_spine x s_horiz` rotates `world_spine` strictly downward toward horizontal
                    // for both upright (`y > 0`) and upside-down (`y < 0`) orientations.
                    let flat_axis = world_spine.cross(s_horiz).normalize_or_zero();
                    if flat_axis.length_squared() > 0.5 {
                        let tilt_angle = world_spine.y.abs().clamp(0.0, 1.0).asin();
                        let target_rate = (tilt_angle * 8.5).clamp(1.2, 6.5);
                        let cur_rate = self.ang_vel.dot(flat_axis);
                        self.ang_vel += flat_axis * ((target_rate - cur_rate) * (12.0 * dt).min(1.0));
                    }
                }
            }
        }
        // Gently relax articulated limb joints toward their flat rest pose when settled near the
        // floor so bent legs and arms settle onto the ground instead of freezing sticking up.
        if !in_vortex && !self.just_launched && clearance_now <= 0.45 && self.vel.length() < 4.0 {
            let relax_alpha = (5.5 * dt).min(1.0);
            let ang_damp = (-6.0 * dt).exp();
            for b in &mut self.bones {
                if let Some(j) = &mut b.joint {
                    j.flex_rot = j.flex_rot.slerp(Quat::IDENTITY, relax_alpha).normalize();
                    j.ang_vel *= ang_damp;
                }
            }
        }
        self.just_launched = false;

        // Clamp maximum horizontal drift from the server-authoritative corpse tile cleanly.
        // While actively carried by an exclusive GrabOwner vortex, allow free travel with the
        // owning Tornado/Hurricane/Whirlwind; after release, allow generous landing distance so
        // carried corpses settle naturally where they land instead of snapping back.
        if self.grab_owner.is_none() {
            let max_drift = if self.was_vortex_carried {
                config.max_corpse_drift_hd.max(64.0)
            } else {
                config.max_corpse_drift_hd
            };
            let delta_xz = Vec3::new(
                self.com.x - self.server_anchor.x,
                0.0,
                self.com.z - self.server_anchor.z,
            );
            let dist_xz = delta_xz.length();
            if dist_xz > max_drift && dist_xz.is_finite() {
                let clamped = delta_xz * (max_drift / dist_xz);
                self.com.x = self.server_anchor.x + clamped.x;
                self.com.z = self.server_anchor.z + clamped.z;
                let out_n = delta_xz / dist_xz;
                let v_out = self.vel.dot(out_n);
                if v_out > 0.0 {
                    self.vel -= out_n * v_out;
                }
            }
        }

        // Sleep check (only when grounded, lying flat horizontally, not in a vortex, and no pending snap).
        let limb_energy: f32 = self
            .bones
            .iter()
            .filter_map(|b| b.joint.as_ref().map(|j| j.ang_vel.length_squared()))
            .sum();
        let energy =
            0.5 * self.vel.length_squared() + 0.25 * self.ang_vel.length_squared() + 0.02 * limb_energy;
        let grounded_near_floor = max_pen > 0.0 || clearance_now < 0.35;
        let lying_flat = if self.started_prone {
            (self.rot * Vec3::Y).y >= 0.85
        } else {
            (self.rot * self.local_spine_axis).y.abs() <= 0.25
        };
        if !in_vortex
            && self.grab_owner.is_none()
            && grounded_near_floor
            && lying_flat
            && self.pending_landing.is_none()
            && energy < config.sleep_energy_threshold
        {
            self.low_energy_time += dt;
            if self.low_energy_time >= config.sleep_delay_s {
                self.sleeping = true;
                self.airborne = false;
                self.locally_launched_or_released = false;
                self.vel = Vec3::ZERO;
                self.ang_vel = Vec3::ZERO;
                for b in &mut self.bones {
                    if let Some(j) = &mut b.joint {
                        j.ang_vel = Vec3::ZERO;
                    }
                }
            }
        } else {
            self.low_energy_time = 0.0;
        }
    }

    /// Advances all articulated appendage joint springs with inertial whip, gravity droop,
    /// and strict cone-angle clamping so limbs flail dynamically without ever stretching.
    fn step_articulated_joints(&mut self, dt: f32, core_accel: Vec3, in_vortex: bool) {
        let n = self.bones.len();
        let gravity_world = Vec3::new(0.0, -34.0, 0.0);
        let inertial_world = -(core_accel - gravity_world);
        for i in 0..n {
            if self.bones[i].joint.is_none() || self.bones[i].is_root {
                continue;
            }
            let pi = self.bones[i].parent as usize;
            let parent_rot_inv = self.bones[pi].world_rot.inverse();
            let local_inert = parent_rot_inv * inertial_world;
            let local_grav = parent_rot_inv * gravity_world;
            if let Some(j) = &mut self.bones[i].joint {
                let cur_dir = j.flex_rot * j.local_limb_dir;
                let inert_torque = cur_dir.cross(local_inert) * (0.045 * j.inertia_gain);
                let grav_torque = cur_dir.cross(local_grav) * (0.018 * j.gravity_gain);
                let vortex_flail = if in_vortex {
                    Vec3::new(
                        (self.age_s * 9.0 + i as f32).sin(),
                        (self.age_s * 7.0 + i as f32 * 1.7).cos(),
                        (self.age_s * 8.0 + i as f32 * 2.3).sin(),
                    ) * (6.0 * j.inertia_gain)
                } else {
                    Vec3::ZERO
                };
                // Spring restoring torque from current `flex_rot` toward `Quat::IDENTITY`.
                let (axis, angle) = quat_axis_angle(j.flex_rot);
                let spring_torque = -axis * (angle * j.stiffness);
                let damp_torque = -j.ang_vel * j.damping;
                let ang_acc = spring_torque + damp_torque + inert_torque + grav_torque + vortex_flail;
                j.ang_vel = (j.ang_vel + ang_acc * dt).clamp_length_max(14.0);
                let w = j.ang_vel.length();
                if w > 1e-5 && w.is_finite() {
                    let dq = Quat::from_axis_angle(j.ang_vel / w, w * dt);
                    j.flex_rot = (dq * j.flex_rot).normalize();
                }
                // Strict anatomical cone clamp so joints never fold inside-out.
                let (clamped_axis, clamped_angle) = quat_axis_angle(j.flex_rot);
                if clamped_angle > j.max_swing_rad {
                    j.flex_rot = Quat::from_axis_angle(clamped_axis, j.max_swing_rad).normalize();
                    let out_w = j.ang_vel.dot(clamped_axis);
                    if out_w > 0.0 {
                        j.ang_vel -= clamped_axis * (out_w * 1.15);
                    }
                }
                if !j.flex_rot.is_finite() || !j.ang_vel.is_finite() {
                    j.flex_rot = Quat::IDENTITY;
                    j.ang_vel = Vec3::ZERO;
                }
            }
        }
    }

    fn update_landing_and_airborne(
        &mut self,
        dt: f32,
        terrain: &dyn TerrainQuery,
        vortices: &[VortexField],
    ) {
        if self.grab_owner.is_some() {
            self.airborne = true;
            return;
        }
        if self.airborne_hold_s > 0.0 {
            self.airborne_hold_s = (self.airborne_hold_s - dt).max(0.0);
            self.airborne = true;
            return;
        }
        let com = self.com;
        let vortex_lifting = vortices.iter().any(|v| {
            let d_xz = (com.x - v.origin[0]).hypot(com.z - v.origin[2]);
            v.remaining_s > 0.0
                && v.upward_lift > 1.0
                && d_xz <= v.radius + self.bound_radius * 0.75
                && self
                    .last_released_owner
                    .is_none_or(|(owner, _)| !v.matches_grab_owner(owner))
        });
        if vortex_lifting {
            self.airborne = true;
            return;
        }
        let clearance = self.min_body_clearance(terrain);
        let speed_h = self.vel.x.hypot(self.vel.z);
        let still_sliding_or_airborne = clearance > 0.35 || speed_h > 1.2 || self.vel.y.abs() > 1.2;

        if clearance > 0.45 || self.vel.y > 1.8 {
            self.airborne = true;
        } else if !still_sliding_or_airborne {
            self.airborne = false;
        }

        // Never tractor-beam an airborne or actively sliding corpse! Let natural ballistic flight
        // and ground slide finish first, then gently ease along the ground for small walkable-tile
        // snaps (`<= 4.0` HD) or remote peer corpses that were not locally launched/released.
        if self.airborne || still_sliding_or_airborne {
            return;
        }
        if let Some([tx, tz]) = self.pending_landing {
            let dx = tx - self.com.x;
            let dz = tz - self.com.z;
            let dist_xz = dx.hypot(dz);
            if dist_xz <= 4.0 || !self.locally_launched_or_released {
                let alpha = (1.0 - (-8.0 * dt).exp()).clamp(0.0, 1.0);
                self.com.x += dx * alpha;
                self.com.z += dz * alpha;
                let floor_min_y = terrain.ground_y(self.com.x, self.com.z) + self.core_radius;
                if self.com.y < floor_min_y {
                    self.com.y = floor_min_y;
                }
                self.vel.x *= (1.0 - 8.0 * dt).clamp(0.0, 1.0);
                self.vel.z *= (1.0 - 8.0 * dt).clamp(0.0, 1.0);
                if dist_xz < 0.06 {
                    self.com.x = tx;
                    self.com.z = tz;
                    self.vel = Vec3::ZERO;
                    self.pending_landing = None;
                    self.locally_launched_or_released = false;
                }
            } else {
                // Stale distant server landing on a locally launched/released corpse: drop it
                // rather than rubber-banding the corpse backward!
                self.pending_landing = None;
            }
        }
    }

    /// Reconstructs an actor-local `d2r_animation::Pose` (`world` + `skin` matrices)
    /// compatible with both GPU key-4 palette skinning and CPU vertex skinning.
    pub fn build_pose(&self, skeleton: &Skeleton, actor_world: &Matrix) -> Pose {
        let actor_m = mat4_from_row(actor_world);
        let actor_inv = if actor_m.determinant().abs() > 1e-8 {
            actor_m.inverse()
        } else {
            Mat4::IDENTITY
        };
        let n = skeleton.bones.len().min(self.bones.len());
        let mut world_mats = Vec::with_capacity(n);
        let mut skin_mats = Vec::with_capacity(n);

        for i in 0..n {
            let b = &self.bones[i];
            let pos = if b.world_pos.is_finite() { b.world_pos } else { self.server_anchor };
            let rot = if b.world_rot.is_finite() && b.world_rot.length_squared() > 1e-6 {
                b.world_rot.normalize()
            } else {
                Quat::IDENTITY
            };
            let bone_world = compose_affine(pos, rot, b.init_scale);
            let local_world = row_from_mat4(actor_inv * bone_world);
            let skin = multiply(&skeleton.bones[i].inverse, &local_world);
            world_mats.push(local_world);
            skin_mats.push(skin);
        }

        Pose {
            local: world_mats.clone(),
            world: world_mats,
            skin: skin_mats,
        }
    }
}

/// Extracts `(unit_axis, non_negative_angle_rad)` in `[0, PI]` from a unit quaternion.
fn quat_axis_angle(q: Quat) -> (Vec3, f32) {
    let qn = if q.is_finite() && q.length_squared() > 1e-6 {
        q.normalize()
    } else {
        return (Vec3::Y, 0.0);
    };
    let q_pos = if qn.w < 0.0 { -qn } else { qn };
    let v = Vec3::new(q_pos.x, q_pos.y, q_pos.z);
    let v_len = v.length();
    if v_len < 1e-5 {
        return (Vec3::Y, 0.0);
    }
    let angle = 2.0 * v_len.atan2(q_pos.w);
    (v / v_len, angle)
}

/// Assigns anatomical ragdoll joint spring properties to appendage bones while leaving
/// torso/pelvis/root bones rigidly locked so the core body never distorts or stretches.
fn classify_articulated_joint(name: &str, local_limb_dir: Vec3) -> Option<ArticulatedJoint> {
    let lower = name.to_ascii_lowercase();
    let (max_swing_rad, stiffness, damping, inertia_gain, gravity_gain) =
        if lower.contains("head") || lower.contains("neck") {
            (0.52, 22.0, 5.2, 0.85, 0.7)
        } else if lower.contains("forearm")
            || lower.contains("elbow")
            || lower.contains("lowerarm")
            || lower.contains("hand")
            || lower.contains("wrist")
        {
            (0.85, 13.0, 3.6, 1.15, 0.9)
        } else if lower.contains("upperarm")
            || lower.contains("shoulder")
            || lower.contains("clavicle")
            || lower.contains("arm")
        {
            (0.92, 11.0, 3.4, 1.2, 1.0)
        } else if lower.contains("calf")
            || lower.contains("shin")
            || lower.contains("knee")
            || lower.contains("lowerleg")
            || lower.contains("foot")
            || lower.contains("ankle")
        {
            (0.78, 14.0, 3.8, 1.0, 0.85)
        } else if lower.contains("thigh") || lower.contains("upperleg") || lower.contains("leg") {
            (0.82, 12.0, 3.5, 1.05, 0.9)
        } else if lower.contains("tail") || lower.contains("wing") {
            (0.82, 10.0, 3.2, 1.25, 0.9)
        } else {
            return None;
        };

    Some(ArticulatedJoint {
        flex_rot: Quat::IDENTITY,
        ang_vel: Vec3::ZERO,
        max_swing_rad,
        stiffness,
        damping,
        inertia_gain,
        gravity_gain,
        local_limb_dir,
    })
}

fn estimate_wall_normal(prev: Vec3, cur: Vec3, terrain: &dyn TerrainQuery) -> Vec3 {
    let x_blocked = !terrain.is_walkable(cur.x, prev.z);
    let z_blocked = !terrain.is_walkable(prev.x, cur.z);
    let dx = cur.x - prev.x;
    let dz = cur.z - prev.z;
    let nx = if x_blocked { -dx.signum() } else { 0.0 };
    let nz = if z_blocked { -dz.signum() } else { 0.0 };
    let n = Vec3::new(nx, 0.0, nz);
    if n.length_squared() > 0.25 {
        n.normalize()
    } else {
        safe_normalize_xz(prev - cur, Vec3::X)
    }
}

/// Evaluates orbital swirl, centripetal funnel confinement, funnel travel entrainment,
/// vertical suction, and tumble torque for a 6-DOF ragdoll corpse inside `v`.
#[allow(clippy::too_many_arguments)]
fn eval_vortex_body_forces(
    com: Vec3,
    vel: Vec3,
    v: &VortexField,
    impulse_scale: f32,
    air_drag_ff: f32,
    age_s: f32,
    vortex_phase: f32,
    bound_radius: f32,
    already_grabbed: bool,
) -> (Vec3, Vec3, bool) {
    let origin = Vec3::from(v.origin);
    let offset = com - origin;
    let horiz = Vec3::new(offset.x, 0.0, offset.z);
    let dist = horiz.length();
    let capture_radius = v.radius + bound_radius * 0.65;
    if !dist.is_finite() || impulse_scale <= 0.0 {
        return (Vec3::ZERO, Vec3::ZERO, false);
    }
    if !already_grabbed && dist > capture_radius {
        return (Vec3::ZERO, Vec3::ZERO, false);
    }

    let t = (dist / capture_radius.max(0.5)).clamp(0.0, 1.0);
    let core_factor = if already_grabbed {
        1.0
    } else {
        (1.0 - t).powf(0.5)
    };
    let radial = if dist > 1e-3 {
        horiz / dist
    } else {
        let (s, c) = (vortex_phase + age_s * 3.0).sin_cos();
        Vec3::new(c, 0.0, s)
    };
    let tangent = Vec3::new(-radial.z, 0.0, radial.x);
    let funnel_vel = Vec3::new(v.velocity[0], 0.0, v.velocity[2]);
    let rel_vel_xz = Vec3::new(vel.x - funnel_vel.x, 0.0, vel.z - funnel_vel.z);
    let v_tan = rel_vel_xz.dot(tangent);
    let v_rad = rel_vel_xz.dot(radial);
    let scale_gain = impulse_scale.sqrt().clamp(0.4, 2.2);

    // Outward-swirl vortices (e.g. Blessed Hammer with negative inward_pull) push outward while swirling.
    if v.inward_pull < 0.0 {
        let swirl = tangent * (v.swirl_strength * core_factor * impulse_scale);
        let push = radial * ((-v.inward_pull) * core_factor * impulse_scale);
        let lift = if v.upward_lift > 0.0 {
            let target_y = origin.y + 3.0 * core_factor;
            Vec3::Y * ((34.0 + (target_y - com.y) * 14.0 - vel.y * 3.0) * core_factor)
        } else {
            Vec3::ZERO
        };
        let torque = Vec3::Y * (v.swirl_strength * 0.14 * core_factor * scale_gain);
        return (swirl + push + lift, torque, true);
    }

    let phase_frac = (vortex_phase / std::f32::consts::TAU).clamp(0.0, 1.0);
    let (r_orbit, v_tan_target, target_y, k_tan, k_spring, k_damp, spin_scale) = match v.skill_id {
        // Druid Hurricane (250): circle smoothly at Hurricane's exact visual wind/debris ring
        // angular speed (~2.85 rad/s in the (d.z, 0, -d.x) = -tangent direction) at 6.4..8.6 HD
        // radius and clear airborne height y = 2.5..5.5 HD.
        Some(250) => {
            let r = 6.4 + phase_frac * 2.2;
            let v_t = -HURRICANE_ORBIT_OMEGA_RAD_S * r;
            let wave = (age_s * 2.4 + vortex_phase).sin() * 0.5;
            let ty = origin.y + (3.0 + phase_frac * 1.7 + wave).clamp(2.5, 5.5);
            (r, v_t, ty, 12.0, 28.0, 9.0, 0.12)
        }
        // Druid Tornado (245) / Twister (240): tight, energetic funnel swirl tracking the
        // specific travelling missile wherever it curves.
        Some(245) | Some(240) => {
            let r = 1.8 + phase_frac * 1.6;
            let omega = if v.skill_id == Some(245) { 7.0 } else { 6.2 };
            let v_t = (omega * r * scale_gain.clamp(0.85, 1.35)).clamp(12.0, 26.0);
            let wave = (age_s * 3.4 + vortex_phase).sin() * 0.9;
            let ty = origin.y + (3.4 + phase_frac * 3.0 + wave).clamp(2.6, 8.2);
            (r, v_t, ty, 13.0, 44.0, 10.0, 0.18)
        }
        // Barbarian Whirlwind (151): tight swirl around the spinning Barbarian throughout the pass.
        Some(151) => {
            let r = 2.4 + phase_frac * 1.6;
            let v_t = (7.4 * r * scale_gain.clamp(0.85, 1.3)).clamp(15.0, 26.0);
            let wave = (age_s * 3.2 + vortex_phase).sin() * 0.55;
            let ty = origin.y + (2.3 + phase_frac * 1.6 + wave).clamp(2.0, 4.8);
            (r, v_t, ty, 12.0, 40.0, 9.5, 0.16)
        }
        // Generic inward vortices (Abyss 402, custom mod fields).
        _ => {
            let r = (v.radius * 0.28).clamp(2.0, 4.0);
            let v_t = (v.swirl_strength * 0.42 * scale_gain).clamp(-26.0, 26.0);
            let wave = (age_s * 3.4 + vortex_phase).sin() * 0.85;
            let base_alt = (v.upward_lift * 0.145 * scale_gain).clamp(2.4, 6.2);
            let ty = origin.y + (base_alt + wave).clamp(2.2, 8.2);
            (r, v_t, ty, 10.0, 32.0, 8.5, 0.15)
        }
    };

    // 1. Tangential orbital velocity tracking + exact air-drag feedforward so steady-state
    //    angular velocity matches the target orbit speed accurately.
    let a_tan = tangent * ((v_tan_target - v_tan) * k_tan + v_tan_target * air_drag_ff);

    // 2. Exact centripetal compensation + radial spring confinement onto `r_orbit` so carried
    //    corpses circle cleanly without drifting outward or getting left behind on turns.
    let centripetal = (v_tan * v_tan) / dist.max(1.2);
    let spring_in = (dist - r_orbit) * k_spring;
    let a_rad = -radial * (centripetal + spring_in) - radial * (v_rad * k_damp);

    // 3. Funnel/caster travel feedforward so air damping never creates steady-state trail lag.
    let a_carry = funnel_vel * air_drag_ff;

    // 4. Vertical updraft holding grabbed corpses cleanly aloft inside the target band.
    let a_up = if v.upward_lift > 0.0 {
        let height_err = target_y - com.y;
        let raw_y = 34.0 + height_err * 20.0 - vel.y * 5.0;
        Vec3::Y * raw_y.clamp(-24.0, 125.0)
    } else {
        Vec3::ZERO
    };

    // 5. Lively multi-axis aerodynamic tumble spin inside the vortex.
    let spin_sign = if v_tan_target < 0.0 { -1.0 } else { 1.0 };
    let spin_tilt = Vec3::new(
        (age_s * 4.2 + vortex_phase).cos(),
        1.5 * spin_sign,
        (age_s * 4.2 + vortex_phase).sin(),
    );
    let torque = spin_tilt * (v.swirl_strength.abs().max(24.0) * spin_scale * scale_gain);

    (a_tan + a_rad + a_carry + a_up, torque, true)
}

/// Simplified field-point vortex acceleration used by reactive scenery/props (`PropBody`).
fn eval_vortex_accel(pos: Vec3, v: &VortexField) -> Vec3 {
    let origin = Vec3::from(v.origin);
    let offset = pos - origin;
    let horiz = Vec3::new(offset.x, 0.0, offset.z);
    let dist = horiz.length();
    if dist > v.radius || !dist.is_finite() {
        return Vec3::ZERO;
    }
    let falloff = (1.0 - dist / v.radius).clamp(0.0, 1.0);
    let radial = if dist > 1e-4 {
        horiz / dist
    } else {
        Vec3::X
    };
    let tangent = Vec3::new(-radial.z, 0.0, radial.x);
    let swirl = tangent * (v.swirl_strength * falloff);
    let pull_factor = if dist > 0.6 { falloff } else { -falloff * 0.25 };
    let pull = -radial * (v.inward_pull * pull_factor);
    let height_above = (pos.y - origin.y).max(0.0);
    let height_taper = (1.0 - height_above / 5.5).clamp(0.0, 1.0);
    let lift = if v.upward_lift > 0.0 {
        Vec3::Y * ((34.0 + v.upward_lift) * falloff * height_taper)
    } else {
        Vec3::ZERO
    };
    swirl + pull + lift
}

fn eval_hero_push_accel(pos: Vec3, hero_pos: Vec3, hero_vel: Vec3) -> Vec3 {
    let speed = hero_vel.length();
    if speed < 0.8 {
        return Vec3::ZERO;
    }
    let offset = Vec3::new(pos.x - hero_pos.x, 0.0, pos.z - hero_pos.z);
    let dist = offset.length();
    const HERO_PUSH_RADIUS: f32 = 2.0;
    if dist >= HERO_PUSH_RADIUS || !dist.is_finite() {
        return Vec3::ZERO;
    }
    let falloff = 1.0 - dist / HERO_PUSH_RADIUS;
    let away = if dist > 1e-4 {
        offset / dist
    } else {
        safe_normalize_xz(hero_vel, Vec3::X)
    };
    let hdir = safe_normalize_xz(hero_vel, away);
    let dir = (away * 0.65 + hdir * 0.35).normalize_or_zero();
    dir * (speed * 16.0 * falloff) + Vec3::Y * (speed * 3.0 * falloff)
}

fn is_detail_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("finger")
        || lower.contains("thumb")
        || lower.contains("toe")
        || lower.contains("eye")
        || lower.contains("jaw")
        || lower.contains("eyelid")
        || lower.contains("brow")
        || lower.contains("tongue")
        || lower.contains("socket")
        || lower.contains("attach")
        || lower.contains("vfx")
        || lower.contains("fx_")
        || lower.contains("fx.")
        || lower.contains("weapon_loc")
}

fn is_torso_bone_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("pelvis")
        || lower.contains("hip")
        || lower.contains("spine")
        || lower.contains("chest")
        || lower.contains("torso")
        || lower.contains("rib")
}

// ---------------------------------------------------------------------------
// Living Monster Directional Hit-Lean Recoil
// ---------------------------------------------------------------------------

/// Damped harmonic spring state driving additive upper-body lean away from incoming hits.
#[derive(Clone, Debug)]
pub struct HitRecoilState {
    /// Horizontal world-space axis to rotate upper body around (`Vec3::Y.cross(hit_dir)`).
    pub lean_axis: Vec3,
    /// Horizontal hit direction (away from attacker/blast).
    pub hit_dir: Vec3,
    /// Current lean angle in radians (`-0.55..=0.55`).
    pub angle: f32,
    /// Angular velocity in rad/s.
    pub ang_vel: f32,
    /// Subtle horizontal stagger offset in HD units.
    pub push_offset: f32,
    /// Stagger velocity in HD units/s.
    pub push_vel: f32,
}

impl Default for HitRecoilState {
    fn default() -> Self {
        Self {
            lean_axis: Vec3::X,
            hit_dir: Vec3::Z,
            angle: 0.0,
            ang_vel: 0.0,
            push_offset: 0.0,
            push_vel: 0.0,
        }
    }
}

impl HitRecoilState {
    /// Applies a directional hit impulse away from the attacker or blast.
    pub fn kick(&mut self, away_dir: Vec3, strength: f32) {
        let dir = safe_normalize_xz(away_dir, self.hit_dir);
        let axis = Vec3::Y.cross(dir).normalize_or_zero();
        let axis = if axis.length_squared() > 0.5 { axis } else { Vec3::X };
        self.hit_dir = dir;
        self.lean_axis = axis;
        let s = strength.clamp(0.1, 3.0);
        self.ang_vel = (self.ang_vel + 6.5 * s).clamp(-14.0, 14.0);
        self.push_vel = (self.push_vel + 2.6 * s).clamp(-8.0, 8.0);
    }

    /// Steps the critically/under-damped elastic recoil spring.
    pub fn step(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let dt = dt.min(0.05);
        // Semi-implicit Euler in 2 substeps for unconditional stability.
        let h = dt * 0.5;
        for _ in 0..2 {
            let ang_acc = -175.0 * self.angle - 18.0 * self.ang_vel;
            self.ang_vel += ang_acc * h;
            self.angle = (self.angle + self.ang_vel * h).clamp(-0.55, 0.55);

            let push_acc = -160.0 * self.push_offset - 19.0 * self.push_vel;
            self.push_vel += push_acc * h;
            self.push_offset = (self.push_offset + self.push_vel * h).clamp(-0.45, 0.45);
        }
        if !self.angle.is_finite() || !self.ang_vel.is_finite() {
            self.angle = 0.0;
            self.ang_vel = 0.0;
        }
        if !self.push_offset.is_finite() || !self.push_vel.is_finite() {
            self.push_offset = 0.0;
            self.push_vel = 0.0;
        }
    }

    /// Returns `true` while the recoil spring still has visible energy.
    pub fn is_active(&self) -> bool {
        self.angle.abs() > 1e-3
            || self.ang_vel.abs() > 1e-2
            || self.push_offset.abs() > 1e-3
            || self.push_vel.abs() > 1e-2
    }
}

/// Computes per-bone upper-body lean weights (`0.0` feet/legs -> `1.0` chest/neck/head/arms)
/// from bone names and skeletal hierarchy so every monster species recoils naturally.
pub fn classify_upper_body_weights(skeleton: &Skeleton) -> Vec<f32> {
    let n = skeleton.bones.len();
    let mut weights = vec![0.0f32; n];
    let mut named_upper = false;

    for (i, b) in skeleton.bones.iter().enumerate() {
        let lower = b.name.to_ascii_lowercase();
        let w = if lower.contains("foot")
            || lower.contains("toe")
            || lower.contains("ankle")
            || lower.contains("shin")
            || lower.contains("calf")
            || lower.contains("knee")
            || lower.contains("thigh")
            || lower.contains("leg")
        {
            0.0
        } else if lower.contains("head") || lower.contains("neck") || lower.contains("jaw") {
            named_upper = true;
            1.0
        } else if lower.contains("chest")
            || lower.contains("rib")
            || lower.contains("shoulder")
            || lower.contains("clavicle")
            || lower.contains("arm")
            || lower.contains("hand")
            || lower.contains("wing")
        {
            named_upper = true;
            0.9
        } else if lower.contains("spine2") || lower.contains("spine3") || lower.contains("upper") {
            named_upper = true;
            0.85
        } else if lower.contains("spine") || lower.contains("torso") {
            named_upper = true;
            0.65
        } else if lower.contains("pelvis") || lower.contains("hip") {
            0.35
        } else if b.parent >= 0 && (b.parent as usize) < i {
            // Inherit parent weight for unnamed children (accessories, weapons, horns).
            weights[b.parent as usize]
        } else {
            0.25
        };
        weights[i] = w;
    }

    // Fallback for non-humanoid skeletons without standard spine/chest names:
    // ramp smoothly by depth from the root bone so non-root segments flex cleanly.
    if !named_upper && n > 1 {
        let mut depth = vec![0u32; n];
        let mut max_depth = 1u32;
        for (i, b) in skeleton.bones.iter().enumerate() {
            if b.parent >= 0 && (b.parent as usize) < i {
                depth[i] = depth[b.parent as usize] + 1;
                max_depth = max_depth.max(depth[i]);
            }
        }
        for i in 0..n {
            weights[i] = if i == 0 {
                0.25
            } else {
                (0.35 + 0.65 * (depth[i] as f32 / max_depth as f32)).clamp(0.0, 1.0)
            };
        }
    }

    weights
}

/// Applies additive living hit-lean recoil to an animated [`Pose`] without overriding the
/// underlying walk, attack, or hit-recovery clip.
pub fn apply_hit_recoil(
    skeleton: &Skeleton,
    base_pose: &Pose,
    actor_world: &Matrix,
    recoil: &HitRecoilState,
) -> Pose {
    if !recoil.is_active() {
        return base_pose.clone();
    }
    let actor_m = mat4_from_row(actor_world);
    let actor_inv = if actor_m.determinant().abs() > 1e-8 {
        actor_m.inverse()
    } else {
        Mat4::IDENTITY
    };
    let n = skeleton.bones.len().min(base_pose.world.len());
    let weights = classify_upper_body_weights(skeleton);
    let anchor = actor_m.w_axis.truncate();

    // Pivot slightly above ground (pelvis height) so feet stay planted while torso snaps back.
    let pivot = anchor + Vec3::Y * 1.4;
    let axis = if recoil.lean_axis.length_squared() > 0.5 && recoil.lean_axis.is_finite() {
        recoil.lean_axis.normalize()
    } else {
        Vec3::X
    };
    let push_vec = safe_normalize_xz(recoil.hit_dir, Vec3::Z) * recoil.push_offset;

    let mut world = Vec::with_capacity(n);
    let mut skin = Vec::with_capacity(n);

    for i in 0..n {
        let w = weights[i];
        if w <= 1e-4 {
            world.push(base_pose.world[i]);
            skin.push(base_pose.skin[i]);
            continue;
        }
        let bw = actor_m * mat4_from_row(&base_pose.world[i]);
        let (pos, rot, scale) = decompose_affine(bw);
        let q = Quat::from_axis_angle(axis, recoil.angle * w);
        let new_pos = pivot + q * (pos - pivot) + push_vec * w;
        let new_rot = (q * rot).normalize();
        let new_bw = compose_affine(new_pos, new_rot, scale);
        let local_world = row_from_mat4(actor_inv * new_bw);
        let bone_skin = multiply(&skeleton.bones[i].inverse, &local_world);
        world.push(local_world);
        skin.push(bone_skin);
    }

    Pose {
        local: base_pose.local.clone(),
        world,
        skin,
    }
}

// ---------------------------------------------------------------------------
// Reactive World Scenery & Props
// ---------------------------------------------------------------------------

/// Reaction category for placed world props and clutter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropClass {
    /// Structural walls, buildings, doors, waypoints, shrines, portals, stashes (never displaced).
    Static,
    /// Foliage, bushes, banners, flags, hanging chains/lanterns, cloth (wind sway + blast bend).
    Swayable,
    /// Barrels, urns, crates, jars, pots, baskets, bone piles, clutter (tilt, topple, and scatter).
    Scatterable,
}

/// Classifies a placed model path into its reactive scenery category.
///
/// Animated interactive objects (`is_animated == true`, e.g. doors, levers, chests) are always
/// treated as [`PropClass::Static`] so click targets and door animations stay exact.
pub fn classify_prop_path(path: &str, is_animated: bool) -> PropClass {
    if is_animated {
        return PropClass::Static;
    }
    let lower = path.to_ascii_lowercase();

    // Structural, architectural, and interactive gameplay fixtures must never move.
    const STATIC_KEYWORDS: &[&str] = &[
        "door", "gate", "wall", "pillar", "column", "arch", "bridge", "stair", "floor",
        "ground", "roof", "house", "building", "tower", "shrine", "waypoint", "portal",
        "stash", "well", "altar", "forge", "anvil", "statue", "obelisk", "monolith",
        "cliff", "ramp", "dock", "pier", "fort", "keep", "palace", "temple", "cathedral",
        "tomb", "crypt", "cellar", "sewer", "cairn", "gibbet_base", "fence_stone", "ledge",
    ];
    if STATIC_KEYWORDS.iter().any(|k| lower.contains(k)) {
        return PropClass::Static;
    }

    const SCATTER_KEYWORDS: &[&str] = &[
        "barrel", "urn", "crate", "box", "jar", "pot", "vase", "jug", "basket", "keg",
        "cask", "sack", "bag", "bucket", "pail", "stool", "chair", "bench", "bonepile",
        "skullpile", "bones", "skull", "rubble", "debris", "woodpile", "log", "plank",
        "casket", "coffin", "rack", "stand", "table", "cart", "wheel", "candle", "chest_small",
        "pottery", "amphora", "breakable", "clutter",
    ];
    if SCATTER_KEYWORDS.iter().any(|k| lower.contains(k)) {
        return PropClass::Scatterable;
    }

    const SWAY_KEYWORDS: &[&str] = &[
        "bush", "shrub", "fern", "plant", "flower", "weed", "grass", "reed", "cattail",
        "ivy", "vine", "foliage", "leaf", "leaves", "branch", "sapling", "banner", "flag",
        "pennant", "cloth", "curtain", "tapest", "tent", "awning", "hanging", "chain",
        "lantern", "sign", "cage", "rope", "web", "cobweb", "torch", "brazier", "tree_small",
    ];
    if SWAY_KEYWORDS.iter().any(|k| lower.contains(k)) {
        return PropClass::Swayable;
    }

    PropClass::Static
}

/// Per-prop presentation reaction state (sway, tilt, topple, and scatter offset).
#[derive(Clone, Debug)]
pub struct PropBody {
    pub class: PropClass,
    pub base_pos: Vec3,
    /// Tilt angles `(pitch_x, roll_z)` in radians around the prop's base pivot.
    pub tilt_xz: [f32; 2],
    /// Angular velocities `(vel_x, vel_z)` in rad/s.
    pub tilt_vel: [f32; 2],
    /// Horizontal + vertical scatter displacement from `base_pos` (used by `Scatterable`).
    pub offset: Vec3,
    /// Linear scatter velocity in HD units/s.
    pub vel: Vec3,
    /// True once a strong blast/vortex has toppled this scatterable prop onto its side.
    pub toppled: bool,
    /// Rest tilt target when toppled (`pitch_x, roll_z`).
    pub rest_tilt_xz: [f32; 2],
    last_seen_frame: u64,
}

impl PropBody {
    pub fn new(class: PropClass, base_pos: Vec3) -> Self {
        Self {
            class,
            base_pos,
            tilt_xz: [0.0, 0.0],
            tilt_vel: [0.0, 0.0],
            offset: Vec3::ZERO,
            vel: Vec3::ZERO,
            toppled: false,
            rest_tilt_xz: [0.0, 0.0],
            last_seen_frame: 0,
        }
    }

    /// Applies an [`ImpulseEvent`] onto this prop (sway bend or scatter/topple).
    pub fn apply_impulse(&mut self, event: &ImpulseEvent, scale: f32) {
        if self.class == PropClass::Static || !event.is_valid() || scale <= 0.0 {
            return;
        }
        let origin = Vec3::from(event.origin);
        let pos = self.base_pos + self.offset;
        let dist = pos.distance(origin);
        if dist > event.radius {
            return;
        }
        let falloff = (1.0 - dist / event.radius).clamp(0.0, 1.0);
        let radial = safe_normalize_xz(pos - origin, Vec3::X);
        let dir = match event.direction {
            Some(d) => (safe_normalize_xz(Vec3::from(d), radial) * 0.6 + radial * 0.4).normalize_or_zero(),
            None => radial,
        };
        let dir = if dir.length_squared() > 0.5 { dir } else { radial };
        let force = event.strength * falloff * scale;

        // Tilt away from blast (`+Z` push pitches around `+X`, `+X` push rolls around `-Z`).
        self.tilt_vel[0] = (self.tilt_vel[0] + dir.z * force * 0.45).clamp(-12.0, 12.0);
        self.tilt_vel[1] = (self.tilt_vel[1] - dir.x * force * 0.45).clamp(-12.0, 12.0);

        if self.class == PropClass::Scatterable && force > 3.5 {
            self.vel += dir * (force * 0.35) + Vec3::Y * ((event.upward_lift * 0.25 + 1.5) * falloff * scale);
            if force > 7.5 {
                self.toppled = true;
                // Settle onto its side (~78 degrees) along the blast direction.
                let angle = 1.36;
                self.rest_tilt_xz = [dir.z * angle, -dir.x * angle];
            }
        }
    }

    /// Steps wind sway, hero brush-aside, vortex force, and damped spring / topple recovery.
    pub fn step(
        &mut self,
        dt: f32,
        time_s: f32,
        vortices: &[VortexField],
        hero_push: Option<(Vec3, Vec3)>,
        config: &PhysicsConfig,
    ) {
        if self.class == PropClass::Static || !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let dt = dt.min(0.05);
        let scale = config.prop_reaction_scale;
        let pos = self.base_pos + self.offset;

        // Environmental wind gust target for swayable foliage/cloth/hanging props.
        let mut target_tilt = if self.toppled {
            self.rest_tilt_xz
        } else {
            [0.0, 0.0]
        };
        if self.class == PropClass::Swayable && config.wind_strength > 0.0 {
            let phase = time_s * 1.85 + self.base_pos.x * 0.19 + self.base_pos.z * 0.13;
            let gust = 0.55 + 0.45 * (time_s * 0.65 + self.base_pos.x * 0.05).sin();
            let amp = 0.065 * config.wind_strength * scale * gust;
            target_tilt[0] += phase.sin() * amp;
            target_tilt[1] += (phase * 0.83 + 1.1).cos() * amp * 0.8;
        }

        // Active vortices bend swayables and jostle/scatter clutter.
        for v in vortices {
            let va = eval_vortex_accel(pos, v) * scale;
            if va.length_squared() > 1e-4 {
                self.tilt_vel[0] += va.z * 0.06 * dt;
                self.tilt_vel[1] -= va.x * 0.06 * dt;
                if self.class == PropClass::Scatterable {
                    self.vel += Vec3::new(va.x * 0.18, va.y * 0.12, va.z * 0.18) * dt;
                }
            }
        }

        // Hero proximity brush/push.
        if let Some((hpos, hvel)) = hero_push {
            let hspeed = hvel.length();
            if hspeed > 0.6 {
                let d = Vec3::new(pos.x - hpos.x, 0.0, pos.z - hpos.z);
                let dist = d.length();
                if dist < 2.2 && dist.is_finite() {
                    let falloff = 1.0 - dist / 2.2;
                    let away = if dist > 1e-4 {
                        d / dist
                    } else {
                        safe_normalize_xz(hvel, Vec3::X)
                    };
                    let kick = hspeed * falloff * scale;
                    self.tilt_vel[0] += away.z * kick * 1.4 * dt;
                    self.tilt_vel[1] -= away.x * kick * 1.4 * dt;
                    if self.class == PropClass::Scatterable && kick > 2.5 {
                        self.vel += away * (kick * 0.35 * dt);
                    }
                }
            }
        }

        // Damped spring integration for tilt.
        let (stiff, damp, max_tilt) = match self.class {
            PropClass::Swayable => (32.0, 5.2, 0.68),
            PropClass::Scatterable => (58.0, 7.5, 1.45),
            PropClass::Static => return,
        };
        for axis in 0..2 {
            let acc = -stiff * (self.tilt_xz[axis] - target_tilt[axis]) - damp * self.tilt_vel[axis];
            self.tilt_vel[axis] = (self.tilt_vel[axis] + acc * dt).clamp(-14.0, 14.0);
            self.tilt_xz[axis] = (self.tilt_xz[axis] + self.tilt_vel[axis] * dt).clamp(-max_tilt, max_tilt);
            if !self.tilt_xz[axis].is_finite() || !self.tilt_vel[axis].is_finite() {
                self.tilt_xz[axis] = 0.0;
                self.tilt_vel[axis] = 0.0;
            }
        }

        // Linear scatter physics for Scatterable props (gravity + ground bounce + clamped radius).
        if self.class == PropClass::Scatterable {
            if self.offset.y > 0.0 || self.vel.length_squared() > 1e-5 {
                self.vel.y += config.gravity * 0.85 * dt;
                self.offset += self.vel * dt;
                if self.offset.y <= 0.0 {
                    self.offset.y = 0.0;
                    if self.vel.y < -0.8 {
                        self.vel.y = -self.vel.y * (config.ground_restitution * 0.8);
                    } else {
                        self.vel.y = 0.0;
                    }
                    let fric = (1.0 - config.ground_friction * 4.0 * dt).clamp(0.0, 1.0);
                    self.vel.x *= fric;
                    self.vel.z *= fric;
                }
                const MAX_SCATTER_HD: f32 = 2.4;
                let hlen = self.offset.x.hypot(self.offset.z);
                if hlen > MAX_SCATTER_HD && hlen.is_finite() {
                    let s = MAX_SCATTER_HD / hlen;
                    self.offset.x *= s;
                    self.offset.z *= s;
                    self.vel.x *= 0.2;
                    self.vel.z *= 0.2;
                }
            }
        }
    }

    /// Applies the prop's tilt and scatter displacement to its base row-vector world matrix.
    pub fn apply_to_matrix(&self, base_world: &Matrix) -> Matrix {
        if self.class == PropClass::Static {
            return *base_world;
        }
        if self.tilt_xz[0].abs() < 1e-4
            && self.tilt_xz[1].abs() < 1e-4
            && self.offset.length_squared() < 1e-6
        {
            return *base_world;
        }
        let m = mat4_from_row(base_world);
        let (pos, rot, scale) = decompose_affine(m);
        let tilt = Quat::from_rotation_x(self.tilt_xz[0]) * Quat::from_rotation_z(self.tilt_xz[1]);
        let new_rot = (tilt * rot).normalize();
        let new_pos = pos + self.offset;
        row_from_mat4(compose_affine(new_pos, new_rot, scale))
    }
}

// ---------------------------------------------------------------------------
// Skill-to-Force-Field Mapping (Classic D2 + Warlock)
// ---------------------------------------------------------------------------

/// Presentation force-field descriptor for a D2 / Warlock skill cast.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SkillPhysicsSpec {
    /// Radial blast centered at the target or caster (`at_caster = true` for Nova/Warcries).
    RadialBlast {
        radius: f32,
        strength: f32,
        upward_lift: f32,
        at_caster: bool,
    },
    /// Directional shockwave or knockback cone from caster toward target.
    DirectionalBlast {
        radius: f32,
        strength: f32,
        upward_lift: f32,
    },
    /// Spinning tangential vortex field (caster-anchored or travelling toward target).
    Vortex {
        radius: f32,
        swirl_strength: f32,
        inward_pull: f32,
        upward_lift: f32,
        duration_s: f32,
        travel_speed: f32,
    },
}

/// Maps classic Diablo II and Warlock skill IDs to presentation blast and vortex specs.
pub fn skill_physics_spec(skill_id: u32) -> Option<SkillPhysicsSpec> {
    if !d2r_assets::skill_identity::retail(skill_id) {
        return None;
    }
    use SkillPhysicsSpec::*;
    match skill_id {
        // Amazon: Exploding Arrow, Immolation Arrow, Lightning Fury, Plague Javelin
        16 => Some(RadialBlast { radius: 6.5, strength: 13.0, upward_lift: 7.0, at_caster: false }),
        27 => Some(RadialBlast { radius: 7.5, strength: 15.0, upward_lift: 8.5, at_caster: false }),
        35 => Some(RadialBlast { radius: 9.0, strength: 16.0, upward_lift: 7.5, at_caster: false }),
        25 => Some(RadialBlast { radius: 6.0, strength: 10.0, upward_lift: 4.5, at_caster: false }),

        // Sorceress: Telekinesis, Frost Nova, Fire Ball, Nova, Glacial Spike, Meteor, Blizzard, Frozen Orb
        43 => Some(DirectionalBlast { radius: 5.5, strength: 14.0, upward_lift: 5.5 }),
        44 => Some(RadialBlast { radius: 9.0, strength: 14.0, upward_lift: 6.5, at_caster: true }),
        47 => Some(RadialBlast { radius: 7.5, strength: 18.0, upward_lift: 9.5, at_caster: false }),
        48 => Some(RadialBlast { radius: 9.5, strength: 16.5, upward_lift: 7.5, at_caster: true }),
        55 => Some(RadialBlast { radius: 6.0, strength: 14.5, upward_lift: 7.0, at_caster: false }),
        56 => Some(RadialBlast { radius: 11.0, strength: 26.0, upward_lift: 14.0, at_caster: false }),
        59 => Some(RadialBlast { radius: 10.0, strength: 15.0, upward_lift: 6.0, at_caster: false }),
        64 => Some(RadialBlast { radius: 8.0, strength: 13.5, upward_lift: 6.5, at_caster: false }),

        // Necromancer: Corpse Explosion, Bone Spear, Poison Nova, Bone Spirit
        74 => Some(RadialBlast { radius: 18.0, strength: 38.0, upward_lift: 20.0, at_caster: false }),
        84 => Some(DirectionalBlast { radius: 7.0, strength: 12.0, upward_lift: 4.5 }),
        92 => Some(RadialBlast { radius: 10.0, strength: 13.0, upward_lift: 5.5, at_caster: true }),
        93 => Some(RadialBlast { radius: 6.5, strength: 17.0, upward_lift: 9.0, at_caster: false }),

        // Paladin: Smite, Charge, Blessed Hammer, Fist of the Heavens
        97 => Some(DirectionalBlast { radius: 4.5, strength: 15.0, upward_lift: 6.0 }),
        107 => Some(DirectionalBlast { radius: 6.5, strength: 22.0, upward_lift: 9.5 }),
        112 => Some(Vortex {
            radius: 7.5,
            swirl_strength: 24.0,
            inward_pull: -6.0,
            upward_lift: 10.0,
            duration_s: 1.4,
            travel_speed: 0.0,
        }),
        121 => Some(RadialBlast { radius: 9.5, strength: 19.0, upward_lift: 10.0, at_caster: false }),

        // Barbarian: Bash, Howl, Leap, Shout, Stun, Leap Attack, Battle Cry, Battle Orders, Whirlwind, War Cry, Battle Command
        126 => Some(DirectionalBlast { radius: 5.0, strength: 16.5, upward_lift: 7.0 }),
        130 | 138 | 146 | 149 | 155 => {
            Some(RadialBlast { radius: 9.0, strength: 12.0, upward_lift: 4.5, at_caster: true })
        }
        132 => Some(RadialBlast { radius: 11.0, strength: 22.0, upward_lift: 12.0, at_caster: false }),
        139 => Some(DirectionalBlast { radius: 5.0, strength: 13.0, upward_lift: 5.0 }),
        143 => Some(RadialBlast { radius: 13.0, strength: 28.0, upward_lift: 15.0, at_caster: false }),
        151 => Some(Vortex {
            radius: 9.0,
            swirl_strength: 46.0,
            inward_pull: 26.0,
            upward_lift: 28.0,
            duration_s: 0.85,
            travel_speed: 0.0,
        }),
        154 => Some(RadialBlast { radius: 12.5, strength: 26.0, upward_lift: 13.0, at_caster: true }),

        // Druid: Firestorm, Molten Boulder, Fissure, Twister, Shock Wave, Volcano, Tornado, Armageddon, Hurricane
        225 => Some(DirectionalBlast { radius: 7.0, strength: 13.0, upward_lift: 6.0 }),
        229 => Some(DirectionalBlast { radius: 8.0, strength: 23.0, upward_lift: 11.5 }),
        234 => Some(RadialBlast { radius: 9.5, strength: 17.5, upward_lift: 12.0, at_caster: false }),
        240 => Some(Vortex {
            radius: 8.0,
            swirl_strength: 42.0,
            inward_pull: 26.0,
            upward_lift: 32.0,
            duration_s: 1.6,
            travel_speed: 13.0,
        }),
        243 => Some(DirectionalBlast { radius: 9.0, strength: 19.0, upward_lift: 8.0 }),
        244 => Some(RadialBlast { radius: 9.5, strength: 21.0, upward_lift: 15.0, at_caster: false }),
        245 => Some(Vortex {
            radius: 10.5,
            swirl_strength: 54.0,
            inward_pull: 34.0,
            upward_lift: 42.0,
            duration_s: 2.2,
            travel_speed: 15.0,
        }),
        249 => Some(RadialBlast { radius: 10.0, strength: 20.0, upward_lift: 11.0, at_caster: false }),
        250 => Some(Vortex {
            radius: 12.5,
            swirl_strength: 38.0,
            inward_pull: 20.0,
            upward_lift: 24.0,
            duration_s: 2.5,
            travel_speed: 0.0,
        }),

        // Assassin: Fire Blast, Psychic Hammer, Dragon Talon, Traps, Mind Blast, Death Sentry, Phoenix Strike
        251 => Some(RadialBlast { radius: 6.5, strength: 16.0, upward_lift: 9.0, at_caster: false }),
        253 => Some(DirectionalBlast { radius: 5.5, strength: 14.0, upward_lift: 5.0 }),
        255 => Some(DirectionalBlast { radius: 5.0, strength: 16.0, upward_lift: 6.5 }),
        261 | 262 | 271 | 272 => {
            Some(RadialBlast { radius: 6.5, strength: 13.0, upward_lift: 6.0, at_caster: false })
        }
        273 => Some(RadialBlast { radius: 8.5, strength: 19.5, upward_lift: 9.0, at_caster: false }),
        275 => Some(RadialBlast { radius: 7.0, strength: 17.0, upward_lift: 8.5, at_caster: false }),
        276 => Some(RadialBlast { radius: 12.0, strength: 26.0, upward_lift: 14.0, at_caster: false }),
        280 => Some(RadialBlast { radius: 9.0, strength: 19.0, upward_lift: 10.0, at_caster: false }),

        // Warlock: Blood Boil, Ring of Fire, Sigils, Flame Wave, Miasma Chains, Apocalypse, Abyss, Blade Warp/Cleave
        380 => Some(RadialBlast { radius: 10.0, strength: 24.0, upward_lift: 13.0, at_caster: false }),
        388 | 390 | 391 | 392 => {
            Some(DirectionalBlast { radius: 6.5, strength: 15.0, upward_lift: 6.5 })
        }
        393 | 396 | 400 => {
            Some(RadialBlast { radius: 8.5, strength: 18.5, upward_lift: 10.0, at_caster: false })
        }
        394 => Some(RadialBlast { radius: 9.5, strength: 20.0, upward_lift: 10.5, at_caster: true }),
        398 => Some(DirectionalBlast { radius: 9.0, strength: 19.0, upward_lift: 8.5 }),
        399 => Some(RadialBlast { radius: 8.0, strength: 16.5, upward_lift: 8.0, at_caster: false }),
        401 => Some(RadialBlast { radius: 13.0, strength: 29.0, upward_lift: 15.5, at_caster: false }),
        402 => Some(Vortex {
            radius: 10.0,
            swirl_strength: 38.0,
            inward_pull: 28.0,
            upward_lift: 20.0,
            duration_s: 2.2,
            travel_speed: 0.0,
        }),

        _ => None,
    }
}

/// Barbarian Leap / Leap Attack horizontal flight velocity in HD units/s
/// (matches `2304 / 4096 * 25 Hz * 2.0 HD/subtile = 28.125`).
pub const LEAP_PATH_VELOCITY_HD_S: f32 = 2304.0 / 4096.0 * 25.0 * 2.0;

/// Keepalive refresh window for sustained caster-anchored vortices (Hurricane / Whirlwind).
const SUSTAINED_VORTEX_KEEPALIVE_S: f32 = 0.5;

/// Default action-frame or fallback touchdown delay in seconds for skills whose visual detonation
/// or stomp impact happens after cast start.
///
/// - Corpse Explosion (`74`): Necromancer `SC` base action frame (`8 / 25 Hz = 0.32 s`).
/// - Leap (`132`) & Leap Attack (`143`): fallback touchdown delay (`0.52 s` = `0.20 s` takeoff
///   windup + `0.32 s` minimum air time) when live distance or landing callback is absent.
pub fn default_skill_impact_delay_s(skill_id: u32) -> f32 {
    if !d2r_assets::skill_identity::retail(skill_id) {
        return 0.0;
    }
    match skill_id {
        74 => 0.32,
        132 | 143 => 0.52,
        _ => 0.0,
    }
}

/// Computes the expected Leap / Leap Attack touchdown time in seconds from takeoff windup
/// (`0.20 s`) plus distance-scaled flight time (`>= 8 / 25 s = 0.32 s`).
pub fn leap_flight_land_delay_s(caster_pos: [f32; 3], target_pos: [f32; 3]) -> f32 {
    const WINDUP_S: f32 = 0.20;
    const MIN_AIR_S: f32 = 8.0 / 25.0;
    let dx = target_pos[0] - caster_pos[0];
    let dz = target_pos[2] - caster_pos[2];
    let dist = dx.hypot(dz);
    let flight = if dist.is_finite() {
        (dist / LEAP_PATH_VELOCITY_HD_S).max(MIN_AIR_S)
    } else {
        MIN_AIR_S
    };
    (WINDUP_S + flight).clamp(WINDUP_S + MIN_AIR_S, 2.0)
}

// ---------------------------------------------------------------------------
// PhysicsWorld — Unified Presentation Physics State & Force-Field Bus
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct RecentHitMemory {
    direction: Vec3,
    strength: f32,
    expires_at_s: f32,
}

/// Delayed blast impulse scheduled to fire at a skill's action frame or fallback touchdown time.
#[derive(Clone, Debug)]
struct ScheduledImpulse {
    remaining_s: f32,
    /// Optional `(caster_unit, skill_id)` tag so an exact landing callback can trigger and
    /// cancel the pending fallback timer without double-firing.
    tag: Option<(u32, u32)>,
    event: ImpulseEvent,
}

/// Unified client presentation physics world managing monster ragdolls, living hit-lean recoils,
/// reactive world scenery/props, and the reusable radial/vortex force-field bus.
pub struct PhysicsWorld {
    config: PhysicsConfig,
    time_s: f32,
    frame_index: u64,
    next_vortex_id: u64,
    ragdolls: HashMap<u64, SkeletonRagdoll>,
    recoils: HashMap<u64, HitRecoilState>,
    recent_hits: HashMap<u64, RecentHitMemory>,
    props: HashMap<u64, PropBody>,
    impulses: Vec<ImpulseEvent>,
    scheduled_impulses: Vec<ScheduledImpulse>,
    vortices: Vec<VortexField>,
    active_sustained_vortices: HashSet<(u32, u32)>,
    /// Live travelling missile vortices keyed by unique `CastFx::serial -> VortexField::id`.
    missile_vortices: HashMap<u64, u64>,
    /// Set of `VortexField::id`s whose `origin` is directly driven each frame by live missiles.
    missile_vortex_ids: HashSet<u64>,
    caster_positions: HashMap<u32, Vec3>,
    caster_velocities: HashMap<u32, Vec3>,
    peer_cast_serials: HashMap<u32, u32>,
    hero_pos: Option<Vec3>,
    hero_vel: Vec3,
    last_cast_origin: Option<(Vec3, f32)>,
    plan_origin_hd: [f32; 2],
    settled_corpses: Vec<(u32, f32, f32)>,
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        Self::new(PhysicsConfig::default())
    }
}

impl PhysicsWorld {
    /// Creates an empty [`PhysicsWorld`] with the supplied configuration.
    pub fn new(config: PhysicsConfig) -> Self {
        Self {
            config: config.sanitized(),
            time_s: 0.0,
            frame_index: 0,
            next_vortex_id: 1,
            ragdolls: HashMap::new(),
            recoils: HashMap::new(),
            recent_hits: HashMap::new(),
            props: HashMap::new(),
            impulses: Vec::new(),
            scheduled_impulses: Vec::new(),
            vortices: Vec::new(),
            active_sustained_vortices: HashSet::new(),
            missile_vortices: HashMap::new(),
            missile_vortex_ids: HashSet::new(),
            caster_positions: HashMap::new(),
            caster_velocities: HashMap::new(),
            peer_cast_serials: HashMap::new(),
            hero_pos: None,
            hero_vel: Vec3::ZERO,
            last_cast_origin: None,
            plan_origin_hd: [0.0, 0.0],
            settled_corpses: Vec::new(),
        }
    }

    /// Sets the active generated-plan origin offset in HD coordinates (`plan_origin_tiles * hd_per_tile`)
    /// so authoritative act-space server coordinates convert cleanly into plan-HD world coordinates.
    pub fn set_plan_origin_hd(&mut self, origin_hd: [f32; 2]) {
        if origin_hd.iter().all(|v| v.is_finite()) {
            self.plan_origin_hd = origin_hd;
        }
    }

    /// Converts act-space HD ground coordinates `[x, z]` into the active plan-HD frame.
    pub fn act_hd_to_plan_hd(&self, act_hd: [f32; 2]) -> [f32; 2] {
        [
            act_hd[0] - self.plan_origin_hd[0],
            act_hd[1] - self.plan_origin_hd[1],
        ]
    }

    /// Converts plan-HD ground coordinates `[x, z]` back into act-space HD coordinates.
    pub fn plan_hd_to_act_hd(&self, plan_hd: [f32; 2]) -> [f32; 2] {
        [
            plan_hd[0] + self.plan_origin_hd[0],
            plan_hd[1] + self.plan_origin_hd[1],
        ]
    }

    /// Drains settled corpse resting positions `(corpse_id, act_subtile_x, act_subtile_y)` produced
    /// during [`PhysicsWorld::step`] so the client can report them via C2S `0x04 RequestCorpseTransport`.
    pub fn drain_settled_corpses(&mut self) -> Vec<(u32, f32, f32)> {
        std::mem::take(&mut self.settled_corpses)
    }

    pub fn config(&self) -> &PhysicsConfig {
        &self.config
    }

    pub fn set_config(&mut self, config: PhysicsConfig) {
        self.config = config.sanitized();
    }

    /// Clears all transient ragdolls, recoils, props, and force fields (e.g. area transition or disable).
    pub fn clear_scene(&mut self) {
        self.ragdolls.clear();
        self.recoils.clear();
        self.recent_hits.clear();
        self.props.clear();
        self.impulses.clear();
        self.scheduled_impulses.clear();
        self.vortices.clear();
        self.active_sustained_vortices.clear();
        self.missile_vortices.clear();
        self.missile_vortex_ids.clear();
        self.caster_positions.clear();
        self.caster_velocities.clear();
        self.peer_cast_serials.clear();
        self.hero_pos = None;
        self.hero_vel = Vec3::ZERO;
        self.last_cast_origin = None;
        self.settled_corpses.clear();
    }

    /// Diagnostic snapshot of live body and force-field counts.
    pub fn stats(&self) -> PhysicsStats {
        let sleeping_ragdolls = self.ragdolls.values().filter(|r| r.is_sleeping()).count();
        PhysicsStats {
            active_ragdolls: self.ragdolls.len().saturating_sub(sleeping_ragdolls),
            sleeping_ragdolls,
            active_recoils: self.recoils.values().filter(|r| r.is_active()).count(),
            active_vortices: self.vortices.len(),
            queued_impulses: self.impulses.len() + self.scheduled_impulses.len(),
            tracked_props: self.props.len(),
        }
    }

    /// Pushes an [`ImpulseEvent`] onto the bus.
    ///
    /// Immediately applies the impulse to all overlapping ragdolls (waking sleeping corpses),
    /// living hit-recoil springs, and reactive world props, and retains lingering impulses for `ttl_s`.
    pub fn push_impulse(&mut self, event: ImpulseEvent) {
        if !event.is_valid() {
            return;
        }
        let frame = self.frame_index;
        let scale = self.config.impulse_scale;
        for ragdoll in self.ragdolls.values_mut() {
            ragdoll.apply_impulse(&event, scale, 1.0 / 60.0);
            if !ragdoll.is_sleeping() {
                ragdoll.last_seen_frame = frame;
            }
        }
        let prop_scale = self.config.prop_reaction_scale;
        for prop in self.props.values_mut() {
            prop.apply_impulse(&event, prop_scale);
        }
        self.last_cast_origin = Some((Vec3::from(event.origin), self.time_s + 1.25));
        if event.ttl_s > 0.0 {
            self.impulses.push(event);
        }
    }

    /// Spawns or updates a [`VortexField`] on the bus.
    pub fn push_vortex(&mut self, mut field: VortexField) -> u64 {
        if !field.is_valid() {
            return 0;
        }
        if field.id == 0 {
            if let Some(owner) = field.owner_unit
                && field.missile_id.is_none()
            {
                // Refresh an existing caster-anchored vortex owned by the same caster and skill.
                if let Some(existing) = self.vortices.iter_mut().find(|v| {
                    v.missile_id.is_none()
                        && v.owner_unit == Some(owner)
                        && v.skill_id == field.skill_id
                }) {
                    existing.origin = field.origin;
                    existing.velocity = field.velocity;
                    existing.radius = field.radius;
                    existing.swirl_strength = field.swirl_strength;
                    existing.inward_pull = field.inward_pull;
                    existing.upward_lift = field.upward_lift;
                    existing.remaining_s = existing.remaining_s.max(field.remaining_s);
                    return existing.id;
                }
            }
            field.id = self.next_vortex_id;
            self.next_vortex_id = self.next_vortex_id.wrapping_add(1).max(1);
        } else if let Some(existing) = self.vortices.iter_mut().find(|v| v.id == field.id) {
            let is_missile = field.missile_id.is_some();
            *existing = field;
            if is_missile {
                self.missile_vortex_ids.insert(existing.id);
            }
            return existing.id;
        }
        let id = field.id;
        if field.missile_id.is_some() {
            self.missile_vortex_ids.insert(id);
        }
        self.vortices.push(field);
        id
    }

    /// Removes an active [`VortexField`] by ID. Returns `true` if a vortex was removed.
    pub fn remove_vortex(&mut self, id: u64) -> bool {
        let before = self.vortices.len();
        self.vortices.retain(|v| v.id != id);
        self.missile_vortex_ids.remove(&id);
        self.missile_vortices.retain(|_, vid| *vid != id);
        self.vortices.len() != before
    }

    /// Emits radial blast or tangential vortex force fields for a cast skill using its default
    /// action-frame or touchdown delay (`Corpse Explosion 74`, `Leap 132`, `Leap Attack 143`).
    pub fn emit_skill_cast(
        &mut self,
        skill_id: u32,
        caster_pos: [f32; 3],
        target_pos: [f32; 3],
        caster_unit: Option<u32>,
    ) {
        self.emit_skill_cast_with_delay(skill_id, caster_pos, target_pos, caster_unit, None);
    }

    /// Emits radial blast or tangential vortex force fields for a cast skill with an optional
    /// explicit impact delay override in seconds.
    pub fn emit_skill_cast_with_delay(
        &mut self,
        skill_id: u32,
        caster_pos: [f32; 3],
        target_pos: [f32; 3],
        caster_unit: Option<u32>,
        delay_override_s: Option<f32>,
    ) {
        let caster = Vec3::from(caster_pos);
        let target = Vec3::from(target_pos);
        if let Some(uid) = caster_unit {
            self.caster_positions.insert(uid, caster);
        }
        self.last_cast_origin = Some((caster, self.time_s + 1.25));

        let Some(spec) = skill_physics_spec(skill_id) else {
            return;
        };
        let delay_s = delay_override_s
            .filter(|d| d.is_finite() && *d >= 0.0)
            .unwrap_or_else(|| {
                if matches!(skill_id, 132 | 143) {
                    leap_flight_land_delay_s(caster_pos, target_pos)
                } else {
                    default_skill_impact_delay_s(skill_id)
                }
            });

        match spec {
            SkillPhysicsSpec::RadialBlast {
                radius,
                strength,
                upward_lift,
                at_caster,
            } => {
                let origin = if at_caster { caster_pos } else { target_pos };
                let event = ImpulseEvent::radial(origin, radius, strength, upward_lift);
                if delay_s > 0.0 {
                    // Replace any stale leap fallback for the same caster if a new leap begins.
                    if matches!(skill_id, 132 | 143)
                        && let Some(uid) = caster_unit
                    {
                        self.scheduled_impulses
                            .retain(|s| !matches!(s.tag, Some((u, sk)) if u == uid && matches!(sk, 132 | 143)));
                    }
                    self.scheduled_impulses.push(ScheduledImpulse {
                        remaining_s: delay_s,
                        tag: caster_unit.map(|u| (u, skill_id)),
                        event,
                    });
                } else {
                    self.push_impulse(event);
                }
            }
            SkillPhysicsSpec::DirectionalBlast {
                radius,
                strength,
                upward_lift,
            } => {
                let dir = safe_normalize_xz(target - caster, Vec3::X);
                let event = ImpulseEvent::directional(
                    target_pos,
                    dir.to_array(),
                    radius,
                    strength,
                    upward_lift,
                );
                if delay_s > 0.0 {
                    self.scheduled_impulses.push(ScheduledImpulse {
                        remaining_s: delay_s,
                        tag: caster_unit.map(|u| (u, skill_id)),
                        event,
                    });
                } else {
                    self.push_impulse(event);
                }
            }
            SkillPhysicsSpec::Vortex {
                radius,
                swirl_strength,
                inward_pull,
                upward_lift,
                duration_s,
                travel_speed,
            } => {
                let dir = safe_normalize_xz(target - caster, Vec3::X);
                let vel = if travel_speed > 0.0 {
                    (dir * travel_speed).to_array()
                } else {
                    [0.0, 0.0, 0.0]
                };
                self.push_vortex(VortexField {
                    id: 0,
                    origin: caster_pos,
                    velocity: vel,
                    radius,
                    swirl_strength,
                    inward_pull,
                    upward_lift,
                    remaining_s: duration_s,
                    owner_unit: if travel_speed == 0.0 { caster_unit } else { None },
                    skill_id: Some(skill_id),
                    missile_id: None,
                    server_missile_id: None,
                });
            }
        }
    }

    /// Triggers a Leap (`132`) or Leap Attack (`143`) touchdown stomp radial blast at `landing_pos`
    /// and cancels any pending scheduled fallback timer for the same caster so it never double-fires.
    pub fn trigger_leap_landing(
        &mut self,
        skill_id: u32,
        landing_pos: [f32; 3],
        caster_unit: Option<u32>,
    ) {
        if !d2r_assets::skill_identity::retail(skill_id) || !matches!(skill_id, 132 | 143) {
            return;
        }
        if let Some(uid) = caster_unit {
            self.scheduled_impulses
                .retain(|s| !matches!(s.tag, Some((u, sk)) if u == uid && matches!(sk, 132 | 143)));
        }
        let Some(SkillPhysicsSpec::RadialBlast {
            radius,
            strength,
            upward_lift,
            ..
        }) = skill_physics_spec(skill_id)
        else {
            return;
        };
        self.push_impulse(ImpulseEvent::radial(landing_pos, radius, strength, upward_lift));
    }

    /// Refreshes or spawns a sustained caster-anchored vortex for `(owner_unit, skill_id)` at `origin`.
    fn refresh_sustained_vortex(&mut self, owner_unit: u32, skill_id: u32, origin: [f32; 3]) {
        if !d2r_assets::skill_identity::retail(skill_id) || !origin.iter().all(|v| v.is_finite()) {
            return;
        }
        if let Some(existing) = self.vortices.iter_mut().find(|v| {
            v.missile_id.is_none()
                && v.owner_unit == Some(owner_unit)
                && v.skill_id == Some(skill_id)
        }) {
            existing.origin = origin;
            if let Some(&vel) = self.caster_velocities.get(&owner_unit) {
                existing.velocity = vel.to_array();
            }
            existing.remaining_s = existing.remaining_s.max(SUSTAINED_VORTEX_KEEPALIVE_S);
            return;
        }
        let Some(SkillPhysicsSpec::Vortex {
            radius,
            swirl_strength,
            inward_pull,
            upward_lift,
            travel_speed,
            ..
        }) = skill_physics_spec(skill_id)
        else {
            return;
        };
        if travel_speed != 0.0 {
            return;
        }
        let velocity = self
            .caster_velocities
            .get(&owner_unit)
            .copied()
            .unwrap_or(Vec3::ZERO)
            .to_array();
        self.push_vortex(VortexField {
            id: 0,
            origin,
            velocity,
            radius,
            swirl_strength,
            inward_pull,
            upward_lift,
            remaining_s: SUSTAINED_VORTEX_KEEPALIVE_S,
            owner_unit: Some(owner_unit),
            skill_id: Some(skill_id),
            missile_id: None,
            server_missile_id: None,
        });
    }

    /// Synchronizes the full set of currently active sustained caster-anchored vortices for this
    /// frame (e.g. Hurricane state `144` -> skill `250`, Whirlwind state `174` / active channel
    /// -> skill `151`).
    ///
    /// - Entries present in `active` are spawned or refreshed indefinitely while the state persists.
    /// - Any `(owner_unit, skill_id)` previously observed active that disappears from `active` is
    ///   cleared immediately so swirl forces stop the moment the buff or channel ends.
    /// - Cast-spawned vortices whose state has not yet arrived over the wire are left untouched.
    pub fn sync_active_sustained_vortices(&mut self, active: &[(u32, u32, [f32; 3])]) {
        let mut next_active = HashSet::with_capacity(active.len());
        for &(owner_unit, skill_id, origin) in active {
            next_active.insert((owner_unit, skill_id));
            self.refresh_sustained_vortex(owner_unit, skill_id, origin);
        }
        for &(owner_unit, skill_id) in &self.active_sustained_vortices {
            if !next_active.contains(&(owner_unit, skill_id)) {
                self.vortices.retain(|v| {
                    !(v.missile_id.is_none()
                        && v.owner_unit == Some(owner_unit)
                        && v.skill_id == Some(skill_id))
                });
            }
        }
        self.active_sustained_vortices = next_active;
    }

    /// Synchronizes a single sustained caster-anchored vortex `(owner_unit, skill_id)` at `origin`.
    pub fn sync_sustained_vortex(
        &mut self,
        owner_unit: u32,
        skill_id: u32,
        origin: [f32; 3],
        active: bool,
    ) {
        if active {
            self.active_sustained_vortices.insert((owner_unit, skill_id));
            self.refresh_sustained_vortex(owner_unit, skill_id, origin);
        } else if self.active_sustained_vortices.remove(&(owner_unit, skill_id)) {
            self.vortices.retain(|v| {
                !(v.missile_id.is_none()
                    && v.owner_unit == Some(owner_unit)
                    && v.skill_id == Some(skill_id))
            });
        }
    }

    /// Synchronizes all live travelling missile vortices (`(missile_serial, skill_id, world_pos)`)
    /// directly from rendered skill missiles (e.g. Tornado `245`, Twister `240`) so corpses are
    /// captured, orbited, and carried along each Tornado's exact curving trajectory.
    pub fn sync_active_missile_vortices(&mut self, active: &[(u64, u32, [f32; 3])], dt: f32) {
        let with_caster: Vec<(u64, u32, u32, [f32; 3])> = active
            .iter()
            .map(|&(serial, skill_id, pos)| (serial, 0, skill_id, pos))
            .collect();
        self.sync_active_missile_vortices_with_caster(&with_caster, dt);
    }

    /// Synchronizes all live travelling missile vortices keyed by
    /// `(missile_serial, caster_id, skill_id, world_pos)` so each Tornado/Twister missile
    /// maintains an exclusive [`GrabOwner::MissileVortex`] identity.
    pub fn sync_active_missile_vortices_with_caster(
        &mut self,
        active: &[(u64, u32, u32, [f32; 3])],
        dt: f32,
    ) {
        let mut seen_serials = HashSet::with_capacity(active.len());
        let dt_safe = if dt.is_finite() && dt > 1e-4 {
            dt.min(0.1)
        } else {
            1.0 / 60.0
        };

        for &(serial, caster_id, skill_id, pos) in active {
            if !pos.iter().all(|v| v.is_finite()) {
                continue;
            }
            let Some(SkillPhysicsSpec::Vortex {
                radius,
                swirl_strength,
                inward_pull,
                upward_lift,
                ..
            }) = skill_physics_spec(skill_id)
            else {
                continue;
            };
            let missile_id = ((serial & 0xFFFF_FFFF) as u32).max(1);
            let owner_unit = (caster_id != 0).then_some(caster_id);
            seen_serials.insert(serial);
            if let Some(&vortex_id) = self.missile_vortices.get(&serial)
                && let Some(existing) = self.vortices.iter_mut().find(|v| v.id == vortex_id)
            {
                let prev = Vec3::from(existing.origin);
                let cur = Vec3::from(pos);
                let raw_vel = (cur - prev) / dt_safe;
                let prev_vel = Vec3::from(existing.velocity);
                let smooth_vel = if raw_vel.is_finite() && raw_vel.length() < 80.0 {
                    if prev_vel.length_squared() > 1e-4 {
                        prev_vel.lerp(raw_vel, 0.5)
                    } else {
                        raw_vel
                    }
                } else {
                    prev_vel
                };
                existing.origin = pos;
                existing.velocity = [smooth_vel.x, 0.0, smooth_vel.z];
                existing.radius = radius;
                existing.swirl_strength = swirl_strength;
                existing.inward_pull = inward_pull;
                existing.upward_lift = upward_lift;
                existing.remaining_s = SUSTAINED_VORTEX_KEEPALIVE_S;
                if owner_unit.is_some() {
                    existing.owner_unit = owner_unit;
                }
                existing.missile_id = Some(missile_id);
                continue;
            }

            let id = self.push_vortex(VortexField {
                id: 0,
                origin: pos,
                velocity: [0.0, 0.0, 0.0],
                radius,
                swirl_strength,
                inward_pull,
                upward_lift,
                remaining_s: SUSTAINED_VORTEX_KEEPALIVE_S,
                owner_unit,
                skill_id: Some(skill_id),
                missile_id: Some(missile_id),
                server_missile_id: None,
            });
            if id != 0 {
                self.missile_vortices.insert(serial, id);
                self.missile_vortex_ids.insert(id);
            }
        }

        // Remove any missile vortex whose live missile finished so carried corpses fling cleanly out.
        let expired: Vec<(u64, u64)> = self
            .missile_vortices
            .iter()
            .filter(|(serial, _)| !seen_serials.contains(serial))
            .map(|(&s, &vid)| (s, vid))
            .collect();
        for (serial, vid) in expired {
            self.missile_vortices.remove(&serial);
            self.missile_vortex_ids.remove(&vid);
            self.vortices.retain(|v| v.id != vid);
        }
    }

    /// Immediately removes any caster-anchored vortex matching `(owner_unit, skill_id)`.
    pub fn clear_sustained_vortex(&mut self, owner_unit: u32, skill_id: u32) {
        self.active_sustained_vortices.remove(&(owner_unit, skill_id));
        self.vortices.retain(|v| {
            !(v.missile_id.is_none()
                && v.owner_unit == Some(owner_unit)
                && v.skill_id == Some(skill_id))
        });
    }

    /// Returns `true` when an active caster-anchored vortex owned by `owner_unit` for `skill_id` is present.
    pub fn has_active_vortex(&self, owner_unit: u32, skill_id: u32) -> bool {
        self.vortices.iter().any(|v| {
            v.missile_id.is_none()
                && v.owner_unit == Some(owner_unit)
                && v.skill_id == Some(skill_id)
                && v.remaining_s > 0.0
        })
    }

    /// Deduplicated peer cast emitter (fires once per `(caster_unit, serial)`).
    pub fn emit_peer_skill_cast(
        &mut self,
        caster_unit: u32,
        serial: u32,
        skill_id: u32,
        caster_pos: [f32; 3],
        target_pos: [f32; 3],
    ) {
        if self.peer_cast_serials.get(&caster_unit) == Some(&serial) {
            return;
        }
        self.peer_cast_serials.insert(caster_unit, serial);
        self.emit_skill_cast(skill_id, caster_pos, target_pos, Some(caster_unit));
    }

    /// Updates a caster's world position so caster-anchored vortices (Whirlwind, Hurricane) follow them.
    pub fn update_caster_position(&mut self, caster_unit: u32, pos: [f32; 3]) {
        self.update_caster_position_with_dt(caster_unit, pos, 1.0 / 60.0);
    }

    /// Updates a caster's world position and derived velocity so caster-anchored vortices
    /// (Whirlwind, Hurricane) follow and carry captured corpses cleanly as the caster moves.
    pub fn update_caster_position_with_dt(&mut self, caster_unit: u32, pos: [f32; 3], dt: f32) {
        let p = Vec3::from(pos);
        if !p.is_finite() {
            return;
        }
        let dt_safe = if dt.is_finite() && dt > 1e-4 {
            dt.min(0.1)
        } else {
            1.0 / 60.0
        };
        let vel = if let Some(&prev) = self.caster_positions.get(&caster_unit) {
            let raw = (p - prev) / dt_safe;
            if raw.is_finite() && raw.length() < 45.0 {
                let prev_v = self
                    .caster_velocities
                    .get(&caster_unit)
                    .copied()
                    .unwrap_or(Vec3::ZERO);
                prev_v.lerp(Vec3::new(raw.x, 0.0, raw.z), 0.55)
            } else {
                Vec3::ZERO
            }
        } else {
            Vec3::ZERO
        };
        self.caster_positions.insert(caster_unit, p);
        self.caster_velocities.insert(caster_unit, vel);
        for v in &mut self.vortices {
            if v.missile_id.is_none() && v.owner_unit == Some(caster_unit) {
                v.origin = pos;
                v.velocity = vel.to_array();
            }
        }
    }

    /// Updates the local hero position & derived velocity for proximity/footstep push impulses.
    pub fn update_hero_motion(&mut self, pos: [f32; 3], dt: f32) {
        let p = Vec3::from(pos);
        if !p.is_finite() {
            return;
        }
        if let Some(prev) = self.hero_pos {
            if dt.is_finite() && dt > 1e-4 {
                let raw_vel = (p - prev) / dt;
                // Ignore teleports / huge warps so stepping across a portal doesn't explode town props.
                if raw_vel.length() < 45.0 {
                    self.hero_vel = self.hero_vel.lerp(raw_vel, 0.55);
                } else {
                    self.hero_vel = Vec3::ZERO;
                }
            }
        }
        self.hero_pos = Some(p);
    }

    /// Records a confirmed living monster hit to drive both upper-body hit-lean recoil and
    /// incoming killing-blow launch direction if the monster dies shortly afterward.
    pub fn record_unit_hit(
        &mut self,
        unit_id: u64,
        unit_pos: [f32; 3],
        unit_facing: f32,
        attacker_pos: Option<[f32; 3]>,
        strength: f32,
    ) {
        let upos = Vec3::from(unit_pos);
        let away = self.resolve_hit_direction(upos, unit_facing, attacker_pos.map(Vec3::from));
        let scaled = strength * self.config.hit_recoil_scale;

        let recoil = self.recoils.entry(unit_id).or_default();
        recoil.kick(away, scaled);

        self.recent_hits.insert(
            unit_id,
            RecentHitMemory {
                direction: away,
                strength: strength.clamp(0.4, 3.0),
                expires_at_s: self.time_s + 1.5,
            },
        );
    }

    /// Resolves the incoming blow direction (away from attacker, recent cast/blast, hero, or monster facing).
    fn resolve_hit_direction(
        &self,
        unit_pos: Vec3,
        unit_facing: f32,
        explicit_attacker: Option<Vec3>,
    ) -> Vec3 {
        if let Some(att) = explicit_attacker {
            let d = unit_pos - att;
            if d.x.hypot(d.z) > 0.1 {
                return safe_normalize_xz(d, Vec3::X);
            }
        }
        if let Some((cast_pos, expires)) = self.last_cast_origin
            && expires >= self.time_s
        {
            let d = unit_pos - cast_pos;
            if d.x.hypot(d.z) > 0.1 && d.x.hypot(d.z) < 35.0 {
                return safe_normalize_xz(d, Vec3::X);
            }
        }
        if let Some(hpos) = self.hero_pos {
            let d = unit_pos - hpos;
            if d.x.hypot(d.z) > 0.1 && d.x.hypot(d.z) < 40.0 {
                return safe_normalize_xz(d, Vec3::X);
            }
        }
        // Fallback: opposite the unit's facing direction.
        let (s, c) = unit_facing.sin_cos();
        safe_normalize_xz(Vec3::new(-s, 0.0, -c), Vec3::X)
    }

    /// Advances all ragdolls, hit-lean recoil springs, vortices, lingering impulses, and reactive props.
    pub fn step(&mut self, dt: f32, terrain: &dyn TerrainQuery) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let dt = dt.min(0.05);
        self.time_s += dt;
        self.frame_index = self.frame_index.wrapping_add(1);

        // Fire scheduled action-frame or fallback landing impulses whose countdown reached zero.
        if !self.scheduled_impulses.is_empty() {
            let mut due = Vec::new();
            let mut idx = 0;
            while idx < self.scheduled_impulses.len() {
                self.scheduled_impulses[idx].remaining_s -= dt;
                if self.scheduled_impulses[idx].remaining_s <= 0.0 {
                    due.push(self.scheduled_impulses.swap_remove(idx).event);
                } else {
                    idx += 1;
                }
            }
            for event in due {
                self.push_impulse(event);
            }
        }

        // Advance lingering impulses and apply them to bodies (do not let an older
        // lingering blast wave cancel an authoritative server landing convergence).
        let scale = self.config.impulse_scale;
        let prop_scale = self.config.prop_reaction_scale;
        for imp in &mut self.impulses {
            for ragdoll in self.ragdolls.values_mut() {
                if ragdoll.pending_landing.is_none() {
                    ragdoll.apply_impulse(imp, scale * dt * 10.0, dt);
                }
            }
            for prop in self.props.values_mut() {
                prop.apply_impulse(imp, prop_scale * dt * 10.0);
            }
            imp.ttl_s -= dt;
        }
        self.impulses.retain(|imp| imp.ttl_s > 0.0);

        // Advance travelling vortices and retire expired ones (live missile-tracked vortices
        // receive their exact positions directly from `sync_active_missile_vortices`).
        for v in &mut self.vortices {
            let caster_anchored = v.owner_unit.is_some() && v.missile_id.is_none();
            if !caster_anchored && !self.missile_vortex_ids.contains(&v.id) {
                v.origin[0] += v.velocity[0] * dt;
                v.origin[1] += v.velocity[1] * dt;
                v.origin[2] += v.velocity[2] * dt;
            }
            v.remaining_s -= dt;
        }
        self.vortices.retain(|v| v.remaining_s > 0.0);
        let live_ids: HashSet<u64> = self.vortices.iter().map(|v| v.id).collect();
        self.missile_vortex_ids.retain(|id| live_ids.contains(id));
        self.missile_vortices.retain(|_, vid| live_ids.contains(vid));

        let hero_push = self.hero_pos.map(|p| (p, self.hero_vel));

        // Step ragdolls and collect resting-spot landing reports for blasted/released corpses.
        let plan_origin = self.plan_origin_hd;
        for (&unit_id, ragdoll) in self.ragdolls.iter_mut() {
            ragdoll.step(dt, terrain, &self.vortices, hero_push, &self.config);
            if let Some([px, pz]) = ragdoll.take_settled_report(terrain) {
                let corpse_id = (unit_id & 0xFFFF_FFFF) as u32;
                let act_subtile_x = (px + plan_origin[0]) * 0.5;
                let act_subtile_y = (pz + plan_origin[1]) * 0.5;
                if corpse_id != 0 && act_subtile_x.is_finite() && act_subtile_y.is_finite() {
                    self.settled_corpses.push((corpse_id, act_subtile_x, act_subtile_y));
                }
            }
        }

        // Step living hit-lean recoils and prune settled ones.
        for recoil in self.recoils.values_mut() {
            recoil.step(dt);
        }
        self.recoils.retain(|_, r| r.is_active());

        // Expire stale recent hit memories.
        let now = self.time_s;
        self.recent_hits.retain(|_, m| m.expires_at_s >= now);

        // Step tracked reactive scenery props.
        for prop in self.props.values_mut() {
            prop.step(dt, self.time_s, &self.vortices, hero_push, &self.config);
        }

        // Periodically prune long-unseen ragdolls/props so despawned units never leak memory.
        if self.frame_index % 120 == 0 {
            let cutoff = self.frame_index.saturating_sub(1800);
            self.ragdolls.retain(|_, r| r.last_seen_frame >= cutoff || r.age_s < 30.0);
            self.props.retain(|_, p| p.last_seen_frame >= cutoff);
        }
    }

    /// Starts (on first death frame) or queries the [`SkeletonRagdoll`] for `unit_id` and returns
    /// its simulated actor-local [`Pose`].
    #[allow(clippy::too_many_arguments)]
    pub fn sample_death_ragdoll(
        &mut self,
        unit_id: u64,
        skeleton: &Skeleton,
        base_pose: &Pose,
        actor_world: &Matrix,
        unit_pos: [f32; 3],
        unit_facing: f32,
    ) -> Pose {
        self.sample_corpse_ragdoll(
            unit_id,
            skeleton,
            base_pose,
            actor_world,
            unit_pos,
            unit_facing,
            false,
        )
    }

    /// Starts or queries the [`SkeletonRagdoll`] for `unit_id` and returns its actor-local [`Pose`].
    ///
    /// When `already_dead` is `true` and no recent hit was recorded (e.g. a pre-existing ground
    /// corpse or `spawn-corpse`), the ragdoll initializes calmly resting on the ground so it
    /// transitions smoothly from `corpse on ground -> thrown/grabbed -> land again as corpse`.
    #[allow(clippy::too_many_arguments)]
    pub fn sample_corpse_ragdoll(
        &mut self,
        unit_id: u64,
        skeleton: &Skeleton,
        base_pose: &Pose,
        actor_world: &Matrix,
        unit_pos: [f32; 3],
        unit_facing: f32,
        already_dead: bool,
    ) -> Pose {
        let frame = self.frame_index;
        if let Some(existing) = self.ragdolls.get_mut(&unit_id) {
            existing.last_seen_frame = frame;
            // When server `0x69` updates the corpse's authoritative tile, refresh `server_anchor`
            // so `max_corpse_drift_hd` never pulls the corpse back to an older spawn tile on a 2nd Tornado.
            let prev_u = existing.last_sampled_unit_pos;
            if unit_pos[0].is_finite()
                && unit_pos[2].is_finite()
                && (unit_pos[0] - prev_u[0]).hypot(unit_pos[2] - prev_u[2]) > 0.25
            {
                existing.last_sampled_unit_pos = unit_pos;
                existing.server_anchor.x = unit_pos[0];
                existing.server_anchor.z = unit_pos[2];
            }
            return existing.build_pose(skeleton, actor_world);
        }

        // Enforce cap by evicting the oldest sleeping (else oldest) ragdoll.
        if self.ragdolls.len() >= self.config.max_active_ragdolls {
            let victim = self
                .ragdolls
                .iter()
                .max_by(|(_, a), (_, b)| {
                    a.sleeping
                        .cmp(&b.sleeping)
                        .then_with(|| a.age_s.total_cmp(&b.age_s))
                })
                .map(|(&id, _)| id);
            if let Some(vid) = victim {
                self.ragdolls.remove(&vid);
            }
        }

        let upos = Vec3::from(unit_pos);
        let recent_hit = self.recent_hits.remove(&unit_id);
        let (launch_dir, speed, lift, spin, start_sleeping) = if already_dead && recent_hit.is_none()
        {
            (Vec3::X, 0.0, 0.0, 0.0, true)
        } else {
            let (dir, hit_strength) = match recent_hit {
                Some(hit) => (hit.direction, hit.strength),
                None => (self.resolve_hit_direction(upos, unit_facing, None), 1.0),
            };
            let scale = self.config.impulse_scale;
            (
                dir,
                (10.5 * hit_strength * scale).clamp(3.0, 32.0),
                (5.8 * hit_strength * scale).clamp(1.5, 16.0),
                (5.5 * hit_strength * scale).clamp(1.0, 12.0),
                false,
            )
        };

        let mut ragdoll = SkeletonRagdoll::from_death_pose(
            skeleton,
            &base_pose.world,
            actor_world,
            launch_dir,
            speed,
            lift,
            spin,
            unit_pos[1],
        );
        if start_sleeping {
            ragdoll.sleeping = true;
            ragdoll.airborne = false;
            ragdoll.just_launched = false;
        }
        ragdoll.last_seen_frame = frame;
        let pose = ragdoll.build_pose(skeleton, actor_world);
        self.ragdolls.insert(unit_id, ragdoll);
        self.recoils.remove(&unit_id);
        pose
    }

    /// Marks `unit_id` seen on the current frame and returns `true` when its ragdoll exists and
    /// is currently sleeping, preventing long-settled corpses from ever being pruned by GC.
    pub fn touch_and_is_sleeping(&mut self, unit_id: u64) -> bool {
        let frame = self.frame_index;
        if let Some(r) = self.ragdolls.get_mut(&unit_id) {
            r.last_seen_frame = frame;
            r.is_sleeping()
        } else {
            false
        }
    }

    /// Returns the simulated world-space visual position (`com`) of a ragdoll corpse if present.
    pub fn ragdoll_visual_pos(&self, unit_id: u64) -> Option<[f32; 3]> {
        self.ragdolls.get(&unit_id).map(|r| r.com.to_array())
    }

    /// Returns a read-only reference to a simulated ragdoll by unit ID (useful for tests/tooling).
    pub fn ragdoll(&self, unit_id: u64) -> Option<&SkeletonRagdoll> {
        self.ragdolls.get(&unit_id)
    }

    /// Returns `true` when `unit_id` has an active ragdoll corpse that is currently airborne
    /// or swirling in flight (so client hover/pick ignores it until touch-down or landing sync).
    pub fn is_corpse_airborne(&self, unit_id: u64) -> bool {
        if let Some(r) = self.ragdolls.get(&unit_id) {
            return r.is_airborne();
        }
        if unit_id <= u32::MAX as u64 {
            return self
                .ragdolls
                .iter()
                .any(|(&k, r)| (k & 0xFFFF_FFFF) == unit_id && r.is_airborne());
        }
        false
    }

    /// Marks `unit_id` airborne from an authoritative server transport notice
    /// (`impulse_kind`: `1 = Whirlwind`, `2 = Tornado`, `3 = Blast`; `flight_ticks` in 25 Hz ticks).
    pub fn mark_corpse_airborne(&mut self, unit_id: u64, impulse_kind: u8, flight_ticks: u16) -> bool {
        let frame = self.frame_index;
        if let Some(r) = self.ragdolls.get_mut(&unit_id) {
            r.mark_airborne(impulse_kind, flight_ticks);
            r.last_seen_frame = frame;
            return true;
        }
        if unit_id <= u32::MAX as u64 {
            let mut matched = false;
            for (&k, r) in self.ragdolls.iter_mut() {
                if (k & 0xFFFF_FFFF) == unit_id {
                    r.mark_airborne(impulse_kind, flight_ticks);
                    r.last_seen_frame = frame;
                    matched = true;
                }
            }
            return matched;
        }
        false
    }

    /// Smoothly converges an airborne or swirling ragdoll corpse onto the server's authoritative
    /// landing ground coordinates `(world_x, world_y)` (mapped to the world XZ ground plane)
    /// and marks it grounded and targetable.
    pub fn apply_server_corpse_landing(&mut self, unit_id: u64, world_x: f32, world_y: f32) -> bool {
        let frame = self.frame_index;
        if let Some(r) = self.ragdolls.get_mut(&unit_id) {
            r.apply_server_landing(world_x, world_y);
            r.last_seen_frame = frame;
            return true;
        }
        if unit_id <= u32::MAX as u64 {
            let mut matched = false;
            for (&k, r) in self.ragdolls.iter_mut() {
                if (k & 0xFFFF_FFFF) == unit_id {
                    r.apply_server_landing(world_x, world_y);
                    r.last_seen_frame = frame;
                    matched = true;
                }
            }
            return matched;
        }
        false
    }

    /// Locks exclusive [`GrabOwner`] attachment on `corpse_id` from an authoritative S2C `0xEC`
    /// `CorpseGrab` (`0x01`) broadcast and marks it airborne (unclickable while carried).
    ///
    /// If no matching vortex is active yet on this client, spawns a matching fallback vortex at
    /// the caster's known position (or the corpse's position) so peers immediately orbit smoothly.
    pub fn apply_server_corpse_grab(
        &mut self,
        corpse_id: u64,
        caster_id: u32,
        skill_id: u16,
        missile_id: u32,
    ) -> bool {
        let frame = self.frame_index;
        let skill_u32 = u32::from(skill_id);
        let owner = if missile_id != 0 {
            GrabOwner::MissileVortex {
                caster_id,
                skill_id: skill_u32,
                missile_id,
            }
        } else {
            GrabOwner::CasterVortex {
                caster_id,
                skill_id: skill_u32,
            }
        };

        let mut matched_com = None;
        if let Some(r) = self.ragdolls.get_mut(&corpse_id) {
            r.apply_server_grab(owner);
            r.last_seen_frame = frame;
            matched_com = Some(r.com);
        } else if corpse_id <= u32::MAX as u64 {
            for (&k, r) in self.ragdolls.iter_mut() {
                if (k & 0xFFFF_FFFF) == corpse_id {
                    r.apply_server_grab(owner);
                    r.last_seen_frame = frame;
                    matched_com.get_or_insert(r.com);
                }
            }
        }
        let Some(corpse_com) = matched_com else {
            return false;
        };

        // Ensure a matching vortex exists on this client so server-grabbed corpses orbit immediately.
        // For server Tornado/Twister missile grabs (`missile_id != 0`), first bridge onto the
        // closest unbound live client missile vortex of the same `(caster_id, skill_id)` so the
        // corpse rides the exact curving visual funnel rather than a stationary fallback.
        if !self.vortices.iter().any(|v| v.matches_grab_owner(owner)) {
            let mut bridged = false;
            if missile_id != 0 {
                let best_idx = self
                    .vortices
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| {
                        v.remaining_s > 0.0
                            && v.missile_id.is_some()
                            && v.server_missile_id.is_none()
                            && v.skill_id == Some(skill_u32)
                            && (caster_id == 0
                                || v.owner_unit.unwrap_or(0) == 0
                                || v.owner_unit == Some(caster_id))
                    })
                    .min_by(|(_, a), (_, b)| {
                        let da = (a.origin[0] - corpse_com.x).hypot(a.origin[2] - corpse_com.z);
                        let db = (b.origin[0] - corpse_com.x).hypot(b.origin[2] - corpse_com.z);
                        da.total_cmp(&db)
                    })
                    .map(|(i, _)| i);
                if let Some(idx) = best_idx {
                    self.vortices[idx].server_missile_id = Some(missile_id);
                    bridged = true;
                }
            }
            if !bridged
                && let Some(SkillPhysicsSpec::Vortex {
                    radius,
                    swirl_strength,
                    inward_pull,
                    upward_lift,
                    duration_s,
                    ..
                }) = skill_physics_spec(skill_u32)
            {
                let origin = self
                    .caster_positions
                    .get(&caster_id)
                    .copied()
                    .unwrap_or(corpse_com)
                    .to_array();
                let velocity = self
                    .caster_velocities
                    .get(&caster_id)
                    .copied()
                    .unwrap_or(Vec3::ZERO)
                    .to_array();
                self.push_vortex(VortexField {
                    id: 0,
                    origin,
                    velocity,
                    radius,
                    swirl_strength,
                    inward_pull,
                    upward_lift,
                    remaining_s: duration_s.max(SUSTAINED_VORTEX_KEEPALIVE_S),
                    owner_unit: (caster_id != 0).then_some(caster_id),
                    skill_id: Some(skill_u32),
                    missile_id: (missile_id != 0).then_some(missile_id),
                    server_missile_id: (missile_id != 0).then_some(missile_id),
                });
            }
        }
        true
    }

    /// Triggers a synchronized directional/radial blast launch on `corpse_id` from an
    /// authoritative S2C `0xEC` `CorpseLaunch` (`0x02`) broadcast and marks it airborne.
    pub fn apply_server_corpse_launch(
        &mut self,
        corpse_id: u64,
        origin_x: f32,
        origin_y: f32,
        skill_id: u16,
    ) -> bool {
        if !origin_x.is_finite() || !origin_y.is_finite() {
            return false;
        }
        let (base_radius, strength, upward_lift) = match skill_physics_spec(u32::from(skill_id)) {
            Some(SkillPhysicsSpec::RadialBlast {
                radius,
                strength,
                upward_lift,
                ..
            })
            | Some(SkillPhysicsSpec::DirectionalBlast {
                radius,
                strength,
                upward_lift,
            }) => (radius, strength, upward_lift),
            _ => (16.0, 28.0, 14.0),
        };
        self.apply_server_corpse_launch_with_params(
            corpse_id,
            origin_x,
            origin_y,
            base_radius,
            strength,
            upward_lift,
        )
    }

    /// Triggers a synchronized blast launch on `corpse_id` using explicit blast parameters
    /// `(base_radius, strength, upward_lift)` and marks it airborne.
    pub fn apply_server_corpse_launch_with_params(
        &mut self,
        corpse_id: u64,
        origin_x: f32,
        origin_y: f32,
        base_radius: f32,
        strength: f32,
        upward_lift: f32,
    ) -> bool {
        if !origin_x.is_finite()
            || !origin_y.is_finite()
            || !base_radius.is_finite()
            || !strength.is_finite()
            || !upward_lift.is_finite()
        {
            return false;
        }
        let frame = self.frame_index;
        let scale = self.config.impulse_scale;

        let mut apply_to = |r: &mut SkeletonRagdoll| {
            r.grab_owner = None;
            r.grab_locked_by_server = false;
            let dist = (r.com.x - origin_x).hypot(r.com.z - origin_y);
            let event = ImpulseEvent::radial(
                [origin_x, r.com.y, origin_y],
                base_radius.max(dist + 4.0),
                strength,
                upward_lift,
            );
            r.apply_impulse(&event, scale, 1.0 / 60.0);
            r.airborne = true;
            r.last_seen_frame = frame;
        };

        if let Some(r) = self.ragdolls.get_mut(&corpse_id) {
            apply_to(r);
            return true;
        }
        if corpse_id <= u32::MAX as u64 {
            let mut matched = false;
            for (&k, r) in self.ragdolls.iter_mut() {
                if (k & 0xFFFF_FFFF) == corpse_id {
                    apply_to(r);
                    matched = true;
                }
            }
            return matched;
        }
        false
    }

    /// Releases any active exclusive [`GrabOwner`] lock on `corpse_id` (e.g. S2C `0xEC` `0x04`
    /// `GrabRelease`) so the corpse flings out tangentially in a spiral arc and lands naturally.
    pub fn release_corpse_grab(&mut self, corpse_id: u64) -> bool {
        let frame = self.frame_index;
        let find_origin = |owner: Option<GrabOwner>, vortices: &[VortexField]| -> Option<Vec3> {
            let owner = owner?;
            vortices
                .iter()
                .find(|v| v.matches_grab_owner(owner))
                .map(|v| Vec3::from(v.origin))
        };
        if let Some(r) = self.ragdolls.get_mut(&corpse_id) {
            let had = r.grab_owner.is_some();
            let origin = find_origin(r.grab_owner, &self.vortices);
            r.release_grab(origin);
            r.last_seen_frame = frame;
            return had;
        }
        if corpse_id <= u32::MAX as u64 {
            let mut matched = false;
            for (&k, r) in self.ragdolls.iter_mut() {
                if (k & 0xFFFF_FFFF) == corpse_id {
                    if r.grab_owner.is_some() {
                        matched = true;
                    }
                    let origin = find_origin(r.grab_owner, &self.vortices);
                    r.release_grab(origin);
                    r.last_seen_frame = frame;
                }
            }
            return matched;
        }
        false
    }

    /// Removes a unit's ragdoll (e.g. when revived or resurrected into a living mode).
    pub fn remove_ragdoll(&mut self, unit_id: u64) {
        self.ragdolls.remove(&unit_id);
    }

    /// Returns whether `unit_id` currently has an active living hit-lean recoil spring.
    pub fn has_active_recoil(&self, unit_id: u64) -> bool {
        self.recoils.get(&unit_id).is_some_and(HitRecoilState::is_active)
    }

    /// Returns the living hit-lean recoil pose for `unit_id`, if active.
    pub fn sample_living_recoil(
        &self,
        unit_id: u64,
        skeleton: &Skeleton,
        base_pose: &Pose,
        actor_world: &Matrix,
    ) -> Option<Pose> {
        let recoil = self.recoils.get(&unit_id)?;
        if !recoil.is_active() {
            return None;
        }
        Some(apply_hit_recoil(skeleton, base_pose, actor_world, recoil))
    }

    /// Evaluates and applies reactive world scenery/prop physics for a placed prop entry.
    pub fn sample_prop_world(
        &mut self,
        prop_id: u64,
        model_path: &str,
        is_animated: bool,
        base_world: &Matrix,
    ) -> Matrix {
        let class = classify_prop_path(model_path, is_animated);
        if class == PropClass::Static {
            return *base_world;
        }
        let base_pos = Vec3::new(base_world[12], base_world[13], base_world[14]);
        let frame = self.frame_index;
        let body = self
            .props
            .entry(prop_id)
            .or_insert_with(|| PropBody::new(class, base_pos));
        body.last_seen_frame = frame;
        body.apply_to_matrix(base_world)
    }

    /// Returns a tracked prop body by ID (for unit tests and inspection).
    pub fn prop_body(&self, prop_id: u64) -> Option<&PropBody> {
        self.props.get(&prop_id)
    }

    /// Retains only ragdolls whose unit IDs are in `live_ids`.
    pub fn retain_units(&mut self, live_ids: &HashSet<u64>) {
        self.ragdolls.retain(|id, _| live_ids.contains(id));
        self.recoils.retain(|id, _| live_ids.contains(id));
    }
}

// ---------------------------------------------------------------------------
// Deterministic CPU Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_animation::Transform;
    use d2r_assets::skeleton::Bone;

    fn make_bone(name: &str, parent: i32, local_t: [f32; 3], world_pos: [f32; 3]) -> Bone {
        let mut inv = d2r_animation::identity();
        inv[12] = -world_pos[0];
        inv[13] = -world_pos[1];
        inv[14] = -world_pos[2];
        Bone {
            name: name.to_owned(),
            parent,
            local: Transform {
                flags: 1,
                translation: local_t,
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            },
            inverse: inv,
        }
    }

    /// Builds a clean 8-bone humanoid skeleton (`root -> pelvis -> spine -> chest -> head`, plus
    /// `left_arm`, `right_arm`, and `left_leg`) and its rest pose matrices.
    fn make_humanoid_skeleton() -> (Skeleton, Pose) {
        let spec = [
            ("root", -1, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
            ("pelvis", 0, [0.0, 1.8, 0.0], [0.0, 1.8, 0.0]),
            ("spine", 1, [0.0, 0.8, 0.0], [0.0, 2.6, 0.0]),
            ("chest", 2, [0.0, 0.8, 0.0], [0.0, 3.4, 0.0]),
            ("head", 3, [0.0, 0.7, 0.0], [0.0, 4.1, 0.0]),
            ("left_arm", 3, [-0.9, -0.1, 0.0], [-0.9, 3.3, 0.0]),
            ("right_arm", 3, [0.9, -0.1, 0.0], [0.9, 3.3, 0.0]),
            ("left_leg", 1, [-0.4, -1.6, 0.0], [-0.4, 0.2, 0.0]),
        ];
        let bones: Vec<Bone> = spec
            .iter()
            .map(|&(name, parent, lt, wp)| make_bone(name, parent, lt, wp))
            .collect();
        let parents: Vec<i32> = bones.iter().map(|b| b.parent).collect();
        let inverses: Vec<Matrix> = bones.iter().map(|b| b.inverse).collect();
        let locals: Vec<Matrix> = bones
            .iter()
            .map(|b| d2r_animation::compose(&b.local).unwrap())
            .collect();
        let pose = d2r_animation::build_pose(&parents, &inverses, &locals).unwrap();
        let skel = Skeleton {
            name: "test_humanoid".to_owned(),
            bones,
        };
        (skel, pose)
    }

    /// Builds a 2-bone boss/construct skeleton to test the rigid-body tumble fallback.
    fn make_two_bone_skeleton() -> (Skeleton, Pose) {
        let bones = vec![
            make_bone("root", -1, [0.0, 1.0, 0.0], [0.0, 1.0, 0.0]),
            make_bone("crown", 0, [0.0, 1.5, 0.0], [0.0, 2.5, 0.0]),
        ];
        let parents: Vec<i32> = bones.iter().map(|b| b.parent).collect();
        let inverses: Vec<Matrix> = bones.iter().map(|b| b.inverse).collect();
        let locals: Vec<Matrix> = bones
            .iter()
            .map(|b| d2r_animation::compose(&b.local).unwrap())
            .collect();
        let pose = d2r_animation::build_pose(&parents, &inverses, &locals).unwrap();
        let skel = Skeleton {
            name: "test_construct".to_owned(),
            bones,
        };
        (skel, pose)
    }

    fn translated_world(pos: [f32; 3]) -> Matrix {
        let mut m = d2r_animation::identity();
        m[12..15].copy_from_slice(&pos);
        m
    }

    #[test]
    fn row_matrix_conversion_matches_d2r_animation_multiply() {
        let a = d2r_animation::compose(&Transform {
            flags: 3,
            translation: [1.5, 2.0, -3.0],
            rotation: [0.0, 0.38268343, 0.0, 0.9238795],
            scale: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        })
        .unwrap();
        let b = d2r_animation::compose(&Transform {
            flags: 3,
            translation: [-4.0, 0.5, 6.0],
            rotation: [0.25881904, 0.0, 0.0, 0.9659258],
            scale: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        })
        .unwrap();
        let expected = d2r_animation::multiply(&a, &b);
        let actual = row_from_mat4(mat4_from_row(&b) * mat4_from_row(&a));
        for (e, g) in expected.iter().zip(actual.iter()) {
            assert!((e - g).abs() < 1e-5, "matrix mismatch: expected {e}, got {g}");
        }
    }

    #[test]
    fn articulated_ragdoll_launches_preserves_bones_bounces_wall_and_settles() {
        let (skel, rest_pose) = make_humanoid_skeleton();
        let anchor = [10.0, 0.0, 10.0];
        let actor_world = translated_world(anchor);

        // Zero-pop check: on death frame 0, initial bone positions match live pose exactly.
        let mut ragdoll = SkeletonRagdoll::from_death_pose(
            &skel,
            &rest_pose.world,
            &actor_world,
            Vec3::new(1.0, 0.0, 0.0),
            16.0,
            7.0,
            6.0,
            0.0,
        );
        assert!(!ragdoll.is_rigid_fallback());
        let init_pose = ragdoll.build_pose(&skel, &actor_world);
        for (i, (orig, rebuilt)) in rest_pose.world.iter().zip(init_pose.world.iter()).enumerate() {
            for c in 0..3 {
                assert!(
                    (orig[12 + c] - rebuilt[12 + c]).abs() < 1e-4,
                    "bone {i} popped on death frame axis {c}: {} vs {}",
                    orig[12 + c],
                    rebuilt[12 + c]
                );
            }
        }

        // Solid wall at x >= 14.0 forces a wall ricochet; flat ground at y = 0.0.
        let terrain = ClosureTerrain {
            height_fn: |_x, _z| 0.0,
            walkable_fn: |x, _z| x < 14.0,
        };
        let cfg = PhysicsConfig::default();

        let mut max_x_seen = anchor[0];
        let mut bounced_back = false;
        for step in 0..240 {
            ragdoll.step(1.0 / 60.0, &terrain, &[], None, &cfg);
            let com = ragdoll.center_of_mass();
            assert!(com.is_finite(), "non-finite COM at step {step}");
            // Must stay above ground and never tunnel past the wall.
            assert!(com.y >= -0.05, "fell through ground: y={}", com.y);
            assert!(com.x <= 14.2, "tunnelled through wall: x={}", com.x);
            if com.x > max_x_seen {
                max_x_seen = com.x;
            } else if max_x_seen > 12.8 && com.x < max_x_seen - 0.15 {
                bounced_back = true;
            }
            // Bone lengths stay tightly preserved throughout impact and ricochet.
            let len_err = ragdoll.max_bone_length_error();
            assert!(
                len_err < 0.08,
                "bone stretch exceeded tolerance at step {step}: {len_err}"
            );
        }

        assert!(max_x_seen > anchor[0] + 2.0, "ragdoll did not launch along killing blow");
        assert!(bounced_back, "ragdoll did not ricochet off wall at x=14");
        assert!(ragdoll.is_sleeping(), "ragdoll should settle to sleep after 4 seconds");

        // Reconstructed skin matrices must be strictly finite for GPU palette upload.
        let final_pose = ragdoll.build_pose(&skel, &actor_world);
        assert!(final_pose.skin.iter().flatten().all(|v| v.is_finite()));
        assert!(final_pose.world.iter().flatten().all(|v| v.is_finite()));
    }

    #[test]
    fn few_bone_boss_uses_rigid_tumble_fallback_and_settles() {
        let (skel, rest_pose) = make_two_bone_skeleton();
        let actor_world = translated_world([0.0, 0.0, 0.0]);
        let mut ragdoll = SkeletonRagdoll::from_death_pose(
            &skel,
            &rest_pose.world,
            &actor_world,
            Vec3::new(0.0, 0.0, 1.0),
            12.0,
            6.5,
            5.0,
            0.0,
        );
        assert!(ragdoll.is_rigid_fallback());
        let terrain = FlatTerrain { floor_y: 0.0 };
        let cfg = PhysicsConfig::default();

        for _ in 0..240 {
            ragdoll.step(1.0 / 60.0, &terrain, &[], None, &cfg);
        }
        let com = ragdoll.center_of_mass();
        assert!(com.z > 1.5, "rigid boss body should travel along launch vector");
        assert!(com.y >= 0.3, "rigid boss body should rest above ground");
        assert!(ragdoll.is_sleeping(), "rigid boss body should sleep when settled");

        let pose = ragdoll.build_pose(&skel, &actor_world);
        assert!(pose.skin.iter().flatten().all(|v| v.is_finite()));
    }

    #[test]
    fn radial_blast_and_vortex_wake_settled_ragdoll_and_clamp_corpse_drift() {
        let (skel, rest_pose) = make_humanoid_skeleton();
        let anchor = [0.0, 0.0, 0.0];
        let actor_world = translated_world(anchor);
        let terrain = FlatTerrain { floor_y: 0.0 };

        let mut world = PhysicsWorld::new(PhysicsConfig {
            max_corpse_drift_hd: 8.0,
            ..PhysicsConfig::default()
        });
        world.record_unit_hit(42, anchor, 0.0, Some([-2.0, 0.0, 0.0]), 1.0);
        let _ = world.sample_death_ragdoll(42, &skel, &rest_pose, &actor_world, anchor, 0.0);

        for _ in 0..260 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(
            world.ragdoll(42).unwrap().is_sleeping(),
            "corpse should settle to sleep before subsequent blast"
        );
        let settled_pos = world.ragdoll(42).unwrap().center_of_mass();

        // Fire a Corpse Explosion radial blast right beside the sleeping corpse; it must wait for
        // the Necromancer cast action frame (0.32 s) before waking and launching the corpse.
        world.emit_skill_cast(
            74,
            [settled_pos.x - 1.5, 0.0, settled_pos.z],
            [settled_pos.x - 1.0, 0.0, settled_pos.z],
            Some(1),
        );
        assert!(
            world.ragdoll(42).unwrap().is_sleeping(),
            "Corpse Explosion must wait for its cast action frame before waking corpse"
        );
        for _ in 0..21 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(
            !world.ragdoll(42).unwrap().is_sleeping(),
            "radial blast must wake sleeping ragdoll corpse at detonation"
        );
        for _ in 0..40 {
            world.step(1.0 / 60.0, &terrain);
        }
        let after_blast = world.ragdoll(42).unwrap().center_of_mass();
        assert!(
            after_blast.distance(settled_pos) > 1.0,
            "corpse should displace under radial blast"
        );
        let drift_xz = after_blast.x.hypot(after_blast.z);
        assert!(
            drift_xz <= 8.2,
            "corpse visual drift must stay clamped near server tile: {drift_xz}"
        );

        // Let it sleep again, then spin up a Whirlwind vortex (skill 151) to lift & swirl it!
        for _ in 0..260 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(world.ragdoll(42).unwrap().is_sleeping());
        let pre_vortex = world.ragdoll(42).unwrap().center_of_mass();
        world.emit_skill_cast(
            151,
            [pre_vortex.x + 1.5, 0.0, pre_vortex.z],
            [pre_vortex.x, 0.0, pre_vortex.z],
            Some(1),
        );
        let mut peak_y = pre_vortex.y;
        for _ in 0..30 {
            world.step(1.0 / 60.0, &terrain);
            peak_y = peak_y.max(world.ragdoll(42).unwrap().center_of_mass().y);
        }
        assert!(
            !world.ragdoll(42).unwrap().is_sleeping(),
            "vortex must wake sleeping corpse"
        );
        assert!(
            peak_y > pre_vortex.y + 0.15,
            "vortex swirl/lift should lift corpse (pre={}, peak={peak_y})",
            pre_vortex.y
        );
    }

    #[test]
    fn living_hit_recoil_leans_away_and_elastically_recovers_without_nans() {
        let (skel, rest_pose) = make_humanoid_skeleton();
        let actor_world = translated_world([5.0, 0.0, 5.0]);
        let mut world = PhysicsWorld::default();

        // Hit from (-X) -> upper body must lean toward (+X), feet remain planted.
        world.record_unit_hit(7, [5.0, 0.0, 5.0], 0.0, Some([2.0, 0.0, 5.0]), 1.2);
        assert!(world.has_active_recoil(7));

        let terrain = FlatTerrain::default();
        let mut max_head_dx = 0.0f32;
        for _ in 0..10 {
            world.step(1.0 / 60.0, &terrain);
            if let Some(recoiled) = world.sample_living_recoil(7, &skel, &rest_pose, &actor_world) {
                assert!(recoiled.skin.iter().flatten().all(|v| v.is_finite()));
                // Head bone is index 4; left_leg bone is index 7 (weight 0.0).
                let head_dx = recoiled.world[4][12] - rest_pose.world[4][12];
                let leg_dx = (recoiled.world[7][12] - rest_pose.world[7][12]).abs();
                assert!(leg_dx < 1e-4, "planted leg bone should not shift during upper-body lean");
                max_head_dx = max_head_dx.max(head_dx);
            }
        }
        assert!(
            max_head_dx > 0.25,
            "upper body head bone should lean away from incoming hit (+X): got {max_head_dx}"
        );

        // After ~1.5s without further hits, recoil spring settles cleanly back to inactive.
        for _ in 0..90 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(
            !world.has_active_recoil(7),
            "hit-lean recoil should elastically settle back to rest"
        );
    }

    #[test]
    fn reactive_scenery_classifies_sways_topples_and_keeps_doors_static() {
        assert_eq!(classify_prop_path("data/hd/env/model/act1/barrel.model", false), PropClass::Scatterable);
        assert_eq!(classify_prop_path("data/hd/env/model/act1/bush_small.model", false), PropClass::Swayable);
        assert_eq!(classify_prop_path("data/hd/env/model/act1/cathedral_door.model", false), PropClass::Static);
        assert_eq!(classify_prop_path("data/hd/env/model/act1/barrel.model", true), PropClass::Static);
        assert_eq!(classify_prop_path("data/hd/env/model/act1/waypoint.model", false), PropClass::Static);

        let mut world = PhysicsWorld::default();
        let terrain = FlatTerrain::default();
        let barrel_base = translated_world([3.0, 0.0, 0.0]);
        let bush_base = translated_world([4.0, 0.0, 0.0]);
        let door_base = translated_world([2.0, 0.0, 0.0]);

        // Register props by sampling once.
        let _ = world.sample_prop_world(101, "act1/barrel.model", false, &barrel_base);
        let _ = world.sample_prop_world(102, "act1/bush_small.model", false, &bush_base);
        let door_out = world.sample_prop_world(103, "act1/door.model", false, &door_base);
        assert_eq!(door_out, door_base, "structural doors must never move");

        // Fireball blast beside barrel & bush!
        world.emit_skill_cast(47, [0.0, 0.0, 0.0], [2.0, 0.0, 0.0], Some(1));
        for _ in 0..30 {
            world.step(1.0 / 60.0, &terrain);
        }
        let barrel_moved = world.sample_prop_world(101, "act1/barrel.model", false, &barrel_base);
        assert!(
            barrel_moved[12] > barrel_base[12] + 0.1,
            "barrel should scatter away from Fireball blast"
        );
        assert!(
            world.prop_body(101).unwrap().toppled,
            "strong Fireball blast should topple nearby barrel"
        );

        let bush_swayed = world.sample_prop_world(102, "act1/bush_small.model", false, &bush_base);
        assert_ne!(bush_swayed, bush_base, "bush should bend under blast + wind");
        assert!(bush_swayed.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn airborne_corpse_tracking_and_server_landing_never_tractor_beams_midair() {
        let (skel, rest_pose) = make_humanoid_skeleton();
        let anchor = [0.0, 0.0, 0.0];
        let actor_world = translated_world(anchor);
        let terrain = FlatTerrain { floor_y: 0.0 };

        let mut world = PhysicsWorld::default();
        world.record_unit_hit(99, anchor, 0.0, Some([-2.0, 0.0, 0.0]), 1.6);
        let _ = world.sample_death_ragdoll(99, &skel, &rest_pose, &actor_world, anchor, 0.0);

        // Immediately after a strong killing-blow launch, corpse is airborne (untargetable).
        assert!(world.is_corpse_airborne(99), "launched corpse must report airborne");

        // Step a few frames mid-flight while still airborne, then receive an early/backward
        // server landing notice: must NEVER tractor-beam backward or kill velocity mid-air!
        for _ in 0..8 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(world.is_corpse_airborne(99));
        let pre_x = world.ragdoll(99).unwrap().center_of_mass().x;
        let pre_vx = world.ragdoll(99).unwrap().velocity().x;
        assert!(pre_vx > 6.0, "corpse should still be flying forward (+X): vx={pre_vx}");

        // Server sends an early landing behind the flying corpse at (-2.0, 0.0).
        assert!(world.apply_server_corpse_landing(99, -2.0, 0.0));
        assert!(
            world.is_corpse_airborne(99),
            "early server landing while airborne must not slam corpse to ground mid-flight"
        );
        for _ in 0..10 {
            world.step(1.0 / 60.0, &terrain);
        }
        let mid_com = world.ragdoll(99).unwrap().center_of_mass();
        assert!(
            mid_com.x > pre_x + 1.0,
            "corpse must continue natural forward arc without mid-air tractor-beam (pre_x={pre_x:.2}, mid_x={:.2})",
            mid_com.x
        );

        // Let the natural arc + ground slide finish completely.
        for _ in 0..240 {
            world.step(1.0 / 60.0, &terrain);
        }
        let stopped = world.ragdoll(99).unwrap().center_of_mass();
        assert!(!world.is_corpse_airborne(99));
        assert!(stopped.x > pre_x + 3.0, "stale distant server landing must not pull corpse backward");

        // Now send a nearby walkable-tile snap landing (`<= 4.0` HD): corpse gently eases along
        // the ground onto the exact authoritative tile while keeping bone lengths intact.
        let snap_x = stopped.x + 1.75;
        let snap_z = stopped.z - 1.25;
        assert!(world.apply_server_corpse_landing(99, snap_x, snap_z));
        let updated_anchor = world.ragdoll(99).unwrap().server_anchor();
        assert!((updated_anchor.x - snap_x).abs() < 1e-4);
        assert!((updated_anchor.z - snap_z).abs() < 1e-4);

        for _ in 0..60 {
            world.step(1.0 / 60.0, &terrain);
            assert!(
                world.ragdoll(99).unwrap().max_bone_length_error() < 0.08,
                "ground snap easing must preserve bone lengths"
            );
        }
        let landed_com = world.ragdoll(99).unwrap().center_of_mass();
        assert!(
            (landed_com.x - snap_x).abs() < 0.15 && (landed_com.z - snap_z).abs() < 0.15,
            "grounded corpse should ease cleanly onto nearby walkable snap ({snap_x}, {snap_z}), got ({}, {})",
            landed_com.x,
            landed_com.z
        );
    }

    /// Builds a 14-bone humanoid skeleton with full 3-segment legs (`pelvis -> thigh -> shin -> foot`)
    /// matching D2R bipedal monster chains for strict high-impulse limb stretch testing.
    fn make_articulated_rogue_skeleton() -> (Skeleton, Pose) {
        let spec = [
            ("root", -1, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
            ("pelvis", 0, [0.0, 1.9, 0.0], [0.0, 1.9, 0.0]),
            ("spine", 1, [0.0, 0.7, 0.0], [0.0, 2.6, 0.0]),
            ("chest", 2, [0.0, 0.7, 0.0], [0.0, 3.3, 0.0]),
            ("head", 3, [0.0, 0.65, 0.0], [0.0, 3.95, 0.0]),
            ("left_upperarm", 3, [-0.55, -0.1, 0.0], [-0.55, 3.2, 0.0]),
            ("left_hand", 5, [-0.65, -0.5, 0.0], [-1.2, 2.7, 0.0]),
            ("right_upperarm", 3, [0.55, -0.1, 0.0], [0.55, 3.2, 0.0]),
            ("right_hand", 7, [0.65, -0.5, 0.0], [1.2, 2.7, 0.0]),
            ("left_thigh", 1, [-0.35, -0.75, 0.0], [-0.35, 1.15, 0.0]),
            ("left_shin", 9, [-0.05, -0.75, 0.0], [-0.4, 0.4, 0.0]),
            ("left_foot", 10, [0.0, -0.35, 0.2], [-0.4, 0.05, 0.2]),
            ("right_thigh", 1, [0.35, -0.75, 0.0], [0.35, 1.15, 0.0]),
            ("right_shin", 12, [0.05, -0.75, 0.0], [0.4, 0.4, 0.0]),
            ("right_foot", 13, [0.0, -0.35, 0.2], [0.4, 0.05, 0.2]),
        ];
        let bones: Vec<Bone> = spec
            .iter()
            .map(|&(name, parent, lt, wp)| make_bone(name, parent, lt, wp))
            .collect();
        let parents: Vec<i32> = bones.iter().map(|b| b.parent).collect();
        let inverses: Vec<Matrix> = bones.iter().map(|b| b.inverse).collect();
        let locals: Vec<Matrix> = bones
            .iter()
            .map(|b| d2r_animation::compose(&b.local).unwrap())
            .collect();
        let pose = d2r_animation::build_pose(&parents, &inverses, &locals).unwrap();
        let skel = Skeleton {
            name: "test_articulated_rogue".to_owned(),
            bones,
        };
        (skel, pose)
    }

    #[test]
    fn corpse_explosion_detonates_at_action_frame_not_cast_start() {
        let (skel, rest_pose) = make_humanoid_skeleton();
        let anchor = [0.0, 0.0, 0.0];
        let actor_world = translated_world(anchor);
        let terrain = FlatTerrain { floor_y: 0.0 };

        let mut world = PhysicsWorld::default();
        let _ = world.sample_death_ragdoll(7, &skel, &rest_pose, &actor_world, anchor, 0.0);
        for _ in 0..240 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(world.ragdoll(7).unwrap().is_sleeping());
        let pre_pos = world.ragdoll(7).unwrap().center_of_mass();

        // Default Corpse Explosion (74) delays 0.32 s (Necromancer SC frame 8 / 25 Hz).
        world.emit_skill_cast(
            74,
            [pre_pos.x - 4.0, 0.0, pre_pos.z],
            [pre_pos.x - 1.0, 0.0, pre_pos.z],
            Some(1),
        );
        assert_eq!(world.stats().queued_impulses, 1);

        // During the first 0.25 s (15 frames at 60 Hz), the corpse must remain untouched.
        for _ in 0..15 {
            world.step(1.0 / 60.0, &terrain);
            assert!(
                world.ragdoll(7).unwrap().is_sleeping(),
                "Corpse Explosion must not detonate during cast windup"
            );
        }

        // Cross the 0.32 s action frame (total 21 frames = 0.35 s): blast detonates & launches corpse.
        for _ in 0..6 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(
            !world.ragdoll(7).unwrap().is_sleeping(),
            "Corpse Explosion must detonate at the 0.32 s action frame"
        );
        assert!(world.is_corpse_airborne(7));
        assert_eq!(world.stats().queued_impulses, 0);

        // Settle again and verify an FCR-scaled override (0.24 s = 6 / 25 Hz) detonates at 0.24 s.
        for _ in 0..260 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(world.ragdoll(7).unwrap().is_sleeping());
        let pre_fcr = world.ragdoll(7).unwrap().center_of_mass();
        world.emit_skill_cast_with_delay(
            74,
            [pre_fcr.x - 4.0, 0.0, pre_fcr.z],
            [pre_fcr.x - 1.0, 0.0, pre_fcr.z],
            Some(1),
            Some(0.24),
        );
        for _ in 0..12 {
            world.step(1.0 / 60.0, &terrain);
            assert!(world.ragdoll(7).unwrap().is_sleeping(), "FCR CE must wait until 0.24 s");
        }
        for _ in 0..4 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(
            !world.ragdoll(7).unwrap().is_sleeping(),
            "FCR CE must detonate right after 0.24 s"
        );
    }

    #[test]
    fn leap_and_leap_attack_stomp_fires_at_touchdown_with_fallback() {
        let (skel, rest_pose) = make_humanoid_skeleton();
        let anchor = [12.0, 0.0, 0.0];
        let actor_world = translated_world(anchor);
        let terrain = FlatTerrain { floor_y: 0.0 };

        let mut world = PhysicsWorld::default();
        let _ = world.sample_death_ragdoll(11, &skel, &rest_pose, &actor_world, anchor, 0.0);
        for _ in 0..240 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(world.ragdoll(11).unwrap().is_sleeping());
        let corpse_pos = world.ragdoll(11).unwrap().center_of_mass();

        // 1. Leap (132) armed with a fallback timer; must NOT fire at takeoff or mid-flight!
        world.emit_skill_cast_with_delay(
            132,
            [0.0, 0.0, 0.0],
            [corpse_pos.x - 1.0, 0.0, corpse_pos.z],
            Some(5),
            Some(0.70),
        );
        assert!(world.ragdoll(11).unwrap().is_sleeping(), "Leap must not fire at takeoff");
        for _ in 0..24 {
            world.step(1.0 / 60.0, &terrain);
            assert!(world.ragdoll(11).unwrap().is_sleeping(), "Leap must not fire mid-flight");
        }

        // Exact touchdown callback triggers the stomp immediately at landing coordinates and
        // cancels the pending fallback timer so it cannot double-fire later.
        world.trigger_leap_landing(132, [corpse_pos.x - 1.0, 0.0, corpse_pos.z], Some(5));
        assert!(
            !world.ragdoll(11).unwrap().is_sleeping(),
            "Leap touchdown callback must wake corpse immediately at landing"
        );
        assert_eq!(
            world.stats().queued_impulses,
            0,
            "Leap touchdown callback must cancel the pending fallback timer"
        );

        // 2. Leap Attack (143) without a landing callback: scheduled fallback must fire cleanly
        //    at flight touchdown (~0.52 s minimum for short hop, scaling with distance).
        for _ in 0..260 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(world.ragdoll(11).unwrap().is_sleeping());
        let settled2 = world.ragdoll(11).unwrap().center_of_mass();
        world.emit_skill_cast(
            143,
            [settled2.x - 6.0, 0.0, settled2.z],
            [settled2.x - 1.0, 0.0, settled2.z],
            Some(5),
        );
        // Must stay quiet for at least 0.45 s (27 frames).
        for _ in 0..27 {
            world.step(1.0 / 60.0, &terrain);
            assert!(
                world.ragdoll(11).unwrap().is_sleeping(),
                "Leap Attack fallback must not fire before touchdown"
            );
        }
        // By 0.60 s (9 more frames), the fallback touchdown stomp fires automatically.
        for _ in 0..9 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(
            !world.ragdoll(11).unwrap().is_sleeping(),
            "Leap Attack fallback must fire at touchdown when callback is not reached"
        );
        assert_eq!(world.stats().queued_impulses, 0);
    }

    #[test]
    fn hurricane_and_whirlwind_sustained_vortices_refresh_and_clear_cleanly() {
        let terrain = FlatTerrain { floor_y: 0.0 };
        let mut world = PhysicsWorld::default();

        // Cast Hurricane (250) on Druid unit 10; brief RTT frames before state 144 arrives must
        // NOT cancel the freshly cast vortex.
        world.emit_skill_cast(250, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], Some(10));
        assert!(world.has_active_vortex(10, 250));
        world.sync_active_sustained_vortices(&[]);
        assert!(
            world.has_active_vortex(10, 250),
            "empty sustained sync before state confirmation must preserve cast vortex during RTT"
        );

        // Once state 144 is active, Hurricane vortex stays alive well past its 2.5 s cast duration
        // (step 4.0 s = 240 frames) and tracks the Druid's moving position.
        for frame in 0..240 {
            let pos = [frame as f32 * 0.05, 0.0, 0.0];
            world.sync_active_sustained_vortices(&[(10, 250, pos)]);
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(
            world.has_active_vortex(10, 250),
            "sustained Hurricane vortex must stay alive past 2.5 s while state 144 is active"
        );

        // The moment state 144 ends, Hurricane vortex clears immediately.
        world.sync_active_sustained_vortices(&[]);
        assert!(
            !world.has_active_vortex(10, 250),
            "Hurricane vortex must clear immediately when state 144 ends"
        );

        // Whirlwind (151) on Barbarian unit 20 stays alive well past its 0.85 s cast duration
        // during a long single channel (2.0 s = 120 frames) and stops cleanly when WW ends.
        world.emit_skill_cast(151, [5.0, 0.0, 5.0], [20.0, 0.0, 5.0], Some(20));
        for frame in 0..120 {
            let pos = [5.0 + frame as f32 * 0.1, 0.0, 5.0];
            world.sync_active_sustained_vortices(&[(20, 151, pos)]);
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(
            world.has_active_vortex(20, 151),
            "sustained Whirlwind vortex must stay alive past 0.85 s while channeling"
        );

        world.sync_active_sustained_vortices(&[]);
        assert!(
            !world.has_active_vortex(20, 151),
            "Whirlwind vortex must stop immediately when Whirlwind ends"
        );
        assert_eq!(world.stats().active_vortices, 0);
    }

    #[test]
    fn extreme_high_intensity_blast_never_overstretches_articulated_leg_bones() {
        let (skel, rest_pose) = make_articulated_rogue_skeleton();
        let anchor = [0.0, 0.0, 0.0];
        let actor_world = translated_world(anchor);
        let terrain = FlatTerrain { floor_y: 0.0 };

        let mut world = PhysicsWorld::new(PhysicsConfig {
            impulse_scale: 2.0,
            ..PhysicsConfig::default()
        });
        let _ = world.sample_death_ragdoll(77, &skel, &rest_pose, &actor_world, anchor, 0.0);

        // Let the rogue settle onto the ground before the extreme blast.
        let rest_parent_lens: Vec<f32> = skel
            .bones
            .iter()
            .enumerate()
            .map(|(i, b)| {
                if b.parent >= 0 && (b.parent as usize) < skel.bones.len() {
                    let pi = b.parent as usize;
                    let p = Vec3::new(rest_pose.world[i][12], rest_pose.world[i][13], rest_pose.world[i][14]);
                    let pp = Vec3::new(rest_pose.world[pi][12], rest_pose.world[pi][13], rest_pose.world[pi][14]);
                    p.distance(pp)
                } else {
                    0.0
                }
            })
            .collect();

        for step in 0..240 {
            world.step(1.0 / 60.0, &terrain);
            let strain = world.ragdoll(77).unwrap().max_bone_strain_ratio();
            assert!(
                strain < 0.005,
                "death launch bone strain exceeded 0.5% at step {step}: {strain}"
            );
        }
        let settled_com = world.ragdoll(77).unwrap().center_of_mass();

        // Point-blank extreme Corpse Explosion radial blast at intensity = 2.0.
        world.push_impulse(ImpulseEvent::radial(
            [settled_com.x - 0.4, 0.0, settled_com.z],
            16.0,
            34.0,
            18.0,
        ));

        let mut max_disp = 0.0f32;
        for step in 0..120 {
            world.step(1.0 / 60.0, &terrain);
            let r = world.ragdoll(77).unwrap();
            let strain = r.max_bone_strain_ratio();
            let len_err = r.max_bone_length_error();
            assert!(
                strain < 0.005,
                "bone over-stretched at step {step} under intensity=2.0 blast: strain={strain:.6}, err={len_err:.6}"
            );
            assert!(
                len_err < 0.005,
                "absolute bone error exceeded 0.005 HD at step {step}: err={len_err:.6}"
            );
            let pose = r.build_pose(&skel, &actor_world);
            assert!(pose.skin.iter().flatten().all(|v| v.is_finite()));
            // Verify EVERY single emitted Pose::world parent-child bone distance stays < 0.5% error.
            for (i, b) in skel.bones.iter().enumerate() {
                if b.parent >= 0 && (b.parent as usize) < skel.bones.len() && rest_parent_lens[i] > 1e-4 {
                    let pi = b.parent as usize;
                    let p = Vec3::new(pose.world[i][12], pose.world[i][13], pose.world[i][14]);
                    let pp = Vec3::new(pose.world[pi][12], pose.world[pi][13], pose.world[pi][14]);
                    let d = p.distance(pp);
                    let rel = (d - rest_parent_lens[i]).abs() / rest_parent_lens[i];
                    assert!(
                        rel < 0.005,
                        "emitted Pose::world bone {i} ({}) stretched at step {step}: rel={rel:.6}",
                        b.name
                    );
                }
            }
            max_disp = max_disp.max(r.center_of_mass().distance(settled_com));
        }
        assert!(
            max_disp > 4.0,
            "corpse should launch dramatically under intensity=2.0 blast (disp={max_disp})"
        );
    }

    #[test]
    fn moving_tornado_missile_wakes_lifts_orbits_and_carries_corpses() {
        let (skel, rest_pose) = make_articulated_rogue_skeleton();
        let terrain = FlatTerrain { floor_y: 0.0 };
        let mut world = PhysicsWorld::new(PhysicsConfig {
            impulse_scale: 1.5,
            max_corpse_drift_hd: 28.0,
            ..PhysicsConfig::default()
        });

        // Spawn a corpse at (8, 0, 2) and let it settle completely to sleep.
        let anchor = [8.0, 0.0, 2.0];
        let actor_world = translated_world(anchor);
        let _ = world.sample_death_ragdoll(501, &skel, &rest_pose, &actor_world, anchor, 0.0);
        for _ in 0..240 {
            world.step(1.0 / 60.0, &terrain);
        }
        assert!(world.ragdoll(501).unwrap().is_sleeping());
        let start_com = world.ragdoll(501).unwrap().center_of_mass();

        // Sweep a live curving Tornado (skill 245, serial 9001) right past the sleeping corpse.
        let dt = 1.0 / 60.0;
        let mut peak_y = start_com.y;
        let mut total_orbit_angle = 0.0f32;
        let mut prev_angle: Option<f32> = None;
        let mut carried_x = start_com.x;

        for frame in 0..140 {
            let t = frame as f32 * dt;
            // Curved Tornado trajectory sweeping through the corpse's position and continuing +X.
            let tx = start_com.x - 4.0 + t * 11.0;
            let tz = start_com.z + (t * 3.5).sin() * 2.2;
            world.sync_active_missile_vortices(&[(9001, 245, [tx, 0.0, tz])], dt);
            world.step(dt, &terrain);

            let r = world.ragdoll(501).unwrap();
            assert!(r.max_bone_strain_ratio() < 0.005, "Tornado must never stretch bones");
            let com = r.center_of_mass();
            peak_y = peak_y.max(com.y);
            carried_x = carried_x.max(com.x);

            let dist = (com.x - tx).hypot(com.z - tz);
            if dist < 9.5 && com.y > 1.5 {
                let ang = (com.z - tz).atan2(com.x - tx);
                if let Some(pa) = prev_angle {
                    let mut da = ang - pa;
                    while da > std::f32::consts::PI {
                        da -= std::f32::consts::TAU;
                    }
                    while da < -std::f32::consts::PI {
                        da += std::f32::consts::TAU;
                    }
                    total_orbit_angle += da.abs();
                }
                prev_angle = Some(ang);
            }
        }

        assert!(
            peak_y >= 2.5,
            "Tornado must lift corpse clearly off the ground (start_y={:.2}, peak_y={peak_y:.2})",
            start_com.y
        );
        assert!(
            total_orbit_angle >= 1.8,
            "Tornado must visibly orbit corpse around the funnel (swept {total_orbit_angle:.2} rad)"
        );
        assert!(
            carried_x > start_com.x + 3.0,
            "Moving Tornado must carry corpse along its path (start_x={:.2}, carried_x={carried_x:.2})",
            start_com.x
        );

        // When the Tornado missile finishes, its vortex clears and the corpse lands cleanly.
        world.sync_active_missile_vortices(&[], dt);
        assert_eq!(world.stats().active_vortices, 0);
        for _ in 0..240 {
            world.step(dt, &terrain);
            assert!(world.ragdoll(501).unwrap().max_bone_strain_ratio() < 0.005);
        }
        assert!(world.ragdoll(501).unwrap().is_sleeping());
    }

    #[test]
    fn corpse_explosion_and_leap_stomp_launch_ring_strictly_radially_outward() {
        let (skel, rest_pose) = make_articulated_rogue_skeleton();
        let terrain = FlatTerrain { floor_y: 0.0 };
        let mut world = PhysicsWorld::new(PhysicsConfig {
            impulse_scale: 1.5,
            max_corpse_drift_hd: 24.0,
            ..PhysicsConfig::default()
        });

        let epicenter = Vec3::new(50.0, 0.0, 50.0);
        let ring_r = 4.5f32;
        let mut settled_positions = Vec::new();

        for i in 0..8u64 {
            let theta = (i as f32) * std::f32::consts::TAU / 8.0;
            let pos = [
                epicenter.x + theta.cos() * ring_r,
                0.0,
                epicenter.z + theta.sin() * ring_r,
            ];
            let aw = translated_world(pos);
            let _ = world.sample_death_ragdoll(1000 + i, &skel, &rest_pose, &aw, pos, 0.0);
        }
        for _ in 0..240 {
            world.step(1.0 / 60.0, &terrain);
        }
        for i in 0..8u64 {
            let r = world.ragdoll(1000 + i).unwrap();
            assert!(r.is_sleeping());
            settled_positions.push(r.center_of_mass());
        }

        // Fire Corpse Explosion (74) at the ring center (detonates at 0.32s action frame).
        world.emit_skill_cast(
            74,
            [epicenter.x - 3.0, 0.0, epicenter.z],
            epicenter.to_array(),
            Some(1),
        );
        for _ in 0..55 {
            world.step(1.0 / 60.0, &terrain);
        }

        for i in 0..8u64 {
            let r = world.ragdoll(1000 + i).unwrap();
            assert!(r.max_bone_strain_ratio() < 0.005);
            let before = settled_positions[i as usize];
            let after = r.center_of_mass();
            let expected_dir = safe_normalize_xz(before - epicenter, Vec3::X);
            let disp_xz = Vec3::new(after.x - before.x, 0.0, after.z - before.z);
            let dist = disp_xz.length();
            assert!(
                dist > 4.0,
                "Corpse Explosion must launch corpse {i} visibly outward (dist={dist:.2})"
            );
            let alignment = (disp_xz / dist).dot(expected_dir);
            assert!(
                alignment > 0.95,
                "Corpse Explosion corpse {i} must fly strictly radially outward (dot={alignment:.3})"
            );
        }

        // Let the ring settle, then trigger a Barbarian Leap Attack (143) touchdown stomp at epicenter.
        for _ in 0..240 {
            world.step(1.0 / 60.0, &terrain);
        }
        let pre_stomp: Vec<Vec3> = (0..8u64)
            .map(|i| world.ragdoll(1000 + i).unwrap().center_of_mass())
            .collect();
        // Place stomp epicenter near corpse 0 to verify radial blast from exact landing point.
        let stomp_origin = [pre_stomp[0].x - 3.0, 0.0, pre_stomp[0].z - 2.0];
        world.trigger_leap_landing(143, stomp_origin, Some(2));
        for _ in 0..35 {
            world.step(1.0 / 60.0, &terrain);
        }
        let after_stomp = world.ragdoll(1000).unwrap().center_of_mass();
        let stomp_disp = Vec3::new(
            after_stomp.x - pre_stomp[0].x,
            0.0,
            after_stomp.z - pre_stomp[0].z,
        );
        let stomp_expected = safe_normalize_xz(pre_stomp[0] - Vec3::from(stomp_origin), Vec3::X);
        assert!(
            stomp_disp.length() > 3.5,
            "Leap Attack stomp must launch nearby corpse outward (dist={:.2})",
            stomp_disp.length()
        );
        assert!(
            stomp_disp.normalize().dot(stomp_expected) > 0.95,
            "Leap Attack stomp must launch strictly radially away from landing point"
        );
    }

    #[test]
    fn real_installed_monster_gr2_skeletons_maintain_zero_stretch_under_extreme_forces() {
        if d2r_assets::gamefiles::init_from_env().is_err() {
            panic!("D2R_GAME_FILES must be available to verify real installed monster GR2 skeletons");
        }
        let game = d2r_assets::gamefiles::active().expect("active GameFiles");
        let terrain = ClosureTerrain {
            height_fn: |_x, _z| 0.0,
            walkable_fn: |x, _z| x < 18.0,
        };

        for monster in ["corruptrogue1", "fallen1", "skeleton1"] {
            let entity_path = format!("data/hd/character/enemy/{monster}.json");
            let entity_bytes = game
                .read(&entity_path)
                .unwrap_or_else(|e| panic!("read {entity_path}: {}", e.0));
            let val: serde_json::Value = serde_json::from_slice(&entity_bytes)
                .unwrap_or_else(|e| panic!("parse {entity_path}: {e}"));
            let skel_path = val["entities"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|e| e["components"].as_array().into_iter().flatten())
                .find(|c| c["type"] == "SkeletonDefinitionComponent")
                .and_then(|c| c["filename"].as_str())
                .unwrap_or_else(|| panic!("{entity_path} missing SkeletonDefinitionComponent"));
            let skel_bytes = game
                .read(skel_path)
                .unwrap_or_else(|e| panic!("read {skel_path}: {}", e.0));
            let mut reader = d2r_assets::gr2::Reader::new(&skel_bytes)
                .unwrap_or_else(|e| panic!("GR2 reader {skel_path}: {e:?}"));
            let skel = d2r_assets::skeleton::read_skeleton(&mut reader)
                .unwrap_or_else(|e| panic!("read_skeleton {skel_path}: {e:?}"));
            assert!(
                skel.bones.len() >= 10,
                "{monster} skeleton should have >= 10 bones, got {}",
                skel.bones.len()
            );

            let rest_pose = build_rest_pose(&skel);
            let anchor = [10.0, 0.0, 10.0];
            let actor_world = translated_world(anchor);

            // Compute exact authored parent-child distances in the rest pose.
            let rest_lens: Vec<f32> = skel
                .bones
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    if b.parent >= 0 && (b.parent as usize) < skel.bones.len() {
                        let pi = b.parent as usize;
                        let p = Vec3::new(rest_pose.world[i][12], rest_pose.world[i][13], rest_pose.world[i][14]);
                        let pp = Vec3::new(rest_pose.world[pi][12], rest_pose.world[pi][13], rest_pose.world[pi][14]);
                        p.distance(pp)
                    } else {
                        0.0
                    }
                })
                .collect();

            let mut world = PhysicsWorld::new(PhysicsConfig {
                impulse_scale: 2.0,
                ..PhysicsConfig::default()
            });
            world.record_unit_hit(1, anchor, 0.0, Some([6.0, 0.0, 10.0]), 2.0);
            let _ = world.sample_death_ragdoll(1, &skel, &rest_pose, &actor_world, anchor, 0.0);

            // Step through killing blow + wall bounce + intensity=2.0 Corpse Explosion + Tornado swirl!
            for step in 0..240 {
                if step == 60 {
                    let c = world.ragdoll(1).unwrap().center_of_mass();
                    world.push_impulse(ImpulseEvent::radial([c.x - 0.5, 0.0, c.z - 0.3], 16.0, 34.0, 18.0));
                }
                if (120..180).contains(&step) {
                    let c = world.ragdoll(1).unwrap().center_of_mass();
                    world.sync_active_missile_vortices(&[(42, 245, [c.x + 1.5, 0.0, c.z])], 1.0 / 60.0);
                } else if step == 180 {
                    world.sync_active_missile_vortices(&[], 1.0 / 60.0);
                }
                world.step(1.0 / 60.0, &terrain);
                let r = world.ragdoll(1).unwrap();
                let strain = r.max_bone_strain_ratio();
                assert!(
                    strain < 0.005,
                    "{monster} ragdoll strain exceeded 0.5% at step {step}: {strain:.6}"
                );
                let pose = r.build_pose(&skel, &actor_world);
                assert!(pose.skin.iter().flatten().all(|v| v.is_finite()));
                for (i, b) in skel.bones.iter().enumerate() {
                    if b.parent >= 0 && (b.parent as usize) < skel.bones.len() && rest_lens[i] > 1e-3 {
                        let pi = b.parent as usize;
                        let p = Vec3::new(pose.world[i][12], pose.world[i][13], pose.world[i][14]);
                        let pp = Vec3::new(pose.world[pi][12], pose.world[pi][13], pose.world[pi][14]);
                        let d = p.distance(pp);
                        let rel = (d - rest_lens[i]).abs() / rest_lens[i];
                        assert!(
                            rel < 0.005,
                            "{monster} Pose::world bone {i} ({}) stretched at step {step}: rest={:.4} got={:.4} rel={rel:.6}",
                            b.name,
                            rest_lens[i],
                            d
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn exclusive_grab_owner_prevents_tornado_from_stealing_whirlwind_hurricane_or_other_tornado() {
        let (skel, rest_pose) = make_articulated_rogue_skeleton();
        let terrain = FlatTerrain { floor_y: 0.0 };
        let dt = 1.0 / 60.0;
        let mut world = PhysicsWorld::default();

        // Spawn three already-dead ground corpses cleanly at distinct positions.
        let p_ww = [10.0, 0.0, 10.0];
        let p_hurr = [40.0, 0.0, 10.0];
        let p_t1 = [70.0, 0.0, 10.0];
        let _ = world.sample_corpse_ragdoll(101, &skel, &rest_pose, &translated_world(p_ww), p_ww, 0.0, true);
        let _ = world.sample_corpse_ragdoll(102, &skel, &rest_pose, &translated_world(p_hurr), p_hurr, 0.0, true);
        let _ = world.sample_corpse_ragdoll(103, &skel, &rest_pose, &translated_world(p_t1), p_t1, 0.0, true);
        assert!(world.ragdoll(101).unwrap().is_sleeping());
        assert!(!world.is_corpse_airborne(101));

        // 1. Barbarian (caster 1) Whirlwind grabs corpse 101; Druid (caster 2) Hurricane grabs corpse 102;
        //    Tornado #1 (serial 501, caster 2) grabs corpse 103.
        world.sync_active_sustained_vortices(&[
            (1, 151, [12.0, 0.0, 10.0]),
            (2, 250, [46.0, 0.0, 10.0]),
        ]);
        world.sync_active_missile_vortices_with_caster(&[(501, 2, 245, [71.5, 0.0, 10.0])], dt);
        for _ in 0..10 {
            world.step(dt, &terrain);
        }

        let ww_owner = GrabOwner::CasterVortex { caster_id: 1, skill_id: 151 };
        let hurr_owner = GrabOwner::CasterVortex { caster_id: 2, skill_id: 250 };
        let t1_owner = GrabOwner::MissileVortex { caster_id: 2, skill_id: 245, missile_id: 501 };
        assert_eq!(world.ragdoll(101).unwrap().grab_owner(), Some(ww_owner));
        assert_eq!(world.ragdoll(102).unwrap().grab_owner(), Some(hurr_owner));
        assert_eq!(world.ragdoll(103).unwrap().grab_owner(), Some(t1_owner));

        // 2. Drive rival Tornadoes right on top of ALL THREE grabbed corpses: NONE may be stolen!
        for step in 0..45 {
            let c1 = world.ragdoll(101).unwrap().center_of_mass();
            let c2 = world.ragdoll(102).unwrap().center_of_mass();
            let c3 = world.ragdoll(103).unwrap().center_of_mass();
            let t = step as f32 * dt;
            // Tornado #1 moves along +X carrying corpse 103; rival Tornado #2 sweeps right over
            // corpse 103 while rival Tornado #3/#4 sweep directly over Whirlwind & Hurricane corpses!
            world.sync_active_sustained_vortices(&[
                (1, 151, [12.0 + t * 5.0, 0.0, 10.0]),
                (2, 250, [46.0, 0.0, 10.0]),
            ]);
            world.sync_active_missile_vortices_with_caster(
                &[
                    (501, 2, 245, [71.5 + t * 10.0, 0.0, 10.0]),
                    (502, 3, 245, [c3.x, 0.0, c3.z]), // Rival Tornado #2 directly on Tornado #1's corpse
                    (503, 3, 245, [c1.x, 0.0, c1.z]), // Rival Tornado directly on Whirlwind's corpse
                    (504, 3, 245, [c2.x, 0.0, c2.z]), // Rival Tornado directly on Hurricane's corpse
                ],
                dt,
            );
            world.step(dt, &terrain);
            assert_eq!(
                world.ragdoll(101).unwrap().grab_owner(),
                Some(ww_owner),
                "Tornado must NEVER steal corpse from Whirlwind (step {step})"
            );
            assert_eq!(
                world.ragdoll(102).unwrap().grab_owner(),
                Some(hurr_owner),
                "Tornado must NEVER steal corpse from Hurricane (step {step})"
            );
            assert_eq!(
                world.ragdoll(103).unwrap().grab_owner(),
                Some(t1_owner),
                "Tornado #2 must NEVER steal corpse from Tornado #1 (step {step})"
            );
        }

        // 3. End all vortices -> grab_owner clears immediately and all corpses land & settle cleanly.
        world.sync_active_sustained_vortices(&[]);
        world.sync_active_missile_vortices_with_caster(&[], dt);
        world.step(dt, &terrain);
        assert_eq!(world.ragdoll(101).unwrap().grab_owner(), None);
        assert_eq!(world.ragdoll(102).unwrap().grab_owner(), None);
        assert_eq!(world.ragdoll(103).unwrap().grab_owner(), None);

        for _ in 0..300 {
            world.step(dt, &terrain);
        }
        for id in [101u64, 102, 103] {
            let r = world.ragdoll(id).expect("landed corpse must remain retained");
            assert!(r.is_sleeping(), "corpse {id} should settle to rest on ground");
            assert!(!world.is_corpse_airborne(id), "landed corpse {id} must be grounded/clickable");
        }
    }

    #[test]
    fn hurricane_orbits_corpses_at_wind_ring_angular_speed_and_radius() {
        let (skel, rest_pose) = make_articulated_rogue_skeleton();
        let terrain = FlatTerrain { floor_y: 0.0 };
        let dt = 1.0 / 60.0;
        let mut world = PhysicsWorld::default();

        let druid_pos = [30.0f32, 0.0, 30.0];
        let corpse_pos = [37.5f32, 0.0, 30.0];
        let _ = world.sample_corpse_ragdoll(
            201,
            &skel,
            &rest_pose,
            &translated_world(corpse_pos),
            corpse_pos,
            0.0,
            true,
        );

        // Activate Druid Hurricane (250) and let the corpse spin up into steady orbit (~1.0s).
        for _ in 0..60 {
            world.sync_active_sustained_vortices(&[(10, 250, druid_pos)]);
            world.step(dt, &terrain);
        }
        assert_eq!(
            world.ragdoll(201).unwrap().grab_owner(),
            Some(GrabOwner::CasterVortex { caster_id: 10, skill_id: 250 })
        );

        // Measure steady-state angular velocity, orbit radius, and airborne height over 1.0s.
        let mut prev_angle: Option<f32> = None;
        let mut signed_delta_sum = 0.0f32;
        let mut radius_sum = 0.0f32;
        let mut y_min = f32::MAX;
        let mut y_max = f32::MIN;
        let samples = 60;
        for _ in 0..samples {
            world.sync_active_sustained_vortices(&[(10, 250, druid_pos)]);
            world.step(dt, &terrain);
            let com = world.ragdoll(201).unwrap().center_of_mass();
            let dx = com.x - druid_pos[0];
            let dz = com.z - druid_pos[2];
            let r = dx.hypot(dz);
            radius_sum += r;
            y_min = y_min.min(com.y);
            y_max = y_max.max(com.y);
            let ang = dz.atan2(dx);
            if let Some(pa) = prev_angle {
                let mut da = ang - pa;
                while da > std::f32::consts::PI {
                    da -= std::f32::consts::TAU;
                }
                while da < -std::f32::consts::PI {
                    da += std::f32::consts::TAU;
                }
                signed_delta_sum += da;
            }
            prev_angle = Some(ang);
        }

        let measured_omega = signed_delta_sum.abs() / ((samples - 1) as f32 * dt);
        let mean_radius = radius_sum / samples as f32;
        assert!(
            signed_delta_sum < 0.0,
            "Hurricane corpse must orbit in Hurricane's (d.z, 0, -d.x) direction (signed_delta={signed_delta_sum:.3})"
        );
        assert!(
            (measured_omega - HURRICANE_ORBIT_OMEGA_RAD_S).abs() < 0.45,
            "Hurricane orbit omega must match wind ring ({HURRICANE_ORBIT_OMEGA_RAD_S:.2} rad/s), got {measured_omega:.2} rad/s"
        );
        assert!(
            (6.0..=9.2).contains(&mean_radius),
            "Hurricane corpse must orbit at Hurricane's 6..9 HD ring radius, got {mean_radius:.2} HD"
        );
        assert!(
            y_min >= 2.2 && y_max <= 5.8,
            "Hurricane corpse must hover in clear airborne band 2.5..5.5 HD, got [{y_min:.2}, {y_max:.2}]"
        );
    }

    #[test]
    fn corpse_grab_launch_and_land_round_trip_retains_visible_grounded_corpse() {
        let (skel, rest_pose) = make_articulated_rogue_skeleton();
        let terrain = FlatTerrain { floor_y: 0.0 };
        let dt = 1.0 / 60.0;
        let mut world = PhysicsWorld::default();

        let anchor = [20.0, 0.0, 20.0];
        let _ = world.sample_corpse_ragdoll(
            301,
            &skel,
            &rest_pose,
            &translated_world(anchor),
            anchor,
            0.0,
            true,
        );
        assert!(!world.is_corpse_airborne(301));

        // 1. Server 0xEC CorpseGrab locks GrabOwner and marks corpse airborne (unclickable).
        assert!(world.apply_server_corpse_grab(301, 7, 151, 0));
        assert_eq!(
            world.ragdoll(301).unwrap().grab_owner(),
            Some(GrabOwner::CasterVortex { caster_id: 7, skill_id: 151 })
        );
        assert!(world.is_corpse_airborne(301));

        // Rival Tornado passes directly over corpse 301 -> CANNOT steal server-locked grab!
        world.sync_active_missile_vortices_with_caster(&[(888, 9, 245, [20.0, 0.0, 20.0])], dt);
        for _ in 0..20 {
            world.step(dt, &terrain);
            assert_eq!(
                world.ragdoll(301).unwrap().grab_owner(),
                Some(GrabOwner::CasterVortex { caster_id: 7, skill_id: 151 })
            );
            assert!(world.is_corpse_airborne(301));
        }

        // 2. Server 0xEC GrabRelease releases GrabOwner cleanly; corpse spirals out, slides to rest,
        //    emits its settled resting coordinates, and eases onto server walkable-tile CorpseLand!
        assert!(world.release_corpse_grab(301));
        assert_eq!(world.ragdoll(301).unwrap().grab_owner(), None);
        world.sync_active_missile_vortices_with_caster(&[], dt);
        let mut reported = Vec::new();
        for _ in 0..240 {
            world.step(dt, &terrain);
            assert!(world.ragdoll(301).unwrap().max_bone_strain_ratio() < 0.005);
            reported.extend(world.drain_settled_corpses());
        }
        assert_eq!(reported.len(), 1, "settled corpse after GrabRelease must emit resting report");
        assert_eq!(reported[0].0, 301);
        let rest_com = world.ragdoll(301).unwrap().center_of_mass();
        let snap_x = rest_com.x + 1.25;
        let snap_z = rest_com.z - 0.75;
        assert!(world.apply_server_corpse_landing(301, snap_x, snap_z));
        for _ in 0..60 {
            world.step(dt, &terrain);
            assert!(world.ragdoll(301).unwrap().max_bone_strain_ratio() < 0.005);
        }
        let landed = world.ragdoll(301).expect("corpse must remain visible after CorpseLand");
        assert!((landed.center_of_mass().x - snap_x).abs() < 0.25);
        assert!((landed.center_of_mass().z - snap_z).abs() < 0.25);
        assert!(!world.is_corpse_airborne(301));

        // 3. Server 0xEC CorpseLaunch triggers radial blast launch and marks airborne, then
        //    touch_and_is_sleeping retains the settled corpse even past 30 seconds!
        assert!(world.apply_server_corpse_launch(301, snap_x - 2.0, snap_z, 74));
        assert!(world.is_corpse_airborne(301));
        for _ in 0..260 {
            world.step(dt, &terrain);
        }
        assert!(!world.is_corpse_airborne(301));
        assert!(world.touch_and_is_sleeping(301));

        // Simulate 35 seconds of sleeping frames while touching every frame: corpse is NEVER pruned!
        for _ in 0..2100 {
            assert!(world.touch_and_is_sleeping(301));
            world.step(dt, &terrain);
        }
        assert!(
            world.ragdoll(301).is_some(),
            "settled corpse rendered every frame must never be pruned by GC"
        );
        assert!(world.ragdoll_visual_pos(301).is_some());
    }

    #[test]
    fn corpse_explosion_far_ballistic_arc_visible_ground_slide_and_settled_report() {
        let (skel, rest_pose) = make_articulated_rogue_skeleton();
        let terrain = FlatTerrain { floor_y: 0.0 };
        let dt = 1.0 / 60.0;
        let mut world = PhysicsWorld::default();
        world.set_plan_origin_hd([200.0, 300.0]);

        // Place a resting corpse 4.5 HD east of the Corpse Explosion epicenter.
        let epicenter = [50.0f32, 0.0, 50.0];
        let corpse_pos = [54.5f32, 0.0, 50.0];
        let _ = world.sample_corpse_ragdoll(
            401,
            &skel,
            &rest_pose,
            &translated_world(corpse_pos),
            corpse_pos,
            0.0,
            true,
        );
        assert!(world.ragdoll(401).unwrap().is_sleeping());
        let start_com = world.ragdoll(401).unwrap().center_of_mass();

        // Trigger Corpse Explosion (74) at epicenter with 0 delay (detonation frame).
        world.emit_skill_cast_with_delay(74, [46.0, 0.0, 50.0], epicenter, Some(1), Some(0.0));
        assert!(world.is_corpse_airborne(401));

        let mut peak_y = start_com.y;
        let mut first_touchdown_x: Option<f32> = None;
        let mut was_above_arc = false;
        let mut settled_reports = Vec::new();

        for _ in 0..260 {
            world.step(dt, &terrain);
            let r = world.ragdoll(401).unwrap();
            let com = r.center_of_mass();
            peak_y = peak_y.max(com.y);
            if com.y > 2.4 {
                was_above_arc = true;
            }
            if was_above_arc && first_touchdown_x.is_none() && r.min_body_clearance(&terrain) <= 0.15 {
                first_touchdown_x = Some(com.x);
            }
            settled_reports.extend(world.drain_settled_corpses());
        }

        let final_r = world.ragdoll(401).unwrap();
        let final_com = final_r.center_of_mass();
        let total_dist = (final_com.x - start_com.x).hypot(final_com.z - start_com.z);
        let touch_x = first_touchdown_x.expect("corpse must arc cleanly above ground and touch down");
        let slide_dist = final_com.x - touch_x;

        assert!(
            peak_y > 3.5,
            "Corpse Explosion must launch corpse into a clear ballistic arc (peak_y={peak_y:.2})"
        );
        assert!(
            total_dist >= 18.0 && total_dist <= 40.0,
            "Corpse Explosion must carry corpse far outward (~18..32 HD), got {total_dist:.2} HD"
        );
        assert!(
            slide_dist >= 3.0,
            "Corpse must visibly bounce/slide >= 3 HD across the floor after touchdown, got {slide_dist:.2} HD"
        );
        assert!(final_r.is_sleeping(), "corpse must settle cleanly to sleep");
        assert!(
            final_r.world_spine_verticality() <= 0.25,
            "resting corpse must lie flat on the floor (verticality={:.3})",
            final_r.world_spine_verticality()
        );
        assert_eq!(settled_reports.len(), 1, "must emit exactly one settled resting-spot report");
        let (cid, ax, ay) = settled_reports[0];
        assert_eq!(cid, 401);
        assert!((ax - (final_com.x + 200.0) * 0.5).abs() < 0.5);
        assert!((ay - (final_com.z + 300.0) * 0.5).abs() < 0.5);
    }

    #[test]
    fn tornado_and_hurricane_release_preserves_tangent_spirals_out_slides_and_reports() {
        let (skel, rest_pose) = make_articulated_rogue_skeleton();
        let terrain = FlatTerrain { floor_y: 0.0 };
        let dt = 1.0 / 60.0;
        let mut world = PhysicsWorld::default();

        // Spawn 4 corpses around a Hurricane (250) and 2 corpses near a Tornado (245).
        let hurr_center = [40.0f32, 0.0, 40.0];
        for i in 0..4u64 {
            let ang = (i as f32) * std::f32::consts::FRAC_PI_2;
            let p = [hurr_center[0] + ang.cos() * 7.0, 0.0, hurr_center[2] + ang.sin() * 7.0];
            let _ = world.sample_corpse_ragdoll(600 + i, &skel, &rest_pose, &translated_world(p), p, 0.0, true);
        }
        let torn_center = [120.0f32, 0.0, 40.0];
        for i in 0..2u64 {
            let p = [torn_center[0] + (i as f32) * 1.5, 0.0, torn_center[2] + 1.2];
            let _ = world.sample_corpse_ragdoll(700 + i, &skel, &rest_pose, &translated_world(p), p, 0.0, true);
        }

        // Spin Hurricane and moving Tornado for 1.0 s so corpses reach steady orbital speed.
        let mut last_tx = torn_center[0];
        for step in 0..60 {
            let tx = torn_center[0] + (step as f32) * dt * 12.0;
            last_tx = tx;
            world.sync_active_sustained_vortices(&[(10, 250, hurr_center)]);
            world.sync_active_missile_vortices_with_caster(&[(901, 10, 245, [tx, 0.0, torn_center[2]])], dt);
            world.step(dt, &terrain);
        }

        // Snapshot pre-release orbital velocities & radial distances for all 6 corpses.
        let mut pre_release: HashMap<u64, (Vec3, Vec3)> = HashMap::new();
        for id in [600u64, 601, 602, 603, 700, 701] {
            let r = world.ragdoll(id).unwrap();
            assert!(r.grab_owner().is_some(), "corpse {id} must be actively grabbed");
            pre_release.insert(id, (r.center_of_mass(), r.velocity()));
        }

        // Release via S2C 0x04 GrabRelease on Hurricane corpses and vortex expiry on Tornado corpses!
        for id in [600u64, 601, 602, 603] {
            assert!(world.release_corpse_grab(id));
        }
        world.sync_active_sustained_vortices(&[]);
        world.sync_active_missile_vortices_with_caster(&[], dt);
        world.step(dt, &terrain);

        // Immediately after release: tangential velocity is preserved AND outward radial fan is added!
        for id in [600u64, 601, 602, 603] {
            let r = world.ragdoll(id).unwrap();
            let (pre_com, pre_vel) = pre_release[&id];
            let pre_h = Vec3::new(pre_vel.x, 0.0, pre_vel.z);
            let post_h = Vec3::new(r.velocity().x, 0.0, r.velocity().z);
            assert!(
                post_h.length() > 8.0,
                "Hurricane release must preserve tangential speed for corpse {id} (got {:.2})",
                post_h.length()
            );
            assert!(
                post_h.normalize().dot(pre_h.normalize()) > 0.6,
                "Hurricane release must preserve tangential orbital direction for corpse {id}"
            );
            let radial = Vec3::new(pre_com.x - hurr_center[0], 0.0, pre_com.z - hurr_center[2]).normalize();
            assert!(
                post_h.dot(radial) > 1.5,
                "Hurricane release must impart outward radial fan for spiral scatter (corpse {id}, v_rad={:.2})",
                post_h.dot(radial)
            );
        }

        // Step until all 6 corpses arc down, slide along ground, flatten, and report resting spots.
        let mut touchdown_xz: HashMap<u64, [f32; 2]> = HashMap::new();
        let mut reports = Vec::new();
        for _ in 0..300 {
            world.step(dt, &terrain);
            for id in [600u64, 601, 602, 603, 700, 701] {
                let r = world.ragdoll(id).unwrap();
                if !touchdown_xz.contains_key(&id) && r.min_body_clearance(&terrain) <= 0.15 {
                    let c = r.center_of_mass();
                    touchdown_xz.insert(id, [c.x, c.z]);
                }
            }
            reports.extend(world.drain_settled_corpses());
        }

        let mut reported_ids: HashSet<u32> = HashSet::new();
        for (cid, _, _) in &reports {
            reported_ids.insert(*cid);
        }
        for id in [600u64, 601, 602, 603, 700, 701] {
            let r = world.ragdoll(id).unwrap();
            assert!(r.is_sleeping(), "corpse {id} must settle cleanly to sleep");
            assert!(!world.is_corpse_airborne(id));
            assert!(
                r.world_spine_verticality() <= 0.25,
                "corpse {id} must settle flat on floor (verticality={:.3})",
                r.world_spine_verticality()
            );
            let td = touchdown_xz.get(&id).expect("corpse must touch down");
            let end = r.center_of_mass();
            let slide = (end.x - td[0]).hypot(end.z - td[1]);
            assert!(
                slide >= 2.0,
                "vortex-released corpse {id} must visibly slide along floor after touchdown (slide={slide:.2})"
            );
            assert!(
                reported_ids.contains(&(id as u32)),
                "vortex-released corpse {id} must emit settled resting-spot report"
            );
            // Verify Hurricane corpses fanned outward well beyond their orbit radius.
            if id < 700 {
                let dist_from_center = (end.x - hurr_center[0]).hypot(end.z - hurr_center[2]);
                assert!(
                    dist_from_center > 11.0,
                    "Hurricane spiral scatter must carry corpse {id} outward (r={dist_from_center:.2})"
                );
            } else {
                let dist_from_stop = (end.x - last_tx).hypot(end.z - torn_center[2]);
                assert!(
                    dist_from_stop > 4.0,
                    "Tornado spiral scatter must carry corpse {id} outward from stop point (d={dist_from_stop:.2})"
                );
            }
        }
    }

    #[test]
    fn upside_down_corpse_flattens_horizontally_on_ground_before_sleeping() {
        let (skel, rest_pose) = make_articulated_rogue_skeleton();
        let terrain = FlatTerrain { floor_y: 0.0 };
        let dt = 1.0 / 60.0;
        let cfg = PhysicsConfig::default();

        let anchor = [15.0, 0.0, 15.0];
        let mut ragdoll = SkeletonRagdoll::from_death_pose(
            &skel,
            &rest_pose.world,
            &translated_world(anchor),
            Vec3::X,
            0.0,
            0.0,
            0.0,
            0.0,
        );
        // Flip the corpse completely upside-down (head pointing straight down, legs sticking
        // straight up into the sky) with zero angular velocity right above the ground!
        ragdoll.rot = Quat::from_rotation_x(std::f32::consts::PI);
        ragdoll.vel = Vec3::ZERO;
        ragdoll.ang_vel = Vec3::ZERO;
        ragdoll.update_fk();
        assert!(
            ragdoll.world_spine_verticality() > 0.95,
            "test setup must start strictly upside-down"
        );

        for _ in 0..240 {
            ragdoll.step(dt, &terrain, &[], None, &cfg);
            if ragdoll.is_sleeping() {
                assert!(
                    ragdoll.world_spine_verticality() <= 0.25,
                    "ragdoll must NEVER sleep vertically/upside-down (verticality={:.3})",
                    ragdoll.world_spine_verticality()
                );
            }
        }
        assert!(ragdoll.is_sleeping(), "upside-down corpse must tumble flat and settle to sleep");
        assert!(
            ragdoll.world_spine_verticality() <= 0.25,
            "final resting corpse must lie flat horizontally (verticality={:.3})",
            ragdoll.world_spine_verticality()
        );
    }

    #[test]
    fn second_tornado_and_second_corpse_explosion_operate_from_new_resting_spot_without_snapback() {
        let (skel, rest_pose) = make_articulated_rogue_skeleton();
        let terrain = FlatTerrain { floor_y: 0.0 };
        let dt = 1.0 / 60.0;
        let mut world = PhysicsWorld::default();

        let spawn = [10.0f32, 0.0, 10.0];
        let _ = world.sample_corpse_ragdoll(801, &skel, &rest_pose, &translated_world(spawn), spawn, 0.0, true);

        // 1. First Tornado carries corpse 801 far east (+X) from x=10 -> x~45 and releases it!
        for step in 0..120 {
            let tx = 10.0 + (step as f32) * dt * 18.0;
            world.sync_active_missile_vortices_with_caster(&[(1001, 1, 245, [tx, 0.0, 10.0])], dt);
            world.step(dt, &terrain);
        }
        world.sync_active_missile_vortices_with_caster(&[], dt);
        for _ in 0..240 {
            world.step(dt, &terrain);
        }
        let _ = world.drain_settled_corpses();
        let rest1 = world.ragdoll(801).unwrap().center_of_mass();
        assert!(rest1.x > 40.0, "1st Tornado should carry corpse far east (x={:.2})", rest1.x);
        assert!(world.ragdoll(801).unwrap().is_sleeping());

        // Simulate server 0x69 + CorpseLand updating corpse 801's authoritative position to rest1.
        assert!(world.apply_server_corpse_landing(801, rest1.x, rest1.z));
        let rest1_arr = [rest1.x, 0.0, rest1.z];
        let _ = world.sample_corpse_ragdoll(801, &skel, &rest_pose, &translated_world(rest1_arr), rest1_arr, 0.0, true);
        for _ in 0..40 {
            world.step(dt, &terrain);
        }

        // 2. Second Tornado sweeps from rest1 even further east (+X by another ~40 HD -> x > 80)!
        //    Original spawn was x=10 (dist > 70 > 64), so if server_anchor had stayed stale at 10,
        //    max_corpse_drift_hd would snap it backward!
        for step in 0..120 {
            let tx = rest1.x + (step as f32) * dt * 18.0;
            world.sync_active_missile_vortices_with_caster(&[(1002, 1, 245, [tx, 0.0, rest1.z])], dt);
            world.step(dt, &terrain);
        }
        world.sync_active_missile_vortices_with_caster(&[], dt);
        for _ in 0..240 {
            world.step(dt, &terrain);
        }
        let rest2 = world.ragdoll(801).unwrap().center_of_mass();
        assert!(
            rest2.x > rest1.x + 25.0,
            "2nd Tornado must carry corpse further east with ZERO snap-back to spawn x=10 (rest1={:.2}, rest2={:.2})",
            rest1.x,
            rest2.x
        );
        assert!(world.ragdoll(801).unwrap().is_sleeping());

        // 3. Chain Corpse Explosion right west of rest2 blasts corpse even further east!
        let _ = world.drain_settled_corpses();
        world.emit_skill_cast_with_delay(
            74,
            [rest2.x - 6.0, 0.0, rest2.z],
            [rest2.x - 4.0, 0.0, rest2.z],
            Some(2),
            Some(0.0),
        );
        for _ in 0..260 {
            world.step(dt, &terrain);
        }
        let rest3 = world.ragdoll(801).unwrap().center_of_mass();
        let ce_reports = world.drain_settled_corpses();
        assert!(
            rest3.x > rest2.x + 18.0,
            "2nd Corpse Explosion at rest2 must launch corpse cleanly outward (rest2={:.2}, rest3={:.2})",
            rest2.x,
            rest3.x
        );
        assert_eq!(ce_reports.len(), 1, "Chain CE resting spot must emit C2S 0x04 report");
    }

    #[test]
    fn prone_corpse_flipped_upside_down_around_spine_rights_flat_before_sleeping() {
        let (skel, rest_pose) = make_articulated_rogue_skeleton();
        let terrain = FlatTerrain { floor_y: 0.0 };
        let dt = 1.0 / 60.0;
        let cfg = PhysicsConfig::default();

        // Lay the skeleton prone horizontally along +Z (matching an already-dead `DD` corpse pose
        // whose longest spine axis is horizontal and whose `Vec3::Y` is the flat back-up normal).
        let prone_rot = Mat4::from_translation(Vec3::new(0.0, 0.35, 0.0))
            * Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2);
        let prone_world: Vec<Matrix> = rest_pose
            .world
            .iter()
            .map(|m| {
                let prod = prone_rot * mat4_from_row(m);
                row_from_mat4(prod)
            })
            .collect();

        let anchor = [20.0, 0.0, 20.0];
        let mut ragdoll = SkeletonRagdoll::from_death_pose(
            &skel,
            &prone_world,
            &translated_world(anchor),
            Vec3::X,
            0.0,
            0.0,
            0.0,
            0.0,
        );
        assert!(
            ragdoll.started_prone,
            "horizontal DD corpse pose must be classified as started_prone (local_spine.y={:.3})",
            ragdoll.local_spine_axis.y
        );

        // Flip the prone corpse 180 degrees around its horizontal spine axis so its spine stays
        // horizontal (`world_spine_verticality() ~ 0`) while its body/legs point straight up
        // (`world_up_y() ~ -1.0`).
        let spine = ragdoll.local_spine_axis;
        ragdoll.rot = Quat::from_axis_angle(spine, std::f32::consts::PI);
        ragdoll.vel = Vec3::ZERO;
        ragdoll.ang_vel = Vec3::ZERO;
        for b in &mut ragdoll.bones {
            if let Some(j) = &mut b.joint {
                j.flex_rot = Quat::from_rotation_x(0.45);
            }
        }
        ragdoll.update_fk();

        assert!(
            ragdoll.world_spine_verticality() < 0.05,
            "flipped prone corpse keeps horizontal spine (verticality={:.3})",
            ragdoll.world_spine_verticality()
        );
        assert!(
            ragdoll.world_up_y() < -0.95,
            "test setup must start strictly inverted around spine (world_up_y={:.3})",
            ragdoll.world_up_y()
        );

        for _ in 0..240 {
            ragdoll.step(dt, &terrain, &[], None, &cfg);
            if ragdoll.is_sleeping() {
                assert!(
                    ragdoll.world_up_y() >= 0.85,
                    "prone ragdoll must NEVER sleep inverted (world_up_y={:.3})",
                    ragdoll.world_up_y()
                );
            }
        }

        assert!(
            ragdoll.is_sleeping(),
            "inverted prone corpse must roll over flat and settle to sleep (world_up_y={:.3})",
            ragdoll.world_up_y()
        );
        assert!(
            ragdoll.world_up_y() >= 0.85,
            "settled prone corpse must rest right-side-up on its flat pose (world_up_y={:.3})",
            ragdoll.world_up_y()
        );
        for b in &ragdoll.bones {
            if let Some(j) = &b.joint {
                let (_, angle) = quat_axis_angle(j.flex_rot);
                assert!(
                    angle < 0.15,
                    "grounded limb flex must relax toward flat rest pose (angle={angle:.3} rad)"
                );
            }
        }
    }

    #[test]
    fn tight_tornado_pack_fans_out_across_quadrants_in_spiral_on_release() {
        let (skel, rest_pose) = make_articulated_rogue_skeleton();
        let terrain = FlatTerrain { floor_y: 0.0 };
        let dt = 1.0 / 60.0;
        let mut world = PhysicsWorld::default();

        // Spawn 6 corpses tightly around the Tornado center so they bunch inside the narrow funnel
        // (`d_xz < 3.0`) before release.
        let center = [60.0f32, 0.0, 60.0];
        let offsets = [
            [0.2, 0.1],
            [0.5, 0.3],
            [0.9, 0.2],
            [1.3, 0.6],
            [1.7, 0.9],
            [2.1, 1.1],
        ];
        for (i, [dx, dz]) in offsets.iter().enumerate() {
            let p = [center[0] + dx, 0.0, center[2] + dz];
            let _ = world.sample_corpse_ragdoll(
                900 + i as u64,
                &skel,
                &rest_pose,
                &translated_world(p),
                p,
                0.0,
                true,
            );
        }

        // Spin inside a stationary Tornado funnel for 0.6 s so all 6 are tightly captured.
        for _ in 0..36 {
            world.sync_active_missile_vortices_with_caster(&[(1201, 10, 245, center)], dt);
            world.step(dt, &terrain);
        }
        // Release the Tornado and let all 6 corpses spiral out and settle.
        world.sync_active_missile_vortices_with_caster(&[], dt);
        for _ in 0..240 {
            world.step(dt, &terrain);
        }

        let mut quadrants = [false; 4];
        for i in 0..6u64 {
            let r = world.ragdoll(900 + i).unwrap();
            assert!(r.is_sleeping(), "corpse {} must settle cleanly to sleep", 900 + i);
            let c = r.center_of_mass();
            let dx = c.x - center[0];
            let dz = c.z - center[2];
            let dist = dx.hypot(dz);
            assert!(
                dist > 5.0,
                "tight Tornado release must fling corpse {} outward in spiral (dist={dist:.2})",
                900 + i
            );
            let q = match (dx >= 0.0, dz >= 0.0) {
                (true, true) => 0,
                (false, true) => 1,
                (false, false) => 2,
                (true, false) => 3,
            };
            quadrants[q] = true;
        }
        let spread_quadrants = quadrants.iter().filter(|&&hit| hit).count();
        assert!(
            spread_quadrants >= 3,
            "tight Tornado pack must fan out across >= 3 quadrants instead of clumping (quadrants={quadrants:?})"
        );
    }
}
