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
    pose: Mutex<OverlayPose>,
    /// A held shrine overlay keeps the identity owner rotation ([`hold_fixed`]).
    fixed: bool,
    /// aura-turn 1212: the owner and states.txt `aura` state of a linked hold (`map_particles::aura_turn`).
    aura: Option<crate::map_particles::aura_turn::AuraTag>,
}

impl EffectMotion for FollowOverlay {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let pose = *self.pose.lock().unwrap_or_else(|e| e.into_inner());
        (std::array::from_fn(|i| pose.at[i] - self.origin[i]), pose.forward)
    }

    fn speed_at(&self, _t: f32) -> f32 { 0. }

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
        && crate::world_frame::unit_overlay::HOLDS.iter().any(|asset| asset.id == row)
}

#[derive(Default)]
pub(super) struct OverlayEffects(BTreeMap<u64, Arc<FollowOverlay>>);

impl OverlayEffects {
    pub(super) fn frame(
        &mut self, scene: &mut Scene, local: Option<LocalHero>, sampled_local: Option<u32>,
        players: &[OtherPlayer], units: &WorldUnits, unit_now_s: f64,
        floor: &dyn Fn(f32, f32) -> Option<f32>, update: Option<&mut OverlayUpdate<'_>>,
    ) {
        self.0.retain(|&serial, _| live(&scene.p_streamer, serial));
        let Some(update) = update else {
            for fx in &mut scene.p_streamer.casts {
                if self.0.contains_key(&fx.serial()) { fx.hard_kill(); }
            }
            self.0.clear();
            return;
        };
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
        update(&mut Host { own: self, streamer: &mut scene.p_streamer, local, players, others: scene.others.as_ref(), units, unit_now_s, floor });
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
        self.own.0.contains_key(&serial) && live(self.streamer, serial)
    }

    fn start_overlay(&mut self, row: u16, pose: OverlayPose) -> Option<u64> {
        self.start_aura_overlay(row, pose, None)
    }

    fn start_aura_overlay(&mut self, row: u16, pose: OverlayPose, aura: Option<(StagedOverlayOwner, u8)>) -> Option<u64> {
        let aura = aura.map(|(owner, state)| (turn_unit(owner), state));
        let follow = Arc::new(FollowOverlay { origin: pose.at, pose: Mutex::new(pose), fixed: hold_fixed(row), aura });
        let effect = match CastFx::overlay_effects(&self.streamer.catalogue, row, pose.at, follow.clone(), pose.unit) {
            Ok(effect) => effect,
            Err(e) => {
                // A refused 0x11 start names its reason.
                static LINES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                if LINES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 8 {
                    eprintln!("world unit_overlay: row {row} start refused: {e}");
                }
                return None;
            }
        };
        let serial = effect.serial();
        self.own.0.insert(serial, follow);
        self.streamer.casts.push(effect);
        Some(serial)
    }

    fn follow_overlay(&mut self, serial: u64, pose: OverlayPose) {
        if let Some(follow) = self.own.0.get(&serial) {
            *follow.pose.lock().unwrap_or_else(|e| e.into_inner()) = pose;
        }
    }

    fn cut_overlay(&mut self, serial: u64) {
        if self.own.0.remove(&serial).is_some()
            && let Some(fx) = self.streamer.casts.iter_mut().find(|fx| fx.serial() == serial)
        {
            fx.hard_kill();
        }
    }
}
