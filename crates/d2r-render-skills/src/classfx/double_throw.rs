//! The Barbarian's Double Throw (140) thrown weapons.
//!
//! SOURCE (D2MOO `SkillBar.cpp` `SKILLS_SrvDo074_DoubleThrow`, legacy code reconstruction of 1.14d; D2R parity
//! HYPOTHESIS): each do frame of the skill's sequence creates one missile of the weapon the frame uses
//! (`PLAYER_GetWeaponForSkill`): the weapons.txt `missiletype` of that item (missiles.txt `*ID`), through the classic
//! default creation `SKILLS_CreateMissileAtOffset` (a throwing potion takes `CreateMissileFromOrigin`, as Throw). The client do (`cltdofunc` 42) has no public reconstruction; the 1.14d server does not echo the caster's
//! own missiles, so the local client draws them itself (as Grim Ward's client do 41).
//!
//! The HD clips `<pose>_doublethrow` carry two `AnimationReleasePoint` events, one per hand (combined.timelines,
//! SOURCE): each release starts the missile of the weapon in that hand (`R_weapon_attach`: the right arm,
//! `L_weapon_attach`: the left arm). The hand weapons come from the connected client's confirmed equipment
//! ([`set_arms`]).
//!
//! Each missile starts at its own hand's release bone, sampled at its release time (`cast_context` hands the
//! offsets over, [`set_hand_rels`]). Its missiles.txt `TravelSound` plays at its start ([`push_travel`]).
//! Open (listed in the policies): the item-specific HD missile models (missiles.json maps `throwaxe` to `missile_hand_axe` for every throwing axe;
//! the installed `balanced_axe_missile` definition is not referenced by the map: UNRESOLVED). Off switch:
//! `D2R_DOUBLE_THROW=0`.
use super::{Read, int, json_of, tsv_rows};
use crate::map_particles::cast::{self, Creation, MissilePlan, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
use crate::map_particles::hitend::UnitFlight;
use crate::map_particles::castapi::{unit_sub, CastInput, CastSkill, Straight, EffectUnit};
use d2r_game::missile_collision::MissileRow;
use d2r_game::skills::Tsv;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub(crate) const ID: u32 = 140;
const OFF_ENV: &str = "D2R_DOUBLE_THROW";
const WEAPONS_TXT: &str = "data/global/excel/weapons.txt";
/// Classic missile clock (Range frames per second).
const CLASSIC_HZ: f32 = 25.0;
pub(super) static SKILL: DoubleThrow = DoubleThrow;

const SOURCES: &[&str] = &[
    "wiki/Skills/Barbarian/140-Double Throw.md",
    "D2MOO SkillBar.cpp SKILLS_SrvDo074_DoubleThrow (legacy code reconstruction)",
    "installed weapons.txt missiletype, missiles.txt, missiles.json, combined.timelines <pose>_doublethrow",
];

pub struct DoubleThrow;

/// The thrown missile of each weapon code and the collision rows of the planned missiles (filled by the plan).
#[derive(Default)]
struct Source {
    missile_of: BTreeMap<String, String>,
    rows: BTreeMap<String, MissileRow>,
    /// missiles.txt `TravelSound` of each planned thrown missile (`throwaxe` -> `weapon_throw_1`).
    travel: BTreeMap<String, String>,
    /// Thrown missiles whose HD definition is a model without a particle program (`throwknife` ->
    /// `missile_dagger`, javelins), drawn by `modelmissile`: missiles.txt Vel and Range.
    model: BTreeMap<String, (i32, i32)>,
}

/// A thrown model missile of a spawned Double Throw, launched on the frame clock (`take_model_launches`).
pub(crate) struct ModelLaunch {
    pub missile: String,
    pub origin: [f32; 3],
    pub dir: [f32; 3],
    pub speed: f32,
    pub life_s: f32,
    /// Seconds after the cast attach (the hand's release time from the first release).
    pub delay_s: f32,
    /// Ends the flight at the first monster (thrown weapons).
    pub contact: Option<Box<UnitFlight>>,
    pub caster: Option<u32>,
}
static MODEL_LAUNCHES: Mutex<Vec<ModelLaunch>> = Mutex::new(Vec::new());

/// Queue one model missile launch of another skill (Multiple Shot arrows, javelins) on the
/// same frame clock. `delay_s` counts from the frame that takes the queue (the cast's attach). False when full.
pub(crate) fn push_model_launch(missile: &str, origin: [f32; 3], dir: [f32; 3], speed: f32, life_s: f32, delay_s: f32) -> bool {
    push_contact_launch(missile, origin, dir, speed, life_s, delay_s, None, context_caster())
}

/// [`push_model_launch`] of an arrow or bolt: it ends at the monster it hits unless the caster's pierce carries it on.
#[allow(clippy::too_many_arguments)]
pub(crate) fn push_arrow_launch(row: Option<&MissileRow>, skill: &str, skill_id: u32, missile: &str, origin: [f32; 3], dir: [f32; 3], speed: f32, life_s: f32, delay_s: f32) -> bool {
    let caster = context_caster();
    let contact = row.and_then(|row| UnitFlight::weapon(row, life_s, skill, skill_id, pierce_of(caster, false)));
    push_contact_launch(missile, origin, dir, speed, life_s, delay_s, contact, caster)
}

#[allow(clippy::too_many_arguments)]
fn push_contact_launch(missile: &str, origin: [f32; 3], dir: [f32; 3], speed: f32, life_s: f32, delay_s: f32, contact: Option<Box<UnitFlight>>, caster: Option<u32>) -> bool {
    MODEL_LAUNCHES.lock().is_ok_and(|mut q| {
        let room = q.len() < 256;
        if room {
            q.push(ModelLaunch { missile: missile.to_string(), origin, dir, speed, life_s, delay_s, contact, caster });
        }
        room
    })
}

/// `D2R_DOUBLE_THROW_HIDE_END=0` keeps a thrown particle weapon ticking after its range end (the former
/// look: the axe spun in place until the after-range cap).
pub(crate) fn hide_at_range_end() -> bool {
    std::env::var("D2R_DOUBLE_THROW_HIDE_END").map_or(true, |v| v.trim() != "0")
}

/// The local hero's confirmed hand weapon codes, [right arm, left arm].
pub(crate) fn arms() -> [Option<String>; 2] {
    ARMS.lock().map(|a| a.clone()).unwrap_or_default()
}

/// A missiles.txt `TravelSound` cue of another skill's model missile, `after_cast_s` after
/// the attach (the same connected-client sound queue as the thrown weapons; `D2R_DOUBLE_THROW_SOUND=0` off).
pub(crate) fn queue_travel(sound: &str, after_cast_s: f32) {
    if std::env::var(SOUND_OFF_ENV).is_ok_and(|v| v.trim() == "0") {
        return;
    }
    if let Ok(mut q) = TRAVEL.lock() {
        if q.len() < 64 {
            q.push((after_cast_s.max(0.), sound.to_string()));
        }
    }
}

/// Whether a model missile launch waits for [`take_model_launches`].
pub(crate) fn model_launches_pending() -> bool {
    MODEL_LAUNCHES.lock().is_ok_and(|q| !q.is_empty())
}

/// The thrown model missiles spawned since the last call.
pub(crate) fn take_model_launches() -> Vec<ModelLaunch> {
    MODEL_LAUNCHES.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}
static SOURCE: Mutex<Option<Arc<Source>>> = Mutex::new(None);

/// The local hero's weapon codes, [right arm, left arm] (connected client, confirmed equipment).
static ARMS: Mutex<[Option<String>; 2]> = Mutex::new([None, None]);

/// The local hero's confirmed hand weapons (weapons.txt `code`), right arm then left arm.
pub fn set_arms(right: Option<&str>, left: Option<&str>) {
    if let Ok(mut arms) = ARMS.lock() {
        *arms = [right.map(str::to_string), left.map(str::to_string)];
    }
}

/// The other players' hand items, [right arm, left arm], by unit id.
static OTHER_ARMS: Mutex<BTreeMap<u32, [Option<String>; 2]>> = Mutex::new(BTreeMap::new());

/// The worn items (code, body location) of another player about to cast.
pub fn set_other_worn(id: u32, worn: &[(String, String)]) {
    let arm = |at: &str| worn.iter().find(|(_, location)| location == at).map(|(code, _)| code.trim().to_string());
    if let Ok(mut arms) = OTHER_ARMS.lock() {
        arms.insert(id, [arm("rarm"), arm("larm")]);
    }
}

/// Pierce chance in percent of the local hero (None) and the other players: [any missile, more for thrown weapons].
static PIERCE: Mutex<BTreeMap<Option<u32>, [i32; 2]>> = Mutex::new(BTreeMap::new());

/// The known pierce chance of the local hero (None) or another player.
pub fn set_pierce(player: Option<u32>, any: i32, thrown: i32) {
    if let Ok(mut p) = PIERCE.lock() {
        p.insert(player, [any, thrown]);
    }
}

/// The pierce chance of a caster (`Caster::other`), 0 when it is not known.
pub(crate) fn pierce_of(caster: Option<u32>, thrown: bool) -> i32 {
    let [any, more] = PIERCE.lock().ok().and_then(|p| p.get(&caster.filter(|_| !local_caster(caster))).copied()).unwrap_or_default();
    if thrown { any + more } else { any }
}

/// Forget the players that left.
pub fn retain_other_worn(present: impl Fn(u32) -> bool) {
    if let Ok(mut arms) = OTHER_ARMS.lock() {
        arms.retain(|id, _| present(*id));
    }
}

/// The hand items of a caster (`Caster::other`), [right arm, left arm].
pub(crate) fn arms_of(caster: Option<u32>) -> [Option<String>; 2] {
    match caster.filter(|_| !local_caster(caster)) {
        Some(id) => OTHER_ARMS.lock().ok().and_then(|arms| arms.get(&id).cloned()).unwrap_or_default(),
        None => arms(),
    }
}

/// The connected local hero's unit id + 1 (0: none). The connected client draws its own hero's casts through the
/// other-player cast path (`other_casts::local`), so the caster id alone does not say "local".
static LOCAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The caster of the last cast context (`Caster::other`), read by its spawn.
static CONTEXT_CASTER: Mutex<Option<Option<u32>>> = Mutex::new(None);

/// The local hero's unit id, before its cast is attached.
pub fn set_local(id: u32) {
    LOCAL.store(u64::from(id) + 1, std::sync::atomic::Ordering::Relaxed);
}

/// Whether a caster (`Caster::other`: None = the viewer avatar) is the local hero.
pub(crate) fn local_caster(other: Option<u32>) -> bool {
    other.map_or(true, |id| LOCAL.load(std::sync::atomic::Ordering::Relaxed) == u64::from(id) + 1)
}

/// The caster of the cast context about to spawn.
pub fn set_context_caster(other: Option<u32>) {
    if let Ok(mut c) = CONTEXT_CASTER.lock() {
        *c = Some(other);
    }
}

pub(crate) fn context_caster() -> Option<u32> {
    CONTEXT_CASTER.lock().ok().and_then(|c| *c).unwrap_or(None)
}

/// The TravelSound cues of the local hero's thrown missiles: (seconds after the attach, sounds.txt name).
static TRAVEL: Mutex<Vec<(f32, String)>> = Mutex::new(Vec::new());
const SOUND_OFF_ENV: &str = "D2R_DOUBLE_THROW_SOUND";

/// A thrown missile of the LOCAL hero's Double Throw was attached; it
/// starts `after_cast_s` later. SOURCE (missiles.txt): the missile's `TravelSound` plays when the missile is created
/// (classic missile creation starts the travel sound), so the cue is the missile row's TravelSound at its start.
/// Another player's cast is not queued. The local hero's casts come through the other
/// player path in the connected client, so "local" is the id of [`set_local`]. `D2R_DOUBLE_THROW_SOUND=0` off.
pub(crate) fn push_travel(skill: u32, caster: Option<u32>, missile: &str, after_cast_s: f32) {
    if skill != ID || !local_caster(caster) {
        return;
    }
    if !on() || std::env::var(SOUND_OFF_ENV).is_ok_and(|v| v.trim() == "0") {
        println!("906 double throw: travel cue of {missile:?} off");
        return;
    }
    let Some(sound) = SOURCE.lock().ok().and_then(|s| s.as_ref().and_then(|s| s.travel.get(missile).cloned())) else {
        println!("906 double throw: thrown missile {missile:?} has no TravelSound row; no cue");
        return;
    };
    if let Ok(mut q) = TRAVEL.lock() {
        if q.len() < 64 {
            println!("906 double throw: travel cue {sound} of {missile} in {after_cast_s:.3} s");
            q.push((after_cast_s.max(0.), sound));
        }
    }
}

/// The thrown-missile TravelSound cues queued since the last call.
pub fn take_travel() -> Vec<(f32, String)> {
    TRAVEL.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

fn text<'a>(row: &'a BTreeMap<String, String>, column: &str) -> &'a str {
    row.get(column).map(|s| s.trim()).unwrap_or("")
}

/// weapons.txt code -> thrown missile name (missiletype -> missiles.txt `*ID`), throwing potions (`tpot`) left out.
pub(super) fn missile_of(weapons: &[BTreeMap<String, String>], missiles: &[BTreeMap<String, String>]) -> BTreeMap<String, String> {
    let by_id: BTreeMap<i32, &str> = missiles.iter().filter_map(|r| Some((int(r, "*ID")?, text(r, "Missile")))).collect();
    weapons
        .iter()
        .filter(|w| text(w, "type") != "tpot")
        .filter_map(|w| {
            let id = int(w, "missiletype").filter(|&id| id > 0)?;
            let name = by_id.get(&id).filter(|n| !n.is_empty())?;
            Some((text(w, "code").to_string(), name.to_string()))
        })
        .filter(|(code, _)| !code.is_empty())
        .collect()
}

/// The hand of a release bone: 0 right arm, 1 left arm.
fn hand(bone: &str) -> Option<usize> {
    if bone.starts_with("R_") {
        Some(0)
    } else if bone.starts_with("L_") {
        Some(1)
    } else {
        None
    }
}

/// The clip's release points in time order (combined.timelines).
fn releases(timelines: &serde_json::Value, clip: &str) -> Vec<cast::Release> {
    let mut out: Vec<cast::Release> = timelines["timelines"][clip]["animationEvents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["type"] == "AnimationReleasePoint")
        .filter_map(|e| {
            let p = |n: &str| e["eventParams"].as_array().into_iter().flatten().find(|p| p["parameterName"] == n).map(|p| &p["value"]);
            let offset = p("offset").map_or([0.; 3], |v| ["x", "y", "z"].map(|c| v[c].as_f64().unwrap_or(0.) as f32));
            Some(cast::Release {
                time: e["eventTimestamp"].as_f64()? as f32,
                bone: p("boneName").and_then(serde_json::Value::as_str).unwrap_or("").to_string(),
                offset,
            })
        })
        .collect();
    out.sort_by(|a, b| a.time.total_cmp(&b.time));
    out
}

/// The release bone offsets (from the cast origin) of the last Double Throw cast context, one per release point in
/// time order (None: the bone did not resolve). Written by `cast_context` right before the spawn of that cast.
static HAND_RELS: Mutex<Vec<Option<[f32; 3]>>> = Mutex::new(Vec::new());

/// Every release point of a Double Throw clip (empty for other skills).
pub(crate) fn hand_releases(skill: u32, timelines: &serde_json::Value, clip: &str) -> Vec<cast::Release> {
    if skill == ID && on() { releases(timelines, clip) } else { Vec::new() }
}

/// The sampled release bone offsets of [`hand_releases`].
pub(crate) fn set_hand_rels(rels: Vec<Option<[f32; 3]>>) {
    if let Ok(mut r) = HAND_RELS.lock() {
        *r = rels;
    }
}

/// The first release point of a Double Throw clip (the clip has one per hand).
pub(crate) fn first_release(skill: u32, timelines: &serde_json::Value, clip: &str) -> Option<cast::Release> {
    (skill == ID && on()).then(|| releases(timelines, clip).into_iter().next()).flatten()
}

impl CastSkill for DoubleThrow {
    fn id(&self) -> u32 {
        ID
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_DOUBLE_THROW=0"))
    }
    /// Model-missile hands (thrown knives, javelins) are drawn by the scene model instances, not as cast units.
    fn units_later(&self) -> bool {
        true
    }
    /// Plan: the `throwaxe` flight (else the first thrown missile that resolves); subs (Unit): every other thrown
    /// weapon missile whose HD program resolves.
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skills.iter().find(|r| int(r, "*Id") == Some(ID as i32)).ok_or("skills.txt has no row 140")?;
        if int(s, "srvdofunc") != Some(74) || int(s, "cltdofunc") != Some(42) {
            return Err(format!("Double Throw srvdofunc {:?} / cltdofunc {:?}, the port is 74 / 42", int(s, "srvdofunc"), int(s, "cltdofunc")));
        }
        let name = text(s, "skill").to_string();
        let missile_bytes = read(MISSILES_TXT)?;
        let missiles = tsv_rows(&missile_bytes);
        let weapons = tsv_rows(&read(WEAPONS_TXT)?);
        let missile_of = missile_of(&weapons, &missiles);
        let map = json_of(read, MISSILES_JSON)?;
        let table = Tsv::parse(&missile_bytes);
        let mut names: Vec<&str> = missile_of.values().map(String::as_str).collect();
        names.sort_unstable();
        names.dedup();
        // throwaxe first: the root plan of the catalogue line
        names.sort_by_key(|n| *n != "throwaxe");
        let mut plans = Vec::new();
        let mut rows = BTreeMap::new();
        let mut travel = BTreeMap::new();
        let mut missing = Vec::new();
        let mut model = BTreeMap::new();
        let mut model_rows = Vec::new();
        for missile in names {
            let Some(row) = missiles.iter().find(|r| text(r, "Missile") == missile) else { continue };
            if !text(row, "TravelSound").is_empty() {
                travel.insert(missile.to_string(), text(row, "TravelSound").to_string());
            }
            match cast::missile_unit_plan(read, &map, row, ID, &name, Creation::Single, 0) {
                Ok(plan) => {
                    if let Some(r) = MissileRow::find(&table, missile) {
                        rows.insert(missile.to_string(), r);
                    }
                    plans.push(plan);
                }
                // Double Throw must present both weapons, including a throwing axe paired with a throwing
                // knife. A thrown weapon whose HD definition is a model without a program (missile_dagger.json,
                // javelin.json) is a model missile (modelmissile, the plain arrow rule).
                Err(e) => match super::super::map_particles::castapi::modelmissile::model_rows(read, &[missile.to_string()]).pop().map(|r| r.1) {
                    Some(Ok(m)) => {
                        if let Some(r) = MissileRow::find(&table, missile) {
                            rows.insert(missile.to_string(), r);
                        }
                        model.insert(missile.to_string(), (m.vel, m.range));
                        println!("906 double throw: thrown missile {missile} -> model missile {} ({}); particle plan: {e}", m.entity, m.model);
                        model_rows.push(m);
                    }
                    Some(Err(m)) => missing.push(format!("{missile}: {e}; model: {m}")),
                    None => missing.push(format!("{missile}: {e}")),
                },
            }
        }
        super::super::map_particles::castapi::modelmissile::add_thrown_rows(model_rows);
        if !missing.is_empty() {
            eprintln!("double throw: thrown missiles not planned: {}", missing.join("; "));
        }
        let mut plans = plans.into_iter();
        let mut plan = plans.next().ok_or("no thrown weapon missile resolves")?;
        plan.subs.extend(plans.map(unit_sub));
        *SOURCE.lock().map_err(|_| "Double Throw source lock poisoned")? = Some(Arc::new(Source { missile_of, rows, travel, model }));
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            if !on() {
                return Err("turned off by D2R_DOUBLE_THROW=0".to_string());
            }
            let source = SOURCE.lock().ok().and_then(|s| s.clone()).ok_or("Double Throw source unavailable")?;
            let caster = context_caster();
            let arms = arms_of(caster);
            if arms.iter().all(Option::is_none) {
                return Err("Double Throw: no confirmed hand weapon".into());
            }
            let timelines = super::timelines(ID).ok_or("Double Throw release points WITHHELD")?;
            let releases = releases(&timelines, &cast.clip);
            if releases.is_empty() {
                return Err(format!("clip {}: no AnimationReleasePoint", cast.clip));
            }
            let first = releases[0].time;
            let hand_rels = HAND_RELS.lock().map(|r| r.clone()).unwrap_or_default();
            let plan_of = |missile: &str| std::iter::once(plan).chain(plan.subs.iter().map(|s| &s.plan)).find(|p| p.missile == missile);
            let mut units = Vec::new();
            let mut skipped = Vec::new();
            let mut launched = 0usize;
            for (k, release) in releases.iter().enumerate() {
                let hand = hand(&release.bone).unwrap_or(k % 2);
                // PLAYER_GetWeaponForSkill: the hand of this do frame, else the other hand's weapon
                let Some(code) = arms[hand].as_deref().or(arms[1 - hand].as_deref()) else {
                    skipped.push(format!("{}: no hand weapon", release.bone));
                    continue;
                };
                if let Some(missile) = super::throw::potion_of(code) {
                    let delay_s = cast.release.time.max(0.) + release.time - first;
                    let release_rel = hand_rels.get(k).copied().flatten().or(cast.release_rel);
                    let route = format!("Double Throw {}", release.bone);
                    launched += usize::from(super::throw::queue(super::throw::ThrowLaunch { missile, weapon: false, origin: cast.origin, target: cast.target, delay_s, release_rel, pierce: 0, caster, route }));
                    continue;
                }
                let Some(missile) = source.missile_of.get(code) else {
                    skipped.push(format!("{}: weapon {code} has no thrown missile", release.bone));
                    continue;
                };
                let dir = cast.facing;
                if let Some(&(vel, range)) = source.model.get(missile) {
                    // model missile: launched on the frame clock; HOST POLICY: from the cast origin (the
                    // modelmissile rule: ground + entity offset; its release-point track is not ported)
                    let speed = crate::map_monster_missile::speed_world_per_s(vel);
                    let mut life_s = range as f32 / CLASSIC_HZ;
                    if let (Some(grid), Some(row)) = (cast.grid.as_ref(), source.rows.get(missile)) {
                        let contact = cast::trace_dirs(grid, row, cast.origin, &[dir]).into_iter().next();
                        life_s = cast::wall_range_s(contact.as_ref(), life_s);
                    }
                    let delay_s = cast.release.time.max(0.) + release.time - first;
                    let contact = source.rows.get(missile).and_then(|row| UnitFlight::weapon(row, life_s, "Double Throw", ID, pierce_of(caster, true)));
                    if let Ok(mut q) = MODEL_LAUNCHES.lock() {
                        q.push(ModelLaunch { missile: missile.clone(), origin: cast.origin, dir, speed, life_s, delay_s, contact, caster });
                        launched += 1;
                    }
                    // Model-missile hands (throwing knives, javelins) emit no CastFx unit, so queue their
                    // missiles.txt TravelSound at the exact hand release timestamp directly.
                    push_travel(ID, caster, missile, delay_s);
                    println!("906 double throw: {} throws {code} -> {missile} (model missile) in {delay_s:.3} s, {speed:.1} world/s for {life_s:.2} s", release.bone);
                    continue;
                }
                let Some(p) = plan_of(missile) else {
                    skipped.push(format!("{}: thrown missile {missile} not planned", release.bone));
                    continue;
                };
                let mut unit = EffectUnit::missile(p, cast, cast.origin, dir, release.time - first);
                if std::env::var("D2R_CAST_TRACK").as_deref() != Ok("0") {
                    // each missile starts at its own hand's release bone (sampled at that release time); the first
                    // release is the cast's own release point
                    let rel = if k == 0 { cast.release_rel } else { hand_rels.get(k).copied().flatten().or(cast.release_rel) };
                    unit.track = p.track_transition.filter(|&t| t > 0.).zip(rel);
                }
                if let (Some(grid), Some(row)) = (cast.grid.as_ref(), source.rows.get(missile)) {
                    let contact = cast::trace_dirs(grid, row, cast.origin, &[dir]).into_iter().next();
                    unit.life_s = cast::wall_range_s(contact.as_ref(), unit.life_s);
                }
                unit.motion = Arc::new(Straight { dir, speed: p.speed_world_per_s, range_s: unit.life_s });
                unit.running_for_life = unit.life_s < p.range_s();
                // Hide the axe at range end to prevent spinning in place until the after-range cap. The
                // classic missile is removed when its frames run out (redivivus Missile.cpp MISSILE_CltDoFn01 ->
                // MISSILE_ClientHitExplode -> RemoveObjectFromServerObjectTable; throwaxe has no ExplosionMissile).
                unit.hide_at_end = hide_at_range_end();
                unit.label = format!("Double Throw {}", if hand == 0 { "right" } else { "left" });
                if k == 0 {
                    unit.policies.push(format!(
                        "Double Throw (SOURCE D2MOO SKILLS_SrvDo074_DoubleThrow): one missile per release point of {} ({} releases), each from the weapons.txt missiletype of that hand's confirmed weapon (right {:?}, left {:?}) -> {missile}; classic default creation toward the target; each missile starts at its own release bone ({}) sampled at its release time; {OFF_ENV}=0 off",
                        cast.clip, releases.len(), arms[0], arms[1], releases.iter().zip(hand_rels.iter().map(Some).chain(std::iter::repeat(None))).map(|(r, rel)| format!("{} {:.3} s at {:?}", r.bone, r.time, rel.copied().flatten())).collect::<Vec<_>>().join(", ")
                    ));
                }
                units.push(unit);
            }
            if !skipped.is_empty() {
                // one hand that cannot draw no longer withholds the other hand's missile
                println!("906 double throw: hands not drawn: {}", skipped.join("; "));
            }
            if units.is_empty() && launched == 0 {
                return Err(format!("Double Throw: no hand draws ({})", skipped.join("; ")));
            }
            Ok(units)
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[(&str, &str)]) -> BTreeMap<String, String> {
        cells.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn thrown_missiles_follow_weapons_missiletype() {
        let weapons = [
            row(&[("code", "7b8"), ("type", "taxe"), ("missiletype", "35")]),
            row(&[("code", "7ja"), ("type", "jave"), ("missiletype", "1")]),
            row(&[("code", "gpl"), ("type", "tpot"), ("missiletype", "60")]),
            row(&[("code", "axe"), ("type", "axe"), ("missiletype", "")]),
        ];
        let missiles = [row(&[("Missile", "javelin"), ("*ID", "1")]), row(&[("Missile", "throwaxe"), ("*ID", "35")]), row(&[("Missile", "rancidgasepotion"), ("*ID", "60")])];
        let m = missile_of(&weapons, &missiles);
        assert_eq!(m.get("7b8").map(String::as_str), Some("throwaxe"));
        assert_eq!(m.get("7ja").map(String::as_str), Some("javelin"));
        assert!(!m.contains_key("gpl"), "throwing potions fly as Throw's");
        assert!(!m.contains_key("axe"));
        assert_eq!(hand("R_weapon_attach"), Some(0));
        assert_eq!(hand("L_weapon_attach"), Some(1));
    }

    #[test]
    fn another_player_throws_its_own_hand_items() {
        let id = 0x7fff_0001;
        set_other_worn(id, &[("cap".into(), "head".into()), ("jav ".into(), "rarm".into()), ("tax".into(), "larm".into())]);
        assert_eq!(arms_of(Some(id)), [Some("jav".into()), Some("tax".into())]);
        set_pierce(Some(id), 30, 20);
        assert_eq!([pierce_of(Some(id), false), pierce_of(Some(id), true)], [30, 50]);
        retain_other_worn(|other| other != id);
        assert_eq!(arms_of(Some(id)), [None, None]);
    }

    #[test]
    fn double_throw_clips_release_once_per_hand() {
        let t: serde_json::Value = serde_json::json!({"timelines": {"1ss_doublethrow": {"animationEvents": [
            {"type": "AnimationReleasePoint", "eventTimestamp": 0.5333334, "eventParams": [{"parameterName": "boneName", "value": "L_weapon_attach"}]},
            {"type": "AnimationReleasePoint", "eventTimestamp": 0.300000042, "eventParams": [{"parameterName": "boneName", "value": "R_weapon_attach"}]}
        ]}}});
        let r = releases(&t, "1ss_doublethrow");
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].bone, "R_weapon_attach");
        assert!((r[1].time - 0.5333334).abs() < 1e-6);
        assert_eq!(first_release(ID, &t, "1ss_doublethrow").map(|r| r.bone), Some("R_weapon_attach".into()));
        assert!(first_release(2, &t, "1ss_doublethrow").is_none());
    }
}
