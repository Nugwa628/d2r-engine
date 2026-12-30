//! Original connected 0x11 particles attached to this frame's already sampled actors.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use super::Scene;
use crate::map_external_units::with_external_units;
use crate::map_particles::cast::CastFx;
use crate::map_particles::castapi::EffectMotion;
use crate::map_particles::ParticleStreamer;
use crate::world_frame::unit_overlay::{OverlayPose, StagedOverlays, StagedOverlayOwner, OverlayUpdate};
use crate::world_frame::{LocalHero, OtherPlayer, WorldUnits, server_key};
use crate::world_host::others::Others;

struct FollowOverlay {
    origin: [f32; 3],
    pose: Arc<Mutex<OverlayPose>>,
    /// A held shrine overlay keeps the identity owner rotation ([`hold_fixed`]).
    fixed: bool,
    /// The scale of the definition's entity.
    scale: f32,
    /// aura-turn 1212: the owner and states.txt `aura` state of a linked hold (`map_particles::aura_turn`).
    aura: Option<crate::map_particles::aura_turn::AuraTag>,
}

impl EffectMotion for FollowOverlay {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let pose = *self.pose.lock().unwrap_or_else(|e| e.into_inner());
        (std::array::from_fn(|i| pose.at[i] - self.origin[i]), pose.forward)
    }

    fn speed_at(&self, _t: f32) -> f32 { 0. }

    fn scale_at(&self, _t: f32) -> f32 { self.scale }

    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        self.fixed.then_some([0., 0., 0., 1.])
    }

    fn aura_turn(&self) -> Option<crate::map_particles::aura_turn::AuraTag> {
        self.aura
    }

    fn tick_cull_safe(&self) -> bool {
        true
    }
}

/// aura-turn 1212: the turn unit of a staged owner (unit type, server id).
fn turn_unit(owner: StagedOverlayOwner) -> crate::map_particles::aura_turn::Unit {
    match owner {
        StagedOverlayOwner::Local(id) | StagedOverlayOwner::Other { id, .. } => (0, id),
        StagedOverlayOwner::Monster { id, .. } => (1, id),
    }
}

/// Zip 17 user report: the shrine buff above the hero "is wiggling left and right" while walking:
/// a held shrine state overlay ([`crate::world_frame::unit_overlay::HOLDS`]) does not turn with its unit's
/// facing. Without a rotation the owner took the heading of the unit's facing, so every turn of a walked route turned
/// the overhead sheet. SOURCE (STATIC, HD placement, Orientation14 /
/// Facing21): the overlay entity's local transform is the height
/// translation with identity rotation and scale 1; a body-only 360 degree turn leaves the source effect orientation
/// unchanged. Human direction (same page, "Latest human visual correction"): the character buff sheet faces the
/// camera regardless of the character's looking or walking direction. The parent unit-root rotation itself stays
/// UNRESOLVED. Off: `D2R_SHRINE_HOLD_FIXED=0` (the hold turns with the unit, zip 17).
fn hold_fixed(row: u16) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SHRINE_HOLD_FIXED").map_or(true, |v| v.trim() != "0"))
        && crate::world_frame::unit_overlay::table_rows::is_held(row)
}

/// A started overlay: its owner's pose, shared by the programs of its definition.
struct Running {
    pose: Arc<Mutex<OverlayPose>>,
    layers: Vec<u64>,
    /// The unit a skill's cast overlay follows (`None`: the packet overlays, which their client owner moves).
    cast: Option<StagedOverlayOwner>,
    /// A cast overlay at a fixed place.
    placed: bool,
}

/// Frames a cast overlay waits for its caster's drawn pose.
const CAST_WAIT: u8 = 30;

#[derive(Default)]
pub(super) struct OverlayEffects {
    running: BTreeMap<u64, Running>,
    casts: Vec<(StagedOverlayOwner, u16, u8)>,
    /// One-shot overlays at a fixed place (a cast's target).
    placed: Vec<([f32; 3], u16)>,
}

impl OverlayEffects {
    pub(super) fn frame(
        &mut self, scene: &mut Scene, local: Option<LocalHero>, sampled_local: Option<u32>,
        players: &[OtherPlayer], units: &WorldUnits, unit_now_s: f64,
        floor: &dyn Fn(f32, f32) -> Option<f32>, update: Option<&mut OverlayUpdate<'_>>,
    ) {
        self.running.retain(|_, r| r.layers.iter().any(|&serial| live(&scene.p_streamer, serial)));
        if update.is_none() {
            for fx in &mut scene.p_streamer.casts {
                if self.running.values().any(|r| r.cast.is_none() && !r.placed && r.layers.contains(&fx.serial())) { fx.hard_kill(); }
            }
            self.running.retain(|_, r| r.cast.is_some() || r.placed);
            if self.running.is_empty() && self.casts.is_empty() && self.placed.is_empty() { return; }
        }
        let local = local.and_then(|hero| {
            if floor(hero.ground_hd[0], hero.ground_hd[1]).is_none() {
                local_trace("no floor under the hero");
                return None;
            }
            let pose = external_pose(crate::shapeshift::shape_key(hero.player))
                .or_else(|| scene.others.as_ref()?.unit_overlay_pose(hero.player, 0))
                .or_else(|| (sampled_local == Some(hero.player) || avatar_local(scene)).then(|| scene.unit_overlay_local_pose(hero.player)).flatten());
            local_trace(if pose.is_some() { "posed" } else if sampled_local != Some(hero.player) { "hero not sampled" } else { "no pose" });
            pose.map(|pose| (hero.player, pose))
        });
        let mut host = Host { own: self, streamer: &mut scene.p_streamer, local, players, others: scene.others.as_ref(), units, unit_now_s, floor };
        host.casts();
        if let Some(update) = update { update(&mut host); }
    }

    /// Play the one-shot overlay `row` of a cast on its caster from the next frame on.
    pub(super) fn cast(&mut self, owner: StagedOverlayOwner, row: u16) {
        self.casts.push((owner, row, CAST_WAIT));
    }

    /// Play the one-shot overlay `row` at `at` from the next frame on.
    pub(super) fn cast_at(&mut self, at: [f32; 3], row: u16) {
        self.placed.push((at, row));
    }
}

/// The local hero drawn as the resident Avatars avatar (the Sorceress rig) is
/// not "sampled" (`cast::hero_sample` leaves it out), so its 0x11 overlays (the shrine state holds) found
/// no pose. The avatar is the local hero's drawn body: its pose is [`Scene::unit_overlay_local_pose`]'s first source.
/// `D2R_OVERLAY_AVATAR_POSE=0` off.
fn avatar_local(scene: &Scene) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_OVERLAY_AVATAR_POSE").map_or(true, |v| v.trim() != "0")) && scene.player_actor.is_some()
}

/// The local hero's 0x11 pose state, a line when it changes (at most 32).
fn local_trace(what: &'static str) {
    static LAST: Mutex<(u32, &str)> = Mutex::new((0, ""));
    let Ok(mut last) = LAST.lock() else { return };
    if last.1 == what { return }
    last.1 = what;
    last.0 += 1;
    if last.0 <= 32 {
        eprintln!("world unit_overlay: local hero {what}");
    }
}

fn live(streamer: &ParticleStreamer, serial: u64) -> bool {
    streamer.casts.iter().any(|fx| fx.serial() == serial && !fx.report.finished)
}

fn external_pose(key: u64) -> Option<OverlayPose> {
    with_external_units(|units| {
        let unit = units.get(key)?;
        OverlayPose::new(unit.pos, unit.facing?, true)
    })
}

struct Host<'a> {
    own: &'a mut OverlayEffects,
    streamer: &'a mut ParticleStreamer,
    local: Option<(u32, OverlayPose)>,
    players: &'a [OtherPlayer],
    others: Option<&'a Others>,
    units: &'a WorldUnits,
    unit_now_s: f64,
    floor: &'a dyn Fn(f32, f32) -> Option<f32>,
}

impl Host<'_> {
    fn casts(&mut self) {
        for (at, row) in std::mem::take(&mut self.own.placed) {
            let Some(pose) = OverlayPose::new(at, 0., true) else { continue };
            // A `cast` tag without an owner to follow: it must survive frames without a 0x11 update.
            if let Some(running) = self.start_overlay(row, pose).and_then(|serial| self.own.running.get_mut(&serial)) {
                running.placed = true;
            }
        }
        let owned: Vec<_> = self.own.running.iter().filter_map(|(&serial, r)| Some((serial, r.cast?))).collect();
        for (serial, owner) in owned {
            if let Some(pose) = self.overlay_pose(owner) { self.follow_overlay(serial, pose); }
        }
        for (owner, row, wait) in std::mem::take(&mut self.own.casts) {
            let Some(pose) = self.overlay_pose(owner) else {
                if wait > 0 { self.own.casts.push((owner, row, wait - 1)); }
                continue;
            };
            if let Some(running) = self.start_overlay(row, pose).and_then(|serial| self.own.running.get_mut(&serial)) {
                running.cast = Some(owner);
            }
        }
    }
}

impl StagedOverlays for Host<'_> {
    fn overlay_pose(&self, owner: StagedOverlayOwner) -> Option<OverlayPose> {
        // The owner's overlay height column (players Height2, monsters their monstats2 OverlayHeight).
        use crate::classfx::barbarian_warcries::{OverlayHeight, shared_heights};
        let with = |pose: Option<OverlayPose>, unit: OverlayHeight| pose.map(|pose| OverlayPose { unit: unit, ..pose });
        let pose = match owner {
            StagedOverlayOwner::Local(id) => with(self.local.filter(|(player, _)| id == *player).map(|(_, pose)| pose), OverlayHeight::Player),
            StagedOverlayOwner::Other { id, generation } => {
                self.players.iter().find(|p| p.id == id && p.generation == generation && generation != 0)?;
                with(external_pose(crate::shapeshift::shape_key(id))
                    .or_else(|| self.others?.unit_overlay_pose(id, generation)), OverlayHeight::Player)
            }
            StagedOverlayOwner::Monster { id, spawn } => {
                let key = server_key(spawn, id)?;
                // No overlay on a monster hidden by the invis state (`D2R_UNIT_INVIS_BODY`).
                if crate::map_external_units::hidden_key(key) { return None }
                let class = with_external_units(|units| units.get(key).map(|unit| unit.monstats.clone()));
                let unit = shared_heights().zip(class).map_or(OverlayHeight::Other, |(h, class)| h.unit(1, Some(&class)));
                let pose = external_pose(key)
                    .or_else(|| self.others?.unit_overlay_pose(crate::world_frame::unit_overlay::DECOY_OTHER_ID_BIT | id, spawn))
                    .or_else(|| self.units.pose_any(key, self.unit_now_s, self.floor));
                with(pose, unit)
            }
        };
        pose
    }

    fn overlay_ready(&self, row: u16) -> bool { CastFx::unit_overlay_ready(&self.streamer.catalogue, row) }

    fn overlay_playing(&self, serial: u64) -> bool {
        self.own.running.get(&serial).is_some_and(|r| r.layers.iter().any(|&layer| live(self.streamer, layer)))
    }

    fn start_overlay(&mut self, row: u16, pose: OverlayPose) -> Option<u64> {
        self.start_aura_overlay(row, pose, None)
    }

    fn start_aura_overlay(&mut self, row: u16, pose: OverlayPose, aura: Option<(StagedOverlayOwner, u16)>) -> Option<u64> {
        let aura = aura.map(|(owner, state)| (turn_unit(owner), state));
        let shared = Arc::new(Mutex::new(pose));
        let motion = |scale| -> Arc<dyn EffectMotion> { Arc::new(FollowOverlay { origin: pose.at, pose: shared.clone(), fixed: hold_fixed(row), scale, aura }) };
        let effects = match CastFx::overlay_layers(&self.streamer.catalogue, row, pose.at, &motion, pose.unit) {
            Ok(effects) => effects,
            Err(e) => {
                // A refused 0x11 start names its reason.
                static LINES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                if LINES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 8 {
                    eprintln!("world unit_overlay: row {row} start refused: {e}");
                }
                return None;
            }
        };
        let layers: Vec<u64> = effects.iter().map(CastFx::serial).collect();
        let serial = *layers.first()?;
        self.own.running.insert(serial, Running { pose: shared, layers, cast: None, placed: false });
        self.streamer.casts.extend(effects);
        Some(serial)
    }

    fn follow_overlay(&mut self, serial: u64, pose: OverlayPose) {
        if let Some(running) = self.own.running.get(&serial) {
            *running.pose.lock().unwrap_or_else(|e| e.into_inner()) = pose;
        }
    }

    fn cut_overlay(&mut self, serial: u64) {
        let Some(running) = self.own.running.remove(&serial) else { return };
        for fx in self.streamer.casts.iter_mut().filter(|fx| running.layers.contains(&fx.serial())) {
            fx.hard_kill();
        }
    }
}
