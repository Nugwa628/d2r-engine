//! Follow the struck monster with the installed Smite or Conversion state overlay.
use super::*;
use crate::map_particles::{
    ParticleStreamer,
    cast::{CastFx, MissilePlan},
    castapi::{
        EffectMotion, EffectUnit, castoverlay::overlay_program, diabclip::clip_plan,
    },
};
use std::{
    path::Path,
    sync::{Arc, Weak},
};

#[derive(Clone)]
struct Visual {
    program: String,
    offset: [f32; 3],
    hard_kill: bool,
}
static VISUAL: Mutex<BTreeMap<u32, Visual>> = Mutex::new(BTreeMap::new());
pub(crate) const PACK_KEY: u32 = 0x1262_0000 + 97;
pub(crate) const CONVERSION_KEY: u32 = 0x1262_0000 + 116;

pub(crate) fn plan(
    read: Read,
    states: &[Row],
    overlays: &[Row],
    install: bool,
) -> Result<MissilePlan, String> {
    state_plan(read, states, overlays, install, PACK_KEY, "stunned", "Smite stunned target")
}

pub(crate) fn conversion_plan(read: Read, states: &[Row], overlays: &[Row], install: bool) -> Result<MissilePlan, String> {
    state_plan(read, states, overlays, install, CONVERSION_KEY, "conversion", "Conversion target")
}

fn state_plan(read: Read, states: &[Row], overlays: &[Row], install: bool, key: u32, state: &str, label: &str) -> Result<MissilePlan, String> {
    if install {
        // The classic overlay.txt height term of the struck monster (`barbarian_warcries`).
        crate::classfx::barbarian_warcries::install_shared_heights(read);
    }
    let visual = (|| {
        let name = states
            .iter()
            .find(|r| r.get("state").is_some_and(|v| v == state))
            .and_then(|r| r.get("overlay1"))
            .ok_or_else(|| format!("missing {state} overlay"))?;
        let folder = overlays
            .iter()
            .find(|r| r.get("overlay") == Some(name))
            .and_then(|r| r.get("Character"))
            .ok_or_else(|| format!("missing overlay definition for {name}"))?;
        let path = format!("data/hd/overlays/{folder}/{name}.json").to_lowercase();
        let def = serde_json::from_slice(&read(&path)?).map_err(|e| format!("{path}: {e}"))?;
        let (program, offset, hard_kill) = overlay_program(&def, &path)?;
        Ok::<_, String>(Visual {
            program,
            offset,
            hard_kill,
        })
    })();
    if install {
        let mut loaded = VISUAL.lock().unwrap();
        loaded.remove(&key);
        if let Ok(v) = &visual { loaded.insert(key,v.clone()); }
    }
    visual.map(|v| clip_plan(key, label, &v.program, 1.))
}

// Registration is deferred to the scene thread, once per live state, including refreshes.
struct Owner {
    handle: LivingHandle,
    pending: bool,
    motion: Weak<Follow>,
}
static OWNERS: Mutex<BTreeMap<(u32,u64), Owner>> = Mutex::new(BTreeMap::new());

impl Drop for Owner {
    fn drop(&mut self) {
        if let Some(motion) = self.motion.upgrade() {
            motion.pose.lock().unwrap().active = false;
        }
    }
}

pub(super) fn applied(handle: LivingHandle, refresh: bool) {
    register(PACK_KEY, handle, refresh);
}
pub(super) fn converted(handle: LivingHandle) { register(CONVERSION_KEY, handle, false); }
fn register(key: u32, handle: LivingHandle, refresh: bool) {
    let mut owners = OWNERS.lock().unwrap();
    if let Some(owner) = owners.get(&(key, handle.id))
        && refresh
        && owner.handle == handle
        && (owner.pending
            || owner
                .motion
                .upgrade()
                .is_some_and(|m| m.pose.lock().unwrap().end.is_none()))
    {
        return;
    }
    owners.insert(
        (key, handle.id),
        Owner {
            handle,
            pending: true,
            motion: Weak::new(),
        },
    );
}

struct Pose {
    active: bool,
    pos: [f32; 3],
    dir: [f32; 3],
    end: Option<f32>,
}
struct Follow {
    key: u32,
    handle: LivingHandle,
    origin: [f32; 3],
    pose: Mutex<Pose>,
}
impl EffectMotion for Follow {
    fn path(&self, _: f32) -> ([f32; 3], [f32; 3]) {
        let p = self.pose.lock().unwrap();
        (std::array::from_fn(|i| p.pos[i] - self.origin[i]), p.dir)
    }
    fn advance_to(&self, age: f32) {
        with_units(|reg| {
            let mut p = self.pose.lock().unwrap();
            if p.end.is_some() {
                return;
            }
            if p.active
                && let Some(unit) =
                    active_target(reg, self.handle, self.key)
            {
                p.pos = unit.pos;
                p.dir = [unit.facing.cos(), 0., unit.facing.sin()];
            } else {
                p.end = Some(age);
            }
        });
    }
    fn speed_at(&self, _: f32) -> f32 {
        0.
    }
    fn end_s(&self) -> Option<f32> {
        self.pose.lock().unwrap().end
    }
}

fn active_target(reg: &UnitRegistry, handle: LivingHandle, key: u32) -> Option<&Unit> {
    crate::corpse::resolve_actor(reg, handle).filter(|u| if key == CONVERSION_KEY { u.converted() } else { reg.is_stunned(u.id) })
}

pub(super) fn take_units() -> Vec<EffectUnit> {
    let visual = VISUAL.lock().unwrap().clone();
    with_units(|reg| {
        let mut owners = OWNERS.lock().unwrap();
        let mut units = Vec::new();
        owners.retain(|&(key,_), owner| {
            let Some(u) = active_target(reg, owner.handle, key) else {
                return false;
            };
            if !owner.pending {
                return owner.motion.strong_count() > 0;
            }
            let Some(visual) = visual.get(&key) else { return false };
            // Overlay.txt Yoffset + the monster's OverlayHeight column; off: `D2R_OVERLAY_HEIGHT=0`.
            let mut offset = visual.offset;
            offset[1] += crate::classfx::barbarian_warcries::monster_lift(&visual.program, &u.monstats);
            let motion = Arc::new(Follow {
                key,
                handle: owner.handle,
                origin: u.pos,
                pose: Mutex::new(Pose {
                    active: true,
                    pos: u.pos,
                    dir: [u.facing.cos(), 0., u.facing.sin()],
                    end: None,
                }),
            });
            owner.pending = false;
            owner.motion = Arc::downgrade(&motion);
            units.push(EffectUnit {
                missile: None,
                program: visual.program.clone(),
                anchor: u.pos,
                offset,
                delay_s: 0.,
                life_s: f32::INFINITY,
                track: None,
                missile_frames: None,
                motion,
                running_for_life: true,
                hide_at_end: visual.hard_kill,
                light: false,
                label: if key == CONVERSION_KEY { "Conversion target" } else { "Smite stunned target" }.into(),
                host_ints: Vec::new(),
                seed: None,
                policies: vec![],
                model_missile: false,
            });
            true
        });
        units
    })
}

pub fn frame(scene: &mut ParticleStreamer, root: &Path) {
    if OWNERS.lock().unwrap().is_empty() {
        return;
    }
    for unit in take_units() {
        match CastFx::equipment_fx(root, &scene.catalogue, unit) {
            Ok(effect) => scene.casts.push(effect),
            Err(e) => eprintln!("Smite stun overlay unavailable: {e}"),
        }
    }
}
