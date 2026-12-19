//! diabclip: the SpawnVFX events of Diablo's cast clips, played on his hand bones.
//!
//! SOURCE: data/hd/character/enemy/diablo/animation/combined.timelines. The cast clips carry:
//!
//! | clip | event | program | bone |
//! |---|---|---|---|
//! | skill2 (1.9 s, DiabCold) | SpawnVFX t 0, duration -1 | vfx_diablo_skill2_fx | hand_middle_01_R_JNT |
//! | skill2 | SpawnObjectEffect t 0, hardKillOnTimeout | vfx_diablo_skill2_objfx | unitPart rhand |
//! | skill3 (1.766667 s, DiabWall / PrimeFirewall / DiabPrison) | 2x SpawnVFX t 0, duration -1 | vfx_diablo_skill3_fx | hand_middle_01_R_JNT, hand_middle_01_L_JNT |
//! | skill3 | 2x SpawnObjectEffect t 0 | vfx_diablo_skill3_rhand_objfx / _lhand_objfx | unitPart rhand / lhand |
//! | cast_start / cast_loop (DiabLight) | 2x SpawnVFXConnected, duration -1 | Diablo_lightning_hands(_loop) | arm_elbowBendy_01 -> arm_wrist_00 (R, L) |
//! | skill1 (DiabFire) | none | | |
//!
//! Port (this module):
//! - `SpawnVFX` with `attachToEntity` true: one program instance from the event time; its owner position follows
//!   the named bone (the clip's original pose x the actor world at the cast, sampled at 60 Hz). A finite
//!   `translationOffset` is the unit's emitter offset, added to the bone position in world axes (y up), as monfx
//!   and the druid skill1 effects add it (HYPOTHESIS: the original frame of the offset is UNRESOLVED). A non-zero
//!   rotation offset or an orientation bone is not ported. The installed Diablo cast and death events all have zero
//!   offsets (SOURCE, CPU test `installed_diablo_clip_offsets_are_zero`).
//! - duration -1: effect.isRunning until the clip end (HYPOTHESIS: -1 = the clip's length; the death clip's
//!   positive durations are the other form), then the source soft stop (`hardKillOnTimeout` false: born particles
//!   finish, SOURCE flag).
//! - orientation: `orientationBoneName` empty -> the owner keeps the entity (actor) orientation (HYPOTHESIS).
//! - `SpawnVFXConnected`: the owner follows `sourceBoneName` as a SpawnVFX owner does (HYPOTHESIS: the same attach
//!   route); the effect attribute `__a_TargetBone` (float3) is the `targetBoneName` bone's world position, rewritten
//!   every tick (SOURCE: the native TargetBone writer = bone translation x entity world matrix, called from a system
//!   update. The per-frame rate is a HYPOTHESIS from the static call chain). Value
//!   space: the unit's simulation space (world minus the anchor, like the owner pose). `D2R_DIABCONNECT=0` off.
//! - multi-step casts (seq, DiabLight cast_start then cast_loop): the bone tracks follow the avatar's action
//!   sequence, and each play of a step's clip fires that clip's events again (HYPOTHESIS: timeline events re-fire on
//!   every clip loop), each living to the end of its play (duration -1) or of the step.
//!
//! - `SpawnObjectEffect` (skill2 rhand, skill3 rhand + lhand): one program instance from the event time with the unit
//!   part's model as its object-effect context (SOURCE static: the effect is
//!   spawned on the entity's model instance; its mesh renderer with an empty `General.Mesh`
//!   draws that model; the context goes to the first `vvCreateAnimatedModelInstance_SI` of the effect). The context
//!   model is the part entity whose `UnitPart.part` is the event's `unitPart` (diablo.json, variant lit:
//!   rhandVFX.model / lhandVFX.model, visibleLayers bit 30, not drawn by the actor) (HYPOTHESIS: event handler not
//!   traced). The packed mesh renderer gets that model's meshes (packaging HOOK); each frame the mesh records draw the
//!   model posed like the actor (the clip pose x actor world at the cast, 60 Hz samples; HYPOTHESIS: the live
//!   animated instance), written through the inverse of the record's own position / size / rotation so the drawn
//!   model sits at the entity pose (HYPOTHESIS: the context model is drawn at its entity transform). HOST POLICY: the
//!   original draws the skinned model instance; the port skins on the CPU and replaces the record's vertex
//!   positions and normals (uvs from the model). hardKillOnTimeout as the event; duration -1 = clip end
//!   (HYPOTHESIS). `D2R_DIABOBJFX=0` off (listed as withheld).
use super::super::cast::{json_of, Creation, MissilePlan, Read};
use super::super::diablo::CLASSIC_HZ;
use super::{CastInput, EffectMotion, EffectUnit};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const TIMELINES: &str = "data/hd/character/enemy/diablo/animation/combined.timelines";
/// Bone track sample rate (s^-1).
pub const TRACK_HZ: f32 = 60.0;
/// `D2R_DIABCLIP=0` turns the clip effects off (all Diablo skills).
pub const OFF_ENV: &str = "D2R_DIABCLIP";
/// `D2R_DIABCONNECT=0` turns the SpawnVFXConnected effects off (they are then listed as withheld).
pub const CONNECT_OFF_ENV: &str = "D2R_DIABCONNECT";
/// The connected-effect target attribute (`TargetBone`, the only effect attribute of the programs that names it).
pub const TARGET_BONE_ATTR: &str = "__a_TargetBone";
/// The pvm native type of the `__a_TargetBone` bindings of Diablo_lightning_hands(_loop) (installed programs, CPU
/// test `target_bone_is_a_float3_binding`: 33, next to int 25 and float 31; the native writer stores a float3).
pub const NATIVE_FLOAT3: u32 = 33;
/// `D2R_DIABOBJFX=0` turns the SpawnObjectEffect effects off (they are then listed as withheld).
pub const OBJFX_OFF_ENV: &str = "D2R_DIABOBJFX";
/// Frame side data of an object-effect mesh record: the context model's posed vertices (see [`objfx_vb`]).
pub const OBJFX_SIDE: &str = "objfx-vb.d12";
/// The entity variant the Diablo actor is loaded with (map_avatar).
const DIABLO_VARIANT: &str = "lit";

/// SpawnObjectEffect played (default on).
pub fn objfx_on() -> bool {
    !std::env::var(OBJFX_OFF_ENV).is_ok_and(|v| v == "0")
}

/// SpawnVFXConnected played (default on).
pub fn connected_on() -> bool {
    !std::env::var(CONNECT_OFF_ENV).is_ok_and(|v| v == "0")
}

/// One clip event the port plays or lists as withheld.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipFx {
    pub clip: String,
    /// `SpawnVFX`, `SpawnObjectEffect`, `SpawnVFXConnected`.
    pub kind: String,
    pub program: String,
    pub time: f32,
    /// Event duration (-1 = until the clip end, HYPOTHESIS).
    pub duration: f32,
    /// `boneName` / `sourceBoneName` / `unitPart`.
    pub bone: String,
    pub target_bone: Option<String>,
    pub hard_kill: bool,
    /// `translationOffset` of a `SpawnVFX` event (0 when omitted or not finite), in the spawn frame
    /// ([`super::spawn_offset`]: the attach bone world, or the unit world when detached, turned by the
    /// orientation bone).
    pub translation_offset: [f32; 3],
    /// `orientationBoneName` (empty when none).
    pub orientation_bone: String,
    /// `rotationOffset` of a `SpawnVFX` event in degrees (0 when omitted or not finite).
    pub rotation_offset: [f32; 3],
    /// Non-zero rotation offset, orientation bone (not ported; none on the Diablo cast clips).
    pub unported: Vec<String>,
}
impl ClipFx {
    pub fn played(&self) -> bool {
        self.withheld().is_none()
    }
    /// The bones the event follows: the owner bone, then the target bone of a connected event.
    pub fn bones(&self) -> Vec<String> {
        if self.kind == "SpawnObjectEffect" {
            return Vec::new(); // a unit part, not a bone
        }
        std::iter::once(self.bone.clone()).chain(self.target_bone.clone()).collect()
    }
    /// Why the event is not played (None = played).
    pub fn withheld(&self) -> Option<String> {
        match self.kind.as_str() {
            "SpawnVFX" if self.unported.is_empty() => None,
            "SpawnVFX" => Some(format!("{} on {}: {} not ported", self.program, self.bone, self.unported.join(", "))),
            "SpawnObjectEffect" if !objfx_on() => Some(format!("SpawnObjectEffect {} on unit part {} off ({OBJFX_OFF_ENV}=0)", self.program, self.bone)),
            "SpawnObjectEffect" if self.bone.is_empty() => Some(format!("SpawnObjectEffect {}: empty unitPart not ported", self.program)),
            "SpawnObjectEffect" => None,
            "SpawnVFXConnected" if !connected_on() => Some(format!("SpawnVFXConnected {} {} -> {} off ({CONNECT_OFF_ENV}=0)", self.program, self.bone, self.target_bone.as_deref().unwrap_or("?"))),
            "SpawnVFXConnected" if self.bone.is_empty() || self.target_bone.as_deref().is_none_or(str::is_empty) || !self.unported.is_empty() => {
                Some(format!("SpawnVFXConnected {} {} -> {}: {} not ported", self.program, self.bone, self.target_bone.as_deref().unwrap_or("?"), if self.unported.is_empty() { "an empty bone name".to_string() } else { self.unported.join(", ") }))
            }
            "SpawnVFXConnected" => None,
            k => Some(format!("{k} {} not ported", self.program)),
        }
    }
}

/// The spawn events of `clip` (SOURCE timeline order) and the clip duration.
pub fn clip_fx(timelines: &Value, clip: &str) -> std::result::Result<(Vec<ClipFx>, f32), String> {
    let t = &timelines["timelines"][clip];
    let dur = t["duration"].as_f64().ok_or(format!("{TIMELINES}: no clip {clip}"))? as f32;
    let mut out = Vec::new();
    for e in t["animationEvents"].as_array().into_iter().flatten() {
        let kind = e["type"].as_str().unwrap_or("");
        if !matches!(kind, "SpawnVFX" | "SpawnObjectEffect" | "SpawnVFXConnected") {
            continue;
        }
        let p: BTreeMap<&str, &Value> = e["eventParams"].as_array().into_iter().flatten().filter_map(|x| Some((x["parameterName"].as_str()?, &x["value"]))).collect();
        let s = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let zero = |k: &str| p.get(k).is_none_or(|v| ["x", "y", "z"].iter().all(|c| v[*c].as_f64().unwrap_or(0.0) == 0.0));
        let mut translation_offset = [0.0f32; 3];
        let mut rotation_offset = [0.0f32; 3];
        let mut unported = Vec::new();
        if kind == "SpawnVFX" || kind == "SpawnVFXConnected" {
            if let Some(v) = p.get("translationOffset") {
                translation_offset = [
                    v["x"].as_f64().unwrap_or(0.0) as f32,
                    v["y"].as_f64().unwrap_or(0.0) as f32,
                    v["z"].as_f64().unwrap_or(0.0) as f32,
                ];
                if !translation_offset.into_iter().all(f32::is_finite) {
                    translation_offset = [0.0; 3];
                    unported.push("translationOffset".to_string());
                } else if kind == "SpawnVFXConnected" && !zero("translationOffset") {
                    unported.push("translationOffset".to_string());
                }
            }
            if let Some(v) = p.get("rotationOffset") {
                let r = ["x", "y", "z"].map(|c| v[c].as_f64().unwrap_or(0.0) as f32);
                if !r.into_iter().all(f32::is_finite) {
                    unported.push("rotationOffset (not finite)".to_string());
                } else if r != [0.0; 3] {
                    if kind == "SpawnVFX" {
                        rotation_offset = r;
                    }
                    unported.push("rotationOffset".to_string());
                }
            }
            if !s("orientationBoneName").is_empty() {
                unported.push("orientationBoneName".to_string());
            }
            if p.get("attachToEntity").and_then(|v| v.as_bool()) == Some(false) {
                unported.push("attachToEntity false".to_string());
            }
        }
        let bone = match kind {
            "SpawnObjectEffect" => s("unitPart"),
            "SpawnVFXConnected" => s("sourceBoneName"),
            _ => s("boneName"),
        };
        out.push(ClipFx {
            clip: clip.to_string(),
            kind: kind.to_string(),
            program: s("filename"),
            time: e["eventTimestamp"].as_f64().unwrap_or(0.0) as f32,
            duration: e["duration"].as_f64().unwrap_or(-1.0) as f32,
            bone,
            target_bone: (kind == "SpawnVFXConnected").then(|| s("targetBoneName")),
            hard_kill: p.get("hardKillOnTimeout").and_then(|v| v.as_bool()).unwrap_or(false),
            translation_offset,
            orientation_bone: s("orientationBoneName"),
            rotation_offset,
            unported,
        });
    }
    Ok((out, dur))
}

/// A program-only plan for a clip effect (packed and bound at start as a unit sub-plan).
pub fn clip_plan(skill: u32, name: &str, program: &str, clip_s: f32) -> MissilePlan {
    MissilePlan {
        skill,
        skill_name: name.into(),
        creation: Creation::Single,
        missile: format!("clip-{}", program.rsplit('/').next().unwrap_or(program).trim_end_matches(".particles")),
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames: clip_s * CLASSIC_HZ,
        accel: 0,
        light: None,
        explosion: None,
        always_explode: false,
        entity: String::new(),
        program: program.into(),
        offset: [0.0; 3],
        programs: Vec::new(),
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    }
}

/// The clips of each Diablo skill with clip effects, recorded at plan time: skill -> clip -> (events, clip duration).
type Clips = BTreeMap<String, (Vec<ClipFx>, f32)>;
static CLIPS: Mutex<BTreeMap<u32, Clips>> = Mutex::new(BTreeMap::new());

/// Object-effect programs of the planned clips -> their context model (the unit part's model file).
static CONTEXT: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// The context model of an object-effect program (None = not an object effect of this port). The
/// mesh renderers of the program with an empty `General.Mesh` pack this model, and the capture instance gets it as
/// its object-effect context.
pub fn context_mesh(program: &str) -> Option<String> {
    CONTEXT.lock().ok()?.get(&program.to_ascii_lowercase()).cloned()
}

/// Record the context model of an object-effect program planned outside the Diablo
/// clips (another unit's SpawnObjectEffect), so packaging packs that model for its mesh renderers.
pub fn register_context(program: &str, model: &str) {
    if let Ok(mut g) = CONTEXT.lock() {
        g.insert(program.to_ascii_lowercase(), model.to_string());
    }
}

/// The model of the part entity whose `UnitPartComponent.part` is `part` (variant lit) in an entity JSON.
pub fn part_model(entity: &Value, part: &str) -> Option<String> {
    for e in entity["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        if comps.iter().any(|c| c["type"] == "UnitPartComponent" && c["part"] == part && c["variant"] == DIABLO_VARIANT) {
            if let Some(f) = comps.iter().find(|c| c["type"] == "ModelDefinitionComponent").and_then(|c| c["filename"].as_str()) {
                return Some(f.to_string());
            }
        }
    }
    None
}

/// Clip effects on (default).
pub fn clip_on() -> bool {
    !std::env::var(OFF_ENV).is_ok_and(|v| v == "0")
}

/// Plan time: read `clip`'s events, record them for `skill` (next to the skill's other clips) and add the played
/// programs to `plan` as unit sub-plans. Returns the notes (played and withheld events).
pub fn plan_clip(read: Read, plan: &mut MissilePlan, clip: &str) -> std::result::Result<Vec<String>, String> {
    if !clip_on() {
        return Ok(vec![format!("clip effects off ({OFF_ENV}=0)")]);
    }
    let tl = json_of(read, TIMELINES)?;
    let (fx, dur) = clip_fx(&tl, clip)?;
    let mut notes = Vec::new();
    let mut seen: Vec<String> = plan.all().into_iter().map(|p| p.program.clone()).collect();
    let entity = if fx.iter().any(|f| f.kind == "SpawnObjectEffect" && f.played()) { Some(json_of(read, crate::map_actor::DIABLO_ENTITY)?) } else { None };
    for f in &fx {
        match f.withheld() {
            None => {
                if f.kind == "SpawnObjectEffect" {
                    match entity.as_ref().and_then(|e| part_model(e, &f.bone)) {
                        Some(m) => {
                            if let Ok(mut g) = CONTEXT.lock() {
                                g.insert(f.program.to_ascii_lowercase(), m.clone());
                            }
                            notes.push(format!("{clip} SpawnObjectEffect {}: context model {m} (unit part {}, {} SOURCE; part entity = unitPart HYPOTHESIS)", f.program, f.bone, crate::map_actor::DIABLO_ENTITY));
                        }
                        None => {
                            notes.push(format!("{clip} SpawnObjectEffect {} on unit part {}: no part model in {} (WITHHELD)", f.program, f.bone, crate::map_actor::DIABLO_ENTITY));
                            continue;
                        }
                    }
                }
                let to = f.target_bone.as_ref().map(|t| format!(" -> {t}")).unwrap_or_default();
                notes.push(format!("{clip} {} {} t {} on {}{to} (SOURCE)", f.kind, f.program, f.time, f.bone));
                if !seen.contains(&f.program) {
                    seen.push(f.program.clone());
                    plan.subs.push(super::unit_sub(clip_plan(plan.skill, &plan.skill_name, &f.program, dur)));
                }
            }
            Some(w) => notes.push(format!("{clip} {w}")),
        }
    }
    if let Ok(mut g) = CLIPS.lock() {
        g.entry(plan.skill).or_default().insert(clip.to_string(), (fx, dur));
    }
    Ok(notes)
}

/// One step of the played action: clip, start (s from the cast start), length (s), clip duration (s).
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub clip: String,
    pub start: f32,
    pub length: f32,
    pub clip_s: f32,
}
impl Step {
    /// Clip-local time of action time `t` inside this step (the clip repeats over the step length).
    pub fn local(&self, t: f32) -> f32 {
        let l = (t - self.start).clamp(0.0, self.length);
        if l > self.clip_s {
            l % self.clip_s
        } else {
            l
        }
    }
    /// Starts of the plays of the clip inside the step (one per loop; the last may be cut by the step end).
    pub fn plays(&self) -> Vec<f32> {
        let n = (self.length / self.clip_s - 1e-4).ceil().max(1.0) as usize;
        (0..n).map(|k| self.start + k as f32 * self.clip_s).collect()
    }
}

/// The steps of the action of one cast: the avatar's sequence when it has one, else the cast clip alone.
pub fn steps(set: &crate::map_actor::ActorSet, clip: &str, sequence: Option<&[(String, f32, f32)]>) -> Option<Vec<Step>> {
    match sequence {
        Some(s) if !s.is_empty() => s.iter().map(|(c, start, length)| Some(Step { clip: c.clone(), start: *start, length: *length, clip_s: set.duration(c).ok()? })).collect(),
        _ => {
            let d = set.duration(clip).ok()?;
            Some(vec![Step { clip: clip.into(), start: 0.0, length: d, clip_s: d }])
        }
    }
}

/// Bone world tracks of the last Diablo cast: bone name -> row-vector world matrices at 60 Hz from the cast start.
#[derive(Clone, Debug, Default)]
pub struct Capture {
    pub skill: u32,
    pub clip: String,
    pub at: [f32; 3],
    pub yaw: f32,
    pub steps: Vec<Step>,
    pub tracks: BTreeMap<String, Arc<Vec<[f32; 16]>>>,
    pub missing: Vec<String>,
    /// SpawnObjectEffect: the original skin matrices at the same 60 Hz samples (empty without object effects).
    pub skins: Arc<Vec<Vec<d2r_animation::Matrix>>>,
    /// The actor world at the cast (row vectors).
    pub world: [f32; 16],
    /// The actor's hidden unit-part meshes (object-effect context models).
    pub parts: Option<Arc<Vec<crate::map_actor::PartMesh>>>,
}
static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);

/// Sample the bones the clip effects of `skill` follow over the
/// cast's action (`sequence` = the avatar's seq steps of the skill, None = the cast clip alone; Diablo only;
/// once per cast: the same skill, clip, position and yaw reuse the last capture).
pub fn capture(avatar: crate::map_avatar::AvatarId, skill: u32, set: &crate::map_actor::ActorSet, yaw: f32, at: [f32; 3], clip: &str, sequence: Option<&[(String, f32, f32)]>) {
    if avatar != crate::map_avatar::AvatarId::Diablo || !clip_on() {
        return;
    }
    let Some(clips) = CLIPS.lock().ok().and_then(|g| g.get(&skill).cloned()) else { return };
    if let Ok(g) = CAPTURE.lock() {
        if g.as_ref().is_some_and(|c| c.skill == skill && c.clip == clip && c.at == at && c.yaw == yaw) {
            return;
        }
    }
    let (Some(steps), Ok(aw)) = (steps(set, clip, sequence), crate::map_actor::actor_world(set.root_rotation, yaw, at)) else { return };
    let mut cap = capture_actor(skill, set, clip, steps, aw, &clips);
    cap.yaw = yaw;
    cap.at = at;
    if let Ok(mut g) = CAPTURE.lock() {
        *g = Some(cap);
    }
}

/// Capture only the supplied actor, without replacing the playable avatar's current cast.
pub fn capture_actor(skill: u32, set: &crate::map_actor::ActorSet, clip: &str,
    steps: Vec<Step>, aw: [f32; 16], clips: &BTreeMap<String, (Vec<ClipFx>, f32)>) -> Capture {
    let mut bones: Vec<String> = Vec::new();
    for b in clips.values().flat_map(|(fx, _)| fx.iter().filter(|f| f.played()).flat_map(ClipFx::bones)) {
        if !bones.contains(&b) {
            bones.push(b);
        }
    }
    let objfx = clips.values().flat_map(|(fx, _)| fx.iter()).any(|f| f.kind == "SpawnObjectEffect" && f.played());

    let total = steps.last().map(|s| s.start + s.length).unwrap_or(0.0);
    let idx: Vec<(String, Option<usize>)> = bones.iter().map(|b| (b.clone(), set.bone_index(b))).collect();
    let n = if bones.is_empty() && !objfx { 0 } else { (total * TRACK_HZ).ceil() as usize + 1 };
    let mut tracks: BTreeMap<String, Vec<[f32; 16]>> = BTreeMap::new();
    let mut skins = Vec::new();
    for k in 0..n {
        let t = (k as f32 / TRACK_HZ).min(total);
        let Some(step) = steps.iter().rev().find(|s| s.start <= t + 1e-6) else { break };
        let Ok(pose) = set.pose_matrices(&step.clip, step.local(t)) else { break };
        if objfx {
            skins.push(pose.skin.clone());
        }
        for (b, i) in &idx {
            if let Some(w) = i.and_then(|i| pose.world.get(i)) {
                tracks.entry(b.clone()).or_default().push(d2r_animation::multiply(w, &aw));
            }
        }
    }
    Capture {
        skill,
        clip: clip.into(),
        at: [aw[12], aw[13], aw[14]],
        yaw: 0.0,
        steps,
        missing: idx.iter().filter(|(_, i)| i.is_none()).map(|(b, _)| b.clone()).collect(),
        tracks: tracks.into_iter().map(|(k, v)| (k, Arc::new(v))).collect(),
        skins: Arc::new(skins),
        world: aw,
        parts: objfx.then(|| set.parts()),
    }
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Bone world of `track` at action time `t` (element-wise linear between the 60 Hz samples).
pub fn track_matrix(track: &[[f32; 16]], t: f32) -> [f32; 16] {
    let x = (t * TRACK_HZ).max(0.0);
    let i = (x.floor() as usize).min(track.len() - 1);
    let j = (i + 1).min(track.len() - 1);
    let f = (x - i as f32).clamp(0.0, 1.0);
    let (a, b) = (&track[i], &track[j]);
    std::array::from_fn(|c| a[c] + (b[c] - a[c]) * f)
}

/// Bone world origin of `track` at action time `t` (linear between the 60 Hz samples).
pub fn track_at(track: &[[f32; 16]], t: f32) -> [f32; 3] {
    let x = (t * TRACK_HZ).max(0.0);
    let i = (x.floor() as usize).min(track.len() - 1);
    let j = (i + 1).min(track.len() - 1);
    let f = (x - i as f32).clamp(0.0, 1.0);
    let (a, b) = (&track[i], &track[j]);
    std::array::from_fn(|c| a[12 + c] + (b[12 + c] - a[12 + c]) * f)
}

/// Owner motion on a captured bone: position = bone world origin at (start + age) plus the event's translation offset
/// in that bone world, minus the anchor and the start displacement (the unit's `offset`); heading = the actor facing.
/// A connected effect also carries its target bone track (`__a_TargetBone`).
#[derive(Clone, Debug)]
pub struct ClipBoneMotion {
    pub track: Arc<Vec<[f32; 16]>>,
    /// Seconds after the cast start at the unit start.
    pub start: f32,
    pub anchor: [f32; 3],
    pub dir: [f32; 3],
    /// SpawnVFXConnected: the target bone's track.
    pub target: Option<Arc<Vec<[f32; 16]>>>,
    /// `translationOffset` in the bone frame (0: none).
    pub offset: [f32; 3],
}
impl ClipBoneMotion {
    fn at(&self, t: f32) -> [f32; 3] {
        let p = track_at(&self.track, self.start + t.max(0.0));
        let d = sub3(self.displacement(t), self.displacement(0.0));
        std::array::from_fn(|c| p[c] + d[c])
    }
    /// World displacement of the offset at unit age `t` (the unit carries the age-0 value as its `offset`).
    pub fn displacement(&self, t: f32) -> [f32; 3] {
        if self.offset == [0.0; 3] {
            return [0.0; 3];
        }
        super::spawn_offset::attached_offset(self.offset, &track_matrix(&self.track, self.start + t.max(0.0)))
    }
    /// The target bone position at unit age `t` in the unit's simulation space (world minus the anchor).
    pub fn target_at(&self, t: f32) -> Option<[f32; 3]> {
        let p = track_at(self.target.as_ref()?, self.start + t.max(0.0));
        Some(std::array::from_fn(|c| p[c] - self.anchor[c]))
    }
}
impl EffectMotion for ClipBoneMotion {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let p = self.at(t);
        ([p[0] - self.anchor[0], p[1] - self.anchor[1], p[2] - self.anchor[2]], self.dir)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn host_float3_at(&self, t: f32) -> Option<(&'static str, [f32; 3], u32)> {
        self.target_at(t).map(|v| (TARGET_BONE_ATTR, v, NATIVE_FLOAT3))
    }
}

/// Quaternion (x, y, z, w) rotation of `v`.
fn qrot(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let u = [q[0], q[1], q[2]];
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let t = cross(u, v).map(|c| 2.0 * c);
    let ut = cross(u, t);
    std::array::from_fn(|c| v[c] + q[3] * t[c] + ut[c])
}

/// Object effect (SpawnObjectEffect) on a unit part: the owner stays at the actor anchor with the actor facing; the
/// unit part's hidden meshes are posed from the cast capture and handed to the drawn mesh records every frame.
#[derive(Clone, Debug)]
pub struct ObjFxMotion {
    /// Skin matrices at 60 Hz from the cast start ([`Capture::skins`]).
    pub skins: Arc<Vec<Vec<d2r_animation::Matrix>>>,
    pub parts: Arc<Vec<crate::map_actor::PartMesh>>,
    /// The meshes of the event's unit part (indices into `parts`).
    pub meshes: Vec<usize>,
    /// Seconds after the cast start at the unit start.
    pub start: f32,
    pub anchor: [f32; 3],
    /// Actor world at the cast (row vectors).
    pub world: [f32; 16],
    pub dir: [f32; 3],
}
impl ObjFxMotion {
    /// The unit part's meshes posed at unit age `t`: world positions and normals per mesh.
    pub fn posed_at(&self, t: f32) -> Vec<Vec<([f32; 3], [f32; 3])>> {
        let Some(last) = self.skins.len().checked_sub(1) else { return Vec::new() };
        let k = (((self.start + t.max(0.0)) * TRACK_HZ).round() as usize).min(last);
        self.meshes
            .iter()
            .map(|&i| {
                let mut out = Vec::new();
                self.parts[i].posed(&self.skins[k], &self.world, &mut out);
                out
            })
            .collect()
    }
}
impl EffectMotion for ObjFxMotion {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        ([0.0; 3], self.dir)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn object_context(&self) -> bool {
        true
    }
    fn frames_indexed(&self, t: f32, frames: &mut [(usize, super::super::ParticleFrame)]) {
        if !frames.iter().any(|(_, f)| f.sample[304..308] != [0; 4]) {
            return;
        }
        let posed = self.posed_at(t);
        let mut sides = ObjfxSides::new(&posed, self.anchor);
        for (_, fr) in frames.iter_mut().filter(|(_, f)| f.sample[304..308] != [0; 4]) {
            fr.side.insert(OBJFX_SIDE, sides.side(&fr.sample));
        }
    }
}

/// Side data of one posed frame, built once per distinct record transform and shared by the records using it.
pub struct ObjfxSides<'a> {
    posed: &'a [Vec<([f32; 3], [f32; 3])>],
    anchor: [f32; 3],
    built: Vec<([u8; 40], super::super::SharedBytes)>,
}
impl<'a> ObjfxSides<'a> {
    pub fn new(posed: &'a [Vec<([f32; 3], [f32; 3])>], anchor: [f32; 3]) -> Self {
        Self { posed, anchor, built: Vec::new() }
    }
    /// The side data of a record with this `sample` (only its position, size and rotation matter).
    pub fn side(&mut self, sample: &[u8]) -> super::super::SharedBytes {
        let mut key = [0u8; 40];
        key[..12].copy_from_slice(&sample[..12]);
        key[12..24].copy_from_slice(&sample[16..28]);
        key[24..].copy_from_slice(&sample[32..48]);
        if let Some((_, side)) = self.built.iter().find(|(k, _)| *k == key) {
            return side.clone();
        }
        let side = objfx_side(self.posed, sample, self.anchor);
        self.built.push((key, side.clone()));
        side
    }
}

/// The side data of one mesh record: u32 mesh count, then per mesh u32 vertex count and per vertex position and
/// normal (6 f32). World vertices go through the inverse of the record's own transform (sample pos 0..12, size
/// 16..28, rotation quaternion 32..48, around the unit anchor), so the record draws them at the entity pose.
pub fn objfx_side(posed: &[Vec<([f32; 3], [f32; 3])>], sample: &[u8], anchor: [f32; 3]) -> super::super::SharedBytes {
    let f = |o: usize| f32::from_le_bytes(sample[o..o + 4].try_into().unwrap());
    let pos = [f(0), f(4), f(8)];
    let size = [f(16), f(20), f(24)].map(|x| if x.abs() > 1e-6 { x } else { 1.0 });
    let q = [f(32), f(36), f(40), f(44)];
    let l = (q.iter().map(|x| x * x).sum::<f32>()).sqrt();
    let qi = if l > 1e-6 { [-q[0] / l, -q[1] / l, -q[2] / l, q[3] / l] } else { [0.0, 0.0, 0.0, 1.0] };
    let mut out = Vec::with_capacity(4 + posed.iter().map(|m| 4 + m.len() * 24).sum::<usize>());
    out.extend_from_slice(&(posed.len() as u32).to_le_bytes());
    for m in posed {
        out.extend_from_slice(&(m.len() as u32).to_le_bytes());
        for (p, n) in m {
            let d: [f32; 3] = std::array::from_fn(|c| p[c] - anchor[c] - pos[c]);
            let r = qrot(qi, d);
            let nn = qrot(qi, *n);
            for c in 0..3 {
                out.extend_from_slice(&(r[c] / size[c]).to_le_bytes());
            }
            for c in nn {
                out.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    out.into()
}

/// The per-draw vertices of an object-effect mesh record: the shared VFX76 vertices (uvs, colours)
/// with the posed positions (offset 0) and normals (offset 16) of the side mesh matching `part` (drharro: when a
/// multi-part context model such as Hadriel's `malachai/wings.model` & `vfxshell.model` has two parts with the same
/// vertex count, indexing by `part` avoids applying part 3's index buffer to part 0's vertices), falling back to the
/// first mesh whose vertex count matches. A record without a matching posed mesh draws collapsed vertices (nothing),
/// never the bind pose.
pub fn objfx_vb(fr: &super::super::ParticleFrame, shared: &[u8]) -> Option<Vec<u8>> {
    objfx_vb_part(fr, shared, None)
}

pub fn objfx_vb_part(fr: &super::super::ParticleFrame, shared: &[u8], part: Option<usize>) -> Option<Vec<u8>> {
    let side = fr.side.get(OBJFX_SIDE)?;
    let n = shared.len() / 76;
    let u = |o: usize| side.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let mut out = shared.to_vec();
    let (mut at, meshes) = (4, u(0)?);
    let mut slices: Vec<(usize, usize)> = Vec::with_capacity(meshes);
    for _ in 0..meshes {
        let count = u(at)?;
        at += 4;
        let start = at;
        slices.push((start, count));
        at = at.saturating_add(count.saturating_mul(24));
    }
    let chosen = part
        .and_then(|pi| slices.get(pi).copied().filter(|&(start, count)| count == n && side.len() >= start + count * 24))
        .or_else(|| slices.into_iter().find(|&(start, count)| count == n && side.len() >= start + count * 24));
    if let Some((start, _)) = chosen {
        for v in 0..n {
            let src = &side[start + v * 24..start + v * 24 + 24];
            out[v * 76..v * 76 + 12].copy_from_slice(&src[..12]);
            out[v * 76 + 16..v * 76 + 28].copy_from_slice(&src[12..]);
        }
        return Some(out);
    }
    for v in 0..n {
        out[v * 76..v * 76 + 12].fill(0);
    }
    Some(out)
}

/// The clip effect units of one Diablo cast of `plan.skill` (empty when off, not Diablo or nothing captured), and
/// the policy lines.
pub fn clip_units(plan: &MissilePlan, cast: &CastInput) -> (Vec<EffectUnit>, Vec<String>) {
    if !clip_on() {
        return (Vec::new(), vec![format!("clip effects off ({OFF_ENV}=0)")]);
    }
    let Some(clips) = CLIPS.lock().ok().and_then(|g| g.get(&plan.skill).cloned()) else { return (Vec::new(), Vec::new()) };
    let cap = CAPTURE.lock().ok().and_then(|g| g.clone()).filter(|c| c.skill == plan.skill && c.clip == cast.clip);
    clip_units_for_actor(plan, cast, &clips, cap.as_ref())
}

pub fn clip_units_for_actor(plan: &MissilePlan, cast: &CastInput,
    clips: &BTreeMap<String, (Vec<ClipFx>, f32)>, cap: Option<&Capture>) -> (Vec<EffectUnit>, Vec<String>) {
    let steps = cap.as_ref().map(|c| c.steps.clone()).unwrap_or_else(|| {
        let d = clips.get(&cast.clip).map(|c| c.1).unwrap_or(cast.clip_s);
        vec![Step { clip: cast.clip.clone(), start: 0.0, length: d, clip_s: d }]
    });
    let track = |b: &str| cap.as_ref().and_then(|c| c.tracks.get(b)).filter(|t| !t.is_empty()).cloned();
    let mut units = Vec::new();
    let mut notes = Vec::new();
    let (mut vfx, mut connected, mut objfx) = (0, 0, 0);
    for step in &steps {
        let Some((fx, _)) = clips.get(&step.clip) else { continue };
        let end_of_step = step.start + step.length;
        for (play, p0) in step.plays().into_iter().enumerate() {
            for f in fx {
                if let Some(w) = f.withheld() {
                    if play == 0 {
                        notes.push(w);
                    }
                    continue;
                }
                let te = p0 + f.time;
                if te >= end_of_step - 1e-6 {
                    continue;
                }
                if f.kind == "SpawnObjectEffect" {
                    let parts = cap.as_ref().and_then(|c| c.parts.clone());
                    let meshes: Vec<usize> = parts.iter().flat_map(|p| p.iter().enumerate()).filter(|(_, m)| m.part == f.bone).map(|(i, _)| i).collect();
                    let (Some(c), Some(parts)) = (cap.as_ref().filter(|c| !c.skins.is_empty() && !meshes.is_empty()), parts) else {
                        if play == 0 {
                            notes.push(format!("SpawnObjectEffect {} on unit part {}: no hidden mesh of the part / no capture (WITHHELD)", f.program, f.bone));
                        }
                        continue;
                    };
                    let end = if f.duration < 0.0 { p0 + step.clip_s } else { te + f.duration }.min(end_of_step);
                    objfx += 1;
                    units.push(EffectUnit {
                        missile: None,
                        program: f.program.clone(),
                        anchor: c.at,
                        delay_s: te,
                        life_s: (end - te).max(0.0),
                        offset: [0.0; 3],
                        track: None,
                        missile_frames: None,
                        motion: Arc::new(ObjFxMotion { skins: c.skins.clone(), parts, meshes, start: te, anchor: c.at, world: c.world, dir: cast.facing }),
                        running_for_life: true,
                        hide_at_end: f.hard_kill,
                        light: true,
                        label: format!("{} {} objfx {}", plan.skill_name, f.clip, f.bone),
                        host_ints: Vec::new(),
                        seed: None,
                        policies: Vec::new(),
                        model_missile: false,
                    });
                    continue;
                }
                let (Some(src), target) = (track(&f.bone), f.target_bone.as_deref().map(track)) else {
                    if play == 0 {
                        notes.push(format!("{} on {}: bone not in the skeleton / no capture (WITHHELD)", f.program, f.bone));
                    }
                    continue;
                };
                if target.as_ref().is_some_and(Option::is_none) {
                    if play == 0 {
                        notes.push(format!("{} target {}: bone not in the skeleton / no capture (WITHHELD)", f.program, f.target_bone.as_deref().unwrap_or("?")));
                    }
                    continue;
                }
                let end = if f.duration < 0.0 { p0 + step.clip_s } else { te + f.duration }.min(end_of_step);
                let life = (end - te).max(0.0);
                let anchor = track_at(&src, te);
                let motion = ClipBoneMotion { track: src, start: te, anchor, dir: cast.facing, target: target.clone().flatten(), offset: f.translation_offset };
                if target.is_some() {
                    connected += 1;
                } else {
                    vfx += 1;
                }
                units.push(EffectUnit {
                    missile: None,
                    program: f.program.clone(),
                    anchor,
                    delay_s: te,
                    life_s: life,
                    offset: motion.displacement(0.0),
                    track: None,
                    missile_frames: None,
                    motion: Arc::new(motion),
                    running_for_life: true,
                    hide_at_end: f.hard_kill,
                    light: true,
                    label: format!("{} {} fx {}{}", plan.skill_name, f.clip, f.bone, f.target_bone.as_ref().map(|t| format!(" -> {t}")).unwrap_or_default()),
                    host_ints: Vec::new(),
                    seed: None,
                    policies: Vec::new(),
                    model_missile: false,
                });
            }
        }
    }
    let clip_list: Vec<String> = steps.iter().map(|s| format!("{} {} s from {} s ({} play(s))", s.clip, s.length, s.start, s.plays().len())).collect();
    let mut policies = vec![format!(
        "clip effects: {vfx} SpawnVFX + {connected} SpawnVFXConnected + {objfx} SpawnObjectEffect over {} (combined.timelines SOURCE): owner on the bone (original clip pose x actor world at the cast, 60 Hz, clips at rate 1 from the cast start along the action steps; actorblend crossfade not followed: HYPOTHESIS), isRunning to the end of the clip play (duration -1 = clip end HYPOTHESIS), every play of a looping step fires its events again (HYPOTHESIS), hardKillOnTimeout as the event, orientation = actor facing (orientationBoneName empty HYPOTHESIS), translationOffset in the bone world frame, riding the bone (spawn transform T(offset) x bone model x actor world, SOURCE); connected: {TARGET_BONE_ATTR} = target bone world position minus the anchor every tick (original behaviour; per-frame rate HYPOTHESIS); object effects: the unit part's hidden model (diablo.json part entity, HYPOTHESIS) as the effect context, posed like the actor (CPU skin, HOST POLICY) and drawn at the entity pose through the inverse record transform (HYPOTHESIS), original behaviour; {OFF_ENV}=0 off, {CONNECT_OFF_ENV}=0 connected off, {OBJFX_OFF_ENV}=0 object effects off",
        clip_list.join(", ")
    )];
    policies.extend(notes);
    (units, policies)
}

/// Test fixture of the callers of [`clip_units`]: serialises the tests that write the recorded clips and the
/// capture.
#[cfg(test)]
pub(crate) static OFFSET_FIXTURE_LOCK: Mutex<()> = Mutex::new(());

/// Bone of the fixture event with a translation offset, its world origin and its offset; the second event sits on
/// [`FIXTURE_PLAIN_BONE`] without an offset.
#[cfg(test)]
pub(crate) const FIXTURE_OFFSET_BONE: (&str, [f32; 3], [f32; 3]) = ("hand_middle_01_R_JNT", [10.0, 1.25, 20.0], [1.5, 2.0, -0.5]);
#[cfg(test)]
pub(crate) const FIXTURE_PLAIN_BONE: (&str, [f32; 3]) = ("hand_middle_01_L_JNT", [12.0, 1.25, 20.0]);

/// Records `clip` for `skill` with two SpawnVFX events (one with a translation offset) and a capture whose bone
/// tracks hold still, as `plan_clip` and `capture` would. Hold [`OFFSET_FIXTURE_LOCK`] while it is used.
#[cfg(test)]
pub(crate) fn offset_fixture(skill: u32, clip: &str) -> (MissilePlan, CastInput) {
    let (bone, at, o) = FIXTURE_OFFSET_BONE;
    let (plain, plain_at) = FIXTURE_PLAIN_BONE;
    let event = |program: &str, bone: &str, o: [f32; 3]| serde_json::json!({"type": "SpawnVFX", "eventTimestamp": 0.1, "duration": -1.0, "eventParams": [
        {"parameterName": "filename", "value": program}, {"parameterName": "attachToEntity", "value": true}, {"parameterName": "boneName", "value": bone},
        {"parameterName": "orientationBoneName", "value": ""}, {"parameterName": "translationOffset", "value": {"x": o[0], "y": o[1], "z": o[2]}},
        {"parameterName": "rotationOffset", "value": {"x": 0.0, "y": 0.0, "z": 0.0}}, {"parameterName": "hardKillOnTimeout", "value": false}]});
    let tl = serde_json::json!({"timelines": {clip: {"duration": 1.0, "animationEvents": [event("a.particles", bone, o), event("b.particles", plain, [0.0; 3])]}}});
    let (fx, dur) = clip_fx(&tl, clip).unwrap();
    let still = |p: [f32; 3]| {
        let mut m = d2r_animation::identity();
        m[12..15].copy_from_slice(&p);
        Arc::new(vec![m; (dur * TRACK_HZ).ceil() as usize + 1])
    };
    let cap = Capture {
        skill,
        clip: clip.into(),
        steps: vec![Step { clip: clip.into(), start: 0.0, length: dur, clip_s: dur }],
        tracks: [(bone.to_string(), still(at)), (plain.to_string(), still(plain_at))].into(),
        ..Default::default()
    };
    CLIPS.lock().unwrap().insert(skill, [(clip.to_string(), (fx, dur))].into());
    *CAPTURE.lock().unwrap() = Some(cap);
    let plan = clip_plan(skill, "offset fixture", "a.particles", dur);
    let release = super::super::cast::Release { time: 0.2, bone: String::new(), offset: [0.0; 3] };
    let cast = CastInput { origin: [10.0, 0.0, 18.0], target: [10.0, 0.0, 30.0], facing: [0.0, 0.0, 1.0], release, release_rel: None, clip: clip.into(), clip_s: dur, caster: None, grid: None };
    (plan, cast)
}

/// The fixture's two clip units among `units`: the offset event's unit carries the offset as its emitter offset,
/// so its owner sits at the bone plus the offset; the other unit sits on its bone.
#[cfg(test)]
pub(crate) fn assert_fixture_offsets(units: &[EffectUnit]) {
    let (bone, at, o) = FIXTURE_OFFSET_BONE;
    let (plain, plain_at) = FIXTURE_PLAIN_BONE;
    let find = |b: &str| units.iter().find(|u| u.label.ends_with(&format!(" fx {b}"))).unwrap_or_else(|| panic!("no unit on {b}: {:?}", units.iter().map(|u| &u.label).collect::<Vec<_>>()));
    let (u, p) = (find(bone), find(plain));
    assert_eq!((u.program.as_str(), u.anchor, u.offset), ("a.particles", at, o));
    assert_eq!((p.program.as_str(), p.anchor, p.offset), ("b.particles", plain_at, [0.0; 3]));
    for age in [0.0, 0.5] {
        // cast step: owner translation = motion path + emitter offset, in the unit's space (world minus anchor).
        let (s, _) = u.motion.path(age);
        let owner: [f32; 3] = std::array::from_fn(|c| u.anchor[c] + s[c] + u.offset[c]);
        assert_eq!(owner, std::array::from_fn(|c| at[c] + o[c]), "age {age}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    #[test]
    fn clip_plan_names_are_bundle_safe() {
        // The missile name becomes a packaging bundle path segment ("bundles/fx<missile>/..."): no ':', '/' or backslash
        // (cc194a: "clip:<program>" was refused by the prepared store and withheld 188 and 194).
        let p = clip_plan(194, "DiabCold", "data/hd/vfx/particles/actors/diablo/vfx_diablo_skill2_fx.particles", 1.9);
        assert_eq!(p.missile, "clip-vfx_diablo_skill2_fx");
        assert!(!p.missile.contains([':', '/', '\\']));
        assert_eq!(p.range_frames, 1.9 * 25.0);
    }
    #[test]
    fn events_of_a_clip() {
        let tl = serde_json::json!({"timelines": {"skill2": {"duration": 1.9, "animationEvents": [
            {"type": "SpawnObjectEffect", "eventTimestamp": 0.0, "duration": -1.0, "eventParams": [
                {"parameterName": "filename", "value": "a_objfx.particles"}, {"parameterName": "unitPart", "value": "rhand"}, {"parameterName": "hardKillOnTimeout", "value": true}]},
            {"type": "PlaySoundById", "eventTimestamp": 0.1, "eventParams": []},
            {"type": "SpawnVFX", "eventTimestamp": 0.0, "duration": -1.0, "eventParams": [
                {"parameterName": "filename", "value": "a_fx.particles"}, {"parameterName": "attachToEntity", "value": true}, {"parameterName": "boneName", "value": "hand_middle_01_R_JNT"},
                {"parameterName": "orientationBoneName", "value": ""}, {"parameterName": "translationOffset", "value": {"x": 0.0, "y": 0.0, "z": 0.0}},
                {"parameterName": "rotationOffset", "value": {"x": 0.0, "y": 0.0, "z": 0.0}}, {"parameterName": "hardKillOnTimeout", "value": false}]}]}}});
        let (fx, d) = clip_fx(&tl, "skill2").unwrap();
        assert_eq!(d, 1.9);
        assert_eq!(fx.len(), 2);
        assert!(fx[0].played() && fx[0].bones().is_empty(), "SpawnObjectEffect played on a unit part, no bone");
        assert_eq!(fx[0].bone, "rhand");
        assert!(fx[0].hard_kill);
        assert!(fx[1].played());
        assert_eq!((fx[1].bone.as_str(), fx[1].duration, fx[1].hard_kill), ("hand_middle_01_R_JNT", -1.0, false));
        assert!(clip_fx(&tl, "skill9").is_err());
    }

    /// The general clip units (DiabCold, DiabPrison, DiabWall, PrimeFirewall, DiabLight) carry a SpawnVFX
    /// translation offset as the unit's emitter offset (in the bone world frame; the fixture bones are unrotated).
    #[test]
    fn clip_units_carry_the_translation_offset() {
        let _g = OFFSET_FIXTURE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (plan, cast) = offset_fixture(0x1210_0001, "skill2");
        let (units, notes) = clip_units(&plan, &cast);
        assert_eq!(units.len(), 2, "{notes:?}");
        assert_fixture_offsets(&units);
        assert!(notes[0].contains("translationOffset in the bone world frame"), "{}", notes[0]);
        // The same events through the explicit-actor route (s1_objfx-style callers).
        let clips = CLIPS.lock().unwrap().get(&plan.skill).cloned().unwrap();
        let cap = CAPTURE.lock().unwrap().clone();
        let (units, _) = clip_units_for_actor(&plan, &cast, &clips, cap.as_ref());
        assert_fixture_offsets(&units);
    }

    /// A non-finite translation offset and a connected event's offset stay withheld (not played without them).
    #[test]
    fn non_finite_or_connected_offsets_stay_withheld() {
        let tl = serde_json::json!({"timelines": {"c": {"duration": 1.0, "animationEvents": [
            {"type": "SpawnVFX", "eventTimestamp": 0.0, "eventParams": [{"parameterName": "filename", "value": "a.particles"}, {"parameterName": "boneName", "value": "b"},
                {"parameterName": "translationOffset", "value": {"x": f64::MAX, "y": 0.0, "z": 0.0}}]},
            {"type": "SpawnVFX", "eventTimestamp": 0.0, "eventParams": [{"parameterName": "filename", "value": "a.particles"}, {"parameterName": "boneName", "value": "b"},
                {"parameterName": "translationOffset", "value": {"x": 0.0, "y": 2.0, "z": 0.0}}]},
            {"type": "SpawnVFXConnected", "eventTimestamp": 0.0, "eventParams": [{"parameterName": "filename", "value": "c.particles"}, {"parameterName": "sourceBoneName", "value": "b"},
                {"parameterName": "targetBoneName", "value": "t"}, {"parameterName": "translationOffset", "value": {"x": 0.0, "y": 2.0, "z": 0.0}}]}]}}});
        let (fx, _) = clip_fx(&tl, "c").unwrap();
        assert_eq!(fx[0].translation_offset, [0.0; 3]);
        assert!(fx[0].withheld().is_some_and(|w| w.contains("translationOffset not ported")), "{:?}", fx[0].withheld());
        assert_eq!((fx[1].translation_offset, fx[1].played()), ([0.0, 2.0, 0.0], true));
        assert!(fx[2].withheld().is_some_and(|w| w.contains("translationOffset")), "{:?}", fx[2].withheld());
    }

    /// The offset rides the bone: it is turned by the bone world at the start (the unit's `offset`) and keeps
    /// turning with the bone over the effect's life.
    #[test]
    fn bone_motion_turns_the_offset_with_the_bone() {
        let yaw = |a: f32, t: [f32; 3]| {
            let (sn, cs) = a.sin_cos();
            [cs, 0.0, -sn, 0.0, 0.0, 1.0, 0.0, 0.0, sn, 0.0, cs, 0.0, t[0], t[1], t[2], 1.0]
        };
        let half = std::f32::consts::FRAC_PI_2;
        let tr = Arc::new(vec![yaw(0.0, [0.0; 3]), yaw(half, [1.0, 0.0, 0.0]), yaw(2.0 * half, [2.0, 0.0, 0.0])]);
        let b = ClipBoneMotion { track: tr, start: 0.0, anchor: [0.0; 3], dir: [0.0, 0.0, 1.0], target: None, offset: [0.0, 0.0, 2.0] };
        let o = b.displacement(0.0);
        let close = |a: [f32; 3], w: [f32; 3]| (0..3).all(|c| (a[c] - w[c]).abs() < 1e-5);
        assert!(close(o, [0.0, 0.0, 2.0]), "{o:?}");
        for (age, want) in [(0.0, [0.0, 0.0, 2.0]), (1.0 / 60.0, [3.0, 0.0, 0.0]), (2.0 / 60.0, [2.0, 0.0, -2.0])] {
            let (s, _) = b.path(age);
            let owner: [f32; 3] = std::array::from_fn(|c| s[c] + o[c]);
            assert!(close(owner, want), "age {age}: {owner:?}");
        }
    }

    #[test]
    fn bone_motion_interpolates_the_track() {
        let mut m = [0.0f32; 16];
        let track: Vec<[f32; 16]> = (0..3).map(|k| {
            m[12] = k as f32;
            m
        }).collect();
        let tr = Arc::new(track);
        let b = ClipBoneMotion { track: tr.clone(), start: 0.0, anchor: [0.0; 3], dir: [0.0, 0.0, 1.0], target: None, offset: [0.0; 3] };
        assert_eq!(b.path(0.5 / 60.0).0[0], 0.5);
        assert_eq!(b.path(10.0).0[0], 2.0);
        assert_eq!(b.host_float3_at(0.0), None);
        // A connected owner: the target track minus the anchor, at the same action time as the owner.
        let c = ClipBoneMotion { track: tr.clone(), start: 1.0 / 60.0, anchor: [1.0, 0.0, 0.0], dir: [0.0, 0.0, 1.0], target: Some(tr), offset: [0.0; 3] };
        let (name, v, ty) = c.host_float3_at(0.5 / 60.0).unwrap();
        assert_eq!((name, ty), (TARGET_BONE_ATTR, NATIVE_FLOAT3));
        assert!((v[0] - 0.5).abs() < 1e-5 && v[1] == 0.0 && v[2] == 0.0, "{v:?}");
    }

    #[test]
    fn steps_repeat_their_clip() {
        let s = Step { clip: "cast_loop".into(), start: 1.0, length: 2.5, clip_s: 1.0 };
        assert_eq!(s.plays(), [1.0, 2.0, 3.0]);
        assert_eq!(s.local(2.25), 0.25);
        assert_eq!(s.local(1.0), 0.0);
        assert_eq!(s.local(3.5), 0.5);
        let one = Step { clip: "skill3".into(), start: 0.0, length: 1.5, clip_s: 1.5 };
        assert_eq!(one.plays(), [0.0]);
        assert_eq!(one.local(1.5), 1.5);
    }

    #[test]
    fn connected_events_are_played() {
        let tl = serde_json::json!({"timelines": {"cast_start": {"duration": 0.5, "animationEvents": [
            {"type": "SpawnVFXConnected", "eventTimestamp": 0.0, "duration": -1.0, "eventParams": [
                {"parameterName": "filename", "value": "hands.particles"}, {"parameterName": "attachToEntity", "value": true},
                {"parameterName": "sourceBoneName", "value": "arm_elbowBendy_01_R_JNT"}, {"parameterName": "targetBoneName", "value": "arm_wrist_00_R_JNT"},
                {"parameterName": "hardKillOnTimeout", "value": false}]},
            {"type": "SpawnVFXConnected", "eventTimestamp": 0.0, "eventParams": [
                {"parameterName": "filename", "value": "x.particles"}, {"parameterName": "sourceBoneName", "value": "a"}, {"parameterName": "targetBoneName", "value": ""}]}]}}});
        let (fx, _) = clip_fx(&tl, "cast_start").unwrap();
        assert!(fx[0].played());
        assert_eq!(fx[0].bones(), ["arm_elbowBendy_01_R_JNT", "arm_wrist_00_R_JNT"]);
        assert!(fx[1].withheld().unwrap().contains("not ported"));
    }

    #[test]
    #[ignore = "reads the installed Diablo timelines"]
    fn diablo_cast_clips() {
        let tl = json_of(&read, TIMELINES).unwrap();
        let (fx, d) = clip_fx(&tl, "skill3").unwrap();
        assert_eq!(d, 1.766667);
        let played: Vec<&str> = fx.iter().filter(|f| f.played() && f.kind == "SpawnVFX").map(|f| f.bone.as_str()).collect();
        assert_eq!(played, ["hand_middle_01_R_JNT", "hand_middle_01_L_JNT"]);
        assert!(fx.iter().filter(|f| f.kind == "SpawnVFX").all(|f| f.program.ends_with("vfx_diablo_skill3_fx.particles")));
        let objfx: Vec<(&str, &str)> = fx.iter().filter(|f| f.kind == "SpawnObjectEffect" && f.played()).map(|f| (f.bone.as_str(), f.program.rsplit('/').next().unwrap())).collect();
        assert_eq!(objfx, [("lhand", "vfx_diablo_skill3_lhand_objfx.particles"), ("rhand", "vfx_diablo_skill3_rhand_objfx.particles")]);
        assert!(fx.iter().filter(|f| f.kind == "SpawnObjectEffect").all(|f| f.hard_kill && f.bones().is_empty()));
        let (fx, _) = clip_fx(&tl, "skill2").unwrap();
        assert_eq!(fx.iter().filter(|f| f.played()).count(), 2);
        for clip in ["cast_start", "cast_loop"] {
            let (fx, _) = clip_fx(&tl, clip).unwrap();
            assert_eq!(fx.len(), 2, "{clip}");
            assert!(fx.iter().all(|f| f.kind == "SpawnVFXConnected" && f.played() && f.program.contains("Diablo_lightning_hands")), "{clip}: {fx:?}");
            let pairs: Vec<(&str, &str)> = fx.iter().map(|f| (f.bone.as_str(), f.target_bone.as_deref().unwrap())).collect();
            assert!(pairs.contains(&("arm_elbowBendy_01_R_JNT", "arm_wrist_00_R_JNT")) && pairs.contains(&("arm_elbowBendy_01_L_JNT", "arm_wrist_00_L_JNT")), "{pairs:?}");
        }
        assert!(clip_fx(&tl, "skill1").unwrap().0.is_empty());
    }

    /// Installed game: every SpawnVFX / SpawnVFXConnected event of Diablo's clips has a zero translation offset, so
    /// the offset port changes no installed Diablo effect position (no GPU check needed for Diablo).
    #[test]
    fn installed_diablo_clip_offsets_are_zero() {
        let mut game = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let bytes = game.read_raw(TIMELINES).unwrap_or_else(|e| panic!("{TIMELINES}: {}", e.0));
        let tl: Value = serde_json::from_slice(&bytes).unwrap();
        let mut n = 0;
        for clip in tl["timelines"].as_object().unwrap().keys() {
            for f in clip_fx(&tl, clip).unwrap().0.iter().filter(|f| f.kind != "SpawnObjectEffect") {
                assert_eq!(f.translation_offset, [0.0; 3], "{clip} {} on {}", f.program, f.bone);
                assert!(f.unported.is_empty(), "{clip} {}: {:?}", f.program, f.unported);
                n += 1;
            }
        }
        // skill2 1, skill3 2, cast_start 2, cast_loop 2, death 2.
        assert_eq!(n, 9);
    }

    #[test]
    #[ignore = "reads the installed Diablo lightning hand programs"]
    fn target_bone_is_a_float3_binding() {
        let tl = json_of(&read, TIMELINES).unwrap();
        for clip in ["cast_start", "cast_loop"] {
            for f in clip_fx(&tl, clip).unwrap().0 {
                let prog = d2r_particles::pvm::EffectProgram::bind(&read(&f.program).unwrap()).unwrap();
                let types: Vec<u32> = prog.layers.iter().filter_map(|lp| lp.binding(TARGET_BONE_ATTR).map(|b| b.native_type)).collect();
                eprintln!("{clip} {}: {} layers, {TARGET_BONE_ATTR} native types {types:?}", f.program, prog.layers.len());
                assert!(!types.is_empty(), "{}: no layer binds {TARGET_BONE_ATTR}", f.program);
                assert!(types.iter().all(|t| *t == NATIVE_FLOAT3), "{types:?}");
                // The live instance takes the float3 every tick (the cast step_at route) and simulates.
                let cfg = d2r_particles::pvm::InstanceConfig { seed: d2r_particles::pvm::SeedPolicy::Reference, slot_rule: d2r_particles::pvm::SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() };
                let mut inst = super::super::super::cast::new_instance(Arc::new(prog), cfg).unwrap();
                assert_eq!(inst.host_attribute_type(TARGET_BONE_ATTR), Some(NATIVE_FLOAT3));
                for k in 0..24 {
                    inst.set_owner_pose([0.0; 3], [0.0, 0.0, 0.0, 1.0]);
                    inst.set_host_float3(TARGET_BONE_ATTR, [0.0, 0.2 * k as f32, 1.5], NATIVE_FLOAT3).unwrap();
                    inst.tick_frame(1.0 / 60.0).unwrap();
                }
                assert!(inst.set_host_float3(TARGET_BONE_ATTR, [0.0; 3], 31).is_err(), "a wrong type is refused");
            }
        }
    }

    /// diablo.json: the unit part of each Diablo object effect names a hidden part model.
    #[test]
    fn hand_part_models() {
        let e = json_of(&read, crate::map_actor::DIABLO_ENTITY).unwrap();
        assert_eq!(part_model(&e, "rhand").as_deref(), Some("data/hd/character/enemy/diablo/rhandVFX.model"));
        assert_eq!(part_model(&e, "lhand").as_deref(), Some("data/hd/character/enemy/diablo/lhandVFX.model"));
        assert_eq!(part_model(&e, "nope"), None);
    }

    /// The actor keeps the hidden hand meshes in the packed vertex order, and the clip pose puts them on the hands.
    #[test]
    fn hand_meshes_follow_the_pose() {
        d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::new()).unwrap();
        let set = crate::map_actor::ActorSet::load(&mut src, crate::map_actor::DIABLO_ENTITY, "lit", &["skill2"], 0).unwrap();
        let parts = set.parts();
        let summary: Vec<(String, String, usize)> = parts.iter().map(|p| (p.part.clone(), p.mesh.clone(), p.vertex_count())).collect();
        eprintln!("hidden unit-part meshes: {summary:?}");
        let packed = crate::prepared::mesh::parts(&read("data/hd/character/enemy/diablo/rhandVFX_lod0.model").or_else(|_| read("data/hd/character/enemy/diablo/rhandVFX.model")).unwrap()).unwrap();
        let rh: Vec<&crate::map_actor::PartMesh> = parts.iter().filter(|p| p.part == "rhand").collect();
        assert!(!rh.is_empty(), "rhand meshes kept");
        for g in &packed {
            assert!(rh.iter().any(|m| m.vertex_count() == g.positions.len() / 3), "packed part {} ({} vertices) has a posed mesh", g.name, g.positions.len() / 3);
        }
        let aw = crate::map_actor::actor_world(set.root_rotation, 0.0, [0.0; 3]).unwrap();
        let pose = set.pose_matrices("skill2", 0.5).unwrap();
        let hand = d2r_animation::multiply(&pose.world[set.bone_index("hand_middle_01_R_JNT").unwrap()], &aw);
        let mut out = Vec::new();
        rh[0].posed(&pose.skin, &aw, &mut out);
        let c: [f32; 3] = std::array::from_fn(|k| out.iter().map(|v| v.0[k]).sum::<f32>() / out.len() as f32);
        let d = ((c[0] - hand[12]).powi(2) + (c[1] - hand[13]).powi(2) + (c[2] - hand[14]).powi(2)).sqrt();
        eprintln!("rhand mesh centre {c:?}, hand bone {:?}, distance {d}", &hand[12..15]);
        assert!(out.iter().all(|v| v.0.iter().chain(&v.1).all(|x| x.is_finite())));
        assert!(d < 1.5, "posed rhand mesh near the right hand bone (distance {d})");
    }

    /// The side data reverses the record transform; the particle_gpu merge takes the mesh of the matching vertex count and
    /// collapses a record without one.
    #[test]
    fn objfx_vertices_round_trip() {
        let mut sample = vec![0u8; super::super::super::SAMPLE];
        let (pos, size, h) = ([1.0f32, 2.0, 3.0], [2.0f32, 2.0, 2.0], std::f32::consts::FRAC_1_SQRT_2);
        let q = [0.0, h, 0.0, h];
        for (k, v) in pos.iter().chain(&[0.0]).chain(&size).chain(&[0.0]).chain(&q).enumerate() {
            sample[k * 4..k * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        let anchor = [10.0, 0.0, -4.0];
        let world = vec![([11.0, 2.0, 0.0], [1.0, 0.0, 0.0]), ([13.0, 5.0, -1.0], [0.0, 1.0, 0.0])];
        let side = objfx_side(&[vec![([0.0; 3], [0.0; 3])], world.clone()], &sample, anchor);
        let fr = super::super::super::ParticleFrame { sample: sample.clone().try_into().unwrap(), side: [(OBJFX_SIDE, side)].into_iter().collect() };
        let mut shared = vec![0u8; 2 * 76];
        shared[44..52].copy_from_slice(&[7; 8]);
        let vb = objfx_vb(&fr, &shared).unwrap();
        let g = |b: &[u8], o: usize| -> [f32; 3] { std::array::from_fn(|c| f32::from_le_bytes(b[o + c * 4..o + c * 4 + 4].try_into().unwrap())) };
        for (v, (p, n)) in world.iter().enumerate() {
            let l = g(&vb, v * 76);
            let r = qrot(q, std::array::from_fn(|c| l[c] * size[c]));
            let back: [f32; 3] = std::array::from_fn(|c| r[c] + pos[c] + anchor[c]);
            assert!((0..3).all(|c| (back[c] - p[c]).abs() < 1e-4), "{back:?} vs {p:?}");
            let nb = qrot(q, g(&vb, v * 76 + 16));
            assert!((0..3).all(|c| (nb[c] - n[c]).abs() < 1e-4), "{nb:?} vs {n:?}");
        }
        assert_eq!(&vb[44..52], &[7; 8], "uvs kept");
        let vb3 = objfx_vb(&fr, &vec![1u8; 3 * 76]).unwrap();
        assert!((0..3).all(|v| vb3[v * 76..v * 76 + 12].iter().all(|b| *b == 0)), "no matching mesh: collapsed");
    }

    /// Source dump of the SpawnObjectEffect programs (withheld part 2): renderer properties, unresolved host
    /// functions, live particles over 2 s. Evidence only, no assertion on values.
    #[test]
    #[ignore]
    fn objfx_program_dump() {
        for f in ["vfx_diablo_skill2_objfx", "vfx_diablo_skill3_rhand_objfx", "vfx_diablo_skill3_lhand_objfx"] {
            let path = format!("data/hd/vfx/particles/character/enemy/diablo/{f}.particles");
            let prog = Arc::new(d2r_particles::pvm::EffectProgram::bind(&read(&path).unwrap()).unwrap());
            eprintln!("== {f}: {} layers, unresolved {:?}, stubs {:?}", prog.layers.len(), prog.unresolved_functions, prog.reference_stubs);
            let model = prog.model();
            for (li, lp) in prog.layers.iter().enumerate() {
                let Some(cache) = model.objects.iter().find(|o| o.uid_is(&lp.source_uid)) else { continue };
                for rid in cache.links("Renderers") {
                    let rr = model.object(rid).unwrap();
                    let class = rr.bytes("RendererClass").get(..4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
                    eprintln!("  layer {li} renderer {rid} class {class} {}", rr.string("FeatureSetPath"));
                    for u in rr.links("Properties") {
                        let o = model.object(u).unwrap();
                        let words: Vec<String> = o.bytes("PropertyValueNumeric").chunks_exact(4).map(|c| { let w = u32::from_le_bytes(c.try_into().unwrap()); if w > 0x00ffffff { format!("{}", f32::from_bits(w)) } else { w.to_string() } }).collect();
                        eprintln!("    {} = [{}] {}", o.string("PropertyName"), words.join(", "), o.string("PropertyValueStr"));
                    }
                }
            }
            for (li, lp) in d2r_particles::pvm::capture::plan(&prog).unwrap().iter().enumerate() {
                for i in &lp.inputs {
                    eprintln!("  layer {li} input r{} sem {} {} field {} type {} slot {:?} constant {:?}", i.renderer, i.semantic, i.name, i.field, i.native_type, i.slot, i.constant.map(|c| c.map(f32::from_bits)));
                }
            }
            let cfg = d2r_particles::pvm::InstanceConfig { seed: d2r_particles::pvm::SeedPolicy::Reference, slot_rule: d2r_particles::pvm::SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() };
            match super::super::super::cast::new_instance(prog.clone(), cfg) {
                Ok(mut inst) => {
                    inst.set_object_context(true);
                    let mut alive = Vec::new();
                    for k in 0..120 {
                        inst.set_owner_pose([0.0; 3], [0.0, 0.0, 0.0, 1.0]);
                        if let Err(e) = inst.tick_frame(1.0 / 60.0) { eprintln!("  tick {k}: {e:?}"); break; }
                        if k % 10 == 9 { alive.push(((0..inst.layer_count()).map(|l| inst.alive(l)).collect::<Vec<_>>(), inst.models().live.clone(), inst.models().refused)); }
                    }
                    eprintln!("  alive every 1/6 s: {alive:?}, stopped {}", inst.is_stopped());
                }
                Err(e) => eprintln!("  instance: {e:?}"),
            }
        }
    }

    #[test]
    fn objfx_vb_part_selects_matching_index_when_vertex_counts_collide() {
        // Hadriel's `malachai/wings.model` & `vfxshell.model` each have two parts with identical
        // vertex counts (part 0 = wings_d, part 3 = wings_a). `objfx_vb_part` must bind part 1's vertices for part=1
        // instead of reusing part 0's vertices with part 1's index buffer.
        let posed = vec![
            vec![([1.0f32, 2.0, 3.0], [0.0, 1.0, 0.0]), ([4.0, 5.0, 6.0], [0.0, 1.0, 0.0])],
            vec![([10.0f32, 20.0, 30.0], [1.0, 0.0, 0.0]), ([40.0, 50.0, 60.0], [1.0, 0.0, 0.0])],
        ];
        let mut sample = [0u8; 308];
        // scale = (1, 1, 1) at bytes 16..28, quat = (0, 0, 0, 1) at bytes 32..48
        for o in [16usize, 20, 24, 44] {
            sample[o..o + 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        let side = objfx_side(&posed, &sample, [0.0; 3]);
        let mut fr = super::super::super::ParticleFrame { sample, side: std::collections::BTreeMap::new() };
        fr.side.insert(OBJFX_SIDE.into(), side);
        let shared = vec![0u8; 2 * 76];
        let p0 = objfx_vb_part(&fr, &shared, Some(0)).unwrap();
        let p1 = objfx_vb_part(&fr, &shared, Some(1)).unwrap();
        let x0 = f32::from_le_bytes(p0[0..4].try_into().unwrap());
        let x1 = f32::from_le_bytes(p1[0..4].try_into().unwrap());
        assert!((x0 - 1.0).abs() < 1e-4, "part 0 x={x0}");
        assert!((x1 - 10.0).abs() < 1e-4, "part 1 x={x1}");
    }

    fn sample_with(pos: [f32; 3], size: [f32; 3], q: [f32; 4]) -> [u8; 308] {
        let mut sample = [0u8; 308];
        for (at, vals) in [(0usize, &pos[..]), (16, &size[..]), (32, &q[..])] {
            for (k, v) in vals.iter().enumerate() {
                sample[at + k * 4..at + k * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        sample
    }

    #[test]
    fn objfx_sides_build_once_per_record_transform_and_match_objfx_side() {
        let posed = vec![vec![([1.0f32, 2.0, 3.0], [0.0, 1.0, 0.0]), ([4.0, 5.0, 6.0], [1.0, 0.0, 0.0])]];
        let anchor = [0.5, 0.0, -1.0];
        let a = sample_with([1.0, 0.0, 0.0], [1.0; 3], [0.0, 0.0, 0.0, 1.0]);
        let mut a_other_tail = a;
        a_other_tail[300..308].fill(9);
        let b = sample_with([2.0, 0.0, 0.0], [1.0; 3], [0.0, 0.0, 0.0, 1.0]);
        let mut sides = ObjfxSides::new(&posed, anchor);
        let (first, again, tail, other) = (sides.side(&a), sides.side(&a), sides.side(&a_other_tail), sides.side(&b));
        assert!(super::super::super::SharedBytes::ptr_eq(&first, &again) && super::super::super::SharedBytes::ptr_eq(&first, &tail), "one build serves every record with this transform");
        assert!(!super::super::super::SharedBytes::ptr_eq(&first, &other));
        assert_eq!(first, objfx_side(&posed, &a, anchor));
        assert_eq!(other, objfx_side(&posed, &b, anchor));
        assert_ne!(first, other);
    }

    #[test]
    fn objfx_vb_reads_the_shared_side_like_the_owned_one() {
        let posed = vec![vec![([1.0f32, 2.0, 3.0], [0.0, 1.0, 0.0]), ([4.0, 5.0, 6.0], [1.0, 0.0, 0.0])]];
        let sample = sample_with([0.0; 3], [1.0; 3], [0.0, 0.0, 0.0, 1.0]);
        let mut sides = ObjfxSides::new(&posed, [0.0; 3]);
        let side = sides.side(&sample);
        let mut fr = super::super::super::ParticleFrame { sample, side: std::collections::BTreeMap::new() };
        fr.side.insert(OBJFX_SIDE, side.clone());
        let shared = vec![0u8; 2 * 76];
        let direct = objfx_vb(&fr, &shared).unwrap();
        let cloned = objfx_vb(&fr.clone(), &shared).unwrap();
        assert_eq!(direct, cloned);
        assert!(super::super::super::SharedBytes::ptr_eq(&fr.clone().side[OBJFX_SIDE], &side), "cloning a frame shares its side data");
        assert_eq!(f32::from_le_bytes(direct[0..4].try_into().unwrap()), 1.0);
    }
}
