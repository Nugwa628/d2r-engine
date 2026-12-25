//! Where a missile of a mod's skill ends early: at the monster that stops it, or at a wall. Its other programs end with it, and what its
//! rows place later on the way or at the end of the range is left out.
use crate::map_particles::cast::{advance_contact, missile_row, watch_targets};
use crate::map_particles::castapi::{EffectMotion, EffectUnit, HitCast, trap};
use crate::map_particles::hitend::{UnitFlight, UnitHitEvent, UnitSteps, push_unit_hit};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// The age (s) at which a flight ended, infinite while it flies, and whether a monster ended it.
#[derive(Debug)]
pub struct FlightEnd(AtomicU32, AtomicBool);

impl FlightEnd {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicU32::new(f32::INFINITY.to_bits()), AtomicBool::new(false)))
    }

    pub fn age(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    pub fn set(&self, age_s: f32) {
        self.0.store(self.age().min(age_s).to_bits(), Ordering::Relaxed);
    }

    /// A monster ended it at `age_s`: what it would leave at that very moment is left out too.
    pub fn strike(&self, age_s: f32) {
        self.set(age_s);
        self.1.store(true, Ordering::Relaxed);
    }

    fn before(&self, born: f32) -> bool {
        self.age() < born + if self.1.load(Ordering::Relaxed) { 1e-3 } else { -1e-3 }
    }
}

/// The motion of a flight's own programs (`born` None), or of a unit the flight leaves behind at its age `born`.
struct Flown {
    inner: Arc<dyn EffectMotion>,
    end: Arc<FlightEnd>,
    born: Option<f32>,
}

impl EffectMotion for Flown {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        self.inner.path(if self.born.is_none() { t.min(self.end.age()) } else { t })
    }
    fn end_s(&self) -> Option<f32> {
        let own = Some(self.end.age()).filter(|age| self.born.is_none() && age.is_finite());
        self.inner.end_s().into_iter().chain(own).reduce(f32::min)
    }
    fn flight(&self) -> Option<&Arc<FlightEnd>> {
        if self.born.is_none() { Some(&self.end) } else { self.inner.flight() }
    }
    fn gone(&self) -> bool {
        self.born.is_some_and(|born| self.end.before(born)) || self.inner.gone()
    }
    fn left_behind(&self) -> bool {
        self.born.is_some() || self.inner.left_behind()
    }
    fn speed_at(&self, t: f32) -> f32 {
        self.inner.speed_at(t)
    }
    fn scale_at(&self, t: f32) -> f32 {
        self.inner.scale_at(t)
    }
    fn advance_to(&self, age: f32) {
        self.inner.advance_to(age);
    }
    fn rotation_at(&self, t: f32) -> Option<[f32; 4]> {
        self.inner.rotation_at(t)
    }
    fn warps_with_player(&self) -> bool {
        self.inner.warps_with_player()
    }
    fn host_float3_at(&self, t: f32) -> Option<(&'static str, [f32; 3], u32)> {
        self.inner.host_float3_at(t)
    }
    fn live_range_s(&self) -> Option<f32> {
        self.inner.live_range_s()
    }
    fn aura_turn(&self) -> Option<crate::map_particles::aura_turn::AuraTag> {
        self.inner.aura_turn()
    }
    fn object_context(&self) -> bool {
        self.inner.object_context()
    }
    fn frames_indexed(&self, t: f32, frames: &mut [(usize, crate::map_particles::ParticleFrame)]) {
        self.inner.frames_indexed(t, frames);
    }
    fn range_end(&self) -> Option<f32> {
        self.inner.range_end()
    }
    fn host_int_at(&self, t: f32) -> Option<(&'static str, i32)> {
        self.inner.host_int_at(t)
    }
    fn host_float_at(&self, t: f32) -> Option<(&'static str, f32)> {
        self.inner.host_float_at(t)
    }
    fn unit_steps(&self) -> Option<UnitSteps> {
        self.inner.unit_steps()
    }
    fn residence_s(&self) -> Option<f32> {
        self.inner.residence_s()
    }
    fn ground_y(&self) -> Option<f32> {
        self.inner.ground_y()
    }
    fn tick_cull_safe(&self) -> bool {
        self.inner.tick_cull_safe()
    }
}

fn bind(unit: &mut EffectUnit, end: &Arc<FlightEnd>, born: Option<f32>) {
    unit.motion = Arc::new(Flown { inner: unit.motion.clone(), end: end.clone(), born });
}

/// How many of `units`, from the first on, are programs of the first one's missile (only the first carries its name).
fn programs(units: &[EffectUnit]) -> usize {
    1 + units.iter().skip(1).take_while(|u| u.missile.is_none() && u.missile_frames.is_some()).count()
}

/// The units of one launch of `missile`: its own programs first, then what it leaves on its way.
pub(super) fn launched(mut units: Vec<EffectUnit>, missile: &str) -> Vec<EffectUnit> {
    if !units.first().and_then(|u| u.missile.as_deref()).is_some_and(|m| m.eq_ignore_ascii_case(missile)) {
        return units;
    }
    let (end, start, own) = (FlightEnd::new(), units[0].delay_s, programs(&units));
    for (i, unit) in units.iter_mut().enumerate() {
        let born = (i >= own).then(|| unit.delay_s - start);
        bind(unit, &end, born);
    }
    units
}

/// `units` placed at the end of the range of `flight`: they do not appear when it ends before.
pub(crate) fn at_range_end(units: &mut [EffectUnit], flight: &EffectUnit) {
    let Some(end) = flight.motion.flight() else { return };
    units.iter_mut().for_each(|unit| bind(unit, end, Some(flight.life_s)));
}

/// Gives every missile of `units` its own end, and ends the straight ones at the first wall.
pub(crate) fn finished(mut units: Vec<EffectUnit>) -> Vec<EffectUnit> {
    let mut i = 0;
    while i < units.len() {
        let own = if units[i].missile.is_some() { programs(&units[i..]) } else { 1 };
        if units[i].missile.is_some() && units[i].motion.flight().is_none() {
            let end = FlightEnd::new();
            units[i..i + own].iter_mut().for_each(|unit| bind(unit, &end, None));
        }
        let unit = &units[i];
        if let Some((missile, (dir, _))) = unit.missile.as_ref().zip(trap::straight_course(&*unit.motion, unit.life_s)) {
            let life_s = trap::wall_life(missile, unit.anchor, dir, unit.life_s);
            if let Some(end) = unit.motion.flight().filter(|_| life_s < unit.life_s) {
                end.set(life_s);
            }
        }
        i += own;
    }
    units.retain(|unit| !unit.motion.gone());
    for unit in &mut units {
        unit.life_s = unit.motion.end_s().map_or(unit.life_s, |end| end.min(unit.life_s));
    }
    units
}

/// The monster contact of a unit's missile; None when a monster does not stop it.
pub fn contact(hits: &Arc<HitCast>, unit: &EffectUnit) -> Option<Box<UnitFlight>> {
    let missile = unit.missile.as_deref().filter(|missile| hits.cast.stops_at_monsters(missile))?;
    let mut flight = UnitFlight::weapon(&missile_row(missile)?, unit.life_s, hits.cast.name(), hits.cast.skill(), 0)?;
    flight.set_caster_pierce(crate::classfx::double_throw::context_caster());
    flight.cast = Some(hits.clone());
    Some(flight)
}

/// Flies `contact` up to `age_s` along `motion`; the age at which a monster stopped it.
pub(crate) fn fly(contact: &mut UnitFlight, origin: [f32; 3], motion: &dyn EffectMotion, age_s: f32, born: f64) -> Option<f32> {
    let at = |age: f32| {
        let (shift, _) = motion.path(age);
        std::array::from_fn(|j| origin[j] + shift[j])
    };
    let mut stopped = None;
    for strike in advance_contact(contact, age_s, born, &at) {
        let dir = motion.path(strike.age_s).1;
        if strike.removed {
            stopped = Some(strike.age_s);
            motion.flight().inspect(|end| end.strike(strike.age_s));
        }
        push_unit_hit(UnitHitEvent { skill_id: contact.skill_id, skill: contact.skill.clone(), missile: contact.row.name.clone(), strike, dir, cast: contact.cast.clone() });
    }
    stopped
}

/// A missile without art of its own that monsters stop: only what it leaves behind is drawn.
struct Unseen {
    contact: Box<UnitFlight>,
    unit: EffectUnit,
    born: Option<f64>,
}

static UNSEEN: Mutex<Vec<Unseen>> = Mutex::new(Vec::new());
/// Most unseen missiles in the air.
const UNSEEN_CAP: usize = 512;

pub fn launch_unseen(unit: EffectUnit, contact: Box<UnitFlight>) {
    let mut list = UNSEEN.lock().unwrap_or_else(|e| e.into_inner());
    if list.len() < UNSEEN_CAP {
        list.push(Unseen { contact, unit, born: None });
    }
}

pub(crate) fn clear_unseen() -> usize {
    std::mem::take(&mut *UNSEEN.lock().unwrap_or_else(|e| e.into_inner())).len()
}

pub(crate) fn tick_unseen(now: f64) {
    let mut list = std::mem::take(&mut *UNSEEN.lock().unwrap_or_else(|e| e.into_inner()));
    list.retain_mut(|Unseen { contact, unit, born }| {
        let born = *born.get_or_insert(now + f64::from(unit.delay_s));
        if unit.motion.gone() {
            return false;
        }
        let age = (now - born) as f32;
        if age < 0.0 {
            watch_targets(contact, -age);
            return true;
        }
        fly(contact, unit.anchor, &*unit.motion, age.min(unit.life_s), born).is_none() && age < unit.life_s
    });
    UNSEEN.lock().unwrap_or_else(|e| e.into_inner()).append(&mut list);
}

#[cfg(test)]
#[path = "flight_tests.rs"]
mod tests;
