//! The four bone-attached persistent body flames declared in
//! `data/hd/character/enemy/firegolem.json` (`vfx_head` -> `head`, `vfx_shoulder_R` -> `R_UpperArm`,
//! `vfx_shoulder_l` -> `L_UpperArm`, `vfx_back` -> `neck`, all `hardKillOnDestroy: true`).
//! Runs for both standalone and connected `firegolem` actors while live; dropping `Set` on death or
//! despawn ends all four effects cleanly via `EffectMotion::end_s() == Some(0.)`.
use crate::map_actor::ActorSet;
use crate::map_cows::{ItemVfx, item_vfx, rotation_of};
use crate::map_particles::cast::{CastFx, MissilePlan, Read};
use crate::map_particles::castapi::{EffectMotion, EffectUnit, diabclip::clip_plan};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, Weak};

const ENTITY: &str = "data/hd/character/enemy/firegolem.json";
pub(super) const KEY_BASE: u32 = 0x1160_b580;
pub(super) const KEY_COUNT: u32 = 4;
type Matrix = [f32; 16];

static SOURCES: LazyLock<Mutex<Arc<[ItemVfx]>>> = LazyLock::new(|| Mutex::new(Arc::from([])));
static PENDING: Mutex<Vec<(Weak<Set>, usize)>> = Mutex::new(Vec::new());

fn source(bytes: &[u8]) -> Result<Vec<ItemVfx>, String> {
    let effects: Vec<ItemVfx> = item_vfx(bytes)?
        .into_iter()
        .filter(|fx| !fx.target_bone.is_empty() && !fx.program.is_empty())
        .collect();
    if effects.is_empty() {
        return Err(format!("{ENTITY}: no bone-attached VfxDefinitionComponent entries"));
    }
    Ok(effects)
}

pub(super) fn plans(read: Read) -> Vec<(u32, Result<MissilePlan, String>)> {
    let loaded = read(ENTITY).and_then(|bytes| source(&bytes));
    let mut table = SOURCES.lock().unwrap_or_else(|e| e.into_inner());
    match loaded {
        Err(e) => {
            *table = Arc::from([]);
            vec![(KEY_BASE, Err(e))]
        }
        Ok(effects) => {
            let shared: Arc<[ItemVfx]> = Arc::from(effects);
            *table = shared.clone();
            shared
                .iter()
                .enumerate()
                .take(KEY_COUNT as usize)
                .map(|(i, fx)| {
                    let key = KEY_BASE + i as u32;
                    let mut plan = clip_plan(
                        key,
                        &format!("firegolem-{}", fx.entity),
                        &fx.program,
                        0.,
                    );
                    plan.entity = ENTITY.into();
                    (key, Ok(plan))
                })
                .collect()
        }
    }
}

pub(in crate::map_cows) struct Set {
    effects: Arc<[ItemVfx]>,
    bones: Vec<usize>,
    worlds: Mutex<Vec<Matrix>>,
}

impl Set {
    fn compute_worlds(
        effects: &[ItemVfx],
        bones: &[usize],
        pose: &[Matrix],
        unit: &Matrix,
    ) -> Option<Vec<Matrix>> {
        effects
            .iter()
            .zip(bones.iter().copied())
            .map(|(fx, bone)| {
                Some(d2r_animation::multiply(
                    &fx.local,
                    &d2r_animation::multiply(pose.get(bone)?, unit),
                ))
            })
            .collect()
    }

    fn bind(
        effects: Arc<[ItemVfx]>,
        set: &ActorSet,
        pose: &[Matrix],
        unit: &Matrix,
    ) -> Option<Arc<Self>> {
        let mut kept_fx = Vec::with_capacity(effects.len());
        let mut bones = Vec::with_capacity(effects.len());
        for fx in effects.iter() {
            if let Some(bone) = set.bone_index(&fx.target_bone) {
                kept_fx.push(fx.clone());
                bones.push(bone);
            }
        }
        if kept_fx.is_empty() {
            return None;
        }
        let worlds = Self::compute_worlds(&kept_fx, &bones, pose, unit)?;
        Some(Arc::new(Self {
            effects: Arc::from(kept_fx),
            bones,
            worlds: Mutex::new(worlds),
        }))
    }
}

pub(in crate::map_cows) fn stage(
    owner: &mut Option<Arc<Set>>,
    live: bool,
    set: &ActorSet,
    pose: &[Matrix],
    unit: &Matrix,
) {
    if !live {
        *owner = None;
        return;
    }
    if let Some(bound) = owner {
        if let Some(worlds) = Set::compute_worlds(&bound.effects, &bound.bones, pose, unit) {
            *bound.worlds.lock().unwrap_or_else(|e| e.into_inner()) = worlds;
        }
        return;
    }
    let effects = SOURCES.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if effects.is_empty() {
        return;
    }
    let Some(bound) = Set::bind(effects, set, pose, unit) else {
        return;
    };
    let count = bound.effects.len();
    PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extend((0..count).map(|i| (Arc::downgrade(&bound), i)));
    *owner = Some(bound);
}

struct Follow {
    owner: Weak<Set>,
    slot: usize,
    initial: Matrix,
}

impl Follow {
    fn world(&self) -> Matrix {
        self.owner
            .upgrade()
            .and_then(|s| s.worlds.lock().unwrap_or_else(|e| e.into_inner()).get(self.slot).copied())
            .unwrap_or(self.initial)
    }
}

impl EffectMotion for Follow {
    fn path(&self, _: f32) -> ([f32; 3], [f32; 3]) {
        let w = self.world();
        let len = (w[8] * w[8] + w[9] * w[9] + w[10] * w[10])
            .sqrt()
            .max(f32::EPSILON);
        (
            std::array::from_fn(|i| w[12 + i] - self.initial[12 + i]),
            std::array::from_fn(|i| w[8 + i] / len),
        )
    }
    fn rotation_at(&self, _: f32) -> Option<[f32; 4]> {
        Some(rotation_of(&self.world()))
    }
    fn speed_at(&self, _: f32) -> f32 {
        0.
    }
    fn end_s(&self) -> Option<f32> {
        (self.owner.strong_count() == 0).then_some(0.)
    }
}

pub(super) fn frame(streamer: &mut crate::map_particles::ParticleStreamer, root: &Path) {
    let pending = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    for (owner, slot) in pending {
        let Some(bound) = owner.upgrade() else {
            continue;
        };
        let Some(fx) = bound.effects.get(slot) else {
            continue;
        };
        let Some(initial) = bound.worlds.lock().unwrap_or_else(|e| e.into_inner()).get(slot).copied() else {
            continue;
        };
        let unit = EffectUnit {
            missile: None,
            program: fx.program.clone(),
            anchor: [initial[12], initial[13], initial[14]],
            delay_s: 0.,
            life_s: f32::INFINITY,
            offset: [0.; 3],
            track: None,
            missile_frames: None,
            motion: Arc::new(Follow {
                owner: owner.clone(),
                slot,
                initial,
            }),
            running_for_life: true,
            hide_at_end: fx.hard_kill,
            // Only the head flame emits a point light so 4 flames do not stack 4 point lights on one unit.
            light: slot == 0,
            label: format!("firegolem-{}", fx.entity),
            host_ints: Vec::new(),
            policies: Vec::new(),
            seed: None,
            model_missile: false,
        };
        match CastFx::equipment_fx(root, &streamer.catalogue, unit) {
            Ok(running) => streamer.casts.push(running),
            Err(e) if e.to_string().contains("cast effects not loaded") => PENDING
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((owner, slot)),
            Err(e) => eprintln!("firegolem {}: {e}", fx.entity),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_firegolem_body_flames_have_four_bone_bound_programs() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        let prepared = plans(&read);
        assert_eq!(prepared.len(), 4);
        assert!(prepared.iter().all(|(_, p)| p.is_ok()));
        let defs = source(&read(ENTITY).unwrap()).unwrap();
        assert_eq!(defs.len(), 4);
        let bones: Vec<&str> = defs.iter().map(|d| d.target_bone.as_str()).collect();
        for expected in ["head", "R_UpperArm", "L_UpperArm", "neck"] {
            assert!(bones.contains(&expected), "missing firegolem flame bone {expected}: {bones:?}");
        }
        assert!(defs.iter().all(|d| d.hard_kill));
    }
}
