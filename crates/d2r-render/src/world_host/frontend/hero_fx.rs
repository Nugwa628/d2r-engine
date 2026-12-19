//! The chosen create hero's clip effects (the `SpawnVFX` / `SpawnVFXConnected` events of its chosen-pose
//! clips), played as castapi units in the front-end stage.
//!
//! SOURCE: `data/hd/character/player/<class>/animation/combined.timelines`, the clips the create preset gives the
//! chosen hero (`CharSel_ToSelected`, `CharSel_Selected`). Installed (RotW): the Necromancer has 9 SpawnVFX in
//! `hth_fe_neutral_to_selected` (spectral flame starts) and 11 in `hth_fe_neutral_selected`; the Sorceress has 5
//! SpawnVFXConnected `sorceress_SelectionScreenFX` (wand -> thumb and fingers) plus 7 SpawnVFX in
//! `hth_fe_unselected_to_selected` and the `_loop` set in `hth_fe_selected`; the Barbarian has the axe sparks; the
//! Warlock has the book and the demon shadow. The Amazon, Assassin, Druid and Paladin clips have no effect event.
//!
//! Rules and labels (the skill lanes' clip effect rules, monfx / diabclip):
//! - Events, times, programs, bones, durations, hardKillOnTimeout: SOURCE.
//! - Trigger: the hero's drawn clip clock (`clip_now`) crosses the event time between two frames (monfx
//!   `crossed`: a clip change or wrap replays, first sight only within 0.1 s; HOST POLICY, frame-sampled clock).
//!   Every play of the looping selected clip fires its events again (HYPOTHESIS, as diabclip).
//! - Life: duration > 0 as the event; 0 and -1 run (effect.isRunning) to the end of the clip play (HYPOTHESIS, as
//!   monfx / diabclip), then the source soft stop (hardKillOnTimeout as the event).
//! - Place: the event bone's world (drawn pose x actor world, the held item product) every frame (attachToEntity
//!   true; false stays at the spawn pose, HYPOTHESIS as monfx). `translationOffset` is applied in the bone's
//!   frame (HYPOTHESIS: the native placement code is not read; only the Barbarian axe sparks carry one).
//! - Orientation: `orientationBoneName` set -> that bone's world rotation (HYPOTHESIS, the companion wrist rule
//!   `rotation_of`); empty -> the hero facing (HYPOTHESIS, as monfx). `D2R_FE_HERO_ORIENT=0` uses the
//!   facing for every event.
//! - Connected: `__a_TargetBone` = the target bone's world position minus the anchor, every tick (diabclip rule:
//!   SOURCE writer, per-frame rate HYPOTHESIS). The owner follows `sourceBoneName`.
//! - Light: the effects' particle Light layers become map point lights each frame (`light: true`, the diabclip
//!   clip-effect rule through the cast light path `cast_lights`; HYPOTHESIS for the front-end stage, where the
//!   retail chosen hero brightens: Necromancer patch 11 -> 45 in capture 04). `D2R_FE_HERO_LIGHT=0`: unlit.
//! - Not set: owner velocity 0. A non-zero `rotationOffset` withholds the event (none installed). The Warlock's `AnimateWarlockEffect` and
//!   `SetSingleMeshLayerVisibility`, the Paladin's `ChangeEquipmentLayerWeight`, the Sorceress's
//!   `DisableTwoHandAttach` and the Barbarian's `PlaySoundById` are not effects and are not played here (UNRESOLVED
//!   in the stage; listed in the notes).
//! - A change of the chosen hero hard-kills the running effects (HOST POLICY: the deselect clips are not played).
//! - Off: `D2R_FE_HERO_FX=0`.
//! New work; human approval none.
mod warlock;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::{FrontendHeroes, StageSpec};
use crate::map_actor::actor_world;
use crate::map_particles::cast::{CastFx, Release};
use crate::map_particles::castapi::diabclip::{NATIVE_FLOAT3, TARGET_BONE_ATTR};
use crate::map_particles::castapi::monfx::{crossed, Seen};
use crate::map_particles::castapi::{Fixed, EffectMotion, EffectUnit};
use crate::map_particles::native_particles::NativeEffect;
use crate::map_particles::ParticleStreamer;

pub const OFF_ENV: &str = "D2R_FE_HERO_FX";
pub const ORIENT_ENV: &str = "D2R_FE_HERO_ORIENT";

pub fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

/// `0`: the hero clip effects add no lights.
pub const LIGHT_ENV: &str = "D2R_FE_HERO_LIGHT";

fn light_on() -> bool {
    std::env::var(LIGHT_ENV).map_or(true, |v| v != "0")
}

fn orient_on() -> bool {
    std::env::var(ORIENT_ENV).map_or(true, |v| v.trim() != "0")
}

/// Policy line printed with the first instance of every program.
pub const POLICY: &str = "realm hero clip effect: SpawnVFX / SpawnVFXConnected of the class combined.timelines (SOURCE event, time, program, bones, duration, hardKillOnTimeout); fired when the drawn clip crosses the event time, every loop play again (crossed, HOST POLICY / HYPOTHESIS); duration 0 / -1 = to the clip end (HYPOTHESIS); place = pose bone world x actor world, translationOffset in the bone frame (HYPOTHESIS); orientation = orientationBoneName world rotation, else hero facing (HYPOTHESIS); connected __a_TargetBone = target bone world minus anchor every tick (diabclip); Light layers as map point lights (diabclip rule, HYPOTHESIS; D2R_FE_HERO_LIGHT=0 off), owner velocity 0 (UNRESOLVED); chosen hero change hard-kills (HOST POLICY); new work, human approval none; D2R_FE_HERO_FX=0 off";

/// One played clip event.
#[derive(Clone, Debug, PartialEq)]
pub struct HeroEvent {
    /// `SpawnVFX` or `SpawnVFXConnected`.
    pub kind: String,
    pub program: String,
    pub time: f32,
    pub duration: f32,
    /// `boneName` / `sourceBoneName`.
    pub bone: String,
    /// `targetBoneName` (connected).
    pub target: Option<String>,
    /// `orientationBoneName` (None: empty).
    pub orientation: Option<String>,
    pub offset: [f32; 3],
    pub attach: bool,
    pub hard_kill: bool,
}

impl HeroEvent {
    /// The bones the event reads.
    pub fn bones(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.bone).chain(self.target.iter()).chain(self.orientation.iter())
    }
}

/// clip -> (events, clip duration).
pub type HeroClips = BTreeMap<String, (Vec<HeroEvent>, f32)>;

/// The played effect events of `clip` (SOURCE order), its duration and the notes of the other events. A clip without
/// a timeline entry has no events (the installed Amazon, Assassin, Druid and Barbarian intro clips).
pub fn clip_events(tl: &Value, clip: &str) -> Result<(Vec<HeroEvent>, f32, Vec<String>), String> {
    if tl["timelines"].as_object().is_none() {
        return Err("no timelines".into());
    }
    let t = &tl["timelines"][clip];
    let Some(dur) = t["duration"].as_f64().map(|d| d as f32) else { return Ok((Vec::new(), 0.0, Vec::new())) };
    let (mut out, mut notes) = (Vec::new(), Vec::new());
    for e in t["animationEvents"].as_array().into_iter().flatten() {
        let kind = e["type"].as_str().unwrap_or("");
        let p: BTreeMap<&str, &Value> = e["eventParams"].as_array().into_iter().flatten().filter_map(|x| Some((x["parameterName"].as_str()?, &x["value"]))).collect();
        let s = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let v3 = |k: &str| -> [f32; 3] { p.get(k).map_or([0.0; 3], |v| ["x", "y", "z"].map(|c| v[c].as_f64().unwrap_or(0.0) as f32)) };
        let time = e["eventTimestamp"].as_f64().unwrap_or(0.0) as f32;
        if !matches!(kind, "SpawnVFX" | "SpawnVFXConnected") {
            if kind != "AnimationReleasePoint" {
                notes.push(format!("{clip} {kind} t {time} not played in the stage (UNRESOLVED)"));
            }
            continue;
        }
        let program = s("filename");
        let bone = if kind == "SpawnVFXConnected" { s("sourceBoneName") } else { s("boneName") };
        let target = (kind == "SpawnVFXConnected").then(|| s("targetBoneName"));
        if v3("rotationOffset") != [0.0; 3] || program.is_empty() || bone.is_empty() || target.as_deref().is_some_and(str::is_empty) {
            notes.push(format!("{clip} {kind} {program} on {bone:?} WITHHELD (rotationOffset or an empty name not ported)"));
            continue;
        }
        let orientation = Some(s("orientationBoneName")).filter(|o| !o.is_empty());
        out.push(HeroEvent {
            kind: kind.into(),
            program,
            time,
            duration: e["duration"].as_f64().unwrap_or(-1.0) as f32,
            bone,
            target,
            orientation,
            offset: v3("translationOffset"),
            attach: p.get("attachToEntity").and_then(|v| v.as_bool()) != Some(false),
            hard_kill: p.get("hardKillOnTimeout").and_then(|v| v.as_bool()).unwrap_or(false),
        });
    }
    Ok((out, dur, notes))
}

/// The timelines of an entity's skeleton directory.
fn timelines_of(skeleton: &str) -> Option<String> {
    d2r_assets::actor::skeleton_parent_dir(skeleton).map(|dir| format!("{dir}/animation/combined.timelines"))
}

/// One `AnimateWarlockEffect` timeline event driving arm Fresnel, weapon outline, or hand VFX intensity.
#[derive(Clone, Debug, PartialEq)]
pub struct WarlockEffectEvent {
    pub time: f32,
    pub duration: f32,
    pub effect_type: u32,
    pub part: u32,
    pub start_value: f32,
    pub end_value: f32,
    pub easing: u32,
    pub use_current_as_start: bool,
}

/// Parses `AnimateWarlockEffect` events for `clip` from `combined.timelines`.
pub fn warlock_effect_events(tl: &Value, clip: &str) -> Vec<WarlockEffectEvent> {
    let mut out = Vec::new();
    let Some(events) = tl["timelines"][clip]["animationEvents"].as_array() else {
        return out;
    };
    for e in events {
        if e["type"].as_str() != Some("AnimateWarlockEffect") {
            continue;
        }
        let p: BTreeMap<&str, &Value> = e["eventParams"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| Some((x["parameterName"].as_str()?, &x["value"])))
            .collect();
        let u = |k: &str| p.get(k).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let f = |k: &str| p.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        let b = |k: &str| p.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
        out.push(WarlockEffectEvent {
            time: e["eventTimestamp"].as_f64().unwrap_or(0.0) as f32,
            duration: e["duration"].as_f64().unwrap_or(0.0) as f32,
            effect_type: u("warlockEffectType"),
            part: u("warlockEffectPart"),
            start_value: f("startValue"),
            end_value: f("endValue"),
            easing: u("easingFunction"),
            use_current_as_start: b("useCurrentValueAsStart"),
        });
    }
    out
}

/// The clip effects of every chosen create hero of `specs`: entity -> its chosen clips; the programs with the
/// longest clip that plays them (pack clock); notes.
#[derive(Clone, Debug, Default)]
pub struct HeroFxPlan {
    pub entities: BTreeMap<String, HeroClips>,
    pub warlock_anims: BTreeMap<String, BTreeMap<String, Vec<WarlockEffectEvent>>>,
    pub programs: Vec<(String, f32)>,
    pub notes: Vec<String>,
}

/// Reads the installed timelines of the heroes with a chosen pose. A hero whose timelines fail gets no effect (noted).
pub fn plan(root: &Path, specs: &[StageSpec]) -> HeroFxPlan {
    let mut plan = HeroFxPlan::default();
    if !on() {
        return plan;
    }
    let extracted = root.join(".local/extracted");
    let mut programs: BTreeMap<String, f32> = BTreeMap::new();
    for h in specs.iter().flat_map(|s| &s.heroes).map(|h| &h.hero) {
        let Some(selection) = &h.selected else { continue };
        if plan.entities.contains_key(&h.entity) {
            continue;
        }
        let Some(path) = timelines_of(&h.definition.skeleton) else {
            plan.notes.push(format!("{}: no timelines directory", h.entity));
            continue;
        };
        let tl: Value = match d2r_assets::gamefiles::read_under(&extracted, &path).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
            Ok(v) => v,
            Err(e) => {
                plan.notes.push(format!("{path}: {e}"));
                continue;
            }
        };
        let mut clips = HeroClips::new();
        for clip in [&selection.intro, &selection.selected] {
            match clip_events(&tl, clip) {
                Ok((evs, dur, notes)) => {
                    plan.notes.extend(notes.into_iter().map(|n| format!("{}: {n}", h.entity)));
                    for e in &evs {
                        let d = programs.entry(e.program.clone()).or_insert(0.0);
                        *d = d.max(dur);
                    }
                    if !evs.is_empty() {
                        clips.insert(clip.clone(), (evs, dur));
                    }
                }
                Err(e) => plan.notes.push(format!("{path}: {e}")),
            }
        }
        let mut anims = BTreeMap::new();
        if let Some(map) = tl["timelines"].as_object() {
            for clip_name in map.keys() {
                let we = warlock_effect_events(&tl, clip_name);
                if !we.is_empty() {
                    anims.insert(clip_name.clone(), we);
                }
            }
        }
        if !anims.is_empty() {
            plan.warlock_anims.insert(h.entity.clone(), anims);
        }
        plan.entities.insert(h.entity.clone(), clips);
    }
    plan.programs = programs.into_iter().collect();
    plan
}

/// Bone worlds of the chosen hero's last frame, shared with its running effects.
type Bones = Arc<Mutex<BTreeMap<String, [f32; 16]>>>;

/// Row-vector point transform.
fn point(m: &[f32; 16], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|c| v[0] * m[c] + v[1] * m[4 + c] + v[2] * m[8 + c] + m[12 + c])
}

/// Owner motion of a hero clip effect: the bone (with its offset) of the hero's last drawn frame.
struct BoneFx {
    bones: Bones,
    bone: String,
    offset: [f32; 3],
    orientation: Option<String>,
    target: Option<String>,
    anchor: [f32; 3],
    dir: [f32; 3],
    last: Mutex<([f32; 3], Option<[f32; 3]>, Option<[f32; 4]>)>,
}

impl BoneFx {
    fn now(&self) -> ([f32; 3], Option<[f32; 3]>, Option<[f32; 4]>) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(b) = self.bones.lock() {
            if let Some(w) = b.get(&self.bone) {
                last.0 = point(w, self.offset);
            }
            if let Some(w) = self.target.as_ref().and_then(|t| b.get(t)) {
                last.1 = Some([w[12], w[13], w[14]]);
            }
            if let Some(w) = self.orientation.as_ref().and_then(|o| b.get(o)) {
                last.2 = Some(crate::map_cows::rotation_of(w));
            }
        }
        *last
    }
}

impl EffectMotion for BoneFx {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let p = self.now().0;
        (std::array::from_fn(|j| p[j] - self.anchor[j]), self.dir)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        self.now().2
    }
    fn host_float3_at(&self, _t: f32) -> Option<(&'static str, [f32; 3], u32)> {
        let p = self.now().1?;
        Some((TARGET_BONE_ATTR, std::array::from_fn(|j| p[j] - self.anchor[j]), NATIVE_FLOAT3))
    }
}

/// The front-end hero clip effects of one scene.
pub struct HeroFx {
    plan: HeroFxPlan,
    warlock: warlock::Attachments,
    effects: BTreeMap<String, Arc<NativeEffect>>,
    /// (stage, slot) of the chosen hero and its last drawn clip.
    chosen: Option<(usize, usize)>,
    seen: Option<Seen>,
    bones: Bones,
    serials: Vec<u64>,
    printed: BTreeSet<String>,
    /// (spawned, start failures, hard-killed).
    pub counts: [u64; 3],
}

impl HeroFx {
    pub fn new(plan: HeroFxPlan) -> Self {
        for n in &plan.notes {
            println!("realm hero fx {n}");
        }
        Self { plan, warlock: Default::default(), effects: BTreeMap::new(), chosen: None, seen: None, bones: Arc::new(Mutex::new(BTreeMap::new())), serials: Vec::new(), printed: BTreeSet::new(), counts: [0; 3] }
    }

    pub(super) fn prepare_attachments(&mut self, scene: &mut super::Scene, projection: &[f32; 16]) {
        self.warlock.prepare_gpu(scene, projection);
    }

    fn kill_running(&mut self, s: &mut ParticleStreamer) {
        for fx in s.casts.iter_mut().filter(|fx| self.serials.contains(&fx.serial())) {
            fx.hard_kill();
            self.counts[2] += 1;
        }
        self.serials.clear();
    }

    /// Every frame after the heroes stepped (`FrontendHeroes::show`): starts the events the chosen hero's clip
    /// crossed, evaluates `AnimateWarlockEffect` tracks, and updates the bone worlds its effects follow.
    pub fn frame(&mut self, heroes: &mut FrontendHeroes, stage: usize, s: &mut ParticleStreamer, root: &Path) {
        if !on() {
            return;
        }
        if let Some(slots) = heroes.stages.get(stage) {
            let slot_count = slots.len();
            for slot_idx in 0..slot_count {
                let look = heroes.stages[stage][slot_idx].look;
                let has_own = heroes.stages[stage][slot_idx].own.is_some();
                let entity = heroes
                    .looks
                    .get(look)
                    .map(|l| l.0.split(' ').next().unwrap_or("").to_string())
                    .unwrap_or_default();
                let Some(anims) = self.plan.warlock_anims.get(&entity) else { continue };
                let actor = if has_own {
                    heroes.stages[stage][slot_idx].own.as_mut()
                } else {
                    heroes.looks.get_mut(look).map(|l| &mut l.1)
                };
                let Some(actor) = actor else { continue };
                let Some((clip, t, _, _)) = actor.clip_now() else { continue };
                let clip = clip.to_string();
                let Some(events) = anims.get(&clip) else { continue };
                if let Some(state) = actor.warlock_state_mut() {
                    for ev in events {
                        if t < ev.time {
                            continue;
                        }
                        let start = if ev.use_current_as_start {
                            state.current_animation_value(ev.effect_type, ev.part)
                        } else {
                            ev.start_value
                        };
                        let elapsed = t - ev.time;
                        let val = d2r_assets::warlock_effects::eval_animation(
                            start,
                            ev.end_value,
                            ev.easing,
                            elapsed,
                            ev.duration,
                        );
                        state.apply_animation_value(ev.effect_type, ev.part, val);
                    }
                    let hand_val = state.hand_effect_value;
                    self.warlock.set_hand_effect_value(hand_val);
                }
            }
        }
        self.warlock.frame(heroes, stage, s, root);
        let chosen = heroes.chosen.filter(|_| heroes.active.is_some_and(|(st, _)| st == stage)).map(|c| (stage, c));
        if chosen != self.chosen {
            self.kill_running(s);
            self.chosen = chosen;
            self.seen = None;
        }
        let Some((st, c)) = chosen else { return };
        let Some(slot) = heroes.stages.get(st).and_then(|v| v.get(c)) else { return };
        let Some(entity) = heroes.looks.get(slot.look).map(|l| l.0.split(' ').next().unwrap_or("").to_string()) else { return };
        let Some(clips) = self.plan.entities.get(&entity) else { return };
        let actor = &heroes.looks[slot.look].1;
        let Some((clip, t, _, _)) = actor.clip_now() else { return };
        let clip = clip.to_string();
        // Bone worlds of this frame (every bone an event of the chosen clips reads).
        let posed = (|| -> Result<(), String> {
            let pose = actor.set().pose_matrices_key(&actor.pose_key_now().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            let world = actor_world(actor.set().root_rotation, actor.yaw(), actor.at()).map_err(|e| e.to_string())?;
            let mut b = self.bones.lock().map_err(|_| "bones poisoned")?;
            for name in clips.values().flat_map(|(evs, _)| evs).flat_map(HeroEvent::bones) {
                let i = actor.set().bone_index(name).ok_or_else(|| format!("no bone {name}"))?;
                let w = pose.world.get(i).ok_or("bone outside the pose")?;
                b.insert(name.clone(), d2r_animation::multiply(w, &world));
            }
            Ok(())
        })();
        if let Err(e) = posed {
            if self.printed.insert(format!("pose {entity}")) {
                println!("realm hero fx {entity}: bone pose WITHHELD ({e})");
            }
            return;
        }
        let prev = self.seen.replace((clip.clone(), t));
        let Some((evs, dur)) = clips.get(&clip) else { return };
        let (sin, cos) = slot.yaw_degrees.to_radians().sin_cos();
        let dir = [sin, 0.0, cos];
        let orient = orient_on();
        let light = light_on();
        let extracted = root.join(".local/extracted");
        for e in evs {
            if !crossed(prev.as_ref(), &clip, t, e.time) {
                continue;
            }
            let effect = match self.effects.get(&e.program) {
                Some(n) => n.clone(),
                None => {
                    let loaded = s.catalogue.effects.get(&e.program).ok_or_else(|| "not in the catalogue (front-end pack)".to_string())
                        .and_then(|x| NativeEffect::load(&extracted, x.clone()).map_err(|e| e.to_string()));
                    match loaded {
                        Ok(n) => {
                            let n = Arc::new(n);
                            self.effects.insert(e.program.clone(), n.clone());
                            n
                        }
                        Err(why) => {
                            if self.printed.insert(format!("load {}", e.program)) {
                                println!("realm hero fx {entity} {clip} {} WITHHELD ({why})", e.program);
                            }
                            self.counts[1] += 1;
                            continue;
                        }
                    }
                }
            };
            let Some(at) = self.bones.lock().ok().and_then(|b| b.get(&e.bone).map(|w| point(w, e.offset))) else { continue };
            let life = if e.duration > 0.0 { e.duration } else { (dur - e.time).max(0.0) };
            let orientation = e.orientation.clone().filter(|_| orient);
            let motion: Arc<dyn EffectMotion> = if e.attach || e.target.is_some() {
                Arc::new(BoneFx { bones: self.bones.clone(), bone: e.bone.clone(), offset: e.offset, orientation, target: e.target.clone(), anchor: at, dir, last: Mutex::new((at, None, None)) })
            } else {
                Arc::new(Fixed { dir })
            };
            let first = self.printed.insert(e.program.clone());
            let u = EffectUnit {
                missile: None,
                program: e.program.clone(),
                anchor: at,
                delay_s: 0.0,
                life_s: life,
                offset: [0.0; 3],
                track: None,
                missile_frames: None,
                motion,
                running_for_life: true,
                hide_at_end: e.hard_kill,
                light,
                label: format!("{entity} {clip} {} {} (realm hero fx)", e.kind, e.bone),
                host_ints: Vec::new(),
                seed: None,
                policies: if first { vec![POLICY.into()] } else { Vec::new() },
                model_missile: false,
            };
            let release = Release { time: 0.0, bone: String::new(), offset: [0.0; 3] };
            match CastFx::from_bound_unit(effect, u, &release, None, 0, 1, first) {
                Ok(fx) => {
                    if first {
                        println!("realm hero fx {entity} {clip} {} {} on {} t {:.3} life {life:.3} s at {at:?}", e.kind, e.program, e.bone, e.time);
                    }
                    self.serials.push(fx.serial());
                    self.counts[0] += 1;
                    s.casts.push(fx);
                }
                Err(why) => {
                    if self.printed.insert(format!("start {}", e.program)) {
                        println!("realm hero fx {entity} {clip} {} not started ({why})", e.program);
                    }
                    self.counts[1] += 1;
                }
            }
        }
    }

    /// Counts and kinds for the frame state line.
    pub fn state(&self) -> String {
        format!("hero fx spawned {}, failed {}, hard-killed {}", self.counts[0], self.counts[1], self.counts[2])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The event parser: SpawnVFX with an orientation bone and an offset, a connected event, a skipped sound.
    #[test]
    fn hero_clip_event_parse() {
        let tl = serde_json::json!({"timelines": {"sel": {"duration": 2.0, "animationEvents": [
            {"type": "SpawnVFX", "eventTimestamp": 0.12, "duration": 0.8, "eventParams": [
                {"parameterName": "filename", "value": "a.particles"}, {"parameterName": "boneName", "value": "R_finger_A_A"},
                {"parameterName": "orientationBoneName", "value": "spine_01"},
                {"parameterName": "translationOffset", "value": {"x": -0.3, "y": -0.25, "z": -0.1}}]},
            {"type": "SpawnVFXConnected", "eventTimestamp": 1.5, "duration": -1.0, "eventParams": [
                {"parameterName": "filename", "value": "b.particles"}, {"parameterName": "sourceBoneName", "value": "R_weapon_attach"},
                {"parameterName": "targetBoneName", "value": "L_thumb_A_C"}, {"parameterName": "hardKillOnTimeout", "value": true}]},
            {"type": "PlaySoundById", "eventTimestamp": 0.07, "eventParams": []}]}}});
        let (evs, dur, notes) = clip_events(&tl, "sel").unwrap();
        assert_eq!(dur, 2.0);
        assert_eq!(evs.len(), 2);
        assert_eq!((evs[0].orientation.as_deref(), evs[0].offset), (Some("spine_01"), [-0.3, -0.25, -0.1]));
        assert!(evs[0].attach && !evs[0].hard_kill && evs[0].target.is_none());
        assert_eq!((evs[1].kind.as_str(), evs[1].target.as_deref(), evs[1].hard_kill), ("SpawnVFXConnected", Some("L_thumb_A_C"), true));
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(point(&[1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 5., 6., 7., 1.], [1., 2., 3.]), [6., 8., 10.]);
    }

    /// The installed chosen-pose clips: Necromancer 9 + 11 SpawnVFX, Sorceress 5 SpawnVFXConnected + 7 SpawnVFX and
    /// 5 + 7 in the loop, the Barbarian axe sparks with its offset, no event for the Amazon. Needs the game files.
    #[test]
    fn installed_hero_clip_events() {
        let game = d2r_assets::gamefiles::require();
        let read = |class: &str| -> Value {
            let path = format!("data/hd/character/player/{class}/animation/combined.timelines");
            serde_json::from_slice(&game.read_io(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).expect("json")
        };
        let count = |evs: &[HeroEvent], kind: &str| evs.iter().filter(|e| e.kind == kind).count();
        let necro = read("necromancer");
        let (intro, _, _) = clip_events(&necro, "hth_fe_neutral_to_selected").unwrap();
        let (looped, _, _) = clip_events(&necro, "hth_fe_neutral_selected").unwrap();
        assert_eq!((count(&intro, "SpawnVFX"), count(&looped, "SpawnVFX")), (9, 11));
        assert!(intro.iter().all(|e| e.orientation.is_some() && e.program.contains("spectralflames")), "{intro:?}");
        let sorc = read("sorceress");
        let (intro, _, _) = clip_events(&sorc, "hth_fe_unselected_to_selected").unwrap();
        let (looped, _, _) = clip_events(&sorc, "hth_fe_selected").unwrap();
        assert_eq!((count(&intro, "SpawnVFXConnected"), intro.len(), count(&looped, "SpawnVFXConnected"), looped.len()), (5, 12, 5, 12));
        assert!(intro.iter().filter(|e| e.kind == "SpawnVFXConnected").all(|e| e.bone == "R_weapon_attach" && e.target.as_deref().is_some_and(|t| t.starts_with("L_"))));
        let barb = read("barbarian");
        let (evs, _, notes) = clip_events(&barb, "hth_fe_neutral_selected").unwrap();
        assert_eq!(evs.len(), 1);
        assert!(evs[0].program.ends_with("fx_barbarian_axe_sparks.particles") && evs[0].offset != [0.0; 3]);
        assert!(notes.iter().any(|n| n.contains("PlaySoundById")), "{notes:?}");
        let ama = read("amazon");
        let tl = ama["timelines"].as_object().unwrap();
        assert!(tl.keys().filter(|k| k.contains("_fe_")).all(|k| clip_events(&ama, k).unwrap().0.is_empty()));
        let warlock = read("warlock");
        let intro_anim = warlock_effect_events(&warlock, "hth_fe_neutral_to_selected");
        assert_eq!(intro_anim.len(), 3, "expected 3 AnimateWarlockEffect tracks on Warlock intro: {intro_anim:?}");
        assert!(intro_anim.iter().any(|e| e.effect_type == 0 && e.part == 0 && (e.end_value - 1.0).abs() < 1e-6));
        assert!(intro_anim.iter().any(|e| e.effect_type == 1 && e.part == 1 && (e.end_value - 1.0).abs() < 1e-6));
        assert!(intro_anim.iter().any(|e| e.effect_type == 2 && e.part == 0 && (e.end_value - 1.0).abs() < 1e-6));
        let desel_anim = warlock_effect_events(&warlock, "hth_fe_selected_to_neutral");
        assert_eq!(desel_anim.len(), 3);
        assert!(desel_anim.iter().all(|e| e.end_value == 0.0));
    }
}
