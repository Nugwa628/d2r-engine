//! Running Sorceress casts keep the lower body running and play the cast on the upper body.
//! The skill uses the standing `Avatars::cast` path with the same action clock, release,
//! effects, sounds and damage.
//!
//! Approved blend ported from d2r-motion:
//! - lower body: the original run clip on its own clock, never restarted by the cast;
//! - upper body: the original cast clip on the cast clock, binary mask = `spine_01` (bone 4) and its
//!   127 descendants (d2r-motion `MotionRig::sorceress`, hierarchy SHA checked);
//! - fade: 150 ms smoothstep in from the press; after the cast clip ends its last pose fades out 150 ms
//!   (d2r-motion `ActorClocks`);
//! - per-bone mix: d2r-motion `AffinePose` (polar decomposition: 3x3 stretch lerp, rotation slerp,
//!   translation lerp);
//! - pairs with a cast form: hth_run/hth_cast, 1hs_run/1hs_cast, stf_run/stf_cast (d2r-motion `PAIRS`).
//! - Apply the same rule to every weapon class with one installed Run and one Cast binding
//!   (weaponcast `clip_for`). The 1ht, 2hs, 2ht, bow and xbw pairs lack class-specific approval.
//!   The articulated Short Bow and Crossbow follow the reported cast clip and the hands holding them
//!   (weaponcast item state rule).
//!
//! Other player classes join the active rig's generic Run and Cast bindings by weapon family
//! and use the subtree at its installed first spine joint. This extends the approved Sorceress rule.
//!
//! New work (labelled where it is used):
//! - AUTHORED: stopping in the middle of a run + cast blends the 54 lower bones from the run pose
//!   (the outgoing run keeps its own clock, the actorblend rule for an outgoing loop) to the cast's
//!   lower body over the approved 150 ms smoothstep. The cast clock is not touched, so the cast phase is
//!   continuous. After the blend the pose is exactly the actor's own full-body cast.
//! - AUTHORED: a new press during the fade-out fades in from the weight reached (no drop to 0).
//! - SOURCE rule (D2MOO action frame): the main missile plan of a run +
//!   cast (anchor, wall trace, unit flight, Frozen Orb track) is built at its release tick from the caster
//!   root of that tick; the caster overlay starts at the press. The D2R server action frame is UNRESOLVED
//!   (the viewer's release is the HD `AnimationReleasePoint`). `D2R_RELEASE_ORIGIN=0` goes back to the
//!   press-time prediction (HYPOTHESIS: run velocity x release time, capped at the walk goal). Skills with
//!   their own castapi units keep the prediction (listed in the wiki).
//! - UNRESOLVED: the facing follows the run direction (no aim layer is established); running out of a
//!   standing cast (the existing movement hold applies).
//!
//! Off: `D2R_RUNCAST=0` (every cast from standing, as before).

use crate::{Result, need};
use d2r_animation::{Animation, Pose, Skeleton};
use std::sync::Mutex;

/// The approved fade length (d2r-motion `FADE_SECONDS`, 150 ms in wall time).
pub const FADE: f32 = 0.15;

/// Approved run + cast pairs (lower clip, upper clip): the cast pairs of d2r-motion `PAIRS`.
pub const CAST_PAIRS: [(&str, &str); 3] = [("hth_run", "hth_cast"), ("1hs_run", "1hs_cast"), ("stf_run", "stf_cast")];

/// Teleport 54: the caster jumps at the release; a run under the jump is not established (AUTHORED exclusion).
pub const TELEPORT: u32 = 54;
/// DiabFire 195: always from standing, always ends the run.
pub const DIABFIRE: u32 = 195;

/// `D2R_RUNCAST=0` turns casting while running off (default on).
pub fn enabled() -> bool {
    std::env::var("D2R_RUNCAST").map_or(true, |v| v.trim() != "0")
}

/// How a class's run + cast pair is backed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PairKind {
    /// Approved run and cast clip pair.
    Approved,
    /// State machine pair using the approved rule without class-specific approval.
    SameRule,
}

/// One weapon class: its run + cast pair (None = no single Run and Cast clip: casts stay standing).
#[derive(Clone, Debug, PartialEq)]
pub struct ClassPair {
    pub class: &'static str,
    pub pair: Option<(String, String, PairKind)>,
}

/// Join the active hero's generic Run and Cast bindings by weapon family. The Barbarian uses
/// PMODE_CAST as its state name. Other installed heroes label the generic state Cast.
pub(crate) fn hero_pairs(states: &serde_json::Value, run_state: &str) -> Vec<(String, String)> {
    let bindings = |label: &str| {
        let mut matching = states["states"].as_array()?.iter().filter(|s|
            (s["name"] == label || s["_name"] == label) && s["skillIndex"].as_i64().unwrap_or(-1) < 0);
        let state = matching.next()?;
        if matching.next().is_some() { return None }
        state["animationBindings"].as_object()
    };
    let (Some(runs), Some(casts)) = (bindings(run_state), bindings("Cast").or_else(|| bindings("PMODE_CAST"))) else { return Vec::new() };
    fn single(binding: &serde_json::Value) -> Option<&str> {
        let [clip] = binding.as_array()?.as_slice() else { return None };
        clip.as_str()
    }
    runs.iter().filter_map(|(family, binding)| Some((single(binding)?.to_owned(), single(casts.get(family)?)?.to_owned()))).collect()
}


/// Whether (run clip, cast clip) is an approved run + cast pair.
pub fn approved_pair(run: &str, cast: &str) -> bool {
    CAST_PAIRS.iter().any(|(r, c)| *r == run && *c == cast)
}
/// The run + cast pair kind of (run clip, cast clip) among `pairs`; None = no pair (stand cast).
pub fn pair_kind_in(pairs: &[ClassPair], run: &str, cast: &str) -> Option<PairKind> {
    pairs.iter().filter_map(|c| c.pair.as_ref()).find(|(r, k, _)| r == run && k == cast).map(|p| p.2)
}


/// What the cast press needs to decide run + cast.
#[derive(Clone, Debug, PartialEq)]
pub struct Press<'a> {
    /// The Sorceress uses her installed weapon registry. Other heroes use their resolved skills.txt SC clip.
    pub source: CastSource,
    pub skill: u32,
    /// The action the avatar plays for this skill: a plain clip name, or None for a step sequence.
    pub plain_clip: Option<&'a str>,
    /// The avatar's run clip and whether it runs at the press.
    pub run_clip: &'a str,
    pub running: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CastSource {
    Sorceress,
    HeroCast,
    Unsupported,
}


pub(crate) fn smooth(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

/// The layer a frame draws over the actor's cast pose (`PoseKey::run_cast_layer`): the run clip at
/// `run_t`, and the weights of the cast pose on the upper subtree and on the remaining bones.
#[derive(Clone, Debug, PartialEq)]
pub struct RunCastLayer {
    pub run: String,
    pub run_t: f32,
    pub w_upper: f32,
    pub w_lower: f32,
}
impl RunCastLayer {
    /// Exact bits for the skin key (perf skinning key match).
    pub fn bits(&self) -> (String, u32, u32, u32) {
        (self.run.clone(), self.run_t.to_bits(), self.w_upper.to_bits(), self.w_lower.to_bits())
    }
    pub fn from_bits(b: &(String, u32, u32, u32)) -> Self {
        Self { run: b.0.clone(), run_t: f32::from_bits(b.1), w_upper: f32::from_bits(b.2), w_lower: f32::from_bits(b.3) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    /// No layer: the actor draws its own pose.
    #[default]
    Off,
    /// Running with the cast on the upper body (including the fade-out after the cast clip ended).
    Run,
    /// The run stopped in the middle of the cast: the lower body blends into the full-body cast.
    Stop,
}

/// The run + cast state of one actor. The actor's own action clock stays the one cast clock; this keeps
/// the run clock and the weights.
#[derive(Clone, Debug, Default)]
pub struct RunCast {
    mode: Mode,
    run: String,
    run_d: f32,
    cast: String,
    cast_d: f32,
    /// Cast time drawn now (mirror of the actor's action time; the last pose after the clip ended).
    cast_t: f32,
    /// Run clip time (looping, continuous through the cast).
    run_t: f32,
    /// Seconds since the press, and the upper weight at the press.
    up_age: f32,
    up_from: f32,
    /// Up age and upper weight when the cast clip ended (fade-out start).
    end: Option<(f32, f32)>,
    /// Seconds since the stop (Stop mode).
    stop_age: f32,
}

/// What the actor applies after a step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sync {
    /// Set the actor's run clock to this phase and drop its own crossfade (the layer owns the blend).
    pub run_t: Option<f32>,
}

impl RunCast {
    pub fn mode(&self) -> Mode {
        self.mode
    }
    /// The run goes on under the cast: movement is not held and the walk destination stays.
    pub fn running(&self) -> bool {
        self.mode == Mode::Run
    }
    pub fn active(&self) -> bool {
        self.mode != Mode::Off
    }
    pub fn run_t(&self) -> f32 {
        self.run_t
    }
    pub fn cast_t(&self) -> f32 {
        self.cast_t
    }
    pub fn cast_clip(&self) -> &str {
        &self.cast
    }
    /// sound_i seam (`audio::steps_layer`): the run clip, run clock and run length while the run goes
    /// on under the cast, so the run's own footstep events keep sounding. None from the stop on (no steps).
    pub fn run_layer(&self) -> Option<(String, f32, f32)> {
        self.running().then(|| (self.run.clone(), self.run_t, self.run_d))
    }
    /// A supported press while running: the cast starts on the upper body at the run phase `run_phase`.
    /// A press during the fade-out of the previous run + cast keeps the run clock and fades in from the
    /// weight reached (AUTHORED continuity).
    pub fn begin(&mut self, run: &str, run_d: f32, cast: &str, cast_d: f32, run_phase: f32) -> Result<()> {
        need(run_d > 0. && cast_d > 0. && run_phase.is_finite(), "run + cast clip durations")?;
        let (w, _) = self.weights();
        let keep = self.mode == Mode::Run && self.run == run;
        self.up_from = if keep { w } else { 0. };
        if !keep {
            self.run_t = run_phase.rem_euclid(run_d);
        }
        self.mode = Mode::Run;
        self.run = run.to_string();
        self.run_d = run_d;
        self.cast = cast.to_string();
        self.cast_d = cast_d;
        self.cast_t = 0.;
        self.up_age = 0.;
        self.end = None;
        self.stop_age = 0.;
        Ok(())
    }
    /// Drop the layer at once (avatar switch, placement).
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    /// (upper weight, lower weight) of the cast pose now.
    pub fn weights(&self) -> (f32, f32) {
        let up = match self.end {
            None => self.up_from + (1. - self.up_from) * smooth(self.up_age / FADE),
            Some((at, w)) => w * (1. - smooth((self.up_age - at) / FADE)),
        };
        match self.mode {
            Mode::Off => (0., 0.),
            Mode::Run => (up, 0.),
            Mode::Stop => (up, smooth(self.stop_age / FADE)),
        }
    }
    /// One play step, after the actor advanced its clocks: `running` = the play layer runs this frame,
    /// `action_t` = the actor's action time after the step (None = the cast clip ended).
    pub fn step(&mut self, running: bool, dt: f32, action_t: Option<f32>) -> Sync {
        let dt = dt.max(0.);
        match self.mode {
            Mode::Off => Sync { run_t: None },
            Mode::Run => {
                self.run_t = (self.run_t + dt).rem_euclid(self.run_d);
                self.up_age += dt;
                match action_t {
                    Some(t) => {
                        self.cast_t = t.min((self.cast_d - 1e-4).max(0.));
                        if !running {
                            self.mode = Mode::Stop;
                            self.stop_age = 0.;
                            return Sync { run_t: None };
                        }
                    }
                    None => {
                        if self.end.is_none() {
                            let (w, _) = self.weights();
                            self.end = Some((self.up_age, w));
                            self.cast_t = (self.cast_d - 1e-4).max(0.);
                        }
                        // The run stopped after the cast clip ended: the existing run -> idle cut (no layer).
                        if !running || self.weights().0 <= 0. {
                            let t = self.run_t;
                            self.clear();
                            return Sync { run_t: running.then_some(t) };
                        }
                    }
                }
                Sync { run_t: Some(self.run_t) }
            }
            Mode::Stop => {
                // The outgoing run keeps its own clock (actorblend rule for an outgoing loop).
                self.run_t = (self.run_t + dt).rem_euclid(self.run_d);
                self.up_age += dt;
                self.stop_age += dt;
                match action_t {
                    Some(t) => self.cast_t = t.min((self.cast_d - 1e-4).max(0.)),
                    // The cast clip ended inside the stop blend: the actor's own cast -> neutral rule takes over.
                    None => self.clear(),
                }
                let (u, l) = self.weights();
                if self.mode == Mode::Stop && u >= 1. && l >= 1. {
                    self.clear();
                }
                Sync { run_t: None }
            }
        }
    }
    /// The layer drawn now (None = the actor's own pose).
    pub fn layer(&self) -> Option<RunCastLayer> {
        if self.mode == Mode::Off {
            return None;
        }
        let (w_upper, w_lower) = self.weights();
        Some(RunCastLayer { run: self.run.clone(), run_t: self.run_t, w_upper, w_lower })
    }
}

/// Actor hook: one layer step with the actor's action after its own step (`action` = (name, time); the
/// layer follows the action only while it is its cast clip).
pub fn step_actor(rc: &mut RunCast, running: bool, dt: f32, action: Option<&(String, f32)>) -> Sync {
    let t = action.filter(|(c, _)| c == rc.cast_clip()).map(|(_, t)| *t);
    rc.step(running, dt, t)
}

/// The first spine joint in the installed player skeletons. Unrecognized rigs keep their full-body action.
pub fn spine_root(skeleton: &Skeleton) -> Option<usize> {
    skeleton.bones.iter().position(|b| matches!(b.name.as_str(), "spine_01" | "spine_01_bind_jnt" | "spine_01_M_JNT"))
}

/// Select the spine subtree in this skeleton's parent-first order. On the accepted Sorceress rig
/// this is exactly the 127 bones rooted at bone 4 (checked against MotionRig::sorceress).
pub fn mask(skeleton: &Skeleton) -> Result<Vec<bool>> {
    let root = spine_root(skeleton).ok_or_else(|| crate::Error::Invalid("runcast: no installed first spine joint".into()))?;
    let mut upper = Vec::with_capacity(skeleton.bones.len());
    for (i, bone) in skeleton.bones.iter().enumerate() {
        need(bone.parent >= -1 && bone.parent < i as i32, "runcast parent-first skeleton")?;
        upper.push(i == root || (bone.parent >= 0 && upper[bone.parent as usize]));
    }
    Ok(upper)
}

/// The pose of a run + cast frame: per bone the run local (original `run` clip at `run_t`) mixed toward
/// the cast local (original `cast` clip at `cast_t`) by the upper weight on masked bones and the lower
/// weight on the others (d2r-motion `AffinePose` arithmetic). A weight of 0 or 1 takes the original local
/// unchanged, so the end states equal the original poses exactly.
pub fn pose(skeleton: &Skeleton, clips: &[(String, Animation)], cast: &str, cast_t: f32, layer: &RunCastLayer) -> Result<Pose> {
    let clip = |n: &str| clips.iter().find(|(c, _)| c == n).map(|(_, a)| a).ok_or_else(|| crate::Error::Invalid(format!("runcast: clip {n} not loaded")));
    let (ra, ca) = (clip(&layer.run)?, clip(cast)?);
    let run = d2r_animation::sample_locals(skeleton, ra, layer.run_t.clamp(0., ra.duration))?;
    let act = d2r_animation::sample_locals(skeleton, ca, cast_t.clamp(0., ca.duration))?;
    let mask = mask(skeleton)?;
    let local = run
        .iter()
        .zip(&act)
        .zip(mask.iter())
        .map(|((r, a), &m)| mix_local(r, a, if m { layer.w_upper } else { layer.w_lower }))
        .collect::<Result<Vec<_>>>()?;
    let parents: Vec<i32> = skeleton.bones.iter().map(|b| b.parent).collect();
    let inverse: Vec<d2r_animation::Matrix> = skeleton.bones.iter().map(|b| b.inverse).collect();
    Ok(d2r_animation::build_pose(&parents, &inverse, &local)?)
}

/// One local matrix toward `b` by weight `w` (0 = `a`, 1 = `b` unchanged; between: AffinePose mix).
pub fn mix_local(a: &[f32; 16], b: &[f32; 16], w: f32) -> Result<[f32; 16]> {
    need(w.is_finite(), "runcast weight")?;
    if w <= 0. {
        return Ok(*a);
    }
    if w >= 1. {
        return Ok(*b);
    }
    let pa = d2r_motion::AffinePose::from_row_matrix(a)?;
    let pb = d2r_motion::AffinePose::from_row_matrix(b)?;
    Ok(pa.mix(&pb, w).to_row_matrix())
}

/// Release times (s) of the avatar clips' `AnimationReleasePoint` events, noted at load
/// ([`note_timelines`]).
static RELEASE: Mutex<Vec<(String, f32)>> = Mutex::new(Vec::new());

/// Load hook (Avatars::load): the Sorceress `combined.timelines`, for the release time of each cast clip.
pub fn note_timelines(timelines: &serde_json::Value) {
    let Some(map) = timelines["timelines"].as_object() else { return };
    let mut out = Vec::new();
    for (clip, t) in map {
        let ev: Vec<&serde_json::Value> = t["animationEvents"].as_array().into_iter().flatten().filter(|e| e["type"] == "AnimationReleasePoint").collect();
        if let [e] = ev.as_slice() {
            if let Some(s) = e["eventTimestamp"].as_f64() {
                out.push((clip.clone(), s as f32));
            }
        }
    }
    if let Ok(mut g) = RELEASE.lock() {
        *g = out;
    }
}

/// The release time of `clip` (None when no single `AnimationReleasePoint` was noted).
pub fn release_s(clip: &str) -> Option<f32> {
    RELEASE.lock().ok()?.iter().find(|(c, _)| c == clip).map(|(_, t)| *t)
}

/// The walk goal of the play layer (x, z), set by the viewer every frame (cap of the origin prediction).
static GOAL: Mutex<Option<[f32; 2]>> = Mutex::new(None);
/// Viewer hook (main.rs, before the cast presses): the play layer's click target (None = WASD or none).
pub fn set_walk_goal(goal: Option<[f32; 2]>) {
    if let Ok(mut g) = GOAL.lock() {
        *g = goal;
    }
}
pub fn walk_goal() -> Option<[f32; 2]> {
    GOAL.lock().ok().and_then(|g| *g)
}

/// HYPOTHESIS (new work): the caster position at the release of a run + cast, predicted at the press:
/// `origin + velocity * release_s` on the ground plane, the travelled distance capped at the walk goal.
/// The classic creation takes the unit position at the release frame; from standing that is the press
/// position. Error: up to speed x release_s when the run turns or stops otherwise inside that time.
pub fn release_origin(origin: [f32; 3], velocity: [f32; 2], release_s: f32, goal: Option<[f32; 2]>) -> [f32; 3] {
    let (vx, vz) = (velocity[0], velocity[1]);
    let speed = (vx * vx + vz * vz).sqrt();
    if !(speed > 1e-6) || !(release_s > 0.) {
        return origin;
    }
    let mut d = speed * release_s;
    if let Some(g) = goal {
        let (gx, gz) = (g[0] - origin[0], g[1] - origin[2]);
        d = d.min((gx * gx + gz * gz).sqrt());
    }
    [origin[0] + vx / speed * d, origin[1], origin[2] + vz / speed * d]
}




/// Off switch of the release-tick build: `D2R_RELEASE_ORIGIN=0` builds the whole cast
/// at the press from the predicted origin (runcast_d behaviour).
pub const RELEASE_ENV: &str = "D2R_RELEASE_ORIGIN";
pub fn release_origin_on() -> bool {
    std::env::var(RELEASE_ENV).map_or(true, |v| v.trim() != "0")
}

/// Which part of a cast cast builds now (runcast HOOK in `CastFx::start_part`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    /// The whole cast at the press: from standing, castapi skills outside [`UNITS_AT_RELEASE`]
    /// (caster-only, Diablo), the switch off. Today's path unchanged (every delay minus 0.0 = the same bits).
    All,
    /// A run + cast press: the caster overlay now; the table chain's missile plan, or the castapi units and
    /// ticker of a [`UNITS_AT_RELEASE`] skill, at the release tick.
    Press,
    /// Set by cast on a `Press` it deferred: the rest waits `release_s` after the press.
    Deferred { release_s: f32 },
    /// The release-tick build: the main missile plan (table chain) or the castapi units and ticker
    /// only, no caster overlay. Table chain: every delay after the press shortened by `shift_s`
    /// (the time since the press), so the 60 Hz ticks keep the press-time grid. castapi: the cast context's
    /// release time is shortened the same way ([`delay`] on `CastInput::release.time`, <= 0).
    Release { shift_s: f32 },
}
impl Part {
    pub fn shift_s(&self) -> f32 {
        match self {
            Part::Release { shift_s } => *shift_s,
            _ => 0.0,
        }
    }
    /// Whether this build includes the caster overlay (not at the release: it started at the press).
    pub fn overlay(&self) -> bool {
        !matches!(self, Part::Release { .. })
    }
    pub fn release(&self) -> bool {
        matches!(self, Part::Release { .. })
    }
}
/// A delay counted from the press, as seen from this build (`All`: `delay_s - 0.0`, the same bits).
pub fn delay(delay_s: f32, part: &Part) -> f32 {
    delay_s - part.shift_s()
}

/// The castapi skills whose own units (`CastSkill::spawn`) and ticker
/// (`CastSkill::ticker`) a run + cast builds at the release tick, from the `CastInput` of that tick (ONE seam
/// in the castapi framework, `cast::start_fx` / `start_ticker`; the owners' unit files unchanged):
/// - `origin` = the caster root of the release tick, `facing` = from that root to the kept target;
/// - `release.time` = the release minus the time since the press (<= 0: every unit reads
///   `release.time.max(0.0)`, so its release frame is the release tick);
/// - `release_rel` from the release pose, as from standing.
/// Same SOURCE rule as the table chain (classic `SKILLS_ExecuteUsedSkill` on the action frame). The caster-only
/// skills (armors, Enchant, Energy Shield, Static Field, Telekinesis, Teleport, Thunder Storm), Inferno (a held
/// channel) and Diablo's skills keep the press build. Ids checked against the owners' constants (CPU test
/// `own_unit_ids_match_the_owners`).
pub const UNITS_AT_RELEASE: [(u32, &str); 7] = [(38, "Charged Bolt"), (46, "Blaze"), (51, "Fire Wall"), (53, "Chain Lightning"), (56, "Meteor"), (59, "Blizzard"), (62, "Hydra")];
pub fn units_at_release(skill: u32) -> bool {
    d2r_assets::skill_identity::retail(skill) && UNITS_AT_RELEASE.iter().any(|(id, _)| *id == skill)
}
/// When cast starts a skill's castapi ticker for this build: at the press (`All`, and a deferred table
/// chain, today's rule), at the release tick for a deferred [`UNITS_AT_RELEASE`] skill.
pub fn ticker_now(part: &Part, units_at_release: bool) -> bool {
    match part {
        Part::All | Part::Press => true,
        Part::Deferred { .. } => !units_at_release,
        Part::Release { .. } => units_at_release,
    }
}

/// Per-frame trace of the run + cast pose (`D2R_RUNCAST_TRACE=1`; default off, a
/// diagnostic): the drawn pose key (clip, time, crossfade from), the layer (run clip and time, weights), the
/// actor's action time (the one cast clock) and the source crossfade of the state pair.
pub const TRACE_ENV: &str = "D2R_RUNCAST_TRACE";
pub fn trace_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(TRACE_ENV).is_ok_and(|v| v.trim() == "1"))
}
/// The source crossfade of the run -> cast state pair of the last run + cast (from state, to state,
/// `crossfadeSeconds`; `sorceress_state_machine.json` `transition_from_PMODE_RUN_to_PMODE_CAST`).
pub static SOURCE: Mutex<Option<(String, String, f32)>> = Mutex::new(None);
static TRACE_CLOCK: Mutex<(u64, f64)> = Mutex::new((0, 0.0));
/// Actor hook (`begin_runcast`): the state pair of this run + cast.
pub fn note_source(pair: Option<(String, String, f32)>) {
    if let Ok(mut g) = SOURCE.lock() {
        *g = pair;
    }
}
/// One trace line (pure; [`trace`] prints it).
pub fn trace_line(frame: u64, t: f64, key: Option<&crate::map_actor::PoseKey>, rc: &RunCast, action: Option<&(String, f32)>, running: bool, source: Option<&(String, String, f32)>) -> String {
    let (wu, wl) = rc.weights();
    let pose = match key {
        Some(k) => {
            let from = k.from.as_ref().map_or_else(|| "-".to_string(), |(c, ft, w)| format!("{c}@{ft:.4} w_out {w:.4}"));
            let layer = k.run_cast_layer.as_ref().map_or_else(|| "-".to_string(), |l| format!("{}@{:.4} w_upper {:.4} w_lower {:.4}", l.run, l.run_t, l.w_upper, l.w_lower));
            format!("pose {}@{:.4} from {from} layer {layer}", k.clip, k.t)
        }
        None => "pose ?".to_string(),
    };
    let act = action.map_or_else(|| "-".to_string(), |(c, a)| format!("{c}@{a:.4}"));
    let src = source.map_or_else(|| "source pair UNRESOLVED".to_string(), |(f, to, x)| format!("source {f} -> {to} crossfadeSeconds {x}"));
    format!("906 runcast trace f{frame} t {t:.4} mode {:?} running {running} {pose} action {act} weights ({wu:.4}, {wl:.4}) stop_age {:.4}; {src}; viewer stop blend {FADE} s smoothstep (APPROVED fade duration)", rc.mode(), rc.stop_age)
}
/// Actor hook (end of `set_player`, with the trace on): print this frame's line while a run + cast layer, a cast
/// action or a crossfade is drawn.
pub fn trace(key: Option<&crate::map_actor::PoseKey>, rc: &RunCast, action: Option<&(String, f32)>, running: bool, dt: f32) {
    let Ok(mut c) = TRACE_CLOCK.lock() else { return };
    c.0 += 1;
    c.1 += dt as f64;
    if !(rc.active() || action.is_some() || key.is_some_and(|k| k.from.is_some())) {
        return;
    }
    let src = SOURCE.lock().ok().and_then(|g| g.clone());
    println!("{}", trace_line(c.0, c.1, key, rc, action, running, src.as_ref()));
}

pub type Key = (u32, [u32; 3], [u32; 3]);
pub fn key(skill: u32, origin: [f32; 3], target: [f32; 3]) -> Key {
    (skill, origin.map(f32::to_bits), target.map(f32::to_bits))
}
/// Run + cast presses not yet taken by cast (exact skill, origin and target bits; the last 8 kept).
pub static PRESS: Mutex<Vec<Key>> = Mutex::new(Vec::new());
pub fn mark_press(skill: u32, origin: [f32; 3], target: [f32; 3]) {
    if let Ok(mut g) = PRESS.lock() {
        g.push(key(skill, origin, target));
        let n = g.len();
        if n > 8 {
            g.drain(..n - 8);
        }
    }
}





/// Avatar hook: start the layer over the cast clip just started.
pub fn begin_actor(actor: &mut crate::map_actor::PlayerActor, cast: &str) {
    if let Err(e) = actor.begin_runcast(cast) {
        println!("906 runcast WITHHELD ({e}): the cast plays full body");
    }
}

/// Off switch of the caster overlay attachment: `D2R_OVERLAY_FOLLOW=0` places the
/// caster overlay once at the cast start (the earlier cast rule).
pub const FOLLOW_ENV: &str = "D2R_OVERLAY_FOLLOW";
pub fn overlay_follow_on() -> bool {
    // cast-stability 1212: read once (the per-frame read cost about 0.4 s per 16 s on the cast pool).
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(FOLLOW_ENV).map_or(true, |v| v.trim() != "0"))
}
/// The active avatar's root of this frame (None with the follow off) and its facing (None with the turn off),
/// for the caster overlay attachment.
static FOLLOW: Mutex<Option<([f32; 3], Option<[f32; 3]>)>> = Mutex::new(None);
/// The caster overlay anchor rule: the unit root of this frame while the follow is on, else none (the overlay
/// keeps its cast-start anchor).
pub fn follow_rule(on: bool, at: [f32; 3]) -> Option<[f32; 3]> {
    on.then_some(at)
}
/// Off switch of the caster overlay rotation: `D2R_OVERLAY_TURN=0` keeps the cast-start
/// facing toward the target (the earlier rule) while the position still follows.
pub const TURN_ENV: &str = "D2R_OVERLAY_TURN";
pub fn overlay_turn_on() -> bool {
    // cast-stability 1212: read once (the per-frame read cost about 0.4 s per 16 s on the cast pool).
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(TURN_ENV).map_or(true, |v| v.trim() != "0"))
}
/// The caster overlay heading rule: the unit root's horizontal facing (normalised) while the turn is on.
pub fn turn_rule(on: bool, facing: Option<[f32; 3]>) -> Option<[f32; 3]> {
    let f = facing.filter(|_| on)?;
    let l = (f[0] * f[0] + f[2] * f[2]).sqrt();
    (l > 1e-6).then(|| [f[0] / l, 0.0, f[2] / l])
}
/// Actor hook (end of `set_player` of the active avatar): the root of this frame and the model's world forward.
pub fn note_root(at: [f32; 3], facing: Option<[f32; 3]>) {
    if let Ok(mut g) = FOLLOW.lock() {
        *g = follow_rule(overlay_follow_on(), at).map(|a| (a, turn_rule(overlay_turn_on(), facing)));
    }
}

// Frost Nova and Nova follow the moving caster (AUTHORED DEVIATION).

/// Off switch: `D2R_NOVA_FOLLOW=0` leaves the nova ring where it was created (the SOURCE rule).
pub const NOVA_FOLLOW_ENV: &str = "D2R_NOVA_FOLLOW";
pub fn nova_follow_on() -> bool {
    // cast-stability 1212: read once (the per-frame read cost about 0.4 s per 16 s on the cast pool).
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(NOVA_FOLLOW_ENV).map_or(true, |v| v.trim() != "0"))
}
/// Only Frost Nova and Nova (skills.txt `*Id` 44 and 48) move their rings with the caster.
pub const NOVA_FOLLOW_SKILLS: [u32; 2] = [44, 48];
/// Move the visual centre and the monster hit region together as the caster runs.
/// - SOURCE: `srvdofunc` 22 creates 64 independent `frostnova` / `nova` missiles at the caster
///   (`SKILLS_CreateMissileRing`, D2MOO SkillSor.cpp:595 / Skills.cpp:3267); each is its own unit with its own
///   `UnitRootComponent` (`data/hd/missiles/frost_nova.json`, `electric_nova.json`) and `pSrvDoFunc` 1 (plain
///   move). Nothing attaches the ring to the caster.
/// - AUTHORED DEVIATION: each ring missile's simulation origin moves by the caster
///   root's displacement since the missile was built (the whole ring and its particles travel rigidly with her),
///   and its live hit tracer moves by the same displacement in Q16 before every 25 Hz test.
/// - A caster that has not moved gives the creation anchor bit for bit and a zero shift (standing casts unchanged).
#[derive(Clone, Debug, PartialEq)]
pub struct NovaFollow {
    pub root0: [f32; 3],
    pub anchor0: [f32; 3],
    /// Q16 shift already applied to the hit tracer.
    pub applied: [i64; 2],
    /// The caster has left `root0` at least once (the wall end then comes from the live tracer).
    pub moved: bool,
    /// Last 10-tick block traced (`trace_due`).
    pub traced: Option<usize>,
}
impl NovaFollow {
    /// The follow state of a new missile of `skill` anchored at `anchor`, with the caster root `root` of this frame;
    /// None for other skills, with the switch off, or without a root.
    pub fn start(skill: u32, anchor: [f32; 3], root: Option<[f32; 3]>, on: bool) -> Option<Self> {
        (on && d2r_assets::skill_identity::retail(skill) && NOVA_FOLLOW_SKILLS.contains(&skill)).then_some(())?;
        Some(Self { root0: root?, anchor0: anchor, applied: [0; 2], moved: false, traced: None })
    }
    /// The log line of the ring centre (missile 0 of a cast that moved), once per 10 viewer ticks.
    pub fn trace_due(&mut self, skill: &str, live_ticks: usize, anchor: [f32; 3]) -> Option<String> {
        let k = live_ticks / 10;
        if !self.moved || self.traced == Some(k) {
            return None;
        }
        self.traced = Some(k);
        let d: [f32; 3] = std::array::from_fn(|j| anchor[j] - self.anchor0[j]);
        Some(format!("906 runcast {skill} nova follow: tick {live_ticks} centre [{:.2}, {:.2}, {:.2}] = creation centre + caster displacement [{:.2}, {:.2}, {:.2}] ({:.2} HD); hit tracer shifted {:?} Q16 (AUTHORED DEVIATION, {NOVA_FOLLOW_ENV}=0 off)", anchor[0], anchor[1], anchor[2], d[0], d[1], d[2], (d[0] * d[0] + d[2] * d[2]).sqrt(), self.applied))
    }
    /// The anchor of this frame and the Q16 shift still to apply to the hit tracer, for the caster root `root`.
    pub fn step(&mut self, root: [f32; 3]) -> ([f32; 3], [i64; 2]) {
        if root == self.root0 {
            let back = [-self.applied[0], -self.applied[1]];
            self.applied = [0; 2];
            return (self.anchor0, back);
        }
        self.moved = true;
        let anchor = std::array::from_fn(|j| self.anchor0[j] + (root[j] - self.root0[j]));
        let (q0, q) = (d2r_game::missile_collision::world_to_q16(self.root0[0], self.root0[2]), d2r_game::missile_collision::world_to_q16(root[0], root[2]));
        let total = [q[0] - q0[0], q[1] - q0[1]];
        let shift = [total[0] - self.applied[0], total[1] - self.applied[1]];
        self.applied = total;
        (anchor, shift)
    }
}
/// The wall end of a following nova once the caster moved: the live tracer's end tick when it stopped with life
/// left (a barrier: nova rows have `CollideKill` 0), else the full Range. Before the caster moves, the cast-point
/// wall trace stands (the same bits as a standing cast).
pub fn nova_wall_range(live_end: Option<(u32, i32)>, range_full_s: f32, ticks_per_s: f32) -> (f32, bool) {
    match live_end {
        Some((tick, left)) if left > 0 => ((tick as f32 / ticks_per_s).min(range_full_s), true),
        _ => (range_full_s, false),
    }
}
/// cast hook (caster overlay step): the caster overlay is attached to the unit root for its whole life,
/// from standing and under a run + cast.
/// - SOURCE, classic (D2MOO 2eef3a65 D2Common Units.cpp `UNITS_SetOverlay`): a cast overlay is the unit's
///   `STAT_UNIT_DOOVERLAY` stat, a property of the unit, not a world-placed object.
/// - SOURCE, D2R (unit-root parent route): the overlay
///   definition instance takes as parent the cloned entity with the unit's UnitRootComponent; the overlay
///   entity root transform is identity (`overlays/sorceress/*_cast_*.json`, `inheritOnlyPosition` false).
/// - Position follows the root. The approved fire projectile comparison kept the cast-start facing
///   toward the target. Native rotation, runtime scale and behavior on avatar switch remain UNRESOLVED.
///   The viewer follows the new active avatar.
pub fn follow() -> Option<[f32; 3]> {
    FOLLOW.lock().ok().and_then(|g| g.map(|(a, _)| a))
}
/// cast hook (caster overlay step): the overlay heading = the unit root's facing.
/// - SOURCE (structure): the overlay entity is a child of the unit-root entity with an identity local transform
///   and `inheritOnlyPosition` false (`overlays/sorceress/*_cast_*.json`), so it takes the root's rotation too.
/// - SOURCE (unit hierarchy transform update and the unit path heading getter): the root matrix composes position, a quaternion from the unit heading on the
///   non-override branch (`doNotInheritRotation` false) and scale; the binding passes that root to the update.
/// - The viewer's unit root is the actor root (position + yaw), the same root the model is drawn by.
/// - UNRESOLVED: the player-type heading branch (validated for missiles only), whether the update runs
///   every frame for a player, runtime scale.
pub fn follow_dir() -> Option<[f32; 3]> {
    FOLLOW.lock().ok().and_then(|g| g.and_then(|(_, d)| d))
}
/// cast hook: the caster overlay placement policy line (replaces "not followed").
pub fn follow_policy() -> String {
    if overlay_follow_on() {
        let turn = if overlay_turn_on() {
            format!("rotation: the root's facing every frame (SOURCE structure: identity child of the unit-root entity, inheritOnlyPosition false; root rotation = unit heading on the non-override branch, player heading branch UNRESOLVED); {TURN_ENV}=0 keeps the cast-start facing")
        } else {
            format!("rotation: kept at the cast start ({TURN_ENV}=0)")
        };
        format!("caster movement: the overlay follows the caster root for its whole life (SOURCE: classic UNITS_SetOverlay unit stat, D2R overlay parent = unit root entity); {turn}; {FOLLOW_ENV}=0 off")
    } else {
        format!("caster movement: not followed ({FOLLOW_ENV}=0: the overlay stays where the cast started)")
    }
}

impl crate::map_actor::PlayerActor {
    /// Run layer for `crate::audio::steps_layer(a, a.active_actor().run_layer())` in scene.rs.
    pub fn run_layer(&self) -> Option<(String, f32, f32)> {
        self.runcast().run_layer()
    }
}

/// The once-per-run console line of the policies (first run + cast).
pub fn policy_line() -> &'static str {
    "906 runcast run + cast: lower body original run clip on its own clock, upper body the cast clip on the cast clock, mask active rig first-spine subtree (127 bones on the approved Sorceress), 150 ms smoothstep in/out (APPROVED, d2r-motion); the skill is cast as from standing (same release, effects, sounds); walk destination kept; stop mid cast -> 150 ms lower-body blend into the full-body cast at the same cast phase (AUTHORED); release origin = the caster root at the release tick (SOURCE rule, D2MOO action frame; D2R server action frame UNRESOLVED; D2R_RELEASE_ORIGIN=0 -> press-time prediction, HYPOTHESIS); facing follows the run (UNRESOLVED, no aim layer); D2R_RUNCAST=0 off"
}



// ------------------------------------------------------------------------------------------------------------
// AUTHORED DEVIATION for Sorceress fire casts: the spiral follows the caster while the glowing
// ground stays at the cast start. In reported original behavior both stay at the cast start.
// Standing still gives bit-identical output under both rules (one instance, same world).

/// Off switch: `D2R_FIRE_CAST_FOLLOW=0` = reported original behavior (the whole fire cast overlay stays at the cast start).
pub const FIRE_CAST_FOLLOW_ENV: &str = "D2R_FIRE_CAST_FOLLOW";
pub fn fire_cast_follow_on() -> bool {
    std::env::var(FIRE_CAST_FOLLOW_ENV).map_or(true, |v| v.trim() != "0")
}
/// The cast program of the shared Sorceress overlay `fire_cast_2` (skills.txt castoverlay of Blaze, Fire Ball,
/// Fire Wall, Meteor and Hydra; overlays/sorceress/fire_cast_2.json VfxDefinitionComponent). SOURCE.
pub const FIRE_CAST_PROGRAM: &str = "overlays/sorceress/fire_cast_2/vfx_fire_cast_2.particles";
/// The glowing-ground layers of that program by their source `LayerName` (CLayerCompileCache):
/// - `MaindecalSmokeSahder` (layer 18, the only drawn layer of the `decal` emitter; T_FX_scortch_gradient02 and
///   the nova mask: the glowing scorch on the floor),
/// - `flatGroundFireMesh` (layer 25, fx_mesh_polarDiscLump.model under the `circle` emitter),
/// - `sparksFloor` (layer 20, glow cards under the `circle` emitter).
/// Every other drawn layer is the spiral group: `randMotioNIssueProto` (5, 28: the inward ring cards), `ribbon`
/// (34), `randMeshExperimentalProto03` (14, fx_mesh_fire_cylinder.model: the tornado), `sparks` (27), `smoke` (30);
/// the two `light` layers (3, 4) light with the spiral (light1124 path, drawn from the overlay anchor).
/// Layer names and meshes suggest this grouping. The assignment of sparksFloor and the lights
/// remains UNRESOLVED.
pub const FIRE_CAST_GROUND: [&str; 3] = ["MaindecalSmokeSahder", "flatGroundFireMesh", "sparksFloor"];
/// Extra serial bit of the ground part's draw instance (inside the cast serial range of cast).
pub const FIRE_CAST_GROUND_SERIAL: u64 = 1 << 42;

/// Per source layer: does the layer belong to the glowing ground of the fire cast overlay? Empty for any other
/// program (the split applies to `vfx_fire_cast_2` only).
pub fn fire_cast_ground_layers(program_key: &str, program: &d2r_particles::pvm::EffectProgram) -> Vec<bool> {
    if !program_key.replace('\\', "/").to_ascii_lowercase().ends_with(FIRE_CAST_PROGRAM) {
        return Vec::new();
    }
    let model = program.model();
    program
        .layers
        .iter()
        .map(|l| model.objects.iter().find(|o| o.uid_is(&l.source_uid)).is_some_and(|o| FIRE_CAST_GROUND.contains(&o.string("LayerName"))))
        .collect()
}

/// The fire cast overlay of one cast: the cast-start anchor, the ground mask per drawn record and the rule.
#[derive(Clone, Debug, PartialEq)]
pub struct FireCast {
    pub anchor0: [f32; 3],
    /// Per record of the bound effect (record order of `NativeEffect::configs`): drawn at the cast start.
    pub ground: Vec<bool>,
    /// The deviation is on (spiral follows, ground stays); off = the whole overlay stays at `anchor0`.
    pub split: bool,
    traced: Option<usize>,
}
impl FireCast {
    /// `ground_layers` per source layer, `record_layers` = the source layer of every record. None when no layer is
    /// ground (any other program: the overlay keeps rule 7).
    pub fn start(ground_layers: &[bool], record_layers: &[usize], anchor0: [f32; 3], split: bool) -> Option<Self> {
        if !ground_layers.iter().any(|g| *g) {
            return None;
        }
        let ground = record_layers.iter().map(|&l| ground_layers.get(l).copied().unwrap_or(false)).collect();
        Some(Self { anchor0, ground, split, traced: None })
    }
    /// The overlay anchor of this frame: the unit root (rule 7) with the deviation on, the cast start with it off.
    pub fn anchor(&self, root: Option<[f32; 3]>, current: [f32; 3]) -> [f32; 3] {
        if self.split { root.unwrap_or(current) } else { self.anchor0 }
    }
    /// The ground records need their own instance at the cast start: only once the anchor left the cast start.
    pub fn ground_apart(&self, anchor: [f32; 3]) -> bool {
        self.split && anchor != self.anchor0 && self.ground.iter().any(|g| *g)
    }
    /// One trace line per 30 ticks while the parts are apart (GPU log evidence).
    pub fn trace_due(&mut self, skill: &str, live_ticks: usize, anchor: [f32; 3], spiral: usize, ground: usize) -> Option<String> {
        if self.traced.is_some_and(|t| live_ticks < t + 30) {
            return None;
        }
        self.traced = Some(live_ticks);
        let d = ((anchor[0] - self.anchor0[0]).powi(2) + (anchor[2] - self.anchor0[2]).powi(2)).sqrt();
        Some(format!("906 runcast {skill} fire cast overlay: tick {live_ticks}: spiral {spiral} record(s) at the unit root {anchor:?}, glowing ground {ground} record(s) at the cast start {:?} ({d:.2} HD apart)", self.anchor0))
    }
}
/// cast hook (caster overlay step): the overlay anchor of this frame (rule 7 for every overlay but fire_cast_2).
pub fn overlay_anchor(fire: Option<&FireCast>, current: [f32; 3]) -> [f32; 3] {
    let root = follow();
    match fire {
        Some(f) => f.anchor(root, current),
        None => root.unwrap_or(current),
    }
}
/// cast hook: the policy line of the fire cast overlay.
pub fn fire_cast_policy(f: &FireCast) -> String {
    let n = f.ground.iter().filter(|g| **g).count();
    if f.split {
        format!("fire cast overlay (AUTHORED DEVIATION): the spiral layers follow the moving caster, the glowing-ground layers {FIRE_CAST_GROUND:?} ({n} of {} records) stay at the cast start (the original reportedly keeps the whole overlay at the cast start); {FIRE_CAST_FOLLOW_ENV}=0 restores that behavior", f.ground.len())
    } else {
        format!("fire cast overlay: the whole overlay stays at the cast start ({FIRE_CAST_FOLLOW_ENV}=0, reported original behavior)")
    }
}

// ------------------------------------------------------------------------------------------------------------
// Leaving a standing cast into a run.
// SOURCE (sorceress_state_machine.json, transitions_from_PMODE_CAST): CAST -> RUN 0.2 s, CAST -> NEUTRAL 0.1 s.
// Viewer path (default): a standing cast holds movement (`running` false) until its clip ends; at the end the actor
// starts the CAST -> NEUTRAL fade; the run starts one frame later (idle -> run is a cut), and that running fade carries
// the outgoing cast pose into the run clip. UNRESOLVED: which mode chain the original takes after a held cast
// (direct CAST -> RUN, or CAST -> NEUTRAL -> RUN), so the default stays today's path.

/// Switch: `D2R_CAST_RUN_FADE=1` = a run that starts while the cast -> neutral fade of a standing cast runs takes
/// the source CAST -> RUN item instead. The default keeps the CAST -> NEUTRAL fade.
pub const CAST_RUN_FADE_ENV: &str = "D2R_CAST_RUN_FADE";
/// Test override of the switch: -1 = the environment, 0 = off, 1 = on.
pub(crate) static CAST_RUN_FADE_FORCE: std::sync::atomic::AtomicI8 = std::sync::atomic::AtomicI8::new(-1);
pub fn cast_run_fade_on() -> bool {
    match CAST_RUN_FADE_FORCE.load(std::sync::atomic::Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => std::env::var(CAST_RUN_FADE_ENV).is_ok_and(|v| v.trim() == "1"),
    }
}
/// The fade of the frame a run starts out of a standing cast, as (elapsed, seconds), or None = keep the fade as it is.
/// - Only with the variant on, on the frame `running` turns true with no action playing, while the running fade is
///   the action-end fade into neutral (`seconds` == the source item from the fade's outgoing state to Neutral).
/// - Seconds = the source item from that state to Run. The elapsed time is scaled to keep the blend weight of this
///   frame (AUTHORED continuity: no pose step at the switch; the original would have started the 0.2 s fade one frame
///   earlier, at the cast end).
pub fn cast_run_fade(on: bool, was_running: bool, running: bool, action_now: bool, fade: Option<(f32, f32)>, to_idle: Option<f32>, to_run: Option<f32>) -> Option<(f32, f32)> {
    if !on || was_running || !running || action_now {
        return None;
    }
    let ((elapsed, seconds), idle, run) = (fade?, to_idle?, to_run?);
    (seconds > 0. && seconds == idle && run > 0. && run != seconds).then(|| (elapsed / seconds * run, run))
}
/// The policy line of rule 9.
pub fn cast_run_fade_policy() -> String {
    if cast_run_fade_on() {
        format!("rule 9: a run out of a standing cast fades by the source CAST -> RUN item (0.2 s for the Sorceress), weight kept at the switch ({CAST_RUN_FADE_ENV}=1, variant; the original mode chain is UNRESOLVED)")
    } else {
        format!("rule 9: a run out of a standing cast keeps the cast -> neutral fade (0.1 s for the Sorceress) into the run clip (today's path; the original mode chain is UNRESOLVED; {CAST_RUN_FADE_ENV}=1 = the source CAST -> RUN item)")
    }
}

#[cfg(test)]
mod cast_run_fade_tests {
    use super::*;
    /// The decision: only the first running frame after a standing cast, only over the action-end fade into neutral.
    #[test]
    fn cast_run_fade_decision() {
        let f = Some((1. / 60., 0.1));
        assert_eq!(cast_run_fade(false, false, true, false, f, Some(0.1), Some(0.2)), None, "default: today's path");
        let (e, s) = cast_run_fade(true, false, true, false, f, Some(0.1), Some(0.2)).unwrap();
        assert_eq!(s, 0.2);
        assert!((e / s - (1. / 60.) / 0.1).abs() < 1e-6, "blend weight kept");
        assert_eq!(cast_run_fade(true, true, true, false, f, Some(0.1), Some(0.2)), None, "already running");
        assert_eq!(cast_run_fade(true, false, false, false, f, Some(0.1), Some(0.2)), None, "not running");
        assert_eq!(cast_run_fade(true, false, true, true, f, Some(0.1), Some(0.2)), None, "an action plays");
        assert_eq!(cast_run_fade(true, false, true, false, None, Some(0.1), Some(0.2)), None, "no fade");
        assert_eq!(cast_run_fade(true, false, true, false, Some((0.01, 0.05)), Some(0.1), Some(0.2)), None, "another fade");
        assert_eq!(cast_run_fade(true, false, true, false, f, Some(0.1), None), None, "no run item");
    }
    /// Installed Sorceress: a standing hth_cast, the stick held from the cast end on. Pins today's path (the
    /// cast -> neutral 0.1 s fade carries into the run clip) and the variant (0.2 s, weight kept).
    #[test]
    #[ignore = "needs the installed game (D2R_GAME_FILES) --include-ignored"]
    fn standing_cast_into_run() {
        let game = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
        let dt = 1. / 60.;
        let mut run = |force: i8| {
            CAST_RUN_FADE_FORCE.store(force, std::sync::atomic::Ordering::Relaxed);
            let mut p = crate::map_actor::PlayerActor::from_entity(&mut src, crate::map_actor::SORCERESS_ENTITY, &["hth_cast"]).unwrap();
            p.set_player([0.; 3], false, dt);
            p.play_action("hth_cast").unwrap();
            let mut log = vec![];
            let mut running = false;
            for _ in 0..90 {
                // The viewer holds movement while the clip plays and runs from the frame after it ended.
                let busy = p.pose_key_now().unwrap().clip == "hth_cast";
                p.set_player([0.; 3], running, dt);
                let k = p.pose_key_now().unwrap();
                log.push((running, k.clip.clone(), p.fade_now().map(|(c, e, s)| (c.to_string(), e, s)), k.from.as_ref().map(|f| f.2)));
                running = running || !busy;
            }
            CAST_RUN_FADE_FORCE.store(-1, std::sync::atomic::Ordering::Relaxed);
            log
        };
        for (force, want) in [(0i8, 0.1f32), (1, 0.2)] {
            let log = run(force);
            let first = log.iter().position(|l| l.0).expect("the run starts");
            for l in &log[first.saturating_sub(2)..(first + 14).min(log.len())] {
                println!("variant {force}: running {} clip {} fade {:?} outgoing weight {:?}", l.0, l.1, l.2, l.3);
            }
            let end = log.iter().position(|l| l.2.as_ref().is_some_and(|f| f.0 == "hth_cast")).expect("a cast-end fade");
            assert_eq!(log[end].2.as_ref().unwrap().2, 0.1, "the cast end fades by CAST -> NEUTRAL first");
            assert!(first > end, "the run starts after the cast end");
            let at = &log[first];
            assert_eq!(at.1, "hth_run", "the run clip is drawn on the first running frame");
            let f = at.2.as_ref().expect("the cast fade still runs into the run clip");
            assert_eq!(f.0, "hth_cast");
            assert_eq!(f.2, want, "variant {force}");
            // Weight continuity at the switch: the outgoing weight does not rise between the two frames.
            let (w0, w1) = (log[first - 1].3.unwrap_or(0.), at.3.unwrap_or(0.));
            assert!(w1 <= w0 + 1e-6, "variant {force}: outgoing weight {w0} -> {w1}");
            let frames = log[first..].iter().take_while(|l| l.2.is_some()).count();
            println!("variant {force}: cast end at frame {end}, run from frame {first}, the cast pose blends out over {frames} more running frame(s)");
        }
    }
}


