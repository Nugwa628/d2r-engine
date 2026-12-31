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
    fn update_outcome_born(&self, born_s: f64) {
        self.inner.update_outcome_born(born_s);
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

fn bind_unit_outcome(flight: &mut UnitFlight, unit: &EffectUnit) {
    if flight.has_outcome() || !crate::map_particles::outcomes::is_active() {
        return;
    }
    let Some(owner) = crate::map_particles::cast::player_owner(crate::classfx::double_throw::context_caster()) else {
        return;
    };
    let (dir_hd, speed_hd_per_s) = match trap::straight_course(&*unit.motion, unit.life_s) {
        Some((dir, speed)) => ([dir[0], dir[2]], speed),
        None => {
            let d = unit.motion.path(0.0).1;
            ([d[0], d[2]], 0.0)
        }
    };
    let base_s = crate::map_particles::outcomes::current_clock().unwrap_or_else(|| crate::map_particles::cast::clock(0.0));
    let born_s = base_s + f64::from(unit.delay_s.max(0.0));
    flight.bind_outcome(crate::map_particles::outcomes::FlightMeta {
        owner,
        skill_id: u16::try_from(flight.skill_id).unwrap_or(0),
        missile_id: u16::try_from(flight.row.id).unwrap_or(0),
        origin_hd: [unit.anchor[0], unit.anchor[2]],
        dir_hd,
        speed_hd_per_s,
        born_s,
        life_s: unit.life_s.max(0.0),
    });
}

/// The monster contact of a colliding missile (stops at monsters or pierces with contact effects).
pub fn contact(hits: &Arc<HitCast>, unit: &EffectUnit) -> Option<Box<UnitFlight>> {
    let missile = unit.missile.as_deref().filter(|missile| hits.cast.tracks_monsters(missile))?;
    contact_with_row(hits, unit, missile_row(missile)?)
}

pub(crate) fn contact_with_row(hits: &Arc<HitCast>, unit: &EffectUnit, mut row: d2r_game::missile_collision::MissileRow) -> Option<Box<UnitFlight>> {
    let missile = unit.missile.as_deref().filter(|missile| hits.cast.tracks_monsters(missile))?;
    // Enforce LastCollide on piercing projectiles so each monster is not re-hit every overlapping frame.
    if !hits.cast.stops_at_monsters(missile) {
        row.last_collide = true;
    }
    let mut flight = UnitFlight::weapon(&row, unit.life_s, hits.cast.name(), hits.cast.skill(), 0)?;
    flight.set_caster_pierce(crate::classfx::double_throw::context_caster());
    flight.cast = Some(hits.clone());
    bind_unit_outcome(&mut flight, unit);
    Some(flight)
}

/// Flies `contact` up to `age_s` along `motion`; the age at which a monster stopped it.
pub(crate) fn fly(contact: &mut UnitFlight, origin: [f32; 3], motion: &dyn EffectMotion, age_s: f32, born: f64) -> Option<f32> {
    fly_against(contact, origin, motion, age_s, born, advance_contact)
}

pub(crate) fn fly_against(
    contact: &mut UnitFlight,
    origin: [f32; 3],
    motion: &dyn EffectMotion,
    age_s: f32,
    born: f64,
    advance: impl FnOnce(&mut UnitFlight, f32, f64, &dyn Fn(f32) -> [f32; 3]) -> Vec<crate::map_particles::hitend::Strike>,
) -> Option<f32> {
    let at = |age: f32| {
        let (shift, _) = motion.path(age);
        std::array::from_fn(|j| origin[j] + shift[j])
    };
    let use_local_dedup = !contact.has_outcome();
    let mut prior: std::collections::BTreeSet<u32> = if use_local_dedup {
        contact.strikes.iter().filter(|s| !s.removed && !s.area && s.hit.client_dispatch).map(|s| s.unit).collect()
    } else {
        std::collections::BTreeSet::new()
    };
    let mut stopped = None;
    for strike in advance(contact, age_s, born, &at) {
        if use_local_dedup && !strike.removed && !strike.area && strike.hit.client_dispatch && !prior.insert(strike.unit) {
            continue;
        }
        let dir = motion.path(strike.age_s).1;
        if strike.removed {
            stopped = Some(strike.age_s);
            motion.flight().inspect(|end| end.strike(strike.age_s));
        }
        if strike.hit.client_dispatch {
            push_unit_hit(UnitHitEvent { skill_id: contact.skill_id, skill: contact.skill.clone(), missile: contact.row.name.clone(), strike, dir, cast: contact.cast.clone() });
        }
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

pub fn launch_unseen(unit: EffectUnit, mut contact: Box<UnitFlight>) {
    bind_unit_outcome(&mut contact, &unit);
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
        let is_new = born.is_none();
        let born = *born.get_or_insert(now + f64::from(unit.delay_s));
        if is_new {
            contact.update_outcome_born(born);
        }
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

#[cfg(test)]
mod outcome_tests {
    use super::*;
    use crate::map_particles::castapi::Straight;
    use crate::map_particles::hitend::take_unit_hits;
    use crate::map_particles::outcomes::{
        self, ClientOutcomeEvent, FLAG_EXPLODE, FLAG_LANDED, FLAG_STOPPED, OWNER_MONSTER, OWNER_PLAYER, OwnerRef,
    };

    #[test]
    fn tick_unseen_silent_stop_strikes_flight_end_without_hit_event() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                outcomes::set_active(false);
                clear_unseen();
            }
        }
        let _mm_lock = crate::map_particles::castapi::modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lock = outcomes::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _reset = Reset;
        clear_unseen();
        outcomes::set_active(true);
        outcomes::set_local_player(Some(66));
        crate::classfx::double_throw::set_context_caster(None);
        let owner = OwnerRef { kind: OWNER_PLAYER, id: 66 };
        let target = OwnerRef { kind: OWNER_MONSTER, id: 801 };

        let end = FlightEnd::new();
        let unit = EffectUnit {
            program: String::new(),
            anchor: [10.0, 0.0, 10.0],
            delay_s: 0.0,
            life_s: 2.0,
            offset: [0.0; 3],
            track: None,
            missile_frames: Some((50.0, 25.0)),
            motion: Arc::new(Flown {
                inner: Arc::new(Straight { dir: [1.0, 0.0, 0.0], speed: 40.0, range_s: 2.0 }),
                end: end.clone(),
                born: None,
            }),
            running_for_life: false,
            hide_at_end: false,
            light: false,
            label: "unseen_outcome".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            missile: Some("outcome_unseen_carrier".into()),
            model_missile: false,
        };
        let row = d2r_game::missile_collision::MissileRow {
            name: "outcome_unseen_carrier".into(),
            id: 77,
            vel: 20,
            max_vel: 20,
            range: 50,
            collide_type: 3,
            collide_kill: true,
            ..Default::default()
        };
        let contact = UnitFlight::weapon(&row, 2.0, "Carrier", 500, 0).expect("contact");
        let _ = take_unit_hits();
        launch_unseen(unit, contact);
        tick_unseen(400.0);
        outcomes::push_events_at(
            400.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 9401,
                    owner,
                    skill_id: 500,
                    missile_id: 77,
                    origin_hd: [10.0, 10.0],
                    dir_hd: [1.0, 0.0],
                    pierce_budget: 0,
                },
                ClientOutcomeEvent::Contact {
                    guid: 9401,
                    target,
                    cell_hd: [20.0, 10.0],
                    flags: FLAG_STOPPED,
                },
            ],
        );
        tick_unseen(400.3);
        assert!((end.age() - 0.25).abs() < 0.02, "unseen FlightEnd must be struck: {}", end.age());
        let hits: Vec<_> = take_unit_hits().into_iter().filter(|e| e.missile == "outcome_unseen_carrier").collect();
        assert!(hits.is_empty(), "silent unseen stop must not emit UnitHitEvent: {hits:?}");
    }

    #[test]
    fn outcome_bound_piercing_flight_does_not_dedup_after_silent_miss_or_repeat_contacts() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                outcomes::set_active(false);
                clear_unseen();
            }
        }
        let _mm_lock = crate::map_particles::castapi::modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lock = outcomes::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _reset = Reset;
        clear_unseen();
        outcomes::set_active(true);
        outcomes::set_local_player(Some(67));
        crate::classfx::double_throw::set_context_caster(None);
        let owner = OwnerRef { kind: OWNER_PLAYER, id: 67 };
        let target = OwnerRef { kind: OWNER_MONSTER, id: 802 };

        let end = FlightEnd::new();
        let unit = EffectUnit {
            program: String::new(),
            anchor: [10.0, 0.0, 10.0],
            delay_s: 0.0,
            life_s: 2.0,
            offset: [0.0; 3],
            track: None,
            missile_frames: Some((50.0, 25.0)),
            motion: Arc::new(Flown {
                inner: Arc::new(Straight { dir: [1.0, 0.0, 0.0], speed: 40.0, range_s: 2.0 }),
                end: end.clone(),
                born: None,
            }),
            running_for_life: false,
            hide_at_end: false,
            light: false,
            label: "unseen_pierce_outcome".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            missile: Some("outcome_pierce_tohit".into()),
            model_missile: false,
        };
        let row = d2r_game::missile_collision::MissileRow {
            name: "outcome_pierce_tohit".into(),
            id: 78,
            vel: 20,
            max_vel: 20,
            range: 50,
            collide_type: 3,
            collide_kill: false,
            to_hit: true,
            ..Default::default()
        };
        let contact = UnitFlight::weapon(&row, 2.0, "Piercer", 501, 0).expect("contact");
        let _ = take_unit_hits();
        launch_unseen(unit, contact);
        tick_unseen(500.0);
        outcomes::push_events_at(
            500.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 9402,
                    owner,
                    skill_id: 501,
                    missile_id: 78,
                    origin_hd: [10.0, 10.0],
                    dir_hd: [1.0, 0.0],
                    pierce_budget: 0,
                },
                ClientOutcomeEvent::Contact {
                    guid: 9402,
                    target,
                    cell_hd: [14.0, 10.0],
                    flags: 0,
                },
                ClientOutcomeEvent::Contact {
                    guid: 9402,
                    target,
                    cell_hd: [22.0, 10.0],
                    flags: FLAG_LANDED,
                },
                ClientOutcomeEvent::Contact {
                    guid: 9402,
                    target,
                    cell_hd: [30.0, 10.0],
                    flags: FLAG_EXPLODE,
                },
            ],
        );
        tick_unseen(500.2);
        assert!(end.age().is_infinite(), "silent miss on piercing missile must not stop flight");
        let after_miss: Vec<_> = take_unit_hits().into_iter().filter(|e| e.missile == "outcome_pierce_tohit").collect();
        assert!(after_miss.is_empty(), "silent miss must not emit UnitHitEvent: {after_miss:?}");

        tick_unseen(500.6);
        assert!(end.age().is_infinite(), "piercing contacts without FLAG_STOPPED must keep flying");
        let hits: Vec<_> = take_unit_hits().into_iter().filter(|e| e.missile == "outcome_pierce_tohit").collect();
        assert_eq!(hits.len(), 2, "both FLAG_LANDED and FLAG_EXPLODE contacts on the same target must dispatch: {hits:?}");
        assert!(hits.iter().all(|e| e.strike.unit == target.id && !e.strike.removed));
    }
}

#[cfg(test)]
mod piercing_tests {
    use super::*;
    use crate::map_particles::cast::{Release, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
    use crate::map_particles::castapi::{CastInput, GenericCast};
    use crate::map_particles::hitend::{take_unit_hits, Units};
    use d2r_game::missile_collision::MissileRow;
    use d2r_game::missile_unit_hit::TargetUnit;
    use serde_json::json;
    use std::collections::BTreeMap;

    struct DummyUnits(Vec<TargetUnit>);
    impl Units for DummyUnits {
        fn targets(&self) -> Vec<TargetUnit> {
            self.0.clone()
        }
        fn damage(&mut self, _: u32, _: &str, _: &str) -> bool {
            true
        }
    }

    #[test]
    fn piercing_contact_emits_once_per_monster_keeps_flying_and_preserves_range_end() {
        let _outcomes = crate::map_particles::outcomes::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        const SKILL_ID: u32 = 98_765;
        let skills = format!("skill\t*Id\tsrvmissile\npiercer\t{SKILL_ID}\tpiercebolt\n");
        let missiles = "Missile\t*ID\tVel\tRange\tCollideType\tCollideKill\tLastCollide\tAlwaysExplode\tExplosionMissile\tHitSound\tpCltDoFunc\n\
            piercebolt\t401\t10\t30\t3\t0\t0\t1\tburst\thit_snd\t1\n\
            burst\t402\t0\t10\t0\t0\t0\t0\t\t\t\n";
        let vfx = |fx: &str| json!({"entities": [{"name": "r", "components": [{"type": "VfxDefinitionComponent", "filename": fx}]}]}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.into_bytes()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (MISSILES_JSON.to_string(), json!({"piercebolt": "e_pb", "burst": "e_burst"}).to_string().into_bytes()),
            ("data/hd/missiles/e_pb.json".to_string(), vfx("fx/pierce.particles")),
            ("data/hd/missiles/e_burst.json".to_string(), vfx("fx/burst.particles")),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let cast_fx = GenericCast::resolve(&read, SKILL_ID).unwrap();
        assert!(cast_fx.tracks_monsters("piercebolt"));
        assert!(!cast_fx.stops_at_monsters("piercebolt"));

        let input = CastInput {
            origin: [0.0; 3],
            target: [40.0, 0.0, 0.0],
            facing: [1.0, 0.0, 0.0],
            release: Release { time: 0.0, bone: String::new(), offset: [0.0; 3] },
            release_rel: None,
            clip: String::new(),
            clip_s: 0.5,
            caster: None,
            grid: None,
        };
        let spawned = cast_fx.spawn(&input).unwrap();
        assert_eq!(spawned.len(), 1);
        let range_hits = cast_fx.ground_hits(&input, &spawned).unwrap();
        assert_eq!(range_hits.len(), 1, "AlwaysExplode keeps its range-end explosion");

        let hits = Arc::new(HitCast { cast: cast_fx.clone(), input: input.clone() });
        let row = MissileRow {
            name: "piercebolt".into(),
            id: 401,
            vel: 10,
            max_vel: 10,
            range: 30,
            collide_type: 3,
            collide_kill: false,
            last_collide: false,
            size: 2,
            always_explode: true,
            explosion_missile: "burst".into(),
            hit_sound: "hit_snd".into(),
            ..Default::default()
        };
        let mut flight = contact_with_row(&hits, &spawned[0], row).expect("piercing contact tracked");
        assert!(flight.row.last_collide, "piercing contact enforces per-monster LastCollide debounce");

        let mut units = DummyUnits(vec![TargetUnit::monster(101, [3, 0], 2), TargetUnit::monster(202, [8, 0], 2)]);
        let _ = take_unit_hits();
        for step in 1..=25 {
            let age = step as f32 / 25.0;
            let stopped = fly_against(&mut flight, spawned[0].anchor, &*spawned[0].motion, age, 0.0, |f, a, _, at| {
                f.advance(a, 0, &mut units, at)
            });
            assert_eq!(stopped, None, "piercing missile must keep flying at step {step}");
        }
        assert!(spawned[0].motion.flight().unwrap().age().is_infinite());
        assert!(!range_hits[0].motion.gone(), "range-end explosion survives piercing monster contacts");

        let events: Vec<_> = take_unit_hits().into_iter().filter(|e| e.skill_id == SKILL_ID).collect();
        let hit_ids: Vec<u32> = events.iter().map(|e| e.strike.unit).collect();
        assert_eq!(hit_ids, vec![101, 202], "each monster along the path is hit once, not every frame");
        assert!(events.iter().all(|e| !e.strike.removed && e.strike.hit.hit_sound.as_deref() == Some("hit_snd")));
        for e in &events {
            let fx = cast_fx.spawn_strike(&input, &e.missile, e.strike.world, e.dir).unwrap();
            assert_eq!(fx.len(), 1, "single contact explosion without duplication");
            assert_eq!(fx[0].program, "fx/burst.particles");
        }
    }
}
