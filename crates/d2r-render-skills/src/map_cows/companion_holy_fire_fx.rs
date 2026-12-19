use super::super::ROSTER;
use crate::classfx::GolemAura;
use crate::map_particles::cast::{CastFx, MissilePlan, Read, json_of, tsv_rows};
use crate::map_particles::castapi::{
    EffectMotion, EffectUnit, castoverlay::overlay_program, diabclip::clip_plan,
};
use std::{
    path::Path,
    sync::{Arc, Mutex, Weak},
};

type Pose = ([f32; 3], f32);
type Overlay = (String, [f32; 3], bool);
static SOURCES: Mutex<[Option<Overlay>; 2]> = Mutex::new([None, None]);

impl GolemAura {
    fn slot(self) -> usize {
        match self { Self::HolyFire => 0, Self::IronThorns => 1 }
    }
    fn state(self) -> &'static str {
        match self { Self::HolyFire => "holyfire", Self::IronThorns => "thorns" }
    }
}

pub(in super::super) struct Presentation {
    aura: GolemAura,
    pub(in super::super) pose: Arc<Mutex<Pose>>,
    published: bool,
}

impl Presentation {
    pub(in super::super) fn new(aura: GolemAura, at: [f32; 3]) -> Self {
        Self { aura, pose: Arc::new(Mutex::new((at, 0.))), published: false }
    }
}

fn source(read: Read, aura: GolemAura, key: u32) -> Result<(MissilePlan, Overlay), String> {
    let states = tsv_rows(&read("data/global/excel/states.txt")?);
    let state = states
        .iter()
        .find(|r| r.get("state").map(String::as_str) == Some(aura.state()))
        .ok_or_else(|| format!("missing {} state", aura.state()))?;
    let overlays = tsv_rows(&read("data/global/excel/overlay.txt")?);
    let mut front = None;
    for field in ["overlay1", "overlay2"] {
        let name = state.get(field).ok_or("missing golem state overlay")?;
        let row = overlays
            .iter()
            .find(|r| r.get("overlay") == Some(name))
            .ok_or("missing overlay row")?;
        let folder = row.get("Character").ok_or("missing overlay folder")?;
        let path = format!("data/hd/overlays/{folder}/{name}.json");
        let def = json_of(read, &path)?;
        if field == "overlay2"
            && def["entities"].as_array().is_some_and(|entities| {
                entities
                    .iter()
                    .all(|e| e["components"].as_array().is_some_and(Vec::is_empty))
            })
        {
            continue;
        }
        if front.is_some() {
            return Err(format!("unexpected second {} program", aura.state()));
        }
        let fx = overlay_program(&def, &path)?;
        let mut plan = clip_plan(key, name, &fx.0, 0.);
        plan.entity = path;
        plan.offset = fx.1;
        front = Some((plan, fx));
    }
    front.ok_or_else(|| format!("missing {} state effect", aura.state()))
}

pub(crate) fn plan(read: Read, aura: GolemAura) -> (u32, Result<MissilePlan, String>) {
    let key = 0x1160_b400 + aura.slot() as u32;
    let loaded = source(read, aura, key);
    SOURCES.lock().unwrap_or_else(|e| e.into_inner())[aura.slot()] =
        loaded.as_ref().ok().map(|(_, fx)| fx.clone());
    (key, loaded.map(|(plan, _)| plan))
}

/// The golem aura plans (0x1160_b400 Fire Golem Holy Fire, 0x1160_b401 Iron
/// Golem Thorns) pack on the class aura state host. Their units run like the Paladin aura units: no missile clock,
/// `running_for_life` ([`pending`]). The pack list carries these plans before the Paladin class plans and keeps one
/// bundle per program, so their host decides the Holy Fire and Thorns bundles of the Paladin auras too. On the default
/// flight host (range 0 frames) `effect.isRunning` was false from the first frame: the Thorns spawner (layer 6) kept only
/// its two first spikes (layer 7) instead of the two arcs of 9 the running program keeps alive.
pub(crate) fn golem_aura_pack_host(plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
    let fire_golem_flames = super::super::fire_golem_fx::KEY_BASE
        ..super::super::fire_golem_fx::KEY_BASE + super::super::fire_golem_fx::KEY_COUNT;
    ((0x1160_b400..0x1160_b400 + 2).contains(&plan.skill) || fire_golem_flames.contains(&plan.skill))
        .then(crate::classfx::state_pack_host)
}

struct Follow {
    owner: Weak<Mutex<Pose>>,
    anchor: [f32; 3],
}
impl EffectMotion for Follow {
    fn path(&self, _: f32) -> ([f32; 3], [f32; 3]) {
        let (at, facing) = self
            .owner
            .upgrade()
            .map(|p| *p.lock().unwrap_or_else(|e| e.into_inner()))
            .unwrap_or((self.anchor, 0.));
        (
            std::array::from_fn(|i| at[i] - self.anchor[i]),
            [facing.cos(), 0., facing.sin()],
        )
    }
    fn speed_at(&self, _: f32) -> f32 {
        0.
    }
    fn end_s(&self) -> Option<f32> {
        (self.owner.strong_count() == 0).then_some(0.)
    }
}

pub(in super::super) fn pending(roster: &super::super::Roster) -> Option<(Weak<Mutex<Pose>>, EffectUnit)> {
    let (aura, anchor, owner) = roster.pets.iter().find_map(|p| {
        let state = p.golem_fx.as_ref()?;
        let u = roster.actors.unit(p.id)?;
        (u.live() && !state.published && p.holy_fire.as_ref().is_none_or(|a| a.active))
            .then(|| (state.aura, u.pos, Arc::downgrade(&state.pose)))
    })?;
    let (program, offset, hard_kill) =
        SOURCES.lock().unwrap_or_else(|e| e.into_inner())[aura.slot()].clone()?;
    let unit = EffectUnit {
        missile: None,
        program,
        anchor,
        offset,
        delay_s: 0.,
        life_s: f32::INFINITY,
        track: None,
        missile_frames: None,
        motion: Arc::new(Follow {
            owner: owner.clone(),
            anchor,
        }),
        running_for_life: true,
        hide_at_end: hard_kill,
        light: true,
        label: match aura {
            GolemAura::HolyFire => "Fire Golem Holy Fire",
            GolemAura::IronThorns => "Iron Golem Thorns",
        }.into(),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    };
    Some((owner, unit))
}

pub(in super::super) fn mark_published(roster: &mut super::super::Roster, owner: &Weak<Mutex<Pose>>) -> bool {
    let Some(state) = roster.pets.iter_mut()
        .filter(|p| roster.actors.unit(p.id).is_some_and(|u| u.live()))
        .filter_map(|p| p.golem_fx.as_mut())
        .find(|a| Weak::ptr_eq(owner, &Arc::downgrade(&a.pose)))
    else { return false; };
    !std::mem::replace(&mut state.published, true)
}

pub(in super::super) fn frame(s: &mut crate::map_particles::ParticleStreamer, root: &Path) {
    let Some((owner, unit)) = pending(&ROSTER.lock().unwrap_or_else(|e| e.into_inner())) else { return; };
    if let Ok(fx) = CastFx::equipment_fx(root, &s.catalogue, unit)
        && mark_published(&mut ROSTER.lock().unwrap_or_else(|e| e.into_inner()), &owner) {
        s.casts.push(fx);
    }
}
