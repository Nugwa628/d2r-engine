//! Presentation of a class-owned ring after its gameplay release.
use super::{cast, json_of, sweep_on, tsv_rows, Read};
use super::war_cry_presentation::Ray;
use crate::map_particles::cast::{Creation, MissilePlan};
use crate::map_particles::castapi::{push_life, state::FollowUnit, LifeEvent, EffectMotion, EffectUnit};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_units::{with_units, MonsterCurse, UnitId};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};

pub(super) type Row = std::collections::BTreeMap<String, String>;

#[derive(Clone, Copy)]
pub(super) struct Identity {
    pub id: u32,
    pub skill: &'static str,
    pub missile: &'static str,
    pub event: &'static str,
}

#[derive(Clone)]
pub(super) struct Layer {
    pub plan: MissilePlan,
    pub root: [f32; 4],
    pub hard_kill: bool,
    pub interpolate: bool,
}

pub(crate) struct Presentation {
    pub skill: u32,
    pub name: &'static str,
    pub missile: Option<&'static str>,
    pub event: &'static str,
    pub clock: u64,
    pub target: Option<UnitId>,
    pub units: Vec<EffectUnit>,
}

static PENDING: AtomicBool = AtomicBool::new(false);
struct Queued {
    visual: Presentation,
    recipient_frame: Option<Arc<()>>,
}

static VISUALS: Mutex<Vec<Queued>> = Mutex::new(Vec::new());

/// The connected recipient stage owns its queued emissions up to the scene drain.
#[derive(Default)]
pub struct RecipientFrame(Arc<()>);

impl RecipientFrame {
    pub(super) fn enqueue(&self, visual: Presentation) -> bool {
        push(visual, Some(self.0.clone()))
    }

    pub fn cancel_undrained(&self) -> bool {
        let Ok(mut pending) = VISUALS.lock() else { return false };
        let before = pending.len();
        pending.retain(|entry| !entry.recipient_frame.as_ref().is_some_and(|frame| Arc::ptr_eq(frame, &self.0)));
        PENDING.store(!pending.is_empty(), Ordering::Relaxed);
        pending.len() != before
    }
}

impl Drop for RecipientFrame {
    fn drop(&mut self) {
        self.cancel_undrained();
    }
}
pub type StateSound = (u32, UnitId, [f32; 3], &'static str);
static STATE_SOUNDS: Mutex<Vec<StateSound>> = Mutex::new(Vec::new());

pub(super) fn queue_state_sound(sound: StateSound) {
    if let Ok(mut queue) = STATE_SOUNDS.lock() {
        queue.push(sound);
    }
}

pub(crate) fn take_state_sounds() -> Vec<StateSound> {
    STATE_SOUNDS.lock().map(|mut queue| std::mem::take(&mut *queue)).unwrap_or_default()
}

pub(super) struct CurseMotion {
    follow: FollowUnit,
    state: MonsterCurse,
    lifetime: Mutex<(f32, bool)>,
}

impl CurseMotion {
    pub(super) fn new(id: UnitId, at: [f32; 3], facing: f32, state: MonsterCurse) -> Self {
        Self { follow: FollowUnit::new(id, at, facing), state, lifetime: Mutex::new((0., false)) }
    }
}

impl EffectMotion for CurseMotion {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        {
            let mut lifetime = self.lifetime.lock().unwrap_or_else(|error| error.into_inner());
            if !lifetime.1 {
                lifetime.0 = lifetime.0.max(t);
            }
        }
        self.follow.path(t)
    }

    fn speed_at(&self, t: f32) -> f32 {
        self.follow.speed_at(t)
    }

    fn rotation_at(&self, t: f32) -> Option<[f32; 4]> {
        self.follow.rotation_at(t)
    }

    fn live_range_s(&self) -> Option<f32> {
        let live = with_units(|registry| registry.monster_curse(self.follow.id)
            .is_some_and(|state| state.kind == self.state.kind && state.began == self.state.began
                && state.rank == self.state.rank));
        let mut lifetime = self.lifetime.lock().unwrap_or_else(|error| error.into_inner());
        lifetime.1 |= !live;
        Some(if lifetime.1 { lifetime.0 } else { f32::INFINITY })
    }
}

/// A shared HD unit can name multiple particle entities. Admit its exact skill-filtered entity.
pub(super) fn filtered_layer(read: Read, missile: &Row, identity: Identity) -> Result<Layer, String> {
    filtered_layer_with(read, missile, identity, false)
}

/// Like [`filtered_layer`], but a skill that no entity filter names takes the entities whose
/// `UnitSourceSkillFilterComponent.sourceSkill` is empty (HYPOTHESIS: the empty filter is the shared default; the
/// retail Howl and Shout captures show this unfiltered ring, `S/Barbarian/Howl*.mp4`, `Shout*.mp4`).
pub(super) fn default_filtered_layer(read: Read, missile: &Row, identity: Identity) -> Result<Layer, String> {
    filtered_layer_with(read, missile, identity, true)
}

fn filtered_layer_with(read: Read, missile: &Row, identity: Identity, default_filter: bool) -> Result<Layer, String> {
    let Identity { id, skill: named, missile: name, .. } = identity;
    let map = json_of(read, cast::MISSILES_JSON)?;
    let entity = map[name].as_str().ok_or_else(|| format!("{named} HD missile mapping missing"))?;
    let definition_path = format!("data/hd/missiles/{entity}.json");
    let mut definition = json_of(read, &definition_path)?;
    let entities = definition["entities"].as_array_mut().ok_or_else(|| format!("{named} HD missile entities missing"))?;
    let names_skill = entities.iter().any(|entity| entity["components"].as_array().is_some_and(|components| components.iter()
        .any(|component| component["type"] == "UnitSourceSkillFilterComponent" && component["sourceSkill"] == named)));
    let skill = if default_filter && !names_skill { "" } else { named };
    let mut root = None;
    let mut hard_kill = None;
    entities.retain(|entity| {
        let Some(components) = entity["components"].as_array() else { return false };
        let of = |kind| components.iter().find(|component| component["type"] == kind);
        if let Some(unit) = of("UnitRootComponent") {
            if unit["doNotInheritRotation"] == false {
                root = Some(["x", "y", "z", "w"].map(|axis| {
                    unit["rotationOverride"][axis].as_f64().map_or(f32::NAN, |value| value as f32)
                }));
            }
            return true;
        }
        if of("UnitSourceSkillFilterComponent").is_none_or(|filter| filter["sourceSkill"] != skill) {
            return false;
        }
        if let Some(vfx) = of("VfxDefinitionComponent") {
            hard_kill = vfx["hardKillOnDestroy"].as_bool();
        }
        true
    });
    let root = root.filter(|q| q[0] == 0. && q[2] == 0. && (q[1] * q[1] + q[3] * q[3] - 1.).abs() < 1e-5)
        .ok_or_else(|| format!("{named} has no finite inherited yaw root"))?;
    let hard_kill = hard_kill.ok_or_else(|| format!("{named} filter has no VFX with an authored lifetime"))?;
    let layer_read = |path: &str| {
        if path == definition_path {
            serde_json::to_vec(&definition).map_err(|error| error.to_string())
        } else {
            read(path)
        }
    };
    let plan = cast::missile_unit_plan(&layer_read, &map, missile, id, named, Creation::Ring, 0)?;
    if plan.track_transition.is_some() {
        return Err(format!("{named} travel mount needs a release transition"));
    }
    Ok(Layer { plan, root, hard_kill, interpolate: false })
}

pub(super) fn missile_row(read: Read, name: &str) -> Result<Row, String> {
    tsv_rows(&read(cast::MISSILES_TXT)?).iter() // Borrowed rows
        .find(|row| row.get("Missile").is_some_and(|missile| missile == name)).cloned()
        .ok_or_else(|| format!("{name} missile row missing"))
}

pub(crate) fn pending() -> bool {
    PENDING.load(Ordering::Relaxed)
}

pub(crate) fn take() -> Vec<Presentation> {
    let Ok(mut pending) = VISUALS.lock() else { return Vec::new() };
    PENDING.store(false, Ordering::Relaxed);
    std::mem::take(&mut *pending).into_iter().map(|entry| entry.visual).collect()
}

pub(super) fn enqueue(visual: Presentation) {
    push(visual, None);
}

fn push(visual: Presentation, recipient_frame: Option<Arc<()>>) -> bool {
    let Ok(mut queue) = VISUALS.lock() else { return false };
    queue.push(Queued { visual, recipient_frame });
    PENDING.store(true, Ordering::Relaxed);
    true
}

pub(super) fn release(identity: Identity, visual: Option<&Layer>, sound: bool,
    born: u64, anchor: [f32; 3], dirs: &[[f32; 3]], range: i32) -> Vec<Arc<Ray>>
{
    let Identity { id, skill, missile, event } = identity;
    let life_s = range as f32 / CLASSIC_HZ;
    if sound && !dirs.is_empty() {
        push_life(LifeEvent {
            skill: id, missile: missile.into(), world: anchor, life_s, after_cast_s: 0.,
            program: visual.map(|layer| layer.plan.program.clone()).unwrap_or_default(),
            live_end: visual.is_some(),
        });
    }
    let Some(Layer { plan, root, hard_kill, interpolate }) = visual else { return Vec::new() };
    let mut rays = Vec::with_capacity(dirs.len());
    let mut units = Vec::with_capacity(dirs.len());
    for &dir in dirs {
        let ray = Arc::new(Ray::new(dir, *root, anchor, *hard_kill, *interpolate));
        units.push(EffectUnit {
            missile: None,
            program: plan.program.clone(), anchor, delay_s: 0., life_s,
            offset: plan.offset, track: None, missile_frames: Some((range as f32, CLASSIC_HZ)),
            motion: ray.clone(), running_for_life: true, hide_at_end: *hard_kill, light: false,
            label: format!("{skill} travel {born}"), host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
        });
        rays.push(ray);
    }
    enqueue(Presentation { skill: id, name: skill, missile: Some(missile), event, clock: born, target: None, units });
    if sweep_on() {
        println!("906 classes {event} presentation {}", serde_json::json!({
            "cast_tick": born, "rays": rays.len(), "applied_mount_root": root, "program": plan.program,
            "hard_kill": hard_kill, "range": range, "sound": sound,
        }));
    }
    rays
}
