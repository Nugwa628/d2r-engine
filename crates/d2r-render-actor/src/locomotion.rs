//! The locomotion mode and clip rate of the connected local hero (walk, run, neutral, town).
//!
//! The client chooses the mode and the playback rate from its movement state (`d2r-client`
//! `play::movement::locomotion`, the classic mode rule and the original velocity rule) and hands them to the
//! world frame with [`HeroMotion`] (`WorldFrameHost::set_local_motion`). The actor plays the generic
//! state of the classic player mode (plrmode.txt code, row index = state `modeId`):
//!
//! | mode | plrmode code | Sorceress state |
//! |---|---|---|
//! | Neutral | NU | State_Neutral `hth_neutral` |
//! | TownNeutral | TN | State_TownNeutral `hth_townneutral` |
//! | Walk | WL | State_Walk `hth_walk` |
//! | TownWalk | TW | State_TownWalk `hth_townwalk` |
//! | Run | RN | State_Run `hth_run` |
//!
//! The rate scales only the idle / run loop clock (`PlayerActor::step_clips`); a cast action keeps its own
//! clock and wins over the loop as before. Off switch: `D2R_CLIENT_LOCOMOTION=0` (the hero stands in
//! Neutral, today's path).

pub const ENV: &str = "D2R_CLIENT_LOCOMOTION";

/// Whether the connected hero follows the client's locomotion (default on).
pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

/// A classic player locomotion mode (D2MOO `PLRMODE_*`, public legacy-code reconstruction).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Locomotion {
    #[default]
    Neutral,
    TownNeutral,
    Walk,
    TownWalk,
    Run,
}

impl Locomotion {
    pub const ALL: [Self; 5] = [Self::Neutral, Self::TownNeutral, Self::Walk, Self::TownWalk, Self::Run];

    /// The plrmode.txt code of the mode.
    pub fn code(self) -> &'static str {
        match self {
            Self::Neutral => "NU",
            Self::TownNeutral => "TN",
            Self::Walk => "WL",
            Self::TownWalk => "TW",
            Self::Run => "RN",
        }
    }

    /// The mode moves the unit (the actor's moving loop slot).
    pub fn moving(self) -> bool {
        matches!(self, Self::Walk | Self::TownWalk | Self::Run)
    }
}

/// The local hero's locomotion this frame: the mode and the clip playback rate (1.0 = the clip's own timing).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeroMotion {
    pub mode: Locomotion,
    pub rate: f32,
}

impl HeroMotion {
    /// The rate the clock uses: a finite positive rate, else 1.0.
    pub fn clock_rate(self) -> f32 {
        if self.rate.is_finite() && self.rate > 0. { self.rate } else { 1. }
    }
}

/// The resolved locomotion clips of one actor: (mode, clip, state id).
#[derive(Clone, Debug)]
pub struct Table {
    pub rows: Vec<(Locomotion, String, Option<i64>)>,
    /// The loop clock rate of the last [`HeroMotion`] (1.0 until the first).
    pub rate: f32,
    /// The run-stop table ([`StopTable`]; empty and off until `enable_stops`).
    pub stops: StopTable,
    /// How long the moving flag has been on (s), the last move heading (radians, `atan2(dz, dx)`) and the time
    /// since the last 180-degree turn (s): the inputs of [`StopTable::step_in`].
    pub ran_s: f32,
    pub heading: Option<f32>,
    pub since_turn_s: f32,
    /// The classic turn law of the drawn facing ([`crate::heading64::Turn`]), whether a turn clip holds it
    /// now, and the body turn of each loaded 180-degree turn clip (degrees, [`clip_turn_deg`]).
    pub turn: crate::heading64::Turn,
    pub turn_hold: bool,
    pub turn_rot: Vec<(String, f32)>,
}

impl Default for Table {
    fn default() -> Self {
        Self { rows: Vec::new(), rate: 1., stops: StopTable::default(), ran_s: 0., heading: None, since_turn_s: f32::INFINITY, turn: Default::default(), turn_hold: false, turn_rot: Vec::new() }
    }
}

impl Table {
    pub fn row(&self, mode: Locomotion) -> Option<&(Locomotion, String, Option<i64>)> {
        self.rows.iter().find(|r| r.0 == mode)
    }
    /// A turn clip that turns the body itself (at least 90 degrees from its first to its last frame): while it
    /// plays, the drawn facing holds and the law's turn ends with it (no double turn, [`TURN_CLIP_DEG`]).
    pub fn clip_turns(&self, clip: &str) -> bool {
        self.turn_rot.iter().any(|(c, d)| c == clip && d.abs() >= TURN_CLIP_DEG)
    }
}

/// A turn clip whose body turns at least this far (degrees) draws the turn itself (HOST POLICY: no double turn with
/// the turn law; whether D2R also locks the facing for the whole clip is UNRESOLVED, its `runTurn180RotationLockTime`
/// is 0.1 s).
pub const TURN_CLIP_DEG: f32 = 90.;

/// The stop table's heading input ([`StepIn::turn_deg`]) under the turn law: the turn the law takes from the
/// drawn (stepped) facing to the new `target` heading, in degrees with the law's sense. A reversal is -180.
pub fn turn_input(turn: &crate::heading64::Turn, target: u8) -> f32 {
    turn.turn_to(target) as f32 * crate::heading64::STEP_DEG
}

/// The body turn of a clip (degrees, the [`StepIn::turn_deg`] sense: from +x toward +z): over the bones, the
/// median yaw change of each horizontal bone axis from the first to the last frame.
#[cfg(feature = "map-shadow")] // Map_actor needs map-shadow
pub fn clip_turn_deg(set: &crate::map_actor::ActorSet, clip: &str) -> crate::Result<f32> {
    let world = crate::map_actor::actor_world(set.root_rotation, 0., [0.; 3])?;
    let d = set.duration(clip)?;
    let (a, b) = (set.pose_matrices(clip, 0.)?, set.pose_matrices(clip, (d - 1e-4).max(0.))?);
    let mut turns = Vec::new();
    for (ma, mb) in a.world.iter().zip(b.world.iter()) {
        let (wa, wb) = (d2r_animation::multiply(ma, &world), d2r_animation::multiply(mb, &world));
        for r in 0..3 {
            let row = |w: &[f32; 16]| [w[4 * r], w[4 * r + 1], w[4 * r + 2]];
            let (ra, rb) = (row(&wa), row(&wb));
            let flat = |v: [f32; 3]| v[0].hypot(v[2]) > 0.7 * (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-9);
            if flat(ra) && flat(rb) {
                let t = (rb[2].atan2(rb[0]) - ra[2].atan2(ra[0])).to_degrees();
                turns.push((t + 540.).rem_euclid(360.) - 180.);
            }
        }
    }
    if turns.is_empty() {
        return Ok(0.);
    }
    turns.sort_by(f32::total_cmp);
    Ok(turns[turns.len() / 2])
}

/// The ground-contact joints of a locomotion clip for the foot-slide measurement (no names: the classes name their
/// leg joints differently, `ankle_L_JNT`, `L_leg_02_bind_jnt` ...): over 32 samples, a joint whose lowest height is
/// within 5% of the skeleton's height above the lowest joint, and which moves horizontally in the clip by more than 5%
/// of that height (this drops the in-place root joints). Heights are in the yaw-0 actor frame.
#[cfg(feature = "map-shadow")]
pub fn contact_joints(set: &crate::map_actor::ActorSet, clip: &str) -> crate::Result<Vec<usize>> {
    let world = crate::map_actor::actor_world(set.root_rotation, 0., [0.; 3])?;
    let d = set.duration(clip)?;
    let n = set.skeleton().bones.len();
    let (mut lo, mut hi) = (vec![f32::MAX; n], vec![f32::MIN; n]);
    let (mut min_xz, mut max_xz) = (vec![[f32::MAX; 2]; n], vec![[f32::MIN; 2]; n]);
    for k in 0..32 {
        let pose = set.pose_matrices(clip, d * k as f32 / 32.)?;
        for (i, m) in pose.world.iter().enumerate() {
            let w = d2r_animation::multiply(m, &world);
            lo[i] = lo[i].min(w[13]);
            hi[i] = hi[i].max(w[13]);
            min_xz[i] = [min_xz[i][0].min(w[12]), min_xz[i][1].min(w[14])];
            max_xz[i] = [max_xz[i][0].max(w[12]), max_xz[i][1].max(w[14])];
        }
    }
    let floor = lo.iter().copied().fold(f32::MAX, f32::min);
    let top = hi.iter().copied().fold(f32::MIN, f32::max);
    let height = (top - floor).max(1e-6);
    Ok((0..n).filter(|&i| lo[i] <= floor + 0.05 * height && (max_xz[i][0] - min_xz[i][0]).hypot(max_xz[i][1] - min_xz[i][1]) > 0.05 * height).collect())
}

/// The (mode, state label, clip) of every locomotion mode the state machine has as a generic plrmode state.
/// Missing modes are returned as notes.
#[cfg(feature = "map-shadow")]
pub fn full_clips(states: &serde_json::Value, plrmode: &[std::collections::BTreeMap<String, String>]) -> (Vec<(Locomotion, String, String)>, Vec<String>) {
    let mut found = Vec::new();
    let mut notes = Vec::new();
    for m in Locomotion::ALL {
        match mode_clip(states, plrmode, m.code()) {
            Ok((label, clip)) => found.push((m, label, clip)),
            Err(e) => notes.push(format!("locomotion {m:?} withheld ({e})")),
        }
    }
    (found, notes)
}

/// The clip of the generic plrmode state `code` (the [`crate::classes::mode_clip`]
/// state: `modeId` = plrmode.txt row, no skill, step 0) for the weapon family `family` (weapons.txt `wclass` token of
/// the decoded appearance, `frontend_hero::gfx`). A state without a single clip of that family plays its `hth`
/// clip (the bool is true; HYPOTHESIS: the original falls back the same way, UNRESOLVED).
pub fn family_clip(states: &serde_json::Value, plrmode: &[std::collections::BTreeMap<String, String>], code: &str, family: &str) -> Result<(String, String, bool), String> {
    let id = plrmode.iter().position(|r| r.get("Code").map(|c| c.trim()) == Some(code)).ok_or(format!("plrmode.txt has no code '{code}'"))?;
    let list = states["states"].as_array().ok_or("state machine has no states")?;
    let g: Vec<&serde_json::Value> = list.iter().filter(|s| s["modeId"].as_u64() == Some(id as u64) && s["skillIndex"].as_i64().is_none_or(|i| i < 0) && s["stepIndex"].as_u64().is_none_or(|k| k == 0)).collect();
    let [s] = g.as_slice() else { return Err(format!("{} generic states of mode {code} (modeId {id})", g.len())) };
    let one = |f: &str| s["animationBindings"][f].as_array().filter(|c| c.len() == 1).and_then(|c| c[0].as_str()).map(str::to_string);
    let (clip, fallback) = match one(family) {
        Some(c) => (c, false),
        None => (one("hth").ok_or(format!("generic state of mode {code} has no single {family} or hth clip"))?, family != "hth"),
    };
    let label = s["_name"].as_str().filter(|n| !n.is_empty()).or_else(|| s["name"].as_str()).unwrap_or_default();
    Ok((label.to_string(), clip, fallback))
}

/// The locomotion rows of `family` ([`full_clips`] per family) plus the death (DT) and
/// dead (DD) clips; missing modes and hth fallbacks are notes.
#[derive(Clone)]
pub struct FamilyClips {
    pub loco: Vec<(Locomotion, String, String)>,
    pub death: Option<(String, String)>,
    pub dead: Option<(String, String)>,
    pub notes: Vec<String>,
}

pub fn family_clips(states: &serde_json::Value, plrmode: &[std::collections::BTreeMap<String, String>], family: &str) -> FamilyClips {
    let mut out = FamilyClips { loco: Vec::new(), death: None, dead: None, notes: Vec::new() };
    let one = |code: &str, notes: &mut Vec<String>| match family_clip(states, plrmode, code, family) {
        Ok((label, clip, fallback)) => {
            if fallback {
                notes.push(format!("mode {code}: no {family} clip, hth {clip} (HYPOTHESIS)"));
            }
            Some((label, clip))
        }
        Err(e) => {
            notes.push(format!("mode {code} withheld ({e})"));
            None
        }
    };
    for m in Locomotion::ALL {
        if let Some((label, clip)) = one(m.code(), &mut out.notes) {
            out.loco.push((m, label, clip));
        }
    }
    out.death = one("DT", &mut out.notes);
    out.dead = one("DD", &mut out.notes);
    out
}

/// Off switch of the stop step (`D2R_LOCO_STOP=0`: the loop cuts into the standing
/// clip as before). Default on.
pub const STOP_ENV: &str = "D2R_LOCO_STOP";

pub fn stop_on() -> bool {
    std::env::var(STOP_ENV).map_or(true, |v| v.trim() != "0")
}

/// The Run_Start one-shot (`D2R_LOCO_START=1`): OFF by default. The entity's traversal component names it
/// (SOURCE) but which event plays it is UNRESOLVED (no shipping before a capture or a source shows it).
pub const START_ENV: &str = "D2R_LOCO_START";
/// The 180-degree run turns (`D2R_LOCO_TURN=1`): OFF by default, as [`START_ENV`].
pub const TURN_ENV: &str = "D2R_LOCO_TURN";

pub fn start_on() -> bool {
    std::env::var(START_ENV).is_ok_and(|v| v.trim() == "1")
}

pub fn turn_on() -> bool {
    std::env::var(TURN_ENV).is_ok_and(|v| v.trim() == "1")
}

/// The `TraversalAnimationComponent` of a hero entity (installed `data/hd/character/player/<class>.json`, SOURCE
/// data). The state names and seconds are the data's; what each value does is read from its key name
/// (HYPOTHESIS until a trace or capture shows it).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Traversal {
    pub run_start: String,
    pub run_stop: String,
    pub run_start_town: String,
    pub run_stop_town: String,
    pub turn_cw: String,
    pub turn_ccw: String,
    pub turn_cw_town: String,
    pub turn_ccw_town: String,
    /// `runStopRequiredTimeRunning` (s): a shorter run ends without the stop.
    pub run_stop_required_time_running: f32,
    /// `stopToStartRunSkipWindow` (s).
    pub stop_to_start_run_skip_window: f32,
    /// `walkToStartRunInterruptWindow` (s; not applied: UNRESOLVED).
    pub walk_to_start_run_interrupt_window: f32,
    /// `runTurn180AngleThresholdMouse` (degrees; the mouse value: the client is mouse driven).
    pub turn180_threshold_mouse: f32,
    /// `runTurn180CooldownTime` (s).
    pub turn180_cooldown: f32,
    /// `runTurn180StopInterruptableTime`, `runTurn180RotationLockTime` (s; not applied: UNRESOLVED).
    pub turn180_stop_interruptable: f32,
    pub turn180_rotation_lock: f32,
    /// `runTurnRateMouseMin` / `runTurnRateMouseMax` (degrees per second; not applied, the facing turns at once:
    /// UNRESOLVED).
    pub run_turn_rate_mouse: [f32; 2],
}

impl Traversal {
    /// The first `TraversalAnimationComponent` of an entity JSON document.
    pub fn of_entity(entity: &serde_json::Value) -> Option<Self> {
        fn find(v: &serde_json::Value) -> Option<&serde_json::Value> {
            match v {
                serde_json::Value::Object(o) if o.get("type").and_then(|t| t.as_str()) == Some("TraversalAnimationComponent") => Some(v),
                serde_json::Value::Object(o) => o.values().find_map(find),
                serde_json::Value::Array(a) => a.iter().find_map(find),
                _ => None,
            }
        }
        let c = find(entity)?;
        let s = |k: &str| c[k].as_str().unwrap_or_default().to_string();
        let f = |k: &str| c[k].as_f64().unwrap_or(0.) as f32;
        Some(Self {
            run_start: s("runStartAnimation"),
            run_stop: s("runStopAnimation"),
            run_start_town: s("runStartTownAnimation"),
            run_stop_town: s("runStopTownAnimation"),
            turn_cw: s("runTurn180CWAnimation"),
            turn_ccw: s("runTurn180CCWAnimation"),
            turn_cw_town: s("runTurn180CWTownAnimation"),
            turn_ccw_town: s("runTurn180CCWTownAnimation"),
            run_stop_required_time_running: f("runStopRequiredTimeRunning"),
            stop_to_start_run_skip_window: f("stopToStartRunSkipWindow"),
            walk_to_start_run_interrupt_window: f("walkToStartRunInterruptWindow"),
            turn180_threshold_mouse: f("runTurn180AngleThresholdMouse"),
            turn180_cooldown: f("runTurn180CooldownTime"),
            turn180_stop_interruptable: f("runTurn180StopInterruptableTime"),
            turn180_rotation_lock: f("runTurn180RotationLockTime"),
            run_turn_rate_mouse: [f("runTurnRateMouseMin"), f("runTurnRateMouseMax")],
        })
    }
    /// From the entity file bytes.
    pub fn of_entity_bytes(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes).ok().as_ref().and_then(Self::of_entity)
    }
}

/// One run-stop state of a class state machine: its label (`_name`, else `name`) and its clip per weapon family.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StopState {
    pub label: String,
    pub clips: std::collections::BTreeMap<String, String>,
}

/// The run-stop data of one class (installed `<class>_state_machine.json`, SOURCE data):
/// - `run`: the generic Run state (plrmode RN) with its clip per family;
/// - `town_neutral`: the generic TownNeutral state (plrmode TN) label;
/// - `field` / `town`: the one-shot states (`modeId` 100, `loopCount` 1, no skill) named run + stop, the town one
///   also named town (`Run_Stop` / `Stop_Run`, `Run_Stop_Town` / `Stop_Run_Town`).
///
/// The data has no walk stop state for any class. The selection rule (which event plays the stop) is not in the
/// data: HYPOTHESIS, a Run -> standing change plays the stop of that family, the town stop when the standing state
/// is TownNeutral (its shortest outgoing crossfade ends there in the classes with a town stop), else the field stop
/// (its shortest outgoing crossfade ends in Neutral). A class without a town stop (Druid) plays the field stop in town
/// (HYPOTHESIS).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stops {
    pub run: StopState,
    pub town_neutral: Option<String>,
    pub field: Option<StopState>,
    pub town: Option<StopState>,
    /// The entity's traversal component ([`Stops::with_traversal`]); None: the name rule above, no start or
    /// turn, no minimum run time.
    pub traversal: Option<Traversal>,
    /// The states the component names: Run_Start (field, town) and the 180-degree turns (cw, ccw, town cw, town ccw).
    pub start: Option<StopState>,
    pub start_town: Option<StopState>,
    pub turns: [Option<StopState>; 4],
}

pub fn label(s: &serde_json::Value) -> String {
    s["_name"].as_str().filter(|n| !n.is_empty()).or_else(|| s["name"].as_str()).unwrap_or_default().to_string()
}

fn singles(s: &serde_json::Value) -> std::collections::BTreeMap<String, String> {
    s["animationBindings"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(f, c)| c.as_array().filter(|c| c.len() == 1).and_then(|c| c[0].as_str()).map(|c| (f.clone(), c.to_string())))
        .collect()
}

/// The generic state (plrmode `code` = `modeId`, no skill, step 0) of a state machine.
fn generic<'a>(states: &'a serde_json::Value, plrmode: &[std::collections::BTreeMap<String, String>], code: &str) -> Result<&'a serde_json::Value, String> {
    let id = plrmode.iter().position(|r| r.get("Code").map(|c| c.trim()) == Some(code)).ok_or(format!("plrmode.txt has no code '{code}'"))?;
    let list = states["states"].as_array().ok_or("state machine has no states")?;
    let g: Vec<&serde_json::Value> = list.iter().filter(|s| s["modeId"].as_u64() == Some(id as u64) && s["skillIndex"].as_i64().is_none_or(|i| i < 0) && s["stepIndex"].as_u64().is_none_or(|k| k == 0)).collect();
    let [s] = g.as_slice() else { return Err(format!("{} generic states of mode {code} (modeId {id})", g.len())) };
    Ok(s)
}

/// The run-stop data of a class state machine ([`Stops`]).
pub fn stops(states: &serde_json::Value, plrmode: &[std::collections::BTreeMap<String, String>]) -> Result<Stops, String> {
    let run = generic(states, plrmode, "RN")?;
    let town_neutral = generic(states, plrmode, "TN").ok().map(label);
    let list = states["states"].as_array().ok_or("state machine has no states")?;
    let (mut field, mut town) = (Vec::new(), Vec::new());
    for s in list.iter().filter(|s| s["modeId"].as_u64() == Some(100) && s["loopCount"].as_u64() == Some(1) && s["skillIndex"].as_i64().is_none_or(|i| i < 0)) {
        let label = label(s);
        let l = label.to_ascii_lowercase();
        if l.contains("stop") && l.contains("run") {
            let state = StopState { label, clips: singles(s) };
            if l.contains("town") {
                town.push(state)
            } else {
                field.push(state)
            }
        }
    }
    if field.len() > 1 || town.len() > 1 {
        return Err(format!("{} field and {} town run-stop states", field.len(), town.len()));
    }
    Ok(Stops { run: StopState { label: label(run), clips: singles(run) }, town_neutral, field: field.pop(), town: town.pop(), ..Default::default() })
}

impl Stops {
    /// The states the entity's traversal component names (SOURCE): its field and town stop replace the name rule's
    /// when the state machine has them (a named state the machine lacks, the Druid's `Run_Stop_Town`, keeps the name
    /// rule's: the Druid plays its field stop in town, HYPOTHESIS), and the start and turn states are added.
    pub fn with_traversal(mut self, states: &serde_json::Value, traversal: Option<Traversal>) -> Self {
        let Some(t) = traversal else { return self };
        let list = states["states"].as_array().cloned().unwrap_or_default();
        // The installed Barbarian state machine spells "Run_turn_180_CW" where its component names "Run_Turn_180_CW":
        // an exact label first, else the one label equal ignoring ASCII case (HYPOTHESIS: the client's name match
        // ignores case; UNRESOLVED in the sources).
        let named = |name: &str| {
            let exact = list.iter().find(|s| label(s) == name);
            let folded = || {
                let mut m = list.iter().filter(|s| label(s).eq_ignore_ascii_case(name));
                m.next().filter(|_| m.next().is_none())
            };
            (!name.is_empty()).then(|| exact.or_else(folded)).flatten().map(|s| StopState { label: label(s), clips: singles(s) })
        };
        if let Some(f) = named(&t.run_stop) {
            self.field = Some(f);
        }
        if let Some(f) = named(&t.run_stop_town) {
            self.town = Some(f);
        }
        self.start = named(&t.run_start);
        self.start_town = named(&t.run_start_town);
        self.turns = [named(&t.turn_cw), named(&t.turn_ccw), named(&t.turn_cw_town), named(&t.turn_ccw_town)];
        self.traversal = Some(t);
        self
    }
    /// The one-shot states to load: the stops, plus the start and turn states while their switches are on.
    fn shots(&self) -> Vec<&StopState> {
        let mut out: Vec<&StopState> = [&self.field, &self.town].into_iter().flatten().collect();
        if start_on() {
            out.extend([&self.start, &self.start_town].into_iter().flatten());
        }
        if turn_on() {
            out.extend(self.turns.iter().flatten());
        }
        out
    }
    /// The weapon family whose Run clip is `run_clip`.
    pub fn family(&self, run_clip: &str) -> Option<&str> {
        self.run.clips.iter().find(|(_, c)| c.as_str() == run_clip).map(|(f, _)| f.as_str())
    }
    /// The stop clips of the families whose Run clip is in `runs` (to load beside them).
    pub fn clips_for(&self, runs: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = runs
            .iter()
            .filter_map(|r| self.family(r))
            .flat_map(|f| self.shots().into_iter().filter_map(move |s| s.clips.get(f).cloned()))
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// The run-stop table an actor plays from: [`Stops`] resolved against its state graph and loaded clips.
#[derive(Clone, Debug, Default)]
pub struct StopTable {
    pub on: bool,
    /// The generic Run state id.
    pub run: Option<i64>,
    /// The generic TownNeutral state id.
    pub town_neutral: Option<i64>,
    /// (run clip, field stop (label, clip), town stop (label, clip)) per family with a loaded stop clip.
    pub rows: Vec<(String, Option<(String, String)>, Option<(String, String)>)>,
    /// `runStopRequiredTimeRunning` (s; 0 without a traversal component).
    pub min_run_s: f32,
    /// Run_Start ([`start_on`]): (run clip, field start, town start) per family with a loaded start clip.
    pub start_on: bool,
    pub starts: Vec<(String, Option<(String, String)>, Option<(String, String)>)>,
    /// `stopToStartRunSkipWindow` (s): a run that begins this soon after a stop began skips the start (HYPOTHESIS
    /// from the key name).
    pub skip_window_s: f32,
    /// The 180-degree turns ([`turn_on`]): (run clip, [cw, ccw, town cw, town ccw]) per family.
    pub turn_on: bool,
    pub turns: Vec<(String, [Option<(String, String)>; 4])>,
    /// `runTurn180AngleThresholdMouse` (degrees) and `runTurn180CooldownTime` (s).
    pub turn_deg: f32,
    pub turn_cooldown_s: f32,
}

/// One frame of the locomotion one-shots ([`StopTable::step_in`]).
#[derive(Clone, Copy, Debug)]
pub struct StepIn<'a> {
    /// The moving flag before / now.
    pub was_running: bool,
    pub running: bool,
    /// The playing action (clip, time).
    pub action: Option<(&'a str, f32)>,
    /// The moving slot (clip, state) and the standing slot's state.
    pub run_clip: &'a str,
    pub run_state: Option<i64>,
    pub idle_state: Option<i64>,
    /// How long the moving flag has been on (s).
    pub ran_s: f32,
    /// The heading change of this frame (degrees, positive = clockwise seen from above, HYPOTHESIS for the actor
    /// convention) and the time since the last turn (s).
    pub turn_deg: f32,
    pub since_turn_s: f32,
}

/// The stop decision of one frame ([`StopTable::step`]).
#[derive(Clone, Debug, PartialEq)]
pub enum StopStep {
    /// Nothing to do.
    Keep,
    /// Play the one-shot stop (label, clip): a Run -> standing change of a family with a stop clip.
    Play(String, String),
    /// Fade the moving loop into the standing loop by the state machine's crossfade item (Walk / TownWalk ->
    /// standing, or a run of a family without a stop clip; e.g. Walk -> Neutral 0.2 s, SOURCE data). The data has no
    /// walk stop clip.
    Fade,
    /// A new move during the stop: the stop ends and the moving loop fades in by the stop -> moving crossfade item
    /// (SOURCE data). The interrupt itself is HOST POLICY: the data has no other rule.
    Interrupt,
}

impl StopTable {
    /// A locomotion one-shot (stop, start or turn): locomotion, not an action.
    pub fn is_stop(&self, clip: &str) -> bool {
        self.is_stop_clip(clip) || self.is_start_clip(clip) || self.is_turn_clip(clip)
    }
    fn is_stop_clip(&self, clip: &str) -> bool {
        self.rows.iter().any(|r| r.1.as_ref().is_some_and(|s| s.1 == clip) || r.2.as_ref().is_some_and(|s| s.1 == clip))
    }
    fn is_start_clip(&self, clip: &str) -> bool {
        self.starts.iter().any(|r| r.1.as_ref().is_some_and(|s| s.1 == clip) || r.2.as_ref().is_some_and(|s| s.1 == clip))
    }
    fn is_turn_clip(&self, clip: &str) -> bool {
        self.turns.iter().any(|r| r.1.iter().flatten().any(|s| s.1 == clip))
    }
    fn town(&self, idle_state: Option<i64>) -> bool {
        idle_state.is_some() && idle_state == self.town_neutral
    }
    fn of_run(&self, s: &StepIn) -> bool {
        s.run_state.is_some() && s.run_state == self.run
    }
    /// The stop of a run that ends now (module rule; a run shorter than `min_run_s` fades).
    fn stop_now(&self, s: &StepIn) -> StopStep {
        if !self.on {
            return StopStep::Keep;
        }
        let row = self.of_run(s).then(|| self.rows.iter().find(|r| r.0 == s.run_clip)).flatten();
        let town = self.town(s.idle_state);
        match row.filter(|_| s.ran_s >= self.min_run_s).and_then(|r| if town { r.2.clone().or_else(|| r.1.clone()) } else { r.1.clone() }) {
            Some((label, clip)) => StopStep::Play(label, clip),
            None => StopStep::Fade,
        }
    }
    /// The start of a run that begins now ([`start_on`]).
    fn start_now(&self, s: &StepIn) -> Option<StopStep> {
        let row = (self.start_on && self.of_run(s)).then(|| self.starts.iter().find(|r| r.0 == s.run_clip)).flatten()?;
        let pick = if self.town(s.idle_state) { row.2.clone().or_else(|| row.1.clone()) } else { row.1.clone() };
        pick.map(|(label, clip)| StopStep::Play(label, clip))
    }
    /// All locomotion one-shots of a frame:
    /// - a run that ends: the stop ([`Self::step`]); during a start or a turn as well;
    /// - a new run during a stop: the start when the stop has played at least `skip_window_s`, else the stop ends
    ///   into the run (Interrupt; also with the start off);
    /// - a run that begins from standing: the start (off by default);
    /// - a heading change of at least `turn_deg` while running, `turn_cooldown_s` after the last turn: the
    ///   clockwise or counter-clockwise turn (off by default). Under the classic turn law the heading change is the
    ///   turn from the drawn (stepped) facing ([`turn_input`]), so the clip follows the facing the law draws.
    pub fn step_in(&self, s: &StepIn) -> StopStep {
        match s.action {
            Some((a, t)) if self.is_stop_clip(a) => {
                if !s.running {
                    return StopStep::Keep;
                }
                if t >= self.skip_window_s {
                    if let Some(p) = self.start_now(s) {
                        return p;
                    }
                }
                return if self.on { StopStep::Interrupt } else { StopStep::Keep };
            }
            Some((a, _)) if self.is_start_clip(a) || self.is_turn_clip(a) => return if s.running { StopStep::Keep } else { self.stop_now(s) },
            Some(_) => return StopStep::Keep,
            None => {}
        }
        if s.was_running && !s.running {
            return self.stop_now(s);
        }
        if !s.was_running && s.running {
            return self.start_now(s).unwrap_or(StopStep::Keep);
        }
        if s.was_running && s.running && self.turn_on && self.turn_deg > 0. && s.turn_deg.abs() >= self.turn_deg && s.since_turn_s >= self.turn_cooldown_s && self.of_run(s) {
            let town = self.town(s.idle_state);
            if let Some(row) = self.turns.iter().find(|r| r.0 == s.run_clip) {
                let (cw, ccw) = if town { (2, 3) } else { (0, 1) };
                let i = if s.turn_deg > 0. { cw } else { ccw };
                if let Some((label, clip)) = row.1[i].clone().or_else(|| row.1[i & 1].clone()) {
                    return StopStep::Play(label, clip);
                }
            }
        }
        StopStep::Keep
    }
    /// The decision of a frame: `was_running` / `running` = the moving flag before / now, `action` = the playing
    /// action clip, `run_clip` / `run_state` = the moving slot, `idle_state` = the standing slot's state.
    pub fn step(&self, was_running: bool, running: bool, action: Option<&str>, run_clip: &str, run_state: Option<i64>, idle_state: Option<i64>) -> StopStep {
        if !self.on {
            return StopStep::Keep;
        }
        self.step_in(&StepIn { was_running, running, action: action.map(|a| (a, 0.)), run_clip, run_state, idle_state, ran_s: f32::INFINITY, turn_deg: 0., since_turn_s: f32::INFINITY })
    }
}

/// The clips of `wanted` that the entity's animation bundle (`<skeleton dir>/animation/combined.animations`) holds,
/// for a strict loader (a missing required clip fails the whole set).
pub fn present_clips(source: &mut dyn d2r_assets::source::AssetSource, entity_path: &str, wanted: Vec<String>) -> Vec<String> {
    let skeleton = source.read(entity_path).ok().and_then(|e| d2r_assets::actor::read_actor_definition(e.bytes(), "lit").ok()).map(|d| d.skeleton);
    bundle_clips(source, skeleton.as_deref().unwrap_or_default(), wanted)
}

/// [`present_clips`] for a definition's skeleton path (`<dir>/skeleton/<file>`).
pub fn bundle_clips(source: &mut dyn d2r_assets::source::AssetSource, skeleton: &str, wanted: Vec<String>) -> Vec<String> {
    let names = (|| -> Option<Vec<String>> {
        let parent = d2r_assets::actor::skeleton_parent_dir(skeleton)?;
        let bundle = source.read(&format!("{parent}/animation/combined.animations")).ok()?;
        d2r_animation::decode::animation_names(&mut d2r_assets::gr2::Reader::new(bundle.bytes()).ok()?).ok()
    })()
    .unwrap_or_default();
    wanted.into_iter().filter(|c| names.contains(c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_map_to_their_plrmode_codes_and_slots() {
        let codes: Vec<_> = Locomotion::ALL.iter().map(|m| m.code()).collect();
        assert_eq!(codes, ["NU", "TN", "WL", "TW", "RN"]);
        assert!(!Locomotion::Neutral.moving() && !Locomotion::TownNeutral.moving());
        assert!(Locomotion::Walk.moving() && Locomotion::TownWalk.moving() && Locomotion::Run.moving());
    }

    #[test]
    fn family_clips_take_the_weapon_binding_or_fall_back_to_hth() {
        let row = |c: &str| std::collections::BTreeMap::from([("Code".to_string(), c.to_string())]);
        let plrmode = vec![row("DT"), row("NU"), row("WL"), row("RN"), row("GH"), row("TN"), row("TW"), row("A1"), row("A2"), row("BL"), row("SC"), row("TH"), row("KK"), row("S1"), row("S2"), row("S3"), row("S4"), row("DD")];
        let states = serde_json::json!({"states": [
            {"_name": "State_Death", "modeId": 0, "animationBindings": {"hth": ["hth_death"], "1hs": ["1hs_death"]}},
            {"_name": "State_Neutral", "modeId": 1, "animationBindings": {"hth": ["hth_neutral"], "1hs": ["1hs_neutral"]}},
            {"_name": "State_Walk", "modeId": 2, "animationBindings": {"hth": ["hth_walk"]}},
            {"_name": "State_Run", "modeId": 3, "animationBindings": {"hth": ["hth_run"], "1hs": ["1hs_run"]}},
            {"_name": "State_Skill", "modeId": 3, "skillIndex": 5, "animationBindings": {"hth": ["x"]}},
            {"_name": "State_Dead", "modeId": 17, "animationBindings": {"hth": ["hth_dead"]}},
        ]});
        let c = family_clips(&states, &plrmode, "1hs");
        let loco: Vec<_> = c.loco.iter().map(|r| (r.0, r.2.as_str())).collect();
        assert_eq!(loco, [(Locomotion::Neutral, "1hs_neutral"), (Locomotion::Walk, "hth_walk"), (Locomotion::Run, "1hs_run")]);
        assert_eq!(c.death.unwrap().1, "1hs_death");
        assert_eq!(c.dead.unwrap().1, "hth_dead");
        assert!(c.notes.iter().any(|n| n.contains("WL: no 1hs clip")) && c.notes.iter().any(|n| n.contains("TN withheld")));
    }

    fn plrmode_rows() -> Vec<std::collections::BTreeMap<String, String>> {
        let row = |c: &str| std::collections::BTreeMap::from([("Code".to_string(), c.to_string())]);
        ["DT", "NU", "WL", "RN", "GH", "TN", "TW"].iter().map(|c| row(c)).collect()
    }

    #[test]
    fn run_stop_states_resolve_by_name_for_both_spellings_and_without_a_town_stop() {
        let plrmode = plrmode_rows();
        // Amazon spelling (Stop_Run, Stop_Run_Town), generic labels from `name` (Barbarian PMODE_*: empty `_name`).
        let amazon = serde_json::json!({"states": [
            {"name": "PMODE_RUN", "_name": "", "modeId": 3, "skillIndex": -1, "animationBindings": {"hth": ["hth_run"], "1hs": ["1hs_run"], "1js": ["1js_run"]}},
            {"name": "PMODE_TOWNNEUTRAL", "_name": "", "modeId": 5, "skillIndex": -1, "animationBindings": {"hth": ["hth_townneutral"]}},
            {"name": "S37", "_name": "Stop_Run", "modeId": 100, "loopCount": 1, "skillIndex": -1, "animationBindings": {"hth": ["hth_stop_run"], "1hs": ["1hs_stop_run"]}},
            {"name": "S38", "_name": "Stop_Run_Town", "modeId": 100, "loopCount": 1, "skillIndex": -1, "animationBindings": {"hth": ["hth_stop_run_town"]}},
            {"name": "S36", "_name": "Start_Run", "modeId": 100, "loopCount": 1, "skillIndex": -1, "animationBindings": {"hth": ["hth_start_run"]}},
            {"name": "S90", "_name": "Run_Stop_Skill", "modeId": 100, "loopCount": 1, "skillIndex": 4, "animationBindings": {"hth": ["x"]}},
        ]});
        let s = stops(&amazon, &plrmode).unwrap();
        assert_eq!(s.run.label, "PMODE_RUN");
        assert_eq!(s.town_neutral.as_deref(), Some("PMODE_TOWNNEUTRAL"));
        assert_eq!(s.field.as_ref().unwrap().label, "Stop_Run");
        assert_eq!(s.town.as_ref().unwrap().label, "Stop_Run_Town");
        assert_eq!(s.family("1hs_run"), Some("1hs"));
        assert_eq!(s.clips_for(&["hth_run", "1hs_run", "1js_run", "hth_neutral"]), ["1hs_stop_run", "hth_stop_run", "hth_stop_run_town"]);
        // Druid: no town stop.
        let druid = serde_json::json!({"states": [
            {"_name": "Run", "modeId": 3, "animationBindings": {"hth": ["hth_run"]}},
            {"_name": "Run_Stop", "modeId": 100, "loopCount": 1, "animationBindings": {"hth": ["hth_stop_run"]}},
        ]});
        let s = stops(&druid, &plrmode).unwrap();
        assert!(s.town.is_none() && s.town_neutral.is_none());
        assert_eq!(s.clips_for(&["hth_run"]), ["hth_stop_run"]);
    }

    #[test]
    fn the_stop_step_plays_the_family_stop_fades_a_walk_and_yields_to_a_new_move() {
        use StopStep::*;
        let stop = |l: &str, c: &str| Some((l.to_string(), c.to_string()));
        let t = StopTable {
            on: true,
            run: Some(3),
            town_neutral: Some(5),
            rows: vec![("hth_run".into(), stop("Run_Stop", "hth_stop_run"), stop("Run_Stop_Town", "hth_stop_run_town")), ("1hs_run".into(), stop("Run_Stop", "1hs_stop_run"), None)],
            ..Default::default()
        };
        // Run -> Neutral (1) / TownNeutral (5).
        assert_eq!(t.step(true, false, None, "hth_run", Some(3), Some(1)), Play("Run_Stop".into(), "hth_stop_run".into()));
        assert_eq!(t.step(true, false, None, "hth_run", Some(3), Some(5)), Play("Run_Stop_Town".into(), "hth_stop_run_town".into()));
        // A family without a town stop plays its field stop in town (HYPOTHESIS).
        assert_eq!(t.step(true, false, None, "1hs_run", Some(3), Some(5)), Play("Run_Stop".into(), "1hs_stop_run".into()));
        // Walk (state 2) and a family without a stop clip fade.
        assert_eq!(t.step(true, false, None, "hth_walk", Some(2), Some(1)), Fade);
        assert_eq!(t.step(true, false, None, "1js_run", Some(3), Some(1)), Fade);
        // Still running, still standing, or a cast playing: nothing.
        assert_eq!(t.step(true, true, None, "hth_run", Some(3), Some(1)), Keep);
        assert_eq!(t.step(false, false, None, "hth_run", Some(3), Some(1)), Keep);
        assert_eq!(t.step(true, false, Some("hth_cast"), "hth_run", Some(3), Some(1)), Keep);
        // During the stop: standing keeps it, a move interrupts it, a cast moving is not a stop.
        assert_eq!(t.step(false, false, Some("hth_stop_run"), "hth_run", Some(3), Some(1)), Keep);
        assert_eq!(t.step(false, true, Some("hth_stop_run"), "hth_run", Some(3), Some(1)), Interrupt);
        assert_eq!(t.step(false, true, Some("hth_cast"), "hth_run", Some(3), Some(1)), Keep);
        // Off switch.
        let off = StopTable { on: false, ..t.clone() };
        assert_eq!(off.step(true, false, None, "hth_run", Some(3), Some(1)), Keep);
        assert!(t.is_stop("1hs_stop_run") && !t.is_stop("hth_run"));
    }

    #[test]
    fn the_traversal_component_names_the_states_and_drives_start_turn_and_the_minimum_run() {
        use StopStep::*;
        let entity = serde_json::json!({"entities": [{"components": [
            {"type": "SomethingElse", "runStartAnimation": "wrong"},
            {"type": "TraversalAnimationComponent", "runStartAnimation": "Run_Start", "runStopAnimation": "Run_Stop", "runStartTownAnimation": "Run_Start",
             "runStopTownAnimation": "Run_Stop_Town", "runTurn180CWAnimation": "Run_Turn_180_CW", "runTurn180CCWAnimation": "Run_Turn_180_CCW",
             "runTurn180CWTownAnimation": "Run_Turn_180_CW", "runTurn180CCWTownAnimation": "Run_Turn_180_CCW", "runStopRequiredTimeRunning": 0.1,
             "stopToStartRunSkipWindow": 0.25, "runTurn180AngleThresholdMouse": 90.0, "runTurn180CooldownTime": 0.2}]}]});
        let t = Traversal::of_entity(&entity).unwrap();
        assert_eq!((t.run_start.as_str(), t.run_stop_town.as_str(), t.turn_ccw.as_str()), ("Run_Start", "Run_Stop_Town", "Run_Turn_180_CCW"));
        assert_eq!((t.run_stop_required_time_running, t.stop_to_start_run_skip_window, t.turn180_threshold_mouse, t.turn180_cooldown), (0.1, 0.25, 90., 0.2));
        // The Druid's machine lacks the named town stop: the name rule's result stays.
        let druid = serde_json::json!({"states": [
            {"_name": "Run", "modeId": 3, "animationBindings": {"hth": ["hth_run"]}},
            {"_name": "Run_Stop", "modeId": 100, "loopCount": 1, "animationBindings": {"hth": ["hth_stop_run"]}},
            {"_name": "Run_Start", "modeId": 100, "loopCount": 1, "animationBindings": {"hth": ["hth_start_run"]}},
            {"_name": "Run_Turn_180_CW", "modeId": 100, "loopCount": 1, "animationBindings": {"hth": ["hth_180_turn_cw"]}},
            {"_name": "Run_Turn_180_CCW", "modeId": 100, "loopCount": 1, "animationBindings": {"hth": ["hth_180_turn_ccw"]}},
        ]});
        let s = stops(&druid, &plrmode_rows()).unwrap().with_traversal(&druid, Some(t.clone()));
        assert!(s.town.is_none());
        assert_eq!(s.field.as_ref().unwrap().label, "Run_Stop");
        assert_eq!(s.start.as_ref().unwrap().clips["hth"], "hth_start_run");
        assert_eq!(s.turns[1].as_ref().unwrap().clips["hth"], "hth_180_turn_ccw");
        // Without the switches only the stops are loaded.
        if !start_on() && !turn_on() {
            assert_eq!(s.clips_for(&["hth_run"]), ["hth_stop_run"]);
        }
        let shot = |l: &str, c: &str| Some((l.to_string(), c.to_string()));
        let table = StopTable {
            on: true,
            run: Some(3),
            town_neutral: Some(5),
            rows: vec![("hth_run".into(), shot("Run_Stop", "hth_stop_run"), None)],
            min_run_s: 0.1,
            start_on: true,
            starts: vec![("hth_run".into(), shot("Run_Start", "hth_start_run"), None)],
            skip_window_s: 0.25,
            turn_on: true,
            turns: vec![("hth_run".into(), [shot("Run_Turn_180_CW", "hth_180_turn_cw"), shot("Run_Turn_180_CCW", "hth_180_turn_ccw"), None, None])],
            turn_deg: 90.,
            turn_cooldown_s: 0.2,
        };
        let input = |was: bool, now: bool, action: Option<(&'static str, f32)>, ran: f32, turn: f32, since: f32| StepIn {
            was_running: was,
            running: now,
            action,
            run_clip: "hth_run",
            run_state: Some(3),
            idle_state: Some(1),
            ran_s: ran,
            turn_deg: turn,
            since_turn_s: since,
        };
        // A run of at least 0.1 s ends with the stop, a shorter one fades.
        assert_eq!(table.step_in(&input(true, false, None, 0.1, 0., 9.)), Play("Run_Stop".into(), "hth_stop_run".into()));
        assert_eq!(table.step_in(&input(true, false, None, 0.05, 0., 9.)), Fade);
        // A run from standing starts with Run_Start (town falls back to the field start).
        assert_eq!(table.step_in(&input(false, true, None, 0., 0., 9.)), Play("Run_Start".into(), "hth_start_run".into()));
        assert_eq!(table.step_in(&StepIn { idle_state: Some(5), ..input(false, true, None, 0., 0., 9.) }), Play("Run_Start".into(), "hth_start_run".into()));
        // A new run during the stop: within the skip window the stop ends into the run, later the start plays.
        assert_eq!(table.step_in(&input(false, true, Some(("hth_stop_run", 0.1)), 0., 0., 9.)), Interrupt);
        assert_eq!(table.step_in(&input(false, true, Some(("hth_stop_run", 0.3)), 0., 0., 9.)), Play("Run_Start".into(), "hth_start_run".into()));
        // The run ends during the start: the stop rule (a short run fades).
        assert_eq!(table.step_in(&input(true, false, Some(("hth_start_run", 0.05)), 0.05, 0., 9.)), Fade);
        assert_eq!(table.step_in(&input(true, true, Some(("hth_start_run", 0.05)), 0.05, 0., 9.)), Keep);
        // A heading change of 90 degrees or more while running turns (positive = clockwise), after the cooldown.
        assert_eq!(table.step_in(&input(true, true, None, 1., 170., 9.)), Play("Run_Turn_180_CW".into(), "hth_180_turn_cw".into()));
        assert_eq!(table.step_in(&input(true, true, None, 1., -95., 9.)), Play("Run_Turn_180_CCW".into(), "hth_180_turn_ccw".into()));
        assert_eq!(table.step_in(&input(true, true, None, 1., 89., 9.)), Keep);
        assert_eq!(table.step_in(&input(true, true, None, 1., 170., 0.1)), Keep, "cooldown");
        // The turn law (heading64): the clip follows the drawn (stepped) facing, not the travel headings.
        // Drawn at 10 and turning to 16, a new heading 30 is 20 steps from the drawn facing (112.5 degrees, a turn)
        // but only 14 from the last travel heading (78.75 degrees, none).
        let mut law = crate::heading64::Turn::at(10);
        law.target(16);
        assert_eq!(turn_input(&law, 30), 112.5);
        assert_eq!(table.step_in(&input(true, true, None, 1., turn_input(&law, 30), 9.)), Play("Run_Turn_180_CW".into(), "hth_180_turn_cw".into()));
        assert_eq!(table.step_in(&input(true, true, None, 1., 14. * crate::heading64::STEP_DEG, 9.)), Keep);
        // A reversal is the law's negative step (-8): counter-clockwise; 31 steps turn clockwise.
        let law = crate::heading64::Turn::at(56);
        assert_eq!(turn_input(&law, 24), -180.);
        assert_eq!(table.step_in(&input(true, true, None, 1., turn_input(&law, 24), 9.)), Play("Run_Turn_180_CCW".into(), "hth_180_turn_ccw".into()));
        assert_eq!(table.step_in(&input(true, true, None, 1., turn_input(&law, 23), 9.)), Play("Run_Turn_180_CW".into(), "hth_180_turn_cw".into()));
        // The current target again is no new turn.
        assert_eq!(turn_input(&law, 56), 0.);
        // A clip that turns the body holds the law; one that does not, does not.
        let rot = Table { turn_rot: vec![("hth_180_turn_cw".into(), 172.), ("hth_180_turn_ccw".into(), -12.)], ..Default::default() };
        assert!(rot.clip_turns("hth_180_turn_cw") && !rot.clip_turns("hth_180_turn_ccw") && !rot.clip_turns("hth_run"));
        // In town the field turn stands in for a missing town turn.
        assert_eq!(table.step_in(&StepIn { idle_state: Some(5), ..input(true, true, None, 1., 170., 9.) }), Play("Run_Turn_180_CW".into(), "hth_180_turn_cw".into()));
        // The switches off: no start, no turn; the stop and its minimum run stay.
        let off = StopTable { start_on: false, turn_on: false, ..table.clone() };
        assert_eq!(off.step_in(&input(false, true, None, 0., 0., 9.)), Keep);
        assert_eq!(off.step_in(&input(true, true, None, 1., 170., 9.)), Keep);
        assert_eq!(off.step_in(&input(false, true, Some(("hth_stop_run", 0.3)), 0., 0., 9.)), Interrupt);
        assert!(table.is_stop("hth_start_run") && table.is_stop("hth_180_turn_ccw") && !table.is_stop("hth_run"));
    }




    #[test]
    fn a_bad_rate_plays_the_clip_timing() {
        let m = |rate| HeroMotion { mode: Locomotion::Run, rate }.clock_rate();
        assert_eq!(m(1.25), 1.25);
        assert_eq!(m(0.), 1.);
        assert_eq!(m(f32::NAN), 1.);
        assert_eq!(m(-1.), 1.);
    }



}

/// Clip of the generic state of plrmode code `mode` (row index = `modeId`, `skillIndex` < 0, step 0, one HTH clip).
pub fn mode_clip(states: &serde_json::Value, plrmode: &[std::collections::BTreeMap<String, String>], mode: &str) -> std::result::Result<(String, String), String> {
    let id = plrmode.iter().position(|r| r.get("Code").map(|c| c.trim()) == Some(mode)).ok_or(format!("plrmode.txt has no code '{mode}'"))?;
    let list = states["states"].as_array().ok_or("state machine has no states")?;
    let g: Vec<&serde_json::Value> = list.iter().filter(|s| s["modeId"].as_u64() == Some(id as u64) && s["skillIndex"].as_i64().is_none_or(|i| i < 0) && s["stepIndex"].as_u64().is_none_or(|k| k == 0)).collect();
    let [s] = g.as_slice() else { return Err(format!("{} generic states of mode {mode} (modeId {id})", g.len())) };
    let clip = s["animationBindings"]["hth"].as_array().filter(|c| c.len() == 1).and_then(|c| c[0].as_str()).ok_or(format!("generic state of mode {mode} has no single HTH clip"))?;
    let label = s["_name"].as_str().filter(|name| !name.is_empty()).or_else(|| s["name"].as_str()).unwrap_or_default();
    Ok((label.to_string(), clip.to_string()))
}
