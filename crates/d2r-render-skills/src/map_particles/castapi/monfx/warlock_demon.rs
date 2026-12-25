//! Native Warlock summon arrivals from the assigned monster's one-shot mode.
//! The state machine points at a parent animation. Only its arrival timeline
//! belongs to this unit. Registering the parent as a kind would also affect
//! ordinary monsters. The connected client already handles MonSounds.Init.

use super::{CLIPS, EXT_PREFIX, KindClips, MissilePlan, Read};
use crate::map_external_units::{ExternalUnit, ExternalUnits, external_key};
use crate::map_particles::cast::json_of;
use crate::map_units::UnitMode;
use crate::world_frame::unit_overlay::{OverlayAsset, holds_on};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

// The client selects its ruleset once, before preparing the cast catalogue.
// Registration enables packing. The callback checks the current session on use.
pub(super) static NATIVE: Native = Native::new();

pub fn register_native(warlock_negotiated: fn() -> bool) -> bool {
    NATIVE.register(warlock_negotiated)
}

/// Registration selects the catalogue before a connection exists. It grants no live capability.
pub(crate) fn registered() -> bool {
    NATIVE.registered()
}

pub(crate) fn params() -> &'static str {
    if !registered() {
        return "";
    }
    match (super::external_on() && super::clip_on(), holds_on()) {
        (true, true) => " warlock-demon-arrivals-ground-v1",
        (true, false) => " warlock-demon-arrivals-v1",
        (false, true) => " warlock-demon-ground-v1",
        (false, false) => "",
    }
}

#[derive(Clone, Copy)]
struct Arrival {
    monster: &'static str,
    mode: u8,
}

const ARRIVALS: [Arrival; 3] = [
    Arrival {
        monster: "wargoatman",
        mode: 8,
    },
    Arrival {
        monster: "warbighead",
        mode: 8,
    },
    Arrival {
        monster: "warputriddefiler",
        mode: 10,
    },
];

// State 214 is a linked hold. Never start it from the spawn clip.
// Bind Demon shares the asset but has its own state and admission rules.
const GROUND: OverlayAsset = OverlayAsset {
    id: 304,
    name: "warlockdemonground",
    definition: "data/hd/overlays/warlock/warlockdemonground.json",
};

pub fn ground_asset() -> Option<&'static OverlayAsset> {
    (NATIVE.registered() && holds_on()).then_some(&GROUND)
}

fn ground_owner(state: u16, monster: &str) -> bool {
    state == 214 && ARRIVALS.iter().any(|a| a.monster == monster)
}

/// For a resolved monster state update, after checking the recipient generation.
/// Reuse the linked hold's regular refresh, removal and retirement handling.
pub fn confirmed_ground(state: u16, monster: &str) -> Option<OverlayAsset> {
    if !ground_owner(state, monster) || !NATIVE.active() {
        return None;
    }
    ground_asset().copied()
}

/// Ground overlay (`warlockdemonground`, overlay 304) for a bound enemy demon
/// holding state 207 (`bind_demon`) during an active native Warlock session.
pub fn confirmed_bind_ground(state: u16) -> Option<OverlayAsset> {
    if state != 207 || !NATIVE.active() {
        return None;
    }
    ground_asset().copied()
}

fn one<T>(mut values: impl Iterator<Item = T>, field: &str) -> Result<T, String> {
    let value = values.next().ok_or_else(|| format!("missing {field}"))?;
    if values.next().is_some() {
        return Err(format!("ambiguous {field}"));
    }
    Ok(value)
}

fn component<'a>(entity: &'a Value, kind: &str, field: &str) -> Result<&'a str, String> {
    let all = entity["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|e| e["components"].as_array().into_iter().flatten());
    one(all.filter(|c| c["type"] == kind), kind)?[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing {kind}.{field}"))
}

fn binding(machine: &Value, mode: u8) -> Result<(&str, String), String> {
    let states = machine["states"].as_array().into_iter().flatten();
    let state = one(
        states.filter(|s| s["modeId"] == mode && s["skillIndex"] == -1 && s["stepIndex"] == 0),
        "summon mode",
    )?;
    let clips = state["animationBindings"]
        .as_object()
        .into_iter()
        .flat_map(|b| b.values())
        .flat_map(|v| v.as_array().into_iter().flatten())
        .filter_map(Value::as_str);
    let clip = one(clips, "summon clip")?;
    let expected = crate::map_external_units::mode_from_monmode(mode).ok_or("unsupported summon mode")?;
    if state["loopCount"] != 1 || expected.clip() != clip {
        return Err("unsupported summon binding".into());
    }
    let animations = machine["animations"].as_array().into_iter().flatten();
    let animation = one(animations.filter(|a| a["name"] == clip), "summon animation")?;
    let dir = animation["filename"]
        .as_str()
        .and_then(|f| f.rsplit_once('/'))
        .filter(|(dir, _)| dir.starts_with("data/hd/character/enemy/") && dir.ends_with("/animation"))
        .ok_or("missing summon animation directory")?
        .0;
    Ok((clip, format!("{dir}/combined.timelines")))
}

fn load(read: Read<'_>, arrival: Arrival, key: u32) -> Result<(MissilePlan, KindClips), String> {
    let monster = arrival.monster;
    let entity = json_of(read, &format!("data/hd/character/enemy/{monster}.json"))?;
    let machine = json_of(read, component(&entity, "UnitRootComponent", "state_machine_filename")?)?;
    let (clip, timeline) = binding(&machine, arrival.mode)?;
    let document = json_of(read, &timeline)?;
    let (mut clips, _) = super::kind_clips(&document);
    let (mut events, seconds) = clips.remove(clip).ok_or("missing summon events")?;
    let [event] = events.as_mut_slice() else {
        return Err("ambiguous summon events".into());
    };
    if !seconds.is_finite()
        || seconds <= 0.0
        || event.time != 0.0
        || event.attach
        || event.target_bone.is_some()
        || !event
            .program
            .starts_with("data/hd/vfx/particles/overlays/warlock/summon/")
    {
        return Err("unsupported summon event".into());
    }
    // A detached event uses the drawn unit world. Request the actual root name
    // for pose readiness because the skeleton lookup is case sensitive.
    let bytes = read(component(&entity, "SkeletonDefinitionComponent", "filename")?)?;
    let mut reader = d2r_assets::gr2::Reader::new(&bytes).map_err(|e| e.to_string())?;
    let skeleton = d2r_assets::skeleton::read_skeleton(&mut reader).map_err(|e| e.to_string())?;
    event.bone = skeleton
        .bones
        .iter()
        .find(|b| b.parent == -1)
        .ok_or("missing skeleton root")?
        .name
        .clone();
    let plan = super::super::diabclip::clip_plan(key, monster, &event.program, seconds);
    Ok((plan, BTreeMap::from([(clip.to_owned(), (events, seconds))])))
}

// Append after every existing clip plan to keep their keys stable.
pub(super) fn append_plans(read: Read<'_>, first: u32, plans: &mut Vec<(u32, Result<MissilePlan, String>)>) {
    if !NATIVE.registered() || !super::external_on() || !super::clip_on() {
        return;
    }
    for (offset, arrival) in ARRIVALS.into_iter().enumerate() {
        let key = first + offset as u32;
        let result = load(read, arrival, key);

        let plan = result
            .map(|(plan, clips)| {
                for (events, _) in clips.values() {
                    for event in events {
                        crate::map_monfx_bones::add_wanted_bone(arrival.monster, &event.bone);
                    }
                }
                CLIPS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert_external(arrival.monster, clips);
                plan
            })
            .map_err(|e| format!("{} arrival: {e}", arrival.monster));
        if plan.is_err() {
            CLIPS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove_external(arrival.monster);
        }
        plans.push((key, plan));
    }
}

fn admits(arrival: Arrival, active: bool, mode: UnitMode, drawn: &str) -> bool {
    active && crate::map_external_units::mode_from_monmode(arrival.mode) == Some(mode) && mode.clip() == drawn
}

// One start per staged generation. Keep the drawn clip available on later
// frames so the ordinary pose wait can finish, even if the clock rewinds.
// A mode change or loss of the negotiated capability retires that generation.
#[derive(Default)]
pub(super) struct Activation {
    // Some(monster) while continuously admitted, None once retired.
    seen: BTreeMap<u64, Option<&'static str>>,
}

pub(super) struct Native {
    negotiated: OnceLock<fn() -> bool>,
    gate: Mutex<Activation>,
}

impl Native {
    const fn new() -> Self {
        Self {
            negotiated: OnceLock::new(),
            gate: Mutex::new(Activation { seen: BTreeMap::new() }),
        }
    }

    fn register(&self, check: fn() -> bool) -> bool {
        self.negotiated.set(check).is_ok()
    }

    fn registered(&self) -> bool {
        self.negotiated.get().is_some()
    }

    fn active(&self) -> bool {
        self.negotiated.get().is_some_and(|check| check())
    }

    pub(super) fn with_activation<T>(&self, f: impl FnOnce(&mut Activation, bool) -> T) -> T {
        if !self.registered() {
            return f(&mut Activation::default(), false);
        }
        let active = self.active();
        f(&mut self.gate.lock().unwrap_or_else(|e| e.into_inner()), active)
    }
}

impl Activation {
    pub(super) fn retain(&mut self, store: &ExternalUnits) {
        self.seen.retain(|&id, state| {
            let Some(u) = external_key(id).and_then(|k| store.get(k)) else {
                return false;
            };
            if u.facing.is_none() || state.is_some_and(|monster| monster != u.monstats) {
                *state = None;
            }
            true
        });
    }

    // Only a staged actor can supply an arrival. Neutral assignment alone
    // must not consume the subsequent skill action.
    pub(super) fn external_kind(
        &mut self,
        active: bool,
        id: u64,
        u: &ExternalUnit,
        drawn: &str,
        kinds: &BTreeMap<String, KindClips>,
    ) -> Option<String> {
        let Some(&arrival) = ARRIVALS.iter().find(|a| a.monster == u.monstats) else {
            return super::external_kind(&u.monstats, kinds);
        };
        if !admits(arrival, active, u.mode, drawn) {
            if self.seen.contains_key(&id) || (!active && admits(arrival, true, u.mode, drawn)) {
                self.seen.insert(id, None);
            }
            return None;
        }
        let key = format!("{EXT_PREFIX}{}", arrival.monster);
        if !u.clip_t.is_finite() || u.clip_t < 0.0 || !kinds.get(&key).is_some_and(|clips| clips.contains_key(drawn)) {
            self.seen.insert(id, None);
            return None;
        }
        let state = self.seen.entry(id).or_insert(Some(arrival.monster));
        (*state == Some(arrival.monster)).then_some(key)
    }
}

// Generic clips can wrap. A summon is a single detached event at time
// zero. Only its first observation can cross, even on an action restart.
pub(super) fn crosses(unit: &crate::map_units::UnitClip, prev: Option<&super::Seen>, time: f32) -> bool {
    if !super::crossed(prev, &unit.clip, unit.t, time) {
        return false;
    }
    prev.is_none()
        || !unit
            .monstats
            .strip_prefix(EXT_PREFIX)
            .is_some_and(|name| ARRIVALS.iter().any(|a| a.monster == name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::cast::tsv_rows;

    use super::super::{PoseWait, external_clips_from_store, queue_pose_wait, take_pose_waits};
    use crate::map_external_units::{external_id, mode_from_monmode};
    use crate::world_frame::server_key;

    fn actor(arrival: Arrival) -> ExternalUnit {
        ExternalUnit {
            monstats: arrival.monster.into(),
            pos: [1., 2., 3.],
            facing: Some(0.5),
            mode: mode_from_monmode(arrival.mode).unwrap(),
            clip_t: 0.,
            life: 1.,
            rh: None,
            sh: None,
            ghostly_mode: None,
            parts: None,
            color_shift: None,
        }
    }

    fn catalogue(arrival: Arrival) -> BTreeMap<String, KindClips> {
        let (_, clips) = load(&read, arrival, super::super::CLIP_KEY_BASE).unwrap();
        BTreeMap::from([(format!("{EXT_PREFIX}{}", arrival.monster), clips)])
    }

    #[test]
    fn installed_suppressed_arrival_waits_for_a_new_generation() {
        for arrival in ARRIVALS {
            let kinds = catalogue(arrival);
            let missing = BTreeMap::new();
            for (initial, time) in [
                (&missing, 0.0),
                (&kinds, -1.0),
                (&kinds, f32::NAN),
                (&kinds, f32::INFINITY),
            ] {
                let mut store = ExternalUnits::default();
                let mut gate = Activation::default();
                let old = server_key(1, 83).unwrap();
                let new = server_key(2, 83).unwrap();
                let mut unit = actor(arrival);
                unit.clip_t = time;
                assert!(store.set(old, unit));
                assert!(
                    external_clips_from_store(initial, &store, &mut gate, true)
                        .0
                        .is_empty()
                );
                assert!(store.set(old, actor(arrival)));
                assert!(
                    external_clips_from_store(&kinds, &store, &mut gate, true)
                        .0
                        .is_empty()
                );
                assert!(store.remove(old));
                assert!(store.set(new, actor(arrival)));
                let (clips, _) = external_clips_from_store(&kinds, &store, &mut gate, true);
                assert_eq!(clips.len(), 1);
                let c = &clips[0];
                assert_eq!(c.id, external_id(new).unwrap());
                let event = &kinds[&c.monstats][&c.clip].0[0];
                assert!(crosses(c, None, event.time));
                assert!(!crosses(c, Some(&(c.clip.clone(), c.t)), event.time));
            }
        }
    }

    #[test]
    fn installed_reused_summon_id_drops_the_old_generations_pose_wait() {
        for arrival in ARRIVALS {
            let kinds = catalogue(arrival);
            let mut store = ExternalUnits::default();
            let mut gate = Activation::default();
            let old = server_key(1, 83).unwrap();
            let new = server_key(2, 83).unwrap();
            let mut waits = Vec::new();
            let mut stage = |store: &ExternalUnits, key| {
                let (clips, _) = external_clips_from_store(&kinds, store, &mut gate, true);
                assert_eq!(clips.len(), 1);
                let c = &clips[0];
                assert_eq!(c.id, external_id(key).unwrap());
                let event = &kinds[&c.monstats][&c.clip].0[0];
                assert!(crosses(c, None, event.time));
                PoseWait {
                    unit: c.id,
                    clip: c.clip.clone(),
                    event: 0,
                    bone: event.bone.clone(),
                }
            };
            assert!(store.set(old, actor(arrival)));
            let first = stage(&store, old);
            assert!(queue_pose_wait(&mut waits, first.clone()));
            // Replace the actor between draws, keeping the server ID, clip and bone.
            assert!(store.remove(old));
            assert!(store.set(new, actor(arrival)));
            let next = stage(&store, new);
            assert_ne!(first.unit, next.unit);
            assert_eq!(first.clip, next.clip);
            assert_eq!(first.bone, next.bone);
            let drawn = BTreeMap::from([(next.unit, next.clip.clone())]);
            let (ready, lost) = take_pose_waits(&mut waits, &drawn, &|_, _| true);
            assert!(ready.is_empty() && waits.is_empty());
            assert_eq!(lost, 1);
            assert!(queue_pose_wait(&mut waits, next.clone()));
            let posed = |unit: u64, bone: &str| unit == next.unit && bone == next.bone.as_str();
            let (ready, lost) = take_pose_waits(&mut waits, &drawn, &posed);
            assert_eq!(lost, 0);
            assert_eq!(ready, vec![next]);
            assert!(waits.is_empty());
        }
    }

    #[test]
    fn installed_neutral_then_action_starts_once_per_generation() {
        for arrival in ARRIVALS {
            let kinds = catalogue(arrival);
            let mut store = ExternalUnits::default();
            let mut gate = Activation::default();
            let mut prev = None;
            let mut actor = actor(arrival);
            let summon = actor.mode;
            let mut starts = |spawn, unit: &ExternalUnit| {
                let key = server_key(spawn, 83).unwrap();
                if spawn > 1 {
                    store.remove(server_key(1, 83).unwrap());
                }
                assert!(store.set(key, unit.clone()));
                let (clips, facings) = external_clips_from_store(&kinds, &store, &mut gate, true);
                let Some(clip) = clips.first() else {
                    prev = None;
                    return false;
                };
                assert_eq!(clips.len(), 1);
                assert_eq!(clip.id, external_id(key).unwrap());
                assert_eq!(clip.world, unit.pos);
                assert_eq!(facings[&clip.id], 0.5);
                let event = &kinds[&clip.monstats][&clip.clip].0[0];
                let prior = prev.replace((clip.id, (clip.clip.clone(), clip.t)));
                let last = prior.as_ref().filter(|(id, _)| *id == clip.id).map(|(_, seen)| seen);
                crosses(clip, last, event.time)
            };
            actor.mode = UnitMode::Neutral;
            assert!(!starts(1, &actor));
            actor.mode = summon;
            assert!(starts(1, &actor));
            assert!(!starts(1, &actor));
            actor.clip_t = 0.08;
            assert!(!starts(1, &actor));
            actor.clip_t = 0.;
            assert!(!starts(1, &actor));
            actor.mode = UnitMode::Neutral;
            assert!(!starts(1, &actor));
            actor.mode = summon;
            assert!(!starts(1, &actor));
            assert!(starts(2, &actor));
            assert_eq!(gate.seen.len(), 1);
        }
    }

    #[test]
    fn installed_activation_loss_cancels_wait_without_rearming() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static NEGOTIATED: AtomicBool = AtomicBool::new(false);
        for arrival in ARRIVALS {
            let kinds = catalogue(arrival);
            let mut store = ExternalUnits::default();
            let key = server_key(3, 19).unwrap();
            assert!(store.set(key, actor(arrival)));
            let native = Native::new();
            let frame =
                || native.with_activation(|gate, active| external_clips_from_store(&kinds, &store, gate, active).0);
            assert!(frame().is_empty());
            assert!(native.register(|| NEGOTIATED.load(Ordering::Relaxed)));
            assert!(!native.register(|| true));
            assert!(native.registered() && !native.active());
            NEGOTIATED.store(true, Ordering::Relaxed);
            let clips = frame();
            let c = &clips[0];
            let ev = &kinds[&c.monstats][&c.clip].0[0];
            assert!(crosses(c, None, ev.time));
            let mut waits = Vec::new();
            let wait = PoseWait {
                unit: c.id,
                clip: c.clip.clone(),
                event: 0,
                bone: ev.bone.clone(),
            };
            assert!(queue_pose_wait(&mut waits, wait.clone()));
            assert!(!queue_pose_wait(&mut waits, wait));
            let drawn = || frame().into_iter().map(|c| (c.id, c.clip)).collect::<BTreeMap<_, _>>();
            let (late, lost) = take_pose_waits(&mut waits.clone(), &drawn(), &|_, _| true);
            assert_eq!((late.len(), lost), (1, 0));
            NEGOTIATED.store(false, Ordering::Relaxed);
            let (late, lost) = take_pose_waits(&mut waits, &drawn(), &|_, _| true);
            assert_eq!((late.len(), lost), (0, 1));
            assert!(waits.is_empty());
            let mut inactive = Activation::default();
            assert!(
                external_clips_from_store(&kinds, &store, &mut inactive, false)
                    .0
                    .is_empty()
            );
            NEGOTIATED.store(true, Ordering::Relaxed);
            assert!(drawn().is_empty());
            assert!(
                external_clips_from_store(&kinds, &store, &mut inactive, true)
                    .0
                    .is_empty()
            );
            NEGOTIATED.store(false, Ordering::Relaxed);
        }
    }

    #[test]
    fn installed_wrong_pose_late_reveal_and_unrelated_loops() {
        let arrival = ARRIVALS[2];
        let kinds = catalogue(arrival);
        let mut store = ExternalUnits::default();
        let mut gate = Activation::default();
        let mut unit = actor(arrival);
        let key = server_key(1, 91).unwrap();
        unit.facing = None;
        assert!(store.set(key, unit.clone()));
        let draw = |store: &ExternalUnits, gate: &mut Activation| {
            external_clips_from_store(&kinds, store, gate, true).0
        };
        assert!(draw(&store, &mut gate).is_empty());
        unit.facing = Some(0.);
        unit.mode = UnitMode::Skill1;
        assert!(store.set(key, unit.clone()));
        assert!(draw(&store, &mut gate).is_empty());
        unit.mode = UnitMode::Skill3;
        unit.clip_t = super::super::FIRST_SIGHT_S + 0.01;
        assert!(store.set(key, unit.clone()));
        store.set_clip(key, Some("skill1"));
        assert!(draw(&store, &mut gate).is_empty());
        store.set_clip(key, None);
        let mut clips = draw(&store, &mut gate);
        let c = &mut clips[0];
        let ev = &kinds[&c.monstats][&c.clip].0[0];
        assert!(!crosses(c, None, ev.time));
        let seen = (c.clip.clone(), c.t);
        let prev = Some(&seen);
        c.t = 0.;
        assert!(!crosses(c, prev, ev.time));
        unit.facing = None;
        assert!(store.set(key, unit.clone()));
        assert!(draw(&store, &mut gate).is_empty());
        unit.facing = Some(0.);
        unit.clip_t = 0.;
        assert!(store.set(key, unit));
        assert!(draw(&store, &mut gate).is_empty());
        c.monstats = format!("{EXT_PREFIX}ordinary");
        assert!(crosses(c, prev, ev.time));
    }

    fn read(path: &str) -> Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require()
            .read_io(path)
            .map_err(|e| format!("{path}: {e}"))
    }

    type Row = BTreeMap<String, String>;

    fn row<'a>(rows: &'a [Row], field: &str, value: &str) -> &'a Row {
        one(rows.iter().filter(|r| r[field] == value), field).unwrap()
    }

    #[test]
    fn installed_arrivals_follow_only_the_summon_clip() {
        let skills = tsv_rows(&read("data/global/excel/skills.txt").unwrap());
        let monsters = tsv_rows(&read("data/global/excel/monstats.txt").unwrap());
        let map = json_of(&read, "data/hd/character/monsters.json").unwrap();
        let cases = [
            ("373", "742", "S1", "skill1", "goatman"),
            ("376", "743", "S1", "skill1", "tainted"),
            ("377", "744", "S3", "skill3", "defiler"),
        ];
        for (arrival, (id, class, token, clip, suffix)) in ARRIVALS.into_iter().zip(cases) {
            let skill = row(&skills, "*Id", id);
            assert_eq!(skill["charclass"], "war");
            assert_eq!(skill["pettype"], "demon");
            assert_eq!(skill["summon"], arrival.monster);
            assert_eq!(skill["summode"], token);
            assert_eq!(row(&monsters, "*hcIdx", class)["Id"], arrival.monster);
            assert_eq!(map[arrival.monster], arrival.monster);
            let mode = crate::map_external_units::mode_from_monmode(arrival.mode).unwrap();
            assert_eq!(mode.token(), token);
            let (plan, clips) = load(&read, arrival, super::super::CLIP_KEY_BASE).unwrap();
            assert_eq!(clips.len(), 1);
            let (events, seconds) = &clips[clip];
            assert_eq!(events.len(), 1);
            let e = &events[0];
            assert_eq!(
                e.program,
                format!("data/hd/vfx/particles/overlays/warlock/summon/vfx_summon_{suffix}.particles")
            );
            assert_eq!(plan.program, e.program);
            assert!(!read(&e.program).unwrap().is_empty());
            assert!(e.time == 0.0 && e.duration == -1.0 && *seconds > 0.0);
            assert!(!e.attach && !e.hard_kill && !e.bone.is_empty());
            assert_eq!((e.offset, e.rotation), ([0.0; 3], [0.0; 3]));
            assert!(e.orient_bone.is_empty() && e.target_bone.is_none());
            assert!(super::super::crossed(None, clip, 0.0, e.time));
            assert!(!super::super::crossed(
                Some(&(clip.to_owned(), 0.0)),
                clip,
                0.04,
                e.time
            ));
            assert!(!super::super::crossed(None, clip, *seconds, e.time));
        }
    }

    #[test]
    fn arrival_needs_native_session_monster_mode_and_matching_clip() {
        for arrival in ARRIVALS {
            let mode = crate::map_external_units::mode_from_monmode(arrival.mode).unwrap();
            assert!(admits(arrival, true, mode, mode.clip()));
            assert!(!admits(arrival, false, mode, mode.clip()));
            assert!(!admits(arrival, true, mode, "neutral"));
            for other in [
                UnitMode::Neutral,
                UnitMode::Dead,
                UnitMode::Cast,
                UnitMode::Skill2,
            ] {
                assert!(!admits(arrival, true, other, mode.clip()));
            }
        }
        let mut machine = serde_json::json!({
            "states": [{"modeId":8, "skillIndex":-1, "stepIndex":0, "loopCount":1,
                        "animationBindings":{"hth":["skill1"]}}],
            "animations": [{"name":"skill1", "filename":"data/hd/character/enemy/example/animation/skill1.animation"}]
        });
        assert!(binding(&machine, 8).is_ok());
        assert!(binding(&machine, 10).is_err());
        machine["states"][0]["animationBindings"]["hth"] = serde_json::json!(["skill1", "skill2"]);
        assert!(binding(&machine, 8).is_err());
    }

    #[test]
    fn ground_needs_the_demons_own_confirmed_state() {
        for monster in ["wargoatman", "warbighead", "warputriddefiler"] {
            assert!(ground_owner(214, monster));
            for state in [196, 207, 215] {
                assert!(!ground_owner(state, monster));
            }
        }
        for monster in ["", "goatman1", "bighead1", "putriddefiler1"] {
            assert!(!ground_owner(214, monster));
        }
    }

    #[test]
    fn installed_monster_init_is_separate_from_cast_and_mastery() {
        let skills = tsv_rows(&read("data/global/excel/skills.txt").unwrap());
        let monsters = tsv_rows(&read("data/global/excel/monstats.txt").unwrap());
        let voices = tsv_rows(&read("data/global/excel/monsounds.txt").unwrap());
        let sounds = tsv_rows(&read("data/global/excel/sounds.txt").unwrap());
        let states = tsv_rows(&read("data/global/excel/states.txt").unwrap());
        let overlays = tsv_rows(&read("data/global/excel/overlay.txt").unwrap());
        for (id, label) in [("373", "Khazra"), ("376", "Tainted"), ("377", "Defiler")] {
            let skill = row(&skills, "*Id", id);
            let monster = row(&monsters, "Id", &skill["summon"]);
            let init = &row(&voices, "Id", &monster["MonSound"])["Init"];
            assert_eq!(init, &format!("Warlock_Skill_Summon_{label}_03"));
            assert_eq!(skill["stsound"], format!("Warlock_Skill_Cast_{label}_03"));
            assert_eq!(row(&sounds, "Sound", init)["Group Size"], "3");
            assert_eq!(row(&sounds, "Sound", &skill["stsound"])["Group Size"], "4");
            for variant in ["03", "01", "02"] {
                let v = row(&sounds, "Sound", &format!("Warlock_Skill_Summon_{label}_{variant}"));
                assert_ne!(v["Loop"], "1");
                assert_eq!(v["Channel"], "sfx/player-skills_hd");
                let path = v["FileName"].replace('\\', "/").to_ascii_lowercase();
                assert!(
                    read(&format!("data/hd/global/sfx/{path}"))
                        .unwrap()
                        .starts_with(b"fLaC")
                );
            }
            assert_eq!(skill["castoverlay"], "warlock_shadow_cast_2");
            assert_eq!(skill["aurastate"], "warlockdemonground");
        }
        let ground = row(&states, "state", "warlockdemonground");
        assert_eq!(ground["*ID"], "214");
        assert_eq!(row(&overlays, "overlay", &ground["overlay1"])["*ID"], "304");
        assert_eq!(ground["aura"], "1");
        assert_eq!(ground["overlay1"], GROUND.name);
        assert_eq!(GROUND.id, 304);
        let entity = json_of(&read, GROUND.definition).unwrap();
        let path = component(&entity, "VfxDefinitionComponent", "filename").unwrap();
        assert!(path.ends_with("/vfx_summon_ground.particles") && !read(path).unwrap().is_empty());
        let mastery = row(&skills, "*Id", "374");
        assert_eq!(mastery["passive"], "1");
        assert_eq!(mastery["passivestate"], "demonic_mastery");
        for key in ["summon", "summode", "castoverlay", "aurastate", "stsound", "dosound"] {
            assert!(mastery[key].is_empty(), "{key}");
        }
        let state = row(&states, "state", &mastery["passivestate"]);
        assert_eq!(state["*ID"], "196");
        assert_eq!(state["nosend"], "1");
    }
}
