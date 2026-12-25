//! Draw only server-confirmed Meditation on the local hero and current hireling.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::itemstate::OwnerPose;
use crate::map_particles::ParticleStreamer;
use crate::map_particles::cast::CastFx;
use crate::map_particles::castapi::EffectMotion;
use crate::world_frame::server_key;

type Owner = (u8, u32, u32);
type Pose = ([f32; 3], [f32; 3]);

static CONFIRMED: Mutex<Vec<(Owner, u64)>> = Mutex::new(Vec::new());

/// Complete latest snapshot from the connected presenter, with only its current hero and hireling.
pub fn set_confirmed(owners: impl IntoIterator<Item = (Owner, u64)>) {
    *CONFIRMED.lock().unwrap_or_else(|e| e.into_inner()) = owners.into_iter().collect();
}

/// The states.txt Meditation row (the aura turn's priority, `super::confirmed_auras`).
pub(super) const STATE: u16 = 48;

/// The owners holding confirmed Meditation (the aura turn, `super::confirmed_auras`).
pub(super) fn confirmed_owners() -> Vec<Owner> {
    CONFIRMED.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(owner, _)| *owner).collect()
}

struct Follow {
    anchor: [f32; 3],
    pose: Mutex<Pose>,
}

impl EffectMotion for Follow {
    fn path(&self, _time: f32) -> Pose {
        let (at, direction) = *self.pose.lock().unwrap_or_else(|e| e.into_inner());
        (std::array::from_fn(|axis| at[axis] - self.anchor[axis]), direction)
    }

    fn speed_at(&self, _time: f32) -> f32 {
        0.0
    }
}

struct Effect {
    activation: u64,
    serial: u64,
    follow: Arc<Follow>,
}

#[derive(Default)]
pub(super) struct MeditationDraw {
    running: BTreeMap<Owner, Effect>,
    reported_error: bool,
}

impl MeditationDraw {
    /// Once the same frame has staged both the player and monster poses.
    pub(super) fn frame(&mut self, streamer: &mut ParticleStreamer, root: &Path, players: &[OwnerPose]) {
        let confirmed = CONFIRMED.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let roster = |(kind, id, generation)| match kind {
            0 => players.iter().find(|p| p.id == id).map(|p| (p.at, [p.yaw.sin(), 0.0, p.yaw.cos()])),
            1 => {
                let key = server_key(generation, id)?;
                crate::map_external_units::with_external_units(|store| {
                    let unit = store.get(key)?;
                    let facing = unit.facing?;
                    Some((unit.pos, [facing.cos(), 0.0, facing.sin()]))
                })
            }
            _ => None,
        };
        let target: BTreeMap<Owner, (u64, Pose)> = confirmed.into_iter()
            .filter_map(|(owner, activation)| roster(owner).map(|pose| (owner, (activation, pose))))
            .collect();

        self.running.retain(|owner, effect| {
            let Some(fx) = streamer.casts.iter_mut().find(|fx| fx.serial() == effect.serial && !fx.report.finished) else { return false };
            if let Some(&(_, pose)) = target.get(owner).filter(|(activation, _)| *activation == effect.activation) {
                *effect.follow.pose.lock().unwrap_or_else(|e| e.into_inner()) = pose;
                fx.report.hidden = !super::confirmed_auras::shown(*owner, STATE);
                true
            } else {
                fx.hard_kill();
                false
            }
        });

        if target.is_empty() || !crate::map_particles::cast::plan_ready(120) {
            return;
        }
        for (owner, (activation, pose)) in target {
            let std::collections::btree_map::Entry::Vacant(slot) = self.running.entry(owner) else { continue };
            let follow = Arc::new(Follow { anchor: pose.0, pose: Mutex::new(pose) });
            match CastFx::confirmed_meditation(root, &streamer.catalogue, pose.0, follow.clone()) {
                Ok(mut fx) => {
                    fx.report.hidden = !super::confirmed_auras::shown(owner, STATE);
                    slot.insert(Effect { activation, serial: fx.serial(), follow });
                    streamer.casts.push(fx);
                }
                Err(e) if !self.reported_error => {
                    self.reported_error = true;
                    eprintln!("world confirmed Meditation overlay withheld ({e})");
                }
                Err(_) => {}
            }
        }
    }
}
