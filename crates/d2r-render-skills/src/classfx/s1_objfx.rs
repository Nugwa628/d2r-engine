//! Druid skill1 (S1) timeline effects (druid round 4): the HD `skill1` clip events of the summon and wereform
//! units, played through the diablo SpawnObjectEffect path (`castapi/diabclip.rs`).
//!
//! Source (installed `data/hd/character/enemy/<base>/animation/combined.timelines`, `skill1`):
//! * druidbear (Grizzly 247), 1.467 s: `SetMeshLayerVisibility` 0x40000000 at 0, 1 at 0.5; `SpawnObjectEffect`
//!   `vfx_druidbear_spawn_objectFX.particles` on unitPart `torso`, 1.0 s, hardKill;
//! * spiritwolf (Spirit Wolf 227, Fenris 237), 2.25 s: `SetSingleMeshLayerVisibility` layer 1 hidden and layer
//!   0x40000000 shown for 0.6 s; `SpawnObjectEffect` `vfx_spiritwolf_spawn_objectFX.particles` on `torso`, 1.0 s;
//! * druidhawk (Raven 221), 0.467 s: `SetMeshLayerVisibility` 0x40000000 at 0, 1 at 0.167; `SpawnObjectEffect`
//!   `vfx_druidhawk_ObjectFX_spawn.particles` on `torso`, 0.35 s;
//! * wolf (Werewolf 223), 0.667 s: `SpawnObjectEffect` `vfx_wolf_skill1_objectfx.particles` on `special7` (the hidden
//!   `vfxshell.model`), duration -1; `SpawnVFX` `bear/vfx_bear_skill1_lightFlash.particles` on bone `root`, offset y 2;
//! * bear (Werebear 228), 1.0 s: `SpawnObjectEffect` `vfx_bear_skill1_objectfx.particles` on `special7`
//!   (`ObjectFX.model`), duration 0, no hardKill; the same lightFlash.
//!
//! Summons: skills.txt `summode` S1 spawns the summon in mode skill1 (companions.rs). On the first skill1 play of a new
//! summon the object effects fire with the summon's drawn torso as the context mesh, and the drawn body (render layer
//! 1) is hidden over the clip's visibility windows (SOURCE events; drawing the 0x40000000 layer meshes the events show
//! is not ported). Wereforms: the transform plays the form's skill1 events once at the body swap. HYPOTHESIS: classic
//! D2 converts SC to MONMODE_CAST (D2MOO `D2Common_11014_ConvertShapeShiftedMode`); that the D2R client plays the
//! wereform S1 clip on the transform is an HD client behaviour still to confirm. Our drawn body keeps its idle clip; the
//! object effect is posed from the skill1 clip (HOST POLICY). Duration 0 runs to the clip end (HYPOTHESIS, as -1).
//! The lightFlash `translationOffset` is added in world space (y up; entity-space rotation not applied, HYPOTHESIS).
//! Off switch: `D2R_S1_OBJFX=0`.
use super::ring_presentation::{self, Presentation};
use super::{MissilePlan, Read};
use crate::map_actor::ActorSet;
use crate::map_particles::cast::{self, int, json_of, tsv_rows, SKILLS_TXT};
use crate::map_particles::castapi::diabclip::{
    capture_actor, clip_fx, clip_plan, part_model, register_context, track_at, ClipBoneMotion, ClipFx, ObjFxMotion,
    Step,
};
use crate::map_particles::castapi::{unit_sub, EffectUnit};
use crate::map_units::UnitMode;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const SUMMONS: [u32; 4] = [221, 227, 237, 247];
pub const FORM_SKILLS: [u32; 2] = [223, 228];
const CLIP: &str = "skill1";
const DEATH_CLIP: &str = "death";
/// Ticks a recently-live summon remains tracked after leaving the live list so its `death` clip can fire.
const ABSENT_RETENTION_TICKS: u32 = 600;

/// Pack key of a skill's S1 timeline plan (not a skills.txt row).
pub const fn key(skill: u32) -> u32 {
    0x1300_0300 + skill
}

pub fn on() -> bool {
    crate::map_actor::s1_objfx_on()
}

/// One unit's skill1 timeline: the played events, their translation offsets (bone frame), the clip length and the body-hidden windows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct S1Def {
    pub skill: u32,
    /// HD unit base (`data/hd/character/enemy/<base>.json`).
    pub base: String,
    pub clip_s: f32,
    pub fx: Vec<ClipFx>,
    /// SpawnVFX translationOffset per event index (world space, HYPOTHESIS).
    pub offsets: BTreeMap<usize, [f32; 3]>,
    /// Clip-time windows in which the drawn render layer 1 is hidden.
    pub hidden: Vec<(f32, f32)>,
    pub notes: Vec<String>,
}

impl S1Def {
    pub fn hidden_at(&self, t: f32) -> bool {
        self.hidden.iter().any(|(a, b)| t >= *a && t < *b)
    }
}

#[derive(Clone, Copy, Debug)]
struct SummonTrack {
    skill: u32,
    s1_fired: bool,
    death_fired: bool,
    absent_ticks: u32,
}

static DEFS: Mutex<BTreeMap<u32, S1Def>> = Mutex::new(BTreeMap::new());
/// Summon skill -> `death` timeline object effects and layer-1 hidden windows.
static DEATH_DEFS: Mutex<BTreeMap<u32, S1Def>> = Mutex::new(BTreeMap::new());
/// Wereform state (states.txt) -> the skill key of its definition.
static FORMS: Mutex<BTreeMap<String, u32>> = Mutex::new(BTreeMap::new());
/// Tracked summon unit id -> timeline firing state (kept briefly after death so `death` plays).
static PENDING: Mutex<BTreeMap<u64, SummonTrack>> = Mutex::new(BTreeMap::new());
/// Witnessed transforms of connected players, external unit key
/// (`shapeshift::shape_key`) -> wereform skill, fired once on the form body's next stage.
static FORM_PENDING: Mutex<BTreeMap<u64, u32>> = Mutex::new(BTreeMap::new());

/// The hidden windows of render layer 1 from the visibility events of a clip.
pub fn hidden_windows(clip: &Value, clip_s: f32) -> Vec<(f32, f32)> {
    let mut events: Vec<(f32, f32, &str, BTreeMap<&str, &Value>)> = clip["animationEvents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let kind = e["type"].as_str()?;
            if !matches!(kind, "SetMeshLayerVisibility" | "SetSingleMeshLayerVisibility") {
                return None;
            }
            let p = e["eventParams"].as_array().into_iter().flatten().filter_map(|x| Some((x["parameterName"].as_str()?, &x["value"]))).collect();
            Some((e["eventTimestamp"].as_f64().unwrap_or(0.0) as f32, e["duration"].as_f64().unwrap_or(0.0) as f32, kind, p))
        })
        .collect();
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    let mut hidden_from: Option<f32> = None;
    for (t, d, kind, p) in &events {
        let n = |k: &str| p.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
        if *kind == "SetMeshLayerVisibility" {
            let visible = n("visibleLayers") & 1 != 0;
            match (visible, hidden_from) {
                (false, None) => hidden_from = Some(*t),
                (true, Some(a)) => {
                    out.push((a, *t));
                    hidden_from = None;
                }
                _ => {}
            }
        } else if n("meshRenderLayer") == 1 && p.get("visible").and_then(|v| v.as_bool()) == Some(false) {
            let end = if *d > 0.0 { t + d } else { clip_s };
            out.push((*t, end.min(clip_s)));
        }
    }
    if let Some(a) = hidden_from {
        out.push((a, clip_s));
    }
    out
}

/// Read a unit's skill1 definition: played object effects (with their context model registered for packaging) and
/// SpawnVFX events whose only unported field is the translation offset.
pub fn read_def(read: Read, skill: u32, base: &str) -> Result<S1Def, String> {
    read_clip_def(read, skill, base, CLIP)
}

/// Read one clip (`skill1` or `death`) of a unit's timeline: played object effects, SpawnVFX events, and
/// layer-1 visibility windows.
pub fn read_clip_def(read: Read, skill: u32, base: &str, clip: &str) -> Result<S1Def, String> {
    let path = format!("data/hd/character/enemy/{base}/animation/combined.timelines");
    let tl = json_of(read, &path)?;
    let (fx, clip_s) = clip_fx(&tl, clip).map_err(|e| format!("{path}: {e}"))?;
    let entity_path = format!("data/hd/character/enemy/{base}.json");
    let entity = json_of(read, &entity_path)?;
    let mut def = S1Def { skill, base: base.into(), clip_s, hidden: hidden_windows(&tl["timelines"][clip], clip_s), ..Default::default() };
    for f in fx {
        // clip_fx reads a finite SpawnVFX translationOffset into `translation_offset`. It no
        // longer lists it as unported, so the offset comes from that field.
        if f.kind == "SpawnVFX" && f.unported.is_empty() && f.translation_offset != [0.0; 3] {
            let o = f.translation_offset;
            def.offsets.insert(def.fx.len(), o);
            def.notes.push(format!("{} on {} offset {o:?} (bone world frame, riding the bone)", f.program, f.bone));
        }
        if let Some(w) = f.withheld() {
            def.notes.push(format!("{base} {clip} {w} (WITHHELD)"));
            continue;
        }
        if f.kind == "SpawnObjectEffect" {
            match part_model(&entity, &f.bone) {
                Some(m) => {
                    register_context(&f.program, &m);
                    def.notes.push(format!("{base} {clip} SpawnObjectEffect {} t {} dur {} on {}: context model {m} (SOURCE)", f.program, f.time, f.duration, f.bone));
                }
                None => {
                    def.notes.push(format!("{base} {clip} SpawnObjectEffect {} on {}: no part model in {entity_path} (WITHHELD)", f.program, f.bone));
                    continue;
                }
            }
        } else if f.kind != "SpawnVFX" {
            def.notes.push(format!("{base} {clip} {} {} not ported (WITHHELD)", f.kind, f.program));
            continue;
        }
        def.fx.push(f);
    }
    if !def.hidden.is_empty() {
        def.notes.push(format!("{base} {clip} render layer 1 hidden {:?} (SOURCE visibility events)", def.hidden));
    }
    Ok(def)
}

fn row<'a>(rows: &'a [BTreeMap<String, String>], col: &str, v: &str) -> Option<&'a BTreeMap<String, String>> {
    rows.iter().find(|r| r.get(col).is_some_and(|x| x.trim() == v))
}

/// skills.txt summon -> monstats BaseId, or aurastate -> states.txt gfxclass -> monstats `*hcIdx` Id (forms.rs).
fn base(read: Read, skill: u32) -> Result<(String, Option<String>), String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(skill as i32)).ok_or(format!("skills.txt has no row {skill}"))?;
    let monstats = tsv_rows(&read("data/global/excel/monstats.txt")?);
    if let Some(summon) = s.get("summon").map(|v| v.trim()).filter(|v| !v.is_empty()) {
        let m = row(&monstats, "Id", summon).ok_or(format!("monstats.txt has no row {summon}"))?;
        let base = m.get("BaseId").map(|v| v.trim()).filter(|v| !v.is_empty()).ok_or(format!("monstats {summon}: no BaseId"))?;
        return Ok((base.into(), None));
    }
    let state = s.get("aurastate").map(|v| v.trim()).filter(|v| !v.is_empty()).ok_or(format!("{skill}: no summon / aurastate"))?;
    let states = tsv_rows(&read("data/global/excel/states.txt")?);
    let st = row(&states, "state", state).ok_or(format!("states.txt has no {state}"))?;
    let gfx = st.get("gfxclass").map(|v| v.trim()).unwrap_or("");
    let id = row(&monstats, "*hcIdx", gfx).and_then(|m| m.get("Id")).map(|v| v.trim()).filter(|v| !v.is_empty()).ok_or(format!("{state} gfxclass {gfx} missing in monstats.txt"))?;
    Ok((id.into(), Some(state.into())))
}

/// The S1 timeline plans of the summon and wereform skills (none when off): one plan per skill, the played programs
/// as unit sub-plans.
pub(super) fn plans(read: Read, print: bool) -> Vec<(u32, Result<MissilePlan, String>)> {
    if !on() {
        return Vec::new();
    }
    SUMMONS.iter().chain(FORM_SKILLS.iter()).map(|&skill| {
        let loaded = base(read, skill).and_then(|(base, state)| {
            let def = read_def(read, skill, &base)?;
            if def.fx.is_empty() {
                return Err(format!("{base} skill1: no played event ({})", def.notes.join("; ")));
            }
            let mut plan = clip_plan(key(skill), "s1 timeline", "", def.clip_s);
            let mut seen: Vec<String> = Vec::new();
            for f in &def.fx {
                if !seen.iter().any(|s| s == &f.program) {
                    seen.push(f.program.clone());
                    plan.subs.push(unit_sub(clip_plan(key(skill), "s1 timeline", &f.program, def.clip_s)));
                }
            }
            if SUMMONS.contains(&skill) {
                if let Ok(death) = read_clip_def(read, skill, &base, DEATH_CLIP) {
                    if !death.fx.is_empty() || !death.hidden.is_empty() {
                        for f in &death.fx {
                            if !seen.iter().any(|s| s == &f.program) {
                                seen.push(f.program.clone());
                                plan.subs.push(unit_sub(clip_plan(key(skill), "death timeline", &f.program, death.clip_s)));
                            }
                        }
                        if print {
                            for n in &death.notes {
                                println!("druid death {skill}: {n}");
                            }
                        }
                        if let Ok(mut g) = DEATH_DEFS.lock() {
                            g.insert(skill, death);
                        }
                    }
                }
            }
            if print {
                for n in &def.notes {
                    println!("906 druid s1 {skill}: {n}");
                }
            }
            if let (Some(state), Ok(mut g)) = (state, FORMS.lock()) {
                g.insert(state, skill);
            }
            if let Ok(mut g) = DEFS.lock() {
                g.insert(skill, def);
            }
            Ok(plan)
        });
        if let (true, Err(e)) = (print, &loaded) {
            println!("906 druid s1 {skill} WITHHELD ({e})");
        }
        (key(skill), loaded)
    }).collect()
}

fn def(skill: u32) -> Option<S1Def> {
    DEFS.lock().ok()?.get(&skill).cloned()
}

fn death_def(skill: u32) -> Option<S1Def> {
    DEATH_DEFS.lock().ok()?.get(&skill).cloned()
}

/// Model forward (z) through the world rotation, flattened: the unit's facing for the program orientation.
fn facing_of(world: &[f32; 16]) -> [f32; 3] {
    let f = [world[8], 0.0, world[10]];
    let l = (f[0] * f[0] + f[2] * f[2]).sqrt();
    if l > 1e-6 { [f[0] / l, 0.0, f[2] / l] } else { [0.0, 0.0, 1.0] }
}

/// The units of one timeline clip play (`skill1` or `death`) that started `t0` seconds ago (clip time),
/// for an actor at `world`.
fn units(def: &S1Def, clip: &str, set: &ActorSet, world: [f32; 16], t0: f32, label: &str) -> (Vec<EffectUnit>, Vec<String>) {
    let steps = vec![Step { clip: clip.into(), start: 0.0, length: def.clip_s, clip_s: def.clip_s }];
    let clips: BTreeMap<String, (Vec<ClipFx>, f32)> = [(clip.to_string(), (def.fx.clone(), def.clip_s))].into();
    let cap = capture_actor(key(def.skill), set, clip, steps, world, &clips);
    let dir = facing_of(&world);
    let mut units = Vec::new();
    let mut notes = Vec::new();
    for (i, f) in def.fx.iter().enumerate() {
        let end = if f.duration <= 0.0 { def.clip_s } else { (f.time + f.duration).min(def.clip_s) };
        let start = f.time.max(t0);
        if end <= start {
            continue;
        }
        let (motion, anchor, offset): (Arc<dyn crate::map_particles::castapi::EffectMotion>, [f32; 3], [f32; 3]) = if f.kind == "SpawnObjectEffect" {
            let parts = cap.parts.clone().unwrap_or_default();
            let meshes: Vec<usize> = parts.iter().enumerate().filter(|(_, m)| m.part == f.bone).map(|(i, _)| i).collect();
            if meshes.is_empty() || cap.skins.is_empty() {
                notes.push(format!("{} on {}: no posed mesh of the part (WITHHELD)", f.program, f.bone));
                continue;
            }
            (Arc::new(ObjFxMotion { skins: cap.skins.clone(), parts, meshes, start, anchor: cap.at, world, dir }), cap.at, [0.0; 3])
        } else {
            let Some(track) = cap.tracks.get(&f.bone).filter(|t| !t.is_empty()).cloned() else {
                notes.push(format!("{} on {}: bone not in the skeleton (WITHHELD)", f.program, f.bone));
                continue;
            };
            let bone = track_at(&track, start);
            let o = def.offsets.get(&i).copied().unwrap_or([0.0; 3]);
            let m = ClipBoneMotion { track, start, anchor: bone, dir, target: None, offset: o };
            let d = m.displacement(0.0);
            (Arc::new(m), bone, d)
        };
        units.push(EffectUnit {
            missile: None,
            program: f.program.clone(),
            anchor,
            delay_s: start - t0,
            life_s: end - start,
            offset,
            track: None,
            missile_frames: None,
            motion,
            running_for_life: true,
            hide_at_end: f.hard_kill,
            light: true,
            label: format!("{label} {clip} {} {}", if f.kind == "SpawnObjectEffect" { "objfx" } else { "fx" }, f.bone),
            host_ints: Vec::new(),
            seed: None,
            policies: vec![format!("{} {clip} {} (combined.timelines SOURCE); trigger and pose: see s1_objfx (HYPOTHESIS)", def.base, f.kind)],
            model_missile: false,
        });
    }
    (units, notes)
}

fn present(skill: u32, event: &'static str, units: Vec<EffectUnit>) {
    if units.is_empty() {
        return;
    }
    let now = cast::clock(0.0);
    ring_presentation::enqueue(Presentation { skill: key(skill), name: "s1 timeline", missile: None, event, clock: (now * 25.0) as u64, target: None, units });
}

/// Track live summons of the ported skills for their `skill1` spawn and `death` dissolve timelines.
/// Recently-live summons stay tracked briefly after leaving the live list so their `death` clip fires.
pub fn publish(summons: &[super::summon_body::Summon]) {
    if !on() {
        return;
    }
    let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let mut next = BTreeMap::new();
    for s in summons.iter().filter(|s| SUMMONS.contains(&s.skill)) {
        let prev = g.get(&s.unit).copied();
        next.insert(
            s.unit,
            SummonTrack {
                skill: s.skill,
                s1_fired: prev.is_some_and(|p| p.s1_fired),
                death_fired: prev.is_some_and(|p| p.death_fired),
                absent_ticks: 0,
            },
        );
    }
    for (&unit, &track) in g.iter() {
        if !next.contains_key(&unit) && track.absent_ticks < ABSENT_RETENTION_TICKS {
            next.insert(unit, SummonTrack { absent_ticks: track.absent_ticks + 1, ..track });
        }
    }
    *g = next;
}

/// A tracked summon in `Skill1` or `Death` at clip time `t`: fire its timeline effects once; true while the
/// drawn body is hidden by the clip's visibility events.
pub fn stage(unit: u64, set: &ActorSet, mode: UnitMode, t: f32, world: impl FnOnce() -> Option<[f32; 16]>) -> bool {
    // A witnessed transform of a connected player (shapeshift) plays the
    // form's skill1 events once on the staged form body, whatever its mode (the drawn form keeps its own clip).
    if let Some(key) = crate::map_external_units::external_key(unit) {
        let form = FORM_PENDING.lock().ok().and_then(|mut g| g.remove(&key));
        if let Some(skill) = form {
            if let (Some(def), Some(w)) = (def(skill), world()) {
                let (units, notes) = units(&def, CLIP, set, w, 0.0, &format!("wereform {skill} {key:#x}"));
                println!("druid s1 transform {} on {key:#x}: {} unit(s) {notes:?} (S1 on transform HYPOTHESIS)", def.base, units.len());
                present(skill, CLIP, units);
            }
            return false;
        }
    }
    let Ok(mut g) = PENDING.lock() else { return false };
    let Some(mut track) = g.get(&unit).copied() else { return false };
    match mode {
        UnitMode::Skill1 => {
            let Some(def) = def(track.skill) else { return false };
            if t >= def.clip_s {
                if !track.s1_fired {
                    track.s1_fired = true;
                    g.insert(unit, track);
                }
                return false;
            }
            if !track.s1_fired {
                track.s1_fired = true;
                g.insert(unit, track);
                drop(g);
                if let Some(w) = world() {
                    let (units, notes) = units(&def, CLIP, set, w, t.max(0.0), &format!("summon {} {unit:#x}", track.skill));
                    if super::sweep_on() {
                        println!("druid s1 summon {} on {unit:#x} at clip {t:.3}: {} unit(s) {notes:?}", track.skill, units.len());
                    }
                    present(track.skill, CLIP, units);
                }
            }
            def.hidden_at(t)
        }
        UnitMode::Death => {
            let Some(def) = death_def(track.skill) else { return false };
            if t >= def.clip_s {
                g.remove(&unit);
                return false;
            }
            if !track.death_fired {
                track.death_fired = true;
                g.insert(unit, track);
                drop(g);
                if let Some(w) = world() {
                    let (units, notes) = units(&def, DEATH_CLIP, set, w, t.max(0.0), &format!("summon {} {unit:#x}", track.skill));
                    if super::sweep_on() {
                        println!("druid death summon {} on {unit:#x} at clip {t:.3}: {} unit(s) {notes:?}", track.skill, units.len());
                    }
                    present(track.skill, DEATH_CLIP, units);
                }
            }
            def.hidden_at(t)
        }
        UnitMode::Dead => {
            g.remove(&unit);
            false
        }
        _ => {
            if !track.s1_fired {
                track.s1_fired = true;
                g.insert(unit, track);
            }
            false
        }
    }
}

/// A connected player's witnessed transform into the
/// wereform `state` (states.txt name); its form body, staged under the external unit `key`, plays the form's skill1
/// events once ([`stage`]).
pub fn form_started(key: u64, state: &str) {
    if !on() {
        return;
    }
    let Some(skill) = FORMS.lock().ok().and_then(|g| g.get(state).copied()) else {
        println!("906 druid s1 transform {state}: no wereform skill1 plan (WITHHELD)");
        return;
    };
    if let Ok(mut g) = FORM_PENDING.lock() {
        g.insert(key, skill);
    }
}

/// Play the form's skill1 events once on the new body.
pub fn transform(state: &str, set: &ActorSet, yaw: f32, at: [f32; 3]) {
    if !on() {
        return;
    }
    let Some(skill) = FORMS.lock().ok().and_then(|g| g.get(state).copied()) else { return };
    let (Some(def), Ok(world)) = (def(skill), crate::map_actor::actor_world(set.root_rotation, yaw, at)) else { return };
    let (units, notes) = units(&def, CLIP, set, world, 0.0, &format!("wereform {state}"));
    println!("druid s1 transform {state} ({}): {} unit(s) {notes:?} (S1 on transform HYPOTHESIS)", def.base, units.len());
    present(skill, CLIP, units);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_windows_follow_the_events() {
        let tl = serde_json::json!({"animationEvents": [
            {"type": "SetMeshLayerVisibility", "eventTimestamp": 0.0, "duration": 0.0, "eventParams": [{"parameterName": "visibleLayers", "value": 1073741824u64}]},
            {"type": "SetMeshLayerVisibility", "eventTimestamp": 0.5, "duration": 0.0, "eventParams": [{"parameterName": "visibleLayers", "value": 1}]}]});
        assert_eq!(hidden_windows(&tl, 1.4667), vec![(0.0, 0.5)]);
        let tl = serde_json::json!({"animationEvents": [
            {"type": "SetSingleMeshLayerVisibility", "eventTimestamp": 0.0, "duration": 0.6, "eventParams": [{"parameterName": "meshRenderLayer", "value": 1}, {"parameterName": "visible", "value": false}]},
            {"type": "SetSingleMeshLayerVisibility", "eventTimestamp": 0.0, "duration": 0.6, "eventParams": [{"parameterName": "meshRenderLayer", "value": 1073741824u64}, {"parameterName": "visible", "value": true}]}]});
        assert_eq!(hidden_windows(&tl, 2.25), vec![(0.0, 0.6)]);
        let death_tl = serde_json::json!({"animationEvents": [
            {"type": "SetMeshLayerVisibility", "eventTimestamp": 0.0, "duration": 0.0, "eventParams": [{"parameterName": "visibleLayers", "value": 1}]},
            {"type": "SetMeshLayerVisibility", "eventTimestamp": 0.5, "duration": 0.0, "eventParams": [{"parameterName": "visibleLayers", "value": 1073741824u64}]}]});
        assert_eq!(hidden_windows(&death_tl, 2.041667), vec![(0.5, 2.041667)]);
    }

    #[test]
    fn installed_s1_timelines_of_the_druid_units() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        let plans: BTreeMap<u32, _> = plans(&read, true).into_iter().collect();
        // skill, base, object effect part, hidden windows, SpawnVFX count
        let want: [(u32, &str, &str, &[(f32, f32)], usize); 6] = [
            (221, "druidhawk", "torso", &[(0.0, 0.16666669)], 0),
            (227, "spiritwolf", "torso", &[(0.0, 0.6)], 0),
            (237, "spiritwolf", "torso", &[(0.0, 0.6)], 0),
            (247, "druidbear", "torso", &[(0.0, 0.5)], 0),
            (223, "wolf", "special7", &[], 1),
            (228, "bear", "special7", &[], 1),
        ];
        for (skill, base, part, hidden, vfx) in want {
            let plan = plans[&key(skill)].as_ref().unwrap_or_else(|e| panic!("{skill}: {e}"));
            let def = def(skill).unwrap();
            assert_eq!(def.base, base);
            assert_eq!(def.hidden, hidden, "{skill}");
            let objfx: Vec<_> = def.fx.iter().filter(|f| f.kind == "SpawnObjectEffect").collect();
            assert_eq!(objfx.len(), 1, "{skill}");
            assert_eq!(objfx[0].bone, part);
            assert!(crate::map_particles::castapi::diabclip::context_mesh(&objfx[0].program).is_some());
            assert_eq!(def.fx.iter().filter(|f| f.kind == "SpawnVFX").count(), vfx, "{skill}");
            if vfx > 0 {
                assert_eq!(def.offsets.values().next(), Some(&[0.0, 2.0, 0.0]));
            }
            for sub in plan.all() {
                if !sub.program.is_empty() {
                    assert!(read(&sub.program).is_ok(), "{}", sub.program);
                }
            }
            if SUMMONS.contains(&skill) {
                let ddef = death_def(skill).unwrap_or_else(|| panic!("{skill}: missing death timeline"));
                assert_eq!(ddef.base, base);
                assert!(!ddef.hidden.is_empty(), "{skill}: expected death hidden window");
                let dobjfx: Vec<_> = ddef.fx.iter().filter(|f| f.kind == "SpawnObjectEffect").collect();
                assert_eq!(dobjfx.len(), 1, "{skill}: death SpawnObjectEffect");
                assert_eq!(dobjfx[0].bone, part);
            }
        }
        assert_eq!(FORMS.lock().unwrap().values().copied().collect::<Vec<_>>().len(), 2);
    }
}
