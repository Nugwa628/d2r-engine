//! diablo: the two playable avatars (installed Sorceress and installed Diablo), their
//! skill lists and casts.
//!
//! Both actor sets load once and are shared for the session; the switch chooses which one
//! the play state drives and draws (`active_actor` / `active_actor_mut`). Input (key V,
//! right mouse, skill selection) belongs to skills; this module owns actor draw,
//! animation and cast.
//!
//! Original: both entities, state machines and clips; the skill lists (`monstats.txt`
//! row `diablo` Skill1..7 / Sk*mode; `skills.txt` rows with charclass `sor`); skill names,
//! passive flags and icon frames (`skills.txt` -> `skilldesc.txt` IconCel); walk/run
//! velocities (`charstats.txt` WalkVelocity / RunVelocity, `monstats.txt` Velocity / Run).
//! Cast clip rule: the skill's own HD state (skillIndex, step 0) with a HTH binding, else
//! the generic state of the skill's mode (SC -> Cast, S1..S4 -> Skill1..4).
//!
//! AUTHORED (host policy) / UNRESOLVED (all in `receipt`): speed = velocity x 3.125 HD/s
//! (the host's 28.125 HD/s run at Sorceress RunVelocity 9); the cast clip plays once with
//! no blend and holds movement; Sorceress sequences play step 0 only (Diablo DiabLight 193 /
//! DiabRun 198 play their original steps, [`skill_sequence`]); the Diablo menu icons are the
//! acceptance spec's assignments (resolved through the named skill's skilldesc IconCel);
//! Stock Flame Circle uses the movement-modulated classic S1 event.

pub mod diablo_timing;
#[cfg(all(test, feature = "map-particles"))]
mod cast_release;

use crate::map_actor::{ActionStep, DIABLO_ENTITY, PlayerActor, SORCERESS_ENTITY, StepLength};
use crate::{Error, Result, need};
use d2r_assets::source::AssetSource;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use crate::equip::{ACTION_MODES, RowIdentity, sequence_action_mode};

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map avatar: {}", s.to_string()))
}

/// Host speed of one original velocity unit (HD units / s): 28.125 HD/s at Sorceress
/// RunVelocity 9. AUTHORED host policy (the host run speed is the reference).
pub const HD_PER_S_PER_VELOCITY: f32 = 28.125 / 9.;
/// Unmodulated S1 event time retained for the explicit legacy comparison.
pub const FLAME_CIRCLE_RELEASE_S: f32 = 8. / 25.;
pub const FLAME_CIRCLE_HAND: &str = "hand_main_00_R_JNT";

fn flame_circle_release(
    source: &mut dyn AssetSource,
    actor: &PlayerActor,
    entry: &SkillEntry,
) -> std::result::Result<f32, String> {
    match std::env::var("D2R_DIABFIRE_RELEASE").as_deref() {
        Ok("legacy" | "0") => Ok(FLAME_CIRCLE_RELEASE_S),
        Ok("bend") => entry.clip.as_ref().and_then(|(_, clip)| {
            actor.bone_lowest_time(clip, FLAME_CIRCLE_HAND, 1. / 120.)
        }).ok_or_else(|| "DiabFire comparison hand pose unavailable".into()),
        _ => {
            let data = source.read(diablo_timing::ANIMDATA).map_err(|e| e.to_string())?;
            Ok(diablo_timing::stock_fire_nova_client_tick(data.bytes(), &entry.mode)? as f32 / GAME_FRAMES_PER_S)
        }
    }
}
pub const SKILLS_TXT: &str = "data/global/excel/skills.txt";
pub const SKILLDESC_TXT: &str = "data/global/excel/skilldesc.txt";
pub const MONSTATS_TXT: &str = "data/global/excel/monstats.txt";
pub const CHARSTATS_TXT: &str = "data/global/excel/charstats.txt";
/// The Diablo HD animation timelines (one entry per clip; `StartCustomAnimation` events).
pub const DIABLO_TIMELINES: &str = "data/hd/character/enemy/diablo/animation/combined.timelines";
/// The Sorceress clip timelines (StartUnitSkillStep events of the SQ step cuts).
pub const SORCERESS_TIMELINES: &str = "data/hd/character/player/sorceress/animation/combined.timelines";
/// Classic game frames per second (the DiabLight channel length is counted in them).
pub const GAME_FRAMES_PER_S: f32 = 25.;

/// diabskills: DiabRun 198 (Diablo's charge), played by the host walk (no effect program).
pub const DIAB_RUN: u32 = 198;
pub const DIAB_RUN_OFF: &str = "D2R_DIABRUN";
/// diabskills: the classic DiabRun chain the charge ports (D2MOO 2eef3a65, MIT).
pub const DIAB_RUN_SOURCE: &str = "SOURCE D2MOO 2eef3a65 SkillMonst.cpp SKILLS_SrvSt54_DiabRun (path target = the target) / SKILLS_SrvDo103_DiabRun (at sequence frame Param3 the path velocity = calc1 << 8, min 256, x velocitypercent, PATHTYPE_ASTAR; frame Param4 loops to Param6) and MonsterMode.cpp MONSTERMODE_UpdateSequence (each frame the path moves; its end sets skill flag 2, SrvDo103 then jumps to frame Param2 = the run stop)";

/// diabskills: a DiabRun charge in play. The sequence's looping `run` step is a held step
/// ([`StepLength::Held`]) held while the charge has not arrived; the host walk moves the player to
/// the cast point at the skill velocity from the start of that step and reports the walk end, which
/// releases the step (classic: path end -> skill flag 2 -> the run stop frames, `runattack1`).
#[derive(Clone, Debug, PartialEq)]
pub struct Charge {
    /// Cast point (XZ).
    pub to: [f32; 2],
    /// HD units / s: calc1 velocity x [`HD_PER_S_PER_VELOCITY`].
    pub speed: f32,
    /// The host walk was given the cast point (first charge frame).
    pub planned: bool,
    /// The host walk ended (target reached or blocked): the run step is released.
    pub arrived: bool,
    /// The target unit (monster registry id) taken at the cast (SrvSt54 Param1/Param2);
    /// None = a charge to the cast point (HOST POLICY), which strikes nothing.
    pub target: Option<u64>,
    /// The run stop's action frame was handled (classic `nActionFrame = 0` after the hit test).
    pub struck: bool,
}

/// diabskills: open differences of the DiabRun charge (printed with every charge).
pub const DIAB_RUN_POLICIES: &[&str] = &[
    "target = the live monster unit whose collision disc holds the cast point, path goal = its position at the cast (SOURCE SrvSt54: target unit, PATH_SetTargetUnit 0 + its x/y); target pick under the point HOST POLICY; with no unit there the charge runs to the cast point and strikes nothing (HOST POLICY: a classic SrvSt54 without a target unit starts nothing)",
    "path = the host player walk (path player path / straight step), not the monster PATHTYPE_ASTAR (HOST POLICY; asked from path)",
    "speed = velocity x 3.125 HD/s: equal to the classic chain (SOURCE: SrvDo103 path velocity calc1 << 8; PathMisc magnitude (base x velocity) >> 6 per 65536 = subtiles per 25 Hz frame; 2 HD per subtile, the shared cast rule), velocity 20 = 1.25 subtiles / frame = 62.5 HD/s; the unit base velocity 1024 is a HYPOTHESIS (the PATH caller is not in the pinned D2MOO subset; 1024 is the default when <= 0); STAT_VELOCITYPERCENT 0 (HOST POLICY)",
    "move start = the runstart -> run step cut for classic sequence frame Param3 5 (HYPOTHESIS)",
    "the run step loops until the walk ends, then runattack1 (classic flag 2 -> frame Param2 14; SOURCE); step cuts runstart -> run and run -> runattack1 are crossfade 0.0 = cuts, runattack1 -> neutral 0.05 s (SOURCE diablo_state_machine.json transitions 21->22, 22->23, 23->1)",
    "strike = SrvDo103 nActionFrame 1 (monseq seq_diablorun event 1 at frame 18) within the run stop frames Param2 14 + Param1 8, mapped proportionally onto the runattack1 step (HYPOTHESIS: classic frames spread over the HD clip; at 25 Hz it would be 0.16 s after the stop); the target unit in melee range (SOURCE UNITS_IsInMeleeRange range bonus 0, D2Common_10399 distance on sub-tiles, Diablo monstats2 SizeX / MeleeRng) takes one monster hit (damage 'DiabRun': its table / AUTHORED damage route, get-hit or death); the to-hit roll (SKILLS_SetDamageResultFlagsFromSkill) and the collision line test are not modelled (every in-range strike hits: HOST POLICY)",
    "movement input is ignored during the charge (a monster sequence; HOST POLICY)",
    "D2R_DIABRUN=0 turns the skill off; D2R_DIABRUN_STRIKE=0 turns the strike off",
];

/// The strike off switch (the charge still plays).
pub const DIAB_RUN_STRIKE_OFF: &str = "D2R_DIABRUN_STRIKE";
pub fn diab_run_strike_on() -> bool {
    !std::env::var(DIAB_RUN_STRIKE_OFF).is_ok_and(|v| v == "0")
}
pub const MONSEQ_TXT: &str = "data/global/excel/monseq.txt";
pub const MONSTATS2_TXT: &str = "data/global/excel/monstats2.txt";
/// HD units per classic sub-tile (monster's unit).
pub const HD_PER_SUBTILE: f32 = 2.0;

/// The DiabRun strike from the tables (SOURCE SrvDo103 + monseq + monstats2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiabRunStrike {
    /// Param2: the run stop's first sequence frame (flag 2 jumps there).
    pub stop_frame: i32,
    /// Param1: the run stop's frame count.
    pub stop_frames: i32,
    /// The monseq frame with event 1 (the attack / nActionFrame 1) inside the run stop.
    pub event_frame: i32,
    /// Diablo monstats2 MeleeRng and SizeX.
    pub melee_rng: u32,
    pub size: u32,
}
impl DiabRunStrike {
    /// Fraction of the runattack1 step at which the strike falls (HYPOTHESIS: proportional frame mapping).
    pub fn fraction(&self) -> f32 {
        ((self.event_frame - self.stop_frame) as f32 / self.stop_frames.max(1) as f32).clamp(0., 1.)
    }
}

/// The strike of a DiabRun skills.txt row: Param1 / Param2, the event-1 frame of its monseq
/// sequence `seq` inside [Param2, Param2 + Param1), and the monstats2 row's MeleeRng / SizeX.
pub fn diablo_run_strike(skill: &BTreeMap<String, String>, monseq: &[BTreeMap<String, String>], seq: &str, monstats2: &BTreeMap<String, String>) -> std::result::Result<DiabRunStrike, String> {
    let int = |r: &BTreeMap<String, String>, k: &str| r.get(k).and_then(|v| v.trim().parse::<i32>().ok()).ok_or(format!("{k} not a number"));
    let (stop_frames, stop_frame) = (int(skill, "Param1")?, int(skill, "Param2")?);
    let events: Vec<i32> = monseq.iter().filter(|r| r.get("sequence").map(String::as_str) == Some(seq) && r.get("event").is_some_and(|e| e.trim() == "1")).filter_map(|r| int(r, "frame").ok()).collect();
    let event_frame = events.iter().copied().find(|f| (stop_frame..stop_frame + stop_frames).contains(f)).ok_or(format!("monseq {seq}: no event 1 in frames {stop_frame}..{} (events 1 at {events:?})", stop_frame + stop_frames))?;
    let melee_rng = int(monstats2, "MeleeRng")?;
    let size = int(monstats2, "SizeX")?;
    Ok(DiabRunStrike { stop_frame, stop_frames, event_frame, melee_rng: melee_rng.max(0) as u32, size: size.max(0) as u32 })
}

/// The target unit of a cast at `point`: the live unit whose collision disc holds it (nearest
/// centre first; HOST POLICY, as DiabPrison's pick). `units` = (id, position, disc radius HD).
pub fn diab_run_target(point: [f32; 3], units: &[(u64, [f32; 3], f32)]) -> Option<(u64, [f32; 3])> {
    let d2 = |p: [f32; 3]| (p[0] - point[0]).powi(2) + (p[2] - point[2]).powi(2);
    units.iter().filter(|(_, p, r)| d2(*p) <= r * r).min_by(|a, b| d2(a.1).total_cmp(&d2(b.1))).map(|(id, p, _)| (*id, *p))
}

/// Classic sub-tile of a ground position (HD).
pub fn subtile_of(p: [f32; 3]) -> [i32; 2] {
    [(p[0] / HD_PER_SUBTILE).floor() as i32, (p[2] / HD_PER_SUBTILE).floor() as i32]
}

/// diabskills: DiabRun is ON unless `D2R_DIABRUN=0`.
pub fn diab_run_on() -> bool {
    !std::env::var(DIAB_RUN_OFF).is_ok_and(|v| v == "0")
}

/// diabskills: DiabRun velocity (classic units) of a skills.txt row: srvdofunc 103 and calc1 a
/// number (the classic skill-formula evaluator is not ported: any other calc1 is UNRESOLVED). Classic
/// `calc1 << 8` with at least 256 = max(calc1, 1); STAT_VELOCITYPERCENT 0 (HOST POLICY: no stats).
pub fn diablo_run_velocity(row: &BTreeMap<String, String>) -> std::result::Result<f32, String> {
    let f = |k: &str| row.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
    if f("srvdofunc") != "103" {
        return Err(format!("DiabRun srvdofunc {:?} (only 103 ported)", f("srvdofunc")));
    }
    let c = f("calc1");
    c.parse::<i32>().map(|v| v.max(1) as f32).map_err(|_| format!("DiabRun calc1 {c:?} is not a number (classic skill formula evaluator not ported, UNRESOLVED)"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AvatarId {
    Sorceress,
    Diablo,
}
impl AvatarId {
    pub const ALL: [AvatarId; 2] = [AvatarId::Sorceress, AvatarId::Diablo];
    pub fn name(self) -> &'static str {
        match self {
            Self::Sorceress => "Sorceress",
            Self::Diablo => "Diablo",
        }
    }
    pub fn from_name(n: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name().eq_ignore_ascii_case(n))
    }
    pub fn other(self) -> Self {
        match self {
            Self::Sorceress => Self::Diablo,
            Self::Diablo => Self::Sorceress,
        }
    }
}

/// State of a skill's cast in play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastState {
    /// Original effect drawn and verified.
    Drawn,
    /// Original effect drawn with named gaps (see `SkillEntry::note`).
    Partial,
    /// No cast: `cast` withholds it (the clip may still play).
    NotStarted,
}
impl CastState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Drawn => "drawn",
            Self::Partial => "partial",
            Self::NotStarted => "not started",
        }
    }
}

/// An original menu icon: frame `frame` of the HD sprite `sprite`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillIcon {
    pub sprite: String,
    pub frame: u32,
    /// skills.txt id the frame came from (differs from the skill for Diablo's assigned logos).
    pub from_skill: u32,
}

#[derive(Clone, Debug)]
pub struct SkillEntry {
    /// skills.txt *Id.
    pub id: u32,
    /// skills.txt `skill`.
    pub name: String,
    /// skills.txt `charclass` ("" for monster skills).
    pub class: String,
    pub icon: Option<SkillIcon>,
    pub passive: bool,
    /// Original mode (Sorceress skills.txt `anim`, Diablo monstats Sk*mode).
    pub mode: String,
    /// Resolved cast clip and its state, if any.
    pub clip: Option<(String, String)>,
    /// The state naming the cast's crossfades ([`skill_fade_state`]).
    pub fade_state: Option<String>,
    /// The original step sequence the cast plays instead of `clip` alone, if any
    /// ([`skill_sequence`]; the actor defines it under the name `seq/<skill>`).
    pub sequence: Option<Vec<ActionStep>>,
    pub cast: CastState,
    /// Why the clip / icon / cast is unresolved or partial.
    pub note: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CastOutcome {
    /// The cast started: `clip` plays, the effect (if any) is queued in `take_casts`.
    Started { clip: Option<String> },
    /// The skill does not cast; `clip` is the animation played anyway, if resolved.
    Withheld { reason: String, clip: Option<String> },
}

/// A cast the host turns into its effect (e.g. DiabFire 195 -> `DiabloFx::flame_circle_live`).
#[derive(Clone, Debug, PartialEq)]
pub struct PendingCast {
    pub avatar: AvatarId,
    pub skill: u32,
    pub origin: [f32; 3],
    pub target: [f32; 3],
    /// DiabFire's delay or a connected cast's classic action time. Zero keeps the HD marker.
    pub release_delay_s: f32,
}

struct Avatar {
    actor: PlayerActor,
    /// World height (HD) of the skeleton bone named `chest`, mean over the idle clip; None when the
    /// skeleton has no such bone (Diablo: UNRESOLVED, the host keeps its default).
    chest_height: Option<f32>,
    skills: Vec<SkillEntry>,
    walk_velocity: f32,
    run_velocity: f32,
}

pub struct Avatars {
    avatars: BTreeMap<AvatarId, Avatar>,
    active: AvatarId,
    pending: Vec<(PendingCast, Option<u64>)>,
    flame_circle_release_s: Option<f32>,
    log: Vec<String>,
    /// Every skills.txt row, for casts of skills outside the avatar's list.
    rows: BTreeMap<u32, SkillRow>,
    /// cast: missing item of a withheld skill (printed instead of "cast not implemented").
    withheld: BTreeMap<(AvatarId, u32), String>,
    /// diabskills: DiabRun velocity (classic units) of the installed row; None = not castable.
    diablo_run_velocity: Option<f32>,
    /// diabskills: the DiabRun charge in play.
    charge: Option<Charge>,
    /// The DiabRun strike from the tables; None = no strike (reason in the skill note).
    diablo_run_strike: Option<DiabRunStrike>,
    /// The classic SC cycle of the action now playing, when a cast supplies one.
    recast: Option<Recast>,
}

/// A cast with a classic SC cycle can start again once that cycle has ended, even during its HD recovery.
#[derive(Clone, Debug)]
struct Recast {
    avatar: AvatarId,
    skill: u32,
    clip: String,
    cycle_s: f32,
    source: String,
}

/// Rows of an installed tab-separated excel table, keyed by header.
pub fn excel_rows(source: &mut dyn AssetSource, path: &str) -> Result<Vec<BTreeMap<String, String>>> {
    let bytes = source.read(path)?;
    let text = String::from_utf8_lossy(bytes.bytes()).into_owned();
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().ok_or_else(|| bad(format!("{path}: empty")))?.split('\t').collect();
    Ok(lines
        .filter(|l| !l.trim().is_empty())
        .map(|l| head.iter().zip(l.split('\t').chain(std::iter::repeat(""))).map(|(h, v)| (h.to_string(), v.to_string())).collect())
        .collect())
}

fn row<'a>(rows: &'a [BTreeMap<String, String>], key: &str, value: &str) -> Option<&'a BTreeMap<String, String>> {
    rows.iter().find(|r| r.get(key).map(String::as_str) == Some(value))
}

fn number(r: &BTreeMap<String, String>, key: &str) -> Result<f32> {
    r.get(key).and_then(|v| v.trim().parse().ok()).ok_or_else(|| bad(format!("number column {key}")))
}

/// HD skill-icon sprite of a skills.txt charclass. The druid, sorceress and warlock paths
/// are the acceptance spec's; any other class is unresolved.
fn class_sprite(class: &str) -> Option<&'static str> {
    match class {
        "sor" => Some("data/hd/global/ui/spells/sorceress/soskillicon.sprite"),
        "dru" => Some("data/hd/global/ui/spells/druid/drskillicon.sprite"),
        "war" => Some("data/hd/global/ui/spells/warlock/waskillicon.sprite"),
        _ => None,
    }
}

fn icon_of(skills: &[BTreeMap<String, String>], desc: &[BTreeMap<String, String>], id: u32) -> std::result::Result<SkillIcon, String> {
    let s = row(skills, "*Id", &id.to_string()).ok_or(format!("skills.txt has no row {id}"))?;
    let class = s.get("charclass").cloned().unwrap_or_default();
    let d = row(desc, "skilldesc", s.get("skilldesc").map(String::as_str).unwrap_or("")).filter(|_| !s["skilldesc"].is_empty()).ok_or(format!("skill {id} has no skilldesc row"))?;
    let frame = d.get("IconCel").and_then(|v| v.trim().parse().ok()).ok_or(format!("skill {id}: skilldesc IconCel"))?;
    let sprite = class_sprite(&class).ok_or(format!("skill {id}: icon sprite of class '{class}' unresolved"))?;
    Ok(SkillIcon { sprite: sprite.into(), frame, from_skill: id })
}

/// The skill's cast clip: its own HD state (skillIndex == id, lowest stepIndex) with a HTH
/// binding, else the generic state of `mode`. Returns (state, clip).
pub fn skill_clip(states: &Value, id: u32, mode: &str) -> std::result::Result<(String, String), String> {
    skill_clip_of(states, id, RowIdentity::of(id), mode)
}

fn skill_clip_of(states: &Value, id: u32, row: RowIdentity, mode: &str) -> std::result::Result<(String, String), String> {
    let list = states["states"].as_array().ok_or("state machine has no states")?;
    let hth = |s: &Value| s["animationBindings"]["hth"].as_array().and_then(|c| c.first()).and_then(|c| c.as_str()).filter(|c| !c.is_empty()).map(String::from);
    let step = |s: &Value| s["stepIndex"].as_u64().unwrap_or(0);
    let own: Vec<&Value> = list
        .iter()
        .filter(|s| s["skillIndex"].as_i64() == Some(i64::from(id)) && row.owns(s, plr_mode_id(mode)))
        .collect();
    if let Some(first) = own.iter().map(|s| step(s)).min() {
        let mut lowest = own.iter().filter(|s| step(s) == first);
        if let (Some(s), None) = (lowest.next(), lowest.next())
            && let Some(c) = hth(s)
        {
            return Ok((s["_name"].as_str().unwrap_or_default().into(), c));
        }
    }
    let generic = match mode {
        "A1" => "Attack1",
        "A2" => "Attack2",
        "SC" => "Cast",
        "TH" => "Throw",
        "KK" => "Kick",
        "S1" => "Skill1",
        "S2" => "Skill2",
        "S3" => "Skill3",
        "S4" => "Skill4",
        _ => return Err(format!("no HD state for skill {id} and mode '{mode}' has no generic state")),
    };
    let g: Vec<&Value> = list.iter().filter(|s| s["_name"] == generic && s["skillIndex"].as_i64().is_none_or(|i| i < 0)).collect();
    match g.as_slice() {
        [s] => hth(s).map(|c| (s["name"].as_str().unwrap_or_default().into(), c)).ok_or(format!("state {generic} has no HTH clip")),
        _ => Err(format!("{} generic states '{generic}'", g.len())),
    }
}

/// The state-machine `modeId` (plrmode.txt row) of a player mode a skill can name.
fn plr_mode_id(mode: &str) -> Option<u64> {
    Some(match mode {
        "A1" => 7,
        "A2" => 8,
        "SC" => 10,
        "TH" => 11,
        "KK" => 12,
        "S1" => 13,
        "S2" => 14,
        "S3" => 15,
        "S4" => 16,
        "SQ" => 18,
        _ => return None,
    })
}

/// The presentation columns of one skills.txt row (any class).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillRow {
    pub mode: String,
    pub seqtrans: String,
    pub passive: bool,
    pub use_attack_rate: bool,
}

impl SkillRow {
    pub fn from_row(r: &BTreeMap<String, String>) -> Self {
        let get = |k: &str| r.get(k).map_or("", |v| v.trim());
        Self { mode: get("anim").into(), seqtrans: get("seqtrans").into(), passive: get("passive") == "1", use_attack_rate: get("UseAttackRate") == "1" }
    }

    /// The plrmode a cast presents (a sequence: its `seqtrans`, else A1 / SC by the attack rate); None = no cast mode.
    pub fn action_mode(&self) -> Option<&str> {
        let mode = match self.mode.as_str() {
            _ if self.passive => return None,
            "SQ" => sequence_action_mode(&self.seqtrans, self.use_attack_rate),
            m => m,
        };
        ACTION_MODES.contains(&mode).then_some(mode)
    }
}

/// The generic Sorceress states that present plrmode `mode`, in preference order.
pub fn mode_states(mode: &str) -> &'static [&'static str] {
    match mode {
        "A1" => &["State_Attack1", "State_Cast"],
        "A2" => &["State_Attack2", "State_Attack1", "State_Cast"],
        "TH" => &["State_Throw", "State_Attack1", "State_Cast"],
        "KK" => &["State_Kick", "State_Attack1", "State_Cast"],
        "S1" => &["State_Skill1", "State_Attack1", "State_Cast"],
        "S2" => &["State_Skill2", "State_Attack1", "State_Cast"],
        "S3" => &["State_Skill3", "State_Attack1", "State_Cast"],
        "S4" => &["State_Skill4", "State_Attack1", "State_Cast"],
        "SC" => &["State_Cast"],
        _ => &[],
    }
}

/// The (state, clip) of `mode`: the first state of [`mode_states`] with a `loaded` clip, else the clip of an SC skill of `skills`.
pub fn generic_mode_clip(skills: &[SkillEntry], mode: &str, loaded: impl Fn(&str) -> Option<String>) -> Option<(String, String)> {
    mode_states(mode)
        .iter()
        .find_map(|state| loaded(state).map(|clip| (state.to_string(), clip)))
        .or_else(|| skills.iter().find(|s| !s.passive && s.mode == "SC").and_then(|s| s.clip.clone()))
}

/// The original step sequence of a skill cast whose first clip is `step0`, from the
/// state machine, the clip timelines and the skills.txt row. Returns (steps, notes), or None
/// when the skill has no later step.
/// - Own steps: the states with `skillIndex == id`, ordered by `stepIndex` (two or more), each
///   with one HTH clip. A state with `loopCount` n > 0 plays n times. A looping state
///   (`loopCount` 0) lasts until the game changes the step; the host plays one loop (AUTHORED).
/// - Custom loop: the step-0 clip's timeline has one `StartCustomAnimation` event naming a
///   state. Step 0 lasts until that event time; the named state's clip follows. A looping
///   custom state lasts until the game ends the mode. For the classic Inferno channel
///   (srvdofunc 152, calc2 = par1) that is Param1 game frames from the cast start
///   (HYPOTHESIS: classic SrvSt53/SrvDo152; the D2R end of mode is unverified).
pub fn skill_sequence(states: &Value, timelines: &Value, skill: &BTreeMap<String, String>, id: u32, step0: &str) -> std::result::Result<Option<(Vec<ActionStep>, Vec<String>)>, String> {
    let list = states["states"].as_array().ok_or("state machine has no states")?;
    let name = |s: &Value| s["_name"].as_str().unwrap_or_default().to_string();
    let hth = |s: &Value| s["animationBindings"]["hth"].as_array().filter(|c| c.len() == 1).and_then(|c| c[0].as_str()).map(String::from).ok_or(format!("state {} has no single HTH clip", name(s)));
    let mut notes = Vec::new();
    let (row, mode_id) = (RowIdentity::of(id), skill.get("anim").and_then(|m| plr_mode_id(m.trim())));
    let mut own: Vec<&Value> = list.iter().filter(|s| s["skillIndex"].as_i64() == Some(id as i64) && row.owns(s, mode_id)).collect();
    own.sort_by_key(|s| s["stepIndex"].as_u64().unwrap_or(u64::MAX));
    if own.len() >= 2 {
        let mut steps = Vec::new();
        for (k, s) in own.iter().enumerate() {
            if s["stepIndex"].as_u64() != Some(k as u64) {
                return Err(format!("skill {id}: step indices are not 0..{}", own.len()));
            }
            let clip = hth(s)?;
            let cut = (k + 1 < own.len()).then(|| unit_skill_step_at(timelines, &clip, id, k as u64 + 1)).flatten();
            let length = match (s["loopCount"].as_u64(), cut) {
                // The clip's StartUnitSkillStep {id, k + 1} event starts the next step (SOURCE).
                (Some(_), Some(at)) => {
                    notes.push(format!("step {k} {} {clip} until its StartUnitSkillStep {{{id}, {}}} at {at} s (combined.timelines)", name(s), k + 1));
                    StepLength::Seconds(at)
                }
                (Some(0), None) if skill.get("repeat").map(|v| v.trim()) == Some("1") => {
                    notes.push(format!("step {k} {} {clip} loops while the cast button is held (loopCount 0, skills.txt repeat 1); release leaves the step at once (HYPOTHESIS: the HD exit transition is UNRESOLVED, no end state)", name(s)));
                    StepLength::Held
                }
                // diabskills: the DiabRun charge holds the looping run step until its walk ends.
                (Some(0), None) if skill.get("srvdofunc").map(|v| v.trim()) == Some("103") && diab_run_on() => {
                    notes.push(format!("step {k} {} {clip} loops until the charge reaches the cast point (classic SrvDo103 loops frames Param6..Param4 until the path ends, MONSTERMODE_UpdateSequence; SOURCE); the host walk ends it (diabskills)", name(s)));
                    StepLength::Held
                }
                (Some(0), None) => {
                    notes.push(format!("step {k} {} loops until the game changes the step (classic: until the path ends); host plays one loop AUTHORED, length UNRESOLVED", name(s)));
                    StepLength::Plays(1)
                }
                (Some(n), None) => StepLength::Plays(n as u32),
                (None, _) => return Err(format!("state {} has no loopCount", name(s))),
            };
            steps.push(ActionStep { clip, length, state: Some(name(s)) });
        }
        notes.push(format!("sequence: {} steps {} (state machine skillIndex {id}); step cuts and the crossfade into neutral are not blended (UNRESOLVED)", steps.len(), own.iter().map(|s| name(s)).collect::<Vec<_>>().join(" -> ")));
        return Ok(Some((steps, notes)));
    }
    let events: Vec<&Value> = timelines["timelines"][step0]["animationEvents"].as_array().into_iter().flatten().filter(|e| e["type"] == "StartCustomAnimation").collect();
    let ev = match events.as_slice() {
        [] => return Ok(None),
        [e] => *e,
        _ => return Err(format!("clip {step0}: {} StartCustomAnimation events, selection UNRESOLVED", events.len())),
    };
    let at = ev["eventTimestamp"].as_f64().ok_or(format!("clip {step0}: StartCustomAnimation has no time"))? as f32;
    let target = ev["eventParams"].as_array().into_iter().flatten().find(|p| p["parameterName"] == "stateName").and_then(|p| p["value"].as_str()).ok_or(format!("clip {step0}: StartCustomAnimation has no stateName"))?;
    let s = list.iter().find(|s| s["_name"] == target).ok_or(format!("custom state {target} not in the state machine"))?;
    let length = match s["loopCount"].as_u64() {
        Some(0) => {
            let channel = skill.get("srvdofunc").map(|v| v.trim()) == Some("152") && skill.get("calc2").map(|v| v.trim()) == Some("par1");
            let frames = skill.get("Param1").and_then(|v| v.trim().parse::<f32>().ok()).filter(|f| *f >= 1.);
            match frames.filter(|_| channel).map(|f| f / GAME_FRAMES_PER_S - at).filter(|l| *l > 0.) {
                Some(l) => {
                    notes.push(format!("step 1 {target} loops for {l:.4} s = Param1 {} game frames / 25 Hz - {at} s (HYPOTHESIS: classic Inferno channel SrvSt53/SrvDo152; D2R end of mode unverified)", frames.unwrap_or_default()));
                    StepLength::Seconds(l)
                }
                None => {
                    notes.push(format!("step 1 {target} loops until the game ends the mode; no channel length in the skill row: host plays one loop AUTHORED, length UNRESOLVED"));
                    StepLength::Plays(1)
                }
            }
        }
        Some(n) => StepLength::Plays(n as u32),
        None => return Err(format!("state {target} has no loopCount")),
    };
    notes.push(format!("sequence: {step0} until its StartCustomAnimation at {at} s (combined.timelines), then {target}; the step cut and the crossfade into neutral are not blended (UNRESOLVED)"));
    Ok(Some((vec![ActionStep { clip: step0.to_string(), length: StepLength::Seconds(at), state: None }, ActionStep { clip: hth(s)?, length, state: Some(target.to_string()) }], notes)))
}

/// Time (s) of the `StartUnitSkillStep` event {skillType `id`, skillStep `step`} in `clip`'s
/// timeline (combined.timelines), if exactly one.
pub fn unit_skill_step_at(timelines: &Value, clip: &str, id: u32, step: u64) -> Option<f32> {
    let param = |e: &Value, n: &str| e["eventParams"].as_array().into_iter().flatten().find(|p| p["parameterName"] == n).and_then(|p| p["value"].as_u64());
    let hits: Vec<f32> = timelines["timelines"][clip]["animationEvents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["type"] == "StartUnitSkillStep" && param(e, "skillType") == Some(id as u64) && param(e, "skillStep") == Some(step))
        .filter_map(|e| e["eventTimestamp"].as_f64().map(|t| t as f32))
        .collect();
    match hits.as_slice() {
        [t] if *t > 0. => Some(*t),
        _ => None,
    }
}

/// Sorceress SQ skills play their original step sequences unless `D2R_INFERNO_LOOP=0`
/// (then step 0 only, as before).
pub fn sorceress_sequences_on() -> bool {
    std::env::var("D2R_INFERNO_LOOP").map_or(true, |v| v != "0")
}

/// The state whose crossfades a cast uses: the skill's own step-0 state
/// (`skillIndex == id`), also when it has no HTH binding and the clip comes from the mode's generic
/// state (HYPOTHESIS: the game enters the skill's own state; its clip binding is empty), else the
/// clip's state `clip_state`.
pub fn skill_fade_state(states: &Value, id: u32, clip_state: &str) -> String {
    let row = RowIdentity::of(id);
    let own: Vec<&Value> = states["states"].as_array().into_iter().flatten().filter(|s| s["skillIndex"].as_i64() == Some(id as i64) && s["stepIndex"].as_u64() == Some(0) && row.names(s)).collect();
    match own.as_slice() {
        [s] => s["_name"].as_str().unwrap_or(clip_state).to_string(),
        _ => clip_state.to_string(),
    }
}

/// The actor name of a skill's sequence.
pub fn sequence_name(id: u32) -> String {
    format!("seq/{id}")
}

/// Mean world height (HD units, root at the floor) of the bone named exactly `bone` over 16
/// poses of the actor's idle clip; None when the skeleton has no such bone.
pub fn bone_height(actor: &PlayerActor, bone: &str) -> Result<Option<f32>> {
    let set = actor.set();
    let Some(i) = set.bone_names().iter().position(|n| *n == bone) else { return Ok(None) };
    let idle = actor.clips().0;
    let d = set.duration(idle)?;
    let mut y = 0.;
    for k in 0..16 {
        y += set.pose_matrices(idle, d * k as f32 / 16.)?.world[i][13] / 16.;
    }
    need(y.is_finite() && y > 0., "chest bone above the floor")?;
    Ok(Some(y))
}

/// Diablo menu icons: the acceptance spec's assignments (skill -> the skill whose icon is used).
/// DiabLight's logo is unresolved; the other three Diablo skills have none assigned.
const DIABLO_ICON_FROM: [(u32, u32); 3] = [(195, 394), (197, 225), (188, 51)];

impl Avatars {
    /// Load both installed avatars (actors, skill lists, speeds) once. The Sorceress is active.
    pub fn load(source: &mut dyn AssetSource) -> Result<Self> {
        let skills = excel_rows(source, SKILLS_TXT)?;
        let desc = excel_rows(source, SKILLDESC_TXT)?;
        let monstats = excel_rows(source, MONSTATS_TXT)?;
        let charstats = excel_rows(source, CHARSTATS_TXT)?;
        let states = |source: &mut dyn AssetSource, entity: &str| -> Result<Value> {
            let e = source.read(entity)?;
            let d = d2r_assets::actor::read_actor_definition(e.bytes(), "lit")?;
            serde_json::from_slice(source.read(&d.state_machine)?.bytes()).map_err(bad)
        };
        let mut avatars = BTreeMap::new();

        // Sorceress: skills.txt charclass "sor" in table order.
        let sm = states(source, SORCERESS_ENTITY)?;
        let sor_timelines: Value = serde_json::from_slice(source.read(SORCERESS_TIMELINES)?.bytes()).map_err(bad)?;
        crate::runcast::note_timelines(&sor_timelines);
        let mut list = Vec::new();
        for r in skills.iter().filter(|r| r.get("charclass").map(String::as_str) == Some("sor")) {
            let id = number(r, "*Id")? as u32;
            let mode = r.get("anim").cloned().unwrap_or_default();
            let passive = r.get("passive").is_some_and(|v| v.trim() == "1");
            let mut note = Vec::new();
            let icon = icon_of(&skills, &desc, id).map_err(|e| note.push(e)).ok();
            let clip = if passive { None } else { skill_clip(&sm, id, &mode).map_err(|e| note.push(e)).ok() };
            // SQ skills with their original steps (Inferno 41: START hth_cast cut at its
            // StartUnitSkillStep event, then LOOP hth_skill2 while held); D2R_INFERNO_LOOP=0 off.
            let sequence = match clip.as_ref().filter(|_| mode == "SQ" && sorceress_sequences_on()).map(|(_, c)| skill_sequence(&sm, &sor_timelines, r, id, c)) {
                Some(Ok(Some((steps, notes)))) => {
                    note.extend(notes);
                    Some(steps)
                }
                Some(Err(e)) => {
                    note.push(format!("sequence UNRESOLVED ({e}): step 0 clip only"));
                    None
                }
                _ => None,
            };
            if mode == "SQ" && clip.is_some() && sequence.is_none() {
                note.push("sequence: step 0 clip only; later steps UNRESOLVED".into());
            }
            let fade_state = clip.as_ref().map(|(st, _)| skill_fade_state(&sm, id, st));
            list.push(SkillEntry { id, name: r["skill"].clone(), class: "sor".into(), icon, passive, mode, clip, fade_state, sequence, cast: CastState::NotStarted, note });
        }
        need(!list.is_empty(), "at least one Sorceress skill")?;
        let mut clips: Vec<String> = list.iter().filter_map(|s| s.clip.as_ref().map(|c| c.1.clone())).collect();
        clips.extend(list.iter().flat_map(|s| s.sequence.iter().flatten().map(|st| st.clip.clone())));
        clips.extend(crate::weaponcast::preload_clips(source, &sm, &sor_timelines, &skills)); // Every weapon class's clips
        crate::runcast::print_class_lines(); // One run + cast line per weapon class
        // The walk, town walk and town neutral loops of the connected hero (plrmode generic states).
        let plrmode = excel_rows(source, crate::classes::PLRMODE_TXT)?;
        let (loco, mut loco_notes) = crate::locomotion::full_clips(&sm, &plrmode);
        clips.extend(loco.iter().map(|r| r.2.clone()));
        let (equip, equip_notes) = crate::equip::register_avatar_loco(source, &sm, &plrmode, crate::weaponcast::SORCERESS_ANIMATIONS); // Every family's locomotion
        clips.extend(equip);
        loco_notes.extend(equip_notes);
        let (attack, attack_notes) = crate::attack::register_avatar(source, &sm, &plrmode, crate::weaponcast::SORCERESS_ANIMATIONS); // Attack (A1) of every family
        clips.extend(attack);
        loco_notes.extend(attack_notes);
        let stops = crate::locomotion::stops(&sm, &plrmode); // The run-stop clips of every loaded run
        if let Ok(s) = &stops {
            let w = s.clips_for(&clips.iter().map(String::as_str).collect::<Vec<_>>());
            clips.extend(crate::locomotion::present_clips(source, SORCERESS_ENTITY, w));
        }
        clips.sort();
        clips.dedup();
        let refs: Vec<&str> = clips.iter().map(String::as_str).collect();
        let mut actor = PlayerActor::from_entity(source, SORCERESS_ENTITY, &refs)?;
        loco_notes.extend(actor.enable_locomotion(&loco));
        match &stops {
            Ok(s) => loco_notes.extend(actor.enable_stops(s)),
            Err(e) => loco_notes.push(format!("run stop withheld ({e})")),
        }
        for n in loco_notes {
            println!("Sorceress {n}");
        }
        for s in list.iter_mut() {
            if let Some(steps) = &s.sequence {
                if let Err(e) = actor.define_sequence(&sequence_name(s.id), steps) {
                    s.note.push(format!("sequence UNRESOLVED ({e}): step 0 clip only"));
                    s.sequence = None;
                }
            }
        }
        let c = row(&charstats, "class", "Sorceress").ok_or_else(|| bad("charstats Sorceress"))?;
        avatars.insert(AvatarId::Sorceress, Avatar { chest_height: bone_height(&actor, "chest")?, actor, skills: list, walk_velocity: number(c, "WalkVelocity")?, run_velocity: number(c, "RunVelocity")? });

        // Diablo: monstats row "diablo" Skill1..7 with Sk*mode.
        let sm = states(source, DIABLO_ENTITY)?;
        let timelines: Value = serde_json::from_slice(source.read(DIABLO_TIMELINES)?.bytes()).map_err(bad)?;
        let m = row(&monstats, "Id", "diablo").ok_or_else(|| bad("monstats diablo"))?;
        let mut list = Vec::new();
        let mut withheld = BTreeMap::new();
        let mut diab_run_velocity = None;
        let mut diab_run_strike = None;
        for k in 1..=8 {
            let Some(name) = m.get(&format!("Skill{k}")).filter(|v| !v.is_empty()) else { continue };
            let s = row(&skills, "skill", name).ok_or_else(|| bad(format!("skills.txt row {name}")))?;
            let id = number(s, "*Id")? as u32;
            let mode = m.get(&format!("Sk{k}mode")).cloned().unwrap_or_default();
            let mut note = Vec::new();
            let icon = match DIABLO_ICON_FROM
                .iter()
                .find(|(s, _)| *s == id)
                .filter(|(s, from)| crate::skill_identity::retail(*s) && crate::skill_identity::retail(*from))
            {
                Some((_, from)) => icon_of(&skills, &desc, *from).map_err(|e| note.push(e)).ok(),
                None => {
                    note.push("menu icon unresolved (no source logo assigned)".into());
                    None
                }
            };
            let clip = skill_clip(&sm, id, &mode).map_err(|e| note.push(e)).ok();
            let sequence = match clip.as_ref().map(|(_, c)| skill_sequence(&sm, &timelines, s, id, c)) {
                Some(Ok(Some((steps, notes)))) => {
                    note.extend(notes);
                    Some(steps)
                }
                Some(Err(e)) => {
                    note.push(format!("sequence UNRESOLVED ({e}): step 0 clip only"));
                    None
                }
                _ => None,
            };
            if mode.starts_with("seq") && sequence.is_none() {
                note.push("sequence: step 0 clip only; later steps UNRESOLVED".into());
            }
            let cast = if crate::skill_identity::retail(id) && id == 195 {
                note.push("Flame Circle: original 64 ring missiles of vfx_DiabloFire_Skill3 simulated live; ring motion and missile capsules UNVERIFIED in play; release from the stock S1 movement-rate counter".into());
                CastState::Partial
            } else if crate::skill_identity::retail(id) && id == DIAB_RUN {
                // diabskills: the charge is played here (host walk), not by cast.
                match diablo_run_velocity(s) {
                    Ok(v) if diab_run_on() => {
                        note.push(format!("DiabRun charge: velocity {v} = {:.4} HD/s, walk to the cast point from the run step start; {}", v * HD_PER_S_PER_VELOCITY, DIAB_RUN_POLICIES.join("; ")));
                        diab_run_velocity = Some(v);
                        // The strike frame and melee reach from the tables; an error withholds the strike only.
                        let strike = (|| -> std::result::Result<DiabRunStrike, String> {
                            let monseq = excel_rows(source, MONSEQ_TXT).map_err(|e| format!("{e:?}"))?;
                            let monstats2 = excel_rows(source, MONSTATS2_TXT).map_err(|e| format!("{e:?}"))?;
                            let m2 = row(&monstats2, "Id", "diablo").ok_or("monstats2 diablo")?;
                            diablo_run_strike(s, &monseq, &mode, m2)
                        })();
                        match strike {
                            Ok(k) if diab_run_strike_on() => {
                                note.push(format!("DiabRun strike: monseq {mode} event 1 at frame {} of the run stop {}..{} = {:.3} of runattack1 (HYPOTHESIS proportional), melee range MeleeRng {} SizeX {}", k.event_frame, k.stop_frame, k.stop_frame + k.stop_frames, k.fraction(), k.melee_rng, k.size));
                                diab_run_strike = Some(k);
                            }
                            Ok(_) => note.push(format!("DiabRun strike off ({DIAB_RUN_STRIKE_OFF}=0)")),
                            Err(e) => note.push(format!("DiabRun strike WITHHELD ({e})")),
                        }
                        CastState::Partial
                    }
                    Ok(_) => {
                        withheld.insert((AvatarId::Diablo, id), format!("turned off by {DIAB_RUN_OFF}=0"));
                        CastState::NotStarted
                    }
                    Err(e) => {
                        withheld.insert((AvatarId::Diablo, id), e);
                        CastState::NotStarted
                    }
                }
            } else {
                CastState::NotStarted
            };
            let fade_state = clip.as_ref().map(|(st, _)| skill_fade_state(&sm, id, st));
            list.push(SkillEntry { id, name: name.clone(), class: String::new(), icon, passive: false, mode, clip, fade_state, sequence, cast, note });
        }
        need(!list.is_empty(), "at least one Diablo skill")?;
        let mut clips: Vec<String> = list.iter().filter_map(|s| s.clip.as_ref().map(|c| c.1.clone())).collect();
        clips.extend(list.iter().flat_map(|s| s.sequence.iter().flatten().map(|st| st.clip.clone())));
        let refs: Vec<&str> = clips.iter().map(String::as_str).collect();
        let mut actor = PlayerActor::from_entity(source, DIABLO_ENTITY, &refs)?;
        for s in list.iter_mut() {
            if let Some(steps) = &s.sequence {
                if let Err(e) = actor.define_sequence(&sequence_name(s.id), steps) {
                    s.note.push(format!("sequence UNRESOLVED ({e}): step 0 clip only"));
                    s.sequence = None;
                }
            }
        }
        // diabskills: the charge needs the held run step of the DiabRun sequence.
        if crate::skill_identity::retail(DIAB_RUN)
            && let Some(s) = list.iter_mut().find(|s| s.id == DIAB_RUN && s.cast == CastState::Partial)
        {
            if actor.held_step(&sequence_name(s.id)).is_none() {
                s.cast = CastState::NotStarted;
                diab_run_velocity = None;
                withheld.insert((AvatarId::Diablo, s.id), "DiabRun sequence has no looping run step (UNRESOLVED)".into());
            }
        }
        let flame_circle_release_s = crate::skill_identity::retail(195)
            .then(|| {
                list.iter_mut().find(|s| s.id == 195).and_then(|entry| {
                    match flame_circle_release(source, &actor, entry) {
                        Ok(time) => Some(time),
                        Err(reason) => {
                            entry.cast = CastState::NotStarted;
                            withheld.insert((AvatarId::Diablo, entry.id), reason);
                            None
                        }
                    }
                })
            })
            .flatten();
        avatars.insert(AvatarId::Diablo, Avatar { chest_height: bone_height(&actor, "chest")?, actor, skills: list, walk_velocity: number(m, "Velocity")?, run_velocity: number(m, "Run")? });

        let rows = skills.iter().filter_map(|r| Some((r.get("*Id")?.trim().parse().ok()?, SkillRow::from_row(r)))).collect();
        Ok(Self { avatars, rows, flame_circle_release_s, active: AvatarId::Sorceress, pending: Vec::new(), log: Vec::new(), withheld, diablo_run_velocity: diab_run_velocity, charge: None, diablo_run_strike: diab_run_strike, recast: None })
    }
    /// Drives the DiabRun charge. From the start of
    /// the sequence's held run step until the walk ends, calls `walk(cast point on the first call, speed)`,
    /// which moves the player and returns whether the walk ended (target reached or blocked); that
    /// releases the run step (classic: the path end -> skill flag 2 -> the run stop, `runattack1`).
    /// Returns true when the charge walked this frame (the host skips its own walk and its cast stop).
    pub fn charge_walk(&mut self, walk: impl FnOnce(Option<[f32; 2]>, f32) -> bool) -> bool {
        if !crate::skill_identity::retail(DIAB_RUN) {
            self.charge = None;
            return false;
        }
        let name = sequence_name(DIAB_RUN);
        let actor = self.active_actor();
        if actor.action() != Some(name.as_str()) {
            self.charge = None;
            return false;
        }
        let start = actor.held_step(&name).and_then(|i| actor.sequence(&name).and_then(|s| s.get(i))).map(|(_, s, _)| *s);
        let (Some(start), Some(t)) = (start, actor.action_time()) else { return false };
        let Some(c) = self.charge.as_mut().filter(|c| !c.arrived && t >= start) else { return false };
        let to = (!c.planned).then_some(c.to);
        c.planned = true;
        c.arrived = walk(to, c.speed);
        true
    }
    /// diabskills: the DiabRun charge in play, if any.
    pub fn charge(&self) -> Option<&Charge> {
        self.charge.as_ref()
    }
    /// diabskills: a DiabRun charge of the active avatar has not arrived (holds its run step).
    fn charge_holds(&self) -> bool {
        self.charge.as_ref().is_some_and(|c| !c.arrived) && self.active_actor().action() == Some(sequence_name(DIAB_RUN).as_str())
    }
    pub fn active(&self) -> AvatarId {
        self.active
    }
    /// cast host: cast state of `skill` of `id` (`Partial` = the host plays its original effect from
    /// `take_casts`; `NotStarted` with `withheld` = that missing item is printed). DiabFire 195 stays
    /// diablo's. `false` = not an active skill of `id`.
    pub fn set_cast(&mut self, id: AvatarId, skill: u32, state: CastState, withheld: Option<String>) -> bool {
        // diabskills: DiabRun 198 is the host walk's (its own state and withheld line).
        if crate::skill_identity::retail(skill) && (skill == 195 || (id == AvatarId::Diablo && skill == DIAB_RUN)) {
            return false;
        }
        let Some(e) = self.avatars.get_mut(&id).and_then(|a| a.skills.iter_mut().find(|s| s.id == skill && !s.passive)) else { return false };
        e.cast = state;
        match withheld {
            Some(r) => self.withheld.insert((id, skill), r),
            None => self.withheld.remove(&(id, skill)),
        };
        true
    }
    /// cast: the missing item of a withheld skill, if the host named one.
    pub fn withheld(&self, id: AvatarId, skill: u32) -> Option<&str> {
        self.withheld.get(&(id, skill)).map(String::as_str).or_else(|| {
            let entry = self.avatars.get(&id)?.skills.iter().find(|entry| entry.id == skill)?;
            entry.note.iter().find_map(|note| note.strip_prefix("clip UNRESOLVED (")?.strip_suffix(')'))
        })
    }
    fn say(&mut self, line: String) {
        println!("{line}");
        self.log.push(line);
    }
    /// Make `id` the driven and drawn avatar. It takes over at the current player position on the
    /// next `set_player`. The line "906 avatar <name>" goes to [`Self::log`] only: the console line
    /// belongs to the caller (skills's glue prints it), so a switch prints once.
    pub fn switch(&mut self, id: AvatarId) {
        if id != self.active {
            let (at, yaw) = {
                let a = &self.avatars[&self.active].actor;
                (a.at(), a.yaw())
            };
            let previous = self.active;
            self.active = id;
            self.active_actor_mut().place(at, yaw);
            use crate::camera::shake::viewer;
            if previous == AvatarId::Diablo {
                viewer::cancel_diablo_intro();
            } else if id == AvatarId::Diablo {
                viewer::arm_diablo_intro();
            }
        }
        self.log.push(format!("906 avatar {}", id.name()));
    }
    pub fn toggle(&mut self) -> AvatarId {
        self.switch(self.active.other());
        self.active
    }
    pub fn skills(&self, id: AvatarId) -> &[SkillEntry] {
        &self.avatars[&id].skills
    }
    pub fn skill_row(&self, skill: u32) -> Option<&SkillRow> {
        self.rows.get(&skill)
    }
    /// The cast entry of a skill outside the Sorceress list (another class, a monster or item skill): its mode's clip in the held weapon class.
    fn foreign_entry(&mut self, skill: u32) -> Option<SkillEntry> {
        let a = &self.avatars[&AvatarId::Sorceress];
        if self.active != AvatarId::Sorceress || a.skills.first().is_none_or(|s| s.class != "sor") {
            return None;
        }
        let row = self.rows.get(&skill)?;
        let mode = row.action_mode()?.to_string();
        let class = crate::weaponcast::weapon_class();
        let (state, clip) = generic_mode_clip(&a.skills, &mode, |s| crate::weaponcast::clip_for(class, s).filter(|c| a.actor.set().has_clip(c)))?;
        #[cfg(feature = "map-particles")]
        let status = crate::map_particles::cast::status(skill);
        #[cfg(not(feature = "map-particles"))]
        let status: std::result::Result<(), String> = Err("cast not implemented".into());
        let cast = match status {
            Ok(()) => CastState::Partial,
            Err(why) => {
                self.withheld.insert((AvatarId::Sorceress, skill), why);
                CastState::NotStarted
            }
        };
        let fade_state = Some(state.clone());
        Some(SkillEntry { id: skill, name: format!("{skill}"), class: String::new(), icon: None, passive: false, mode, clip: Some((state, clip)), fade_state, sequence: None, cast, note: Vec::new() })
    }
    pub fn active_actor(&self) -> &PlayerActor {
        &self.avatars[&self.active].actor
    }
    pub fn active_actor_mut(&mut self) -> &mut PlayerActor {
        let id = self.active;
        &mut self.avatars.get_mut(&id).expect("both avatars loaded").actor
    }
    /// The Sorceress skill list and actor, for the weapon class switch.
    pub fn sorceress_mut(&mut self) -> (&mut Vec<SkillEntry>, &mut PlayerActor) {
        let a = self.avatars.get_mut(&AvatarId::Sorceress).expect("both avatars loaded");
        (&mut a.skills, &mut a.actor)
    }
    /// The skill-test class switch exchanges the hero slot (`AvatarId::Sorceress`) with `parts`
    /// (another class's actor, skills, chest height and speeds; the slot's old parts come back in `parts`). Position
    /// and facing carry over.
    pub fn swap_hero(&mut self, parts: &mut crate::classes::HeroParts) {
        let a = self.avatars.get_mut(&AvatarId::Sorceress).expect("both avatars loaded");
        let (at, yaw) = (a.actor.at(), a.actor.yaw());
        std::mem::swap(&mut a.actor, &mut parts.actor);
        std::mem::swap(&mut a.skills, &mut parts.skills);
        std::mem::swap(&mut a.chest_height, &mut parts.chest_height);
        std::mem::swap(&mut a.walk_velocity, &mut parts.walk_velocity);
        std::mem::swap(&mut a.run_velocity, &mut parts.run_velocity);
        a.actor.place(at, yaw);
    }
    pub fn actor(&self, id: AvatarId) -> &PlayerActor {
        &self.avatars[&id].actor
    }
    /// XZ footprint radius (world HD units, idle clip) of the active avatar
    /// ([`PlayerActor::footprint_radius_hd`]); for an AUTHORED spawn clearance.
    pub fn footprint_radius_hd(&self) -> Option<f32> {
        self.active_actor().footprint_radius_hd()
    }
    /// The larger footprint radius of the two avatars (a spawn that holds either), None if one fails.
    pub fn max_footprint_radius_hd(&self) -> Option<f32> {
        self.avatars.values().map(|a| a.actor.footprint_radius_hd()).try_fold(0f32, |m, r| r.map(|r| m.max(r)))
    }
    /// Movement speed of the active avatar (HD units / s): original velocity x
    /// `HD_PER_S_PER_VELOCITY` (AUTHORED host policy).
    pub fn speed_hd_per_s(&self, running: bool) -> f32 {
        let a = &self.avatars[&self.active];
        if a.actor.walks() {
            // A walking monster avatar (Diablo) moves at monstats Velocity x the ordinary monster
            // walking conversion (SOURCE: wiki Monsters/Act I monster animation and sound "Baseline movement
            // table", map_monsters::HD_PER_S_PER_VELOCITY = 2.34375): Diablo Velocity 6 = 14.0625 HD/s.
            return a.walk_velocity * crate::map_monsters::HD_PER_S_PER_VELOCITY;
        }
        let base = if running { a.run_velocity } else { a.walk_velocity };
        // The hero's Blaze state adds its velocitypercent of the walk velocity.
        let blaze = if self.active == AvatarId::Sorceress
            && crate::skill_identity::retail(crate::classfx::blaze::ID)
            && a.skills.iter().any(|s| s.id == crate::classfx::blaze::ID)
        {
            crate::classfx::blaze::velocity_percent()
        } else {
            0
        };
        crate::classfx::blaze::with_velocity_percent(base, a.walk_velocity, blaze) * HD_PER_S_PER_VELOCITY
    }
    /// Chest height of the active avatar (HD above its floor) from its skeleton bone `chest`
    /// (idle mean); None = no source record (Diablo, UNRESOLVED): the host keeps its default.
    pub fn chest_height(&self) -> Option<f32> {
        self.avatars[&self.active].chest_height
    }
    /// A cast clip plays: the host holds movement (AUTHORED: no move-cancel).
    pub fn busy(&self) -> bool {
        // The tail of a forwarded-rate cast clip after its classic mode is not busy.
        let actor = self.active_actor();
        actor.action().is_some() && !actor.classic_cycle_done()
    }
    /// (Action time, record) when the active avatar has reached the classic SC cycle end for the same skill.
    fn recast_ready(&self, skill: u32) -> Option<(f32, Recast)> {
        let r = self.recast.as_ref().filter(|r| r.avatar == self.active && r.skill == skill)?;
        let actor = self.active_actor();
        if actor.action() != Some(r.clip.as_str()) {
            return None;
        }
        // The mapped clip ends at classic recovery. Until then the HD sample
        // time has no bearing on recast eligibility.
        if actor.has_classic_spell_pose() {
            return None;
        }
        let t = actor.action_time()?;
        (t + 1e-4 >= r.cycle_s).then(|| (t, r.clone()))
    }
    #[cfg(feature = "map-particles")]
    fn recast_cycle(avatar: AvatarId, skill: u32, clip: Option<&str>, plain: bool) -> Option<Recast> {
        let clip = clip.filter(|_| plain && crate::skill_identity::retail(skill) && skill == crate::classfx::holy_bolt::ID)?;
        let (cycle_s, source) = crate::classfx::holy_bolt::recast_cycle(clip)?;
        Some(Recast { avatar, skill, clip: clip.to_string(), cycle_s, source })
    }
    #[cfg(not(feature = "map-particles"))]
    fn recast_cycle(_: AvatarId, _: u32, _: Option<&str>, _: bool) -> Option<Recast> {
        None
    }
    /// The active avatar runs under a run + cast (the run and walk destination go on).
    pub fn runcast_running(&self) -> bool {
        self.active_actor().runcast().running()
    }
    /// The host holds movement: a cast clip plays from standing (not under a run + cast).
    pub fn holds_movement(&self) -> bool {
        self.busy() && !self.runcast_running()
    }
    /// `set_player` with the accepted local ground leg of a held route (`None`: as `set_player`).
    /// The DiabRun charge step never takes a leg.
    pub fn set_player_with_ground(&mut self, at: [f32; 3], running: bool, dt: f32,
        ground: Option<(crate::locomotion::Locomotion, crate::map_actor::AcceptedGroundLeg)>) {
        let charge = crate::skill_identity::retail(DIAB_RUN) && self.active_actor().action() == Some(sequence_name(DIAB_RUN).as_str());
        if ground.is_none() || charge {
            return self.set_player(at, running, dt);
        }
        let held = self.held_now();
        let actor = self.active_actor_mut();
        actor.set_held(held);
        actor.set_player_with_ground_leg(at, running, dt, None, ground);
    }
    /// Player state of this frame for the active avatar.
    pub fn set_player(&mut self, at: [f32; 3], running: bool, dt: f32) {
        // diabskills: the DiabRun run step is held by its charge, never by the cast button.
        let charge = crate::skill_identity::retail(DIAB_RUN) && self.active_actor().action() == Some(sequence_name(DIAB_RUN).as_str());
        let held = if charge { self.charge_holds() } else { self.held_now() };
        let actor = self.active_actor_mut();
        actor.set_held(held);
        actor.set_player(at, running, dt);
        if charge {
            self.diab_run_strike_frame(at);
        }
    }
    /// SrvDo103's `nActionFrame == 1` branch, once per charge: when the action time reaches the
    /// strike point of the runattack1 step, the target unit in melee range of Diablo's feet `at` takes one
    /// monster hit (`damage` "DiabRun"); out of range, gone or no target = no hit (one console line).
    fn diab_run_strike_frame(&mut self, at: [f32; 3]) {
        let Some(k) = self.diablo_run_strike else { return };
        let name = sequence_name(DIAB_RUN);
        let actor = self.active_actor();
        let (Some(t), Some((_, start, length))) = (actor.action_time(), actor.sequence(&name).and_then(|s| s.last()).cloned()) else { return };
        let Some(c) = self.charge.as_mut().filter(|c| c.arrived && !c.struck) else { return };
        let strike_t = start + length * k.fraction();
        if t < strike_t {
            return;
        }
        c.struck = true;
        let target = c.target;
        let line = match target {
            None => "no target unit (charge to the cast point): no hit".to_string(),
            Some(id) => match crate::map_units::unit(id).filter(|u| u.live()) {
                None => format!("target unit {id} gone or dead: no hit"),
                Some(u) => {
                    let (a, b) = (subtile_of(at), subtile_of(u.pos));
                    if crate::map_units::in_melee_range(a, b, k.size, u.size[0], k.melee_rng, 0) {
                        let r = crate::map_units::damage(id, crate::map_units::SKILL_DAMAGE, "DiabRun", None);
                        format!("target unit {id} ({}) in melee range (sub-tiles {a:?} -> {b:?}, MeleeRng {} SizeX {}/{}): hit {r:?}", u.monstats, k.melee_rng, k.size, u.size[0])
                    } else {
                        format!("target unit {id} ({}) out of melee range (sub-tiles {a:?} -> {b:?}, MeleeRng {} SizeX {}/{}): no hit", u.monstats, k.melee_rng, k.size, u.size[0])
                    }
                }
            },
        };
        self.say(format!("906 skill DiabRun strike at action {t:.3} s (runattack1 {start:.3} s + {:.3} x {length:.3} s, monseq frame {} of the run stop {}..{}): {line}", k.fraction(), k.event_frame, k.stop_frame, k.stop_frame + k.stop_frames));
    }
    /// The playing action is the sequence of the skill whose cast button the input side
    /// reports held for the active avatar (`castapi::cast_held`, arrow's report).
    #[cfg(feature = "map-particles")]
    fn held_now(&self) -> bool {
        let Some(h) = crate::map_particles::castapi::cast_held() else { return false };
        let Some(skill) = h.skill.filter(|_| h.avatar == self.active) else { return false };
        self.active_actor().action() == Some(sequence_name(skill).as_str())
    }
    #[cfg(not(feature = "map-particles"))]
    fn held_now(&self) -> bool {
        false
    }
    /// Cast `skill` (skills.txt id) of the active avatar from `origin` at `target`.
    pub fn cast(&mut self, skill: u32, origin: [f32; 3], target: [f32; 3]) -> CastOutcome {
        self.cast_with_timing(skill, origin, target, None, false)
    }

    pub fn cast_with_timing(&mut self, skill: u32, origin: [f32; 3], target: [f32; 3], timing: Option<crate::attack::SpellTiming>, held_fire_bolt: bool) -> CastOutcome {
        let avatar = self.active;
        let listed = self.avatars[&avatar].skills.iter().find(|s| s.id == skill).cloned();
        let Some(entry) = listed.or_else(|| self.foreign_entry(skill)) else {
            let reason = format!("skill {skill} is not in the {} list", avatar.name());
            self.say(format!("906 skill {skill} WITHHELD ({reason})"));
            return CastOutcome::Withheld { reason, clip: None };
        };
        if entry.passive {
            let reason = "passive skill".to_string();
            self.say(format!("906 skill {} WITHHELD ({reason})", entry.name));
            return CastOutcome::Withheld { reason, clip: None };
        }
        #[cfg(feature = "map-particles")]
        if entry.mode.is_empty() && avatar == AvatarId::Sorceress && crate::classfx::is_aura(skill) && crate::map_particles::cast::plan_ready(skill) {
            if let Some(id) = crate::classfx::select_aura(Some(skill)) {
                self.start_aura(id);
            }
            self.say(format!("906 skill {} cast (aura selected); clip none (no cast animation in skills.txt)", entry.name));
            return CastOutcome::Started { clip: None };
        }
        let recast = if self.busy() { self.recast_ready(skill) } else { None };
        // A cadence-scheduled repeat can reach this frame before the
        // presentation clock finishes the previous Fire Bolt by one redraw.
        let same_scheduled_cast = held_fire_bolt && timing.is_some()
            && self.recast.as_ref().is_some_and(|r| r.avatar == avatar && r.skill == skill
                && self.active_actor().action() == Some(r.clip.as_str()));
        if self.busy() && recast.is_none() && !same_scheduled_cast {
            let reason = "a cast clip is playing".to_string();
            self.say(format!("906 skill {} WITHHELD ({reason})", entry.name));
            return CastOutcome::Withheld { reason, clip: None };
        }
        if let Some((t, r)) = &recast {
            self.say(format!("906 skill {} recast at action {t:.3} s of {}: {} ended; the HD clip restarts at rate 1", entry.name, r.clip, r.source));
        }
        // A supported press while running is a run + cast (no facing snap, the run goes on).
        // Always face the cast target so casting while running
        // (e.g. Glacial Spike / Ice Blast) faces the cursor rather than remaining stuck in the old walk direction.
        let plain = entry.clip.as_ref().filter(|_| entry.sequence.is_none()).map(|(_, c)| c.clone());
        let run = crate::runcast::decide_actor(&entry.mode, skill, plain.as_deref(), self.active_actor());
        let origin = if run { crate::runcast::origin_press(skill, origin, target, plain.as_deref(), self.active_actor()) } else { origin }; // Marks the run + cast press
        let actor = self.active_actor_mut();
        if !run || crate::map_actor::cast_face_fix_on() {
            actor.face(target);
        }
        // A skill with an original step sequence plays its steps; `clip` stays step 0.
        let action = |c: &String| if entry.sequence.is_some() { sequence_name(entry.id) } else { c.clone() };
        // The skill's state names its crossfades (AUTHORED blend, user approval 2026-11-20 02:30).
        let clip = entry.clip.as_ref().and_then(|(state, c)| actor.play_action_as(&action(c), Some(entry.fade_state.as_deref().unwrap_or(state))).ok().map(|_| c.clone()));
        // A transformed melee strike plays its HD clip over the classic animation
        // length at the D2Common_11043 shapeshift speed.
        #[cfg(feature = "map-particles")]
        if let Some(c) = clip.as_deref() {
            let clip_s = actor.set().duration(c).unwrap_or(0.0);
            if let Some((rate, why)) = crate::classfx::transformed_action_rate(skill, &actor.set().entity, c, clip_s) {
                actor.set_action_rate(rate);
                println!("906 druid were-speed {skill} {c}: HD rate {rate:.3} ({why})");
            }
        }
        let mut timing_line = None;
        if let (Some(timing), Some(c)) = (timing.as_ref(), clip.as_deref()) {
            let duration = actor.set().duration(c).ok();
            // The forwarded HD rate (`spell_pose` module note) for a plain clip; a step sequence
            // takes the rate alone (its steps keep their own lengths).
            let forwarded = duration.filter(|_| entry.sequence.is_none()).and_then(|d| crate::attack::ClassicSpellPose::forwarded(timing, d));
            let pose = forwarded.or_else(|| crate::runcast::release_s(c)
                .zip(duration)
                .and_then(|(release, duration)| crate::attack::ClassicSpellPose::new(timing, release, duration)));
            let how = if let Some(pose) = pose {
                actor.set_classic_spell_pose(pose);
                match pose.rate() {
                    Some(rate) => format!("HD clip at the forwarded rate {rate:.3} to its end ({:.3} s of wall time)", pose.wall_s()),
                    None => "release-mapped classic pose (D2R_CAST_HD_RATE=0 or no forwarded rate)".to_string(),
                }
            } else if let (Some(rate), true) = (timing.hd_rate.filter(|_| crate::attack::forwarded_on()), entry.sequence.is_some()) {
                actor.set_action_rate(rate);
                format!("step sequence at the forwarded rate {rate:.3}")
            } else if let Some(duration) = duration.filter(|d| d.is_finite() && *d > 0.0 && timing.cycle_s > 0.0) {
                actor.set_action_rate(duration / timing.cycle_s);
                format!("uniform rate {:.3} over the cycle", duration / timing.cycle_s)
            } else {
                "clip unscaled (no duration)".to_string()
            };
            timing_line = Some(format!(
                "906 cast-rate skill {} ({skill}) {c} {:.3} s HD: action {} ticks ({:.3} s), cycle {} ticks ({:.3} s) from {}; {how}",
                entry.name, duration.unwrap_or(0.0), timing.action_ticks, timing.action_s, timing.cycle_ticks, timing.cycle_s, timing.source
            ));
        }
        if let Some(line) = timing_line {
            self.say(line);
        }
        let actor = self.active_actor_mut();
        if let (true, Some(c)) = (run, clip.as_deref()) {
            crate::runcast::begin_actor(actor, c);
        }
        let action_stamp = clip.as_ref().and_then(|_| actor.action_stamp());
        self.recast = if let Some(timing) = timing.as_ref() {
            clip.as_ref().filter(|_| entry.sequence.is_none()).map(|clip| Recast { avatar, skill, clip: clip.clone(), cycle_s: timing.cycle_s, source: timing.source.clone() })
        } else {
            Self::recast_cycle(avatar, skill, clip.as_deref(), entry.sequence.is_none())
        };
        match entry.cast {
            CastState::NotStarted => {
                let reason = self.withheld(avatar, skill).unwrap_or("cast not implemented").to_string();
                self.say(format!("906 skill {} WITHHELD ({reason}); clip {}", entry.name, clip.as_deref().unwrap_or("UNRESOLVED")));
                CastOutcome::Withheld { reason, clip }
            }
            _ => {
                let release_delay_s = if avatar == AvatarId::Diablo && crate::skill_identity::retail(skill) && skill == 195 {
                    self.flame_circle_release_s.expect("castable DiabFire has a resolved release")
                } else {
                    timing.map_or(0.0, |timing| timing.action_s)
                };
                self.pending.push((PendingCast { avatar, skill, origin, target, release_delay_s }, action_stamp));
                self.say(format!("906 skill {} cast ({}); clip {}", entry.name, entry.cast.name(), clip.as_deref().unwrap_or("UNRESOLVED")));
                // diabskills: DiabRun starts its charge to the cast point (the host walk moves the player).
                if let Some(v) = self.diablo_run_velocity.filter(|_| avatar == AvatarId::Diablo && crate::skill_identity::retail(skill) && skill == DIAB_RUN) {
                    // The target unit under the cast point (SrvSt54); the path goal is its position now.
                    let live: Vec<(u64, [f32; 3], f32)> = crate::map_units::live_units().into_iter().map(|u| (u.id, u.pos, u.radius_hd)).collect();
                    let unit = diab_run_target(target, &live);
                    let goal = unit.map_or(target, |(_, p)| p);
                    let c = Charge { to: [goal[0], goal[2]], speed: v * HD_PER_S_PER_VELOCITY, planned: false, arrived: false, target: unit.map(|(id, _)| id), struck: false };
                    let d = ((goal[0] - origin[0]).powi(2) + (goal[2] - origin[2]).powi(2)).sqrt();
                    let aim = unit.map_or(format!("the cast point (no live unit under it of {})", live.len()), |(id, _)| format!("target unit {id}"));
                    self.say(format!("906 skill DiabRun charge from [{:.1}, {:.1}] to [{:.1}, {:.1}] ({d:.1} HD, {aim}) at velocity {v} = {:.4} HD/s from the run step start; {DIAB_RUN_SOURCE}; {}", origin[0], origin[2], c.to[0], c.to[1], c.speed, DIAB_RUN_POLICIES.join("; ")));
                    self.charge = Some(c);
                }
                CastOutcome::Started { clip }
            }
        }
    }
    /// Casts started since the last call, for the host's effect streamer.
    /// Queue the selected aura through the normal effect dispatcher without playing a cast clip.
    #[cfg(feature = "map-particles")]
    pub fn start_aura(&mut self, skill: u32) {
        let origin = self.active_actor().at();
        self.pending.push((PendingCast { avatar: self.active, skill, origin, target: origin, release_delay_s: 0.0 }, None));
    }

    pub fn take_casts(&mut self) -> Vec<PendingCast> {
        self.take_casts_with_actions().into_iter().map(|(cast, _)| cast).collect()
    }

    pub fn take_casts_with_actions(&mut self) -> Vec<(PendingCast, Option<u64>)> {
        std::mem::take(&mut self.pending)
    }
    /// Console lines printed so far (tests and receipts).
    pub fn log(&self) -> &[String] {
        &self.log
    }
    pub fn receipt(&self) -> Value {
        let list = |id: AvatarId| -> Value {
            self.avatars[&id]
                .skills
                .iter()
                .map(|s| {
                    json!({"id": s.id, "name": s.name, "class": s.class, "passive": s.passive, "mode": s.mode,
                        "clip": s.clip, "fade_state": s.fade_state, "sequence": s.sequence.as_ref().map(|v| v.iter().map(|st| json!({"clip": st.clip, "length": format!("{:?}", st.length)})).collect::<Vec<_>>()), "cast": s.cast.name(), "icon": s.icon.as_ref().map(|i| json!({"sprite": i.sprite, "frame": i.frame, "from_skill": i.from_skill})), "note": s.note})
                })
                .collect()
        };
        json!({
            "active": self.active.name(),
            "avatars": AvatarId::ALL.iter().map(|id| {
                let a = &self.avatars[id];
                json!({"name": id.name(), "chest_height_hd": a.chest_height, "chest_source": if a.chest_height.is_some() { "skeleton bone 'chest', idle-clip mean world height" } else { "UNRESOLVED: no bone named 'chest' (candidate spine_main_02_M_JNT not adopted)" }, "walk_velocity": a.walk_velocity, "run_velocity": a.run_velocity,
                    "walks": a.actor.walks(), "speed_walk_hd_s": a.walk_velocity * if a.actor.walks() { crate::map_monsters::HD_PER_S_PER_VELOCITY } else { HD_PER_S_PER_VELOCITY }, "speed_run_hd_s": a.run_velocity * HD_PER_S_PER_VELOCITY, "skills": list(*id)})
            }).collect::<Vec<_>>(),
            "policies": [
                "AUTHORED (host policy): speed = original velocity x 3.125 HD/s (host run 28.125 HD/s at Sorceress RunVelocity 9)",
                "AUTHORED: cast clip plays once, no blend in/out, movement held while it plays, facing snaps to the target",
                "AUTHORED: switch keeps position and facing; both actor sets stay loaded",
                "UNRESOLVED: sequence steps after step 0; DiabLight cast_loop phase; Diablo icons other than the spec's three assignments",
                "Flame Circle uses the stock movement-modulated S1 event unless a comparison override is selected"
            ],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn states(v: Value) -> Value {
        json!({ "states": v })
    }

    #[test]
    fn skill_clip_prefers_own_state_then_mode() {
        let sm = states(json!([
            {"name": "State_Cast", "_name": "Cast", "skillIndex": -1, "stepIndex": 0, "animationBindings": {"hth": ["cast_start"]}},
            {"name": "State_Skill1", "_name": "Skill1", "skillIndex": -1, "stepIndex": 0, "animationBindings": {"hth": ["skill1"]}},
            {"name": "State_Skill3", "_name": "Skill3", "skillIndex": -1, "stepIndex": 0, "animationBindings": {"hth": ["skill3"]}},
            {"name": "A1", "_name": "DiabloFire_Skill1", "skillIndex": 195, "stepIndex": 0, "animationBindings": {"hth": ["skill1"]}},
            {"name": "A2", "_name": "DiabloWall_Skill3", "skillIndex": 197, "stepIndex": 0},
            {"name": "A3", "_name": "DiabloRun_Seq_RunStart", "skillIndex": 198, "stepIndex": 0, "animationBindings": {"hth": ["runstart"]}},
            {"name": "A4", "_name": "DiabloRun_Seq_Run", "skillIndex": 198, "stepIndex": 1, "animationBindings": {"hth": ["run"]}}
        ]));
        assert_eq!(skill_clip(&sm, 195, "S1").unwrap(), ("DiabloFire_Skill1".into(), "skill1".into()));
        assert_eq!(skill_clip(&sm, 197, "S3").unwrap(), ("State_Skill3".into(), "skill3".into()));
        assert_eq!(skill_clip(&sm, 198, "seq_diablorun").unwrap(), ("DiabloRun_Seq_RunStart".into(), "runstart".into()));
        assert_eq!(skill_clip(&sm, 193, "SC").unwrap(), ("State_Cast".into(), "cast_start".into()));
        assert!(skill_clip(&sm, 194, "S2").is_err(), "no Skill2 state in this fixture");
        assert!(skill_clip(&sm, 1, "xx").is_err());
    }

    #[test]
    fn skill_clip_resolves_attack_throw_and_kick_modes() {
        let generic = |name: &str, clip: &str| json!({"name": format!("State_{name}"), "_name": name, "skillIndex": -1, "stepIndex": 0, "animationBindings": {"hth": [clip]}});
        let sm = states(json!([generic("Attack1", "attack1"), generic("Attack2", "attack2"), generic("Throw", "throw"), generic("Kick", "kick")]));
        for (mode, state, clip) in [("A1", "State_Attack1", "attack1"), ("A2", "State_Attack2", "attack2"), ("TH", "State_Throw", "throw"), ("KK", "State_Kick", "kick")] {
            assert_eq!(skill_clip(&sm, 9, mode).unwrap(), (state.to_string(), clip.to_string()), "{mode}");
        }
    }

    #[test]
    fn skill_clip_takes_the_lowest_step_and_variants_and_skips_stale_states() {
        let sm = states(json!([
            {"name": "State_Cast", "_name": "Cast", "modeId": 10, "skillIndex": -1, "stepIndex": 0, "animationBindings": {"hth": ["cast"]}},
            {"name": "B", "_name": "Old_Second", "modeId": 7, "skillIndex": 9, "stepIndex": 2, "animationBindings": {"hth": ["late"]}},
            {"name": "A", "_name": "Old_First", "modeId": 7, "skillIndex": 9, "stepIndex": 1, "animationBindings": {"hth": ["first", "other"]}}
        ]));
        assert_eq!(skill_clip_of(&sm, 9, RowIdentity::Retail, "SC").unwrap(), ("Old_First".into(), "first".into()));
        assert_eq!(skill_clip_of(&sm, 9, RowIdentity::Changed, "SC").unwrap(), ("State_Cast".into(), "cast".into()), "a changed row drops the A1 states");
        assert_eq!(skill_clip_of(&sm, 9, RowIdentity::Changed, "A1").unwrap(), ("Old_First".into(), "first".into()));
    }

    #[test]
    fn a_renamed_row_takes_only_states_naming_it() {
        let sm = states(json!([
            {"name": "State_Cast", "_name": "Cast", "modeId": 10, "skillIndex": -1, "stepIndex": 0, "animationBindings": {"hth": ["cast"]}},
            {"name": "A", "_name": "SKILL_FINDITEM", "modeId": 10, "skillIndex": 9, "stepIndex": 0, "animationBindings": {"hth": ["stale"]}},
        ]));
        assert_eq!(skill_clip_of(&sm, 9, RowIdentity::Changed, "SC").unwrap().1, "stale");
        let renamed = |name: &str| crate::equip::RenamedRow { name: name.into(), ..Default::default() };
        assert_eq!(skill_clip_of(&sm, 9, RowIdentity::Renamed(&renamed("Firebolt Nova")), "SC").unwrap().1, "cast");
        assert_eq!(skill_clip_of(&sm, 9, RowIdentity::Renamed(&renamed("Find Item")), "SC").unwrap().1, "stale");
    }

    #[test]
    fn a_skill_row_presents_its_action_mode() {
        let row = |kv: &[(&str, &str)]| SkillRow::from_row(&kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
        assert_eq!(row(&[("anim", "KK")]).action_mode(), Some("KK"));
        assert_eq!(row(&[("anim", "SQ"), ("seqtrans", "A1")]).action_mode(), Some("A1"));
        assert_eq!(row(&[("anim", "SQ"), ("seqtrans", "SQ"), ("UseAttackRate", "1")]).action_mode(), Some("A1"));
        assert_eq!(row(&[("anim", "SQ"), ("seqtrans", "SQ")]).action_mode(), Some("SC"));
        assert_eq!(row(&[("anim", "A1"), ("passive", "1")]).action_mode(), None);
        assert_eq!(row(&[("anim", "")]).action_mode(), None);
    }

    #[test]
    fn a_missing_mode_clip_falls_back_to_attack_then_cast() {
        let only = |have: &'static str| move |state: &str| (state == have).then(|| have.to_string());
        let pick = |mode: &str, have: &'static str| generic_mode_clip(&[], mode, only(have)).map(|c| c.0);
        assert_eq!(pick("A2", "State_Attack1").as_deref(), Some("State_Attack1"));
        assert_eq!(pick("S3", "State_Cast").as_deref(), Some("State_Cast"));
        assert_eq!(pick("SC", "State_Attack1"), None);
    }

    /// The step rules of `skill_sequence` on fixtures shaped like the installed Diablo
    /// state machine / timelines / skills.txt rows (DiabRun 198 own steps, DiabLight 193 custom loop).
    #[test]
    fn skill_sequence_own_steps_and_custom_loop() {
        let sm = states(json!([
            {"_name": "Cast", "skillIndex": -1, "stepIndex": 0, "loopCount": 1, "animationBindings": {"hth": ["cast_start"]}},
            {"_name": "DiabloLight_Cast_Loop", "skillIndex": -1, "stepIndex": 0, "loopCount": 0, "animationBindings": {"hth": ["cast_loop"]}},
            {"_name": "DiabloRun_Seq_Attack", "skillIndex": 198, "stepIndex": 2, "loopCount": 1, "animationBindings": {"hth": ["runattack1"]}},
            {"_name": "DiabloRun_Seq_RunStart", "skillIndex": 198, "stepIndex": 0, "loopCount": 1, "animationBindings": {"hth": ["runstart"]}},
            {"_name": "DiabloRun_Seq_Run", "skillIndex": 198, "stepIndex": 1, "loopCount": 0, "animationBindings": {"hth": ["run"]}},
            {"_name": "DiabloFire_Skill1", "skillIndex": 195, "stepIndex": 0, "loopCount": 1, "animationBindings": {"hth": ["skill1"]}}
        ]));
        let tl = json!({"timelines": {"cast_start": {"animationEvents": [
            {"type": "SpawnVFXConnected", "eventTimestamp": 0.0},
            {"type": "StartCustomAnimation", "eventTimestamp": 0.400000036, "eventParams": [{"parameterName": "stateName", "value": "DiabloLight_Cast_Loop"}]}
        ]}, "skill1": {"animationEvents": []}}});
        let row = |kv: &[(&str, &str)]| kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>();
        let light = row(&[("srvdofunc", "152"), ("calc2", "par1"), ("Param1", "40")]);
        let run = row(&[("srvdofunc", "103")]);
        let (steps, notes) = skill_sequence(&sm, &tl, &run, 198, "runstart").unwrap().unwrap();
        let st = |c: &str, l: StepLength, s: Option<&str>| ActionStep { clip: c.into(), length: l, state: s.map(String::from) };
        // diabskills: the DiabRun charge (srvdofunc 103) holds the looping run step until its walk ends.
        assert_eq!(steps, [st("runstart", StepLength::Plays(1), Some("DiabloRun_Seq_RunStart")), st("run", StepLength::Held, Some("DiabloRun_Seq_Run")), st("runattack1", StepLength::Plays(1), Some("DiabloRun_Seq_Attack"))]);
        assert!(notes.iter().any(|n| n.contains("charge") && n.contains("DiabloRun_Seq_Run")));
        // Without the charge row the looping step plays one loop (AUTHORED).
        let (steps, notes) = skill_sequence(&sm, &tl, &row(&[("srvdofunc", "0")]), 198, "runstart").unwrap().unwrap();
        assert_eq!(steps[1].length, StepLength::Plays(1));
        assert!(notes.iter().any(|n| n.contains("AUTHORED") && n.contains("DiabloRun_Seq_Run")));
        let (steps, notes) = skill_sequence(&sm, &tl, &light, 193, "cast_start").unwrap().unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0], st("cast_start", StepLength::Seconds(0.400000036), None));
        assert_eq!(steps[1].state.as_deref(), Some("DiabloLight_Cast_Loop"));
        assert_eq!(steps[1].clip, "cast_loop");
        let StepLength::Seconds(l) = steps[1].length else { panic!("channel length in seconds") };
        assert!((l - 1.2).abs() < 1e-5, "40 / 25 - 0.4 = {l}");
        assert!(notes.iter().any(|n| n.contains("HYPOTHESIS")));
        // Without the Inferno channel row the loop length is UNRESOLVED: one loop, AUTHORED.
        let (steps, _) = skill_sequence(&sm, &tl, &run, 193, "cast_start").unwrap().unwrap();
        assert_eq!(steps[1].length, StepLength::Plays(1));
        // No later step: no sequence.
        assert_eq!(skill_sequence(&sm, &tl, &run, 195, "skill1").unwrap(), None);
    }

    /// diabskills: DiabRun velocity from the skills.txt row (classic calc1 << 8, min 256).
    #[test]
    fn diab_run_velocity_from_the_row() {
        let row = |kv: &[(&str, &str)]| kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>();
        assert_eq!(diablo_run_velocity(&row(&[("srvdofunc", "103"), ("calc1", "20")])), Ok(20.));
        assert!((20. * HD_PER_S_PER_VELOCITY - 62.5).abs() < 1e-4);
        // The classic chain gives the same speed: (base 1024 x (calc1 << 8)) >> 6 per 65536 subtiles per
        // 25 Hz frame, 2 HD per subtile.
        let classic = |calc1: i64| ((1024 * (calc1 << 8)) >> 6) as f32 / 65536. * 2. * crate::map_particles::diablo::CLASSIC_HZ;
        assert_eq!(classic(20), 62.5);
        for c in 1..=40 {
            assert!((classic(c) - c as f32 * HD_PER_S_PER_VELOCITY).abs() < 1e-3, "calc1 {c}");
        }
        assert_eq!(diablo_run_velocity(&row(&[("srvdofunc", "103"), ("calc1", "0")])), Ok(1.), "at least 256 = velocity 1");
        assert!(diablo_run_velocity(&row(&[("srvdofunc", "103"), ("calc1", "ln12")])).unwrap_err().contains("UNRESOLVED"));
        assert!(diablo_run_velocity(&row(&[("srvdofunc", "54"), ("calc1", "20")])).is_err());
        assert!(DIAB_RUN_POLICIES.iter().any(|p| p.contains("HOST POLICY")) && DIAB_RUN_POLICIES.iter().any(|p| p.contains("HYPOTHESIS")));
    }

    /// diabskills: installed DiabRun charge. The run step does not move before its start, loops
    /// while the walk goes on (longer than one run loop for 120 HD at 62.5 HD/s), and runattack1 follows
    /// the walk end within one frame; then the action ends.
    #[test]
    #[ignore]
    fn diab_run_charge_installed() {
        let root = std::env::var("D2R_EXTRACTED").expect("D2R_EXTRACTED");
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(root)).unwrap();
        let mut a = Avatars::load(&mut src).unwrap();
        a.toggle();
        assert_eq!(a.active(), AvatarId::Diablo);
        let e = a.skills(AvatarId::Diablo).iter().find(|s| s.id == DIAB_RUN).unwrap().clone();
        assert_eq!(e.cast, CastState::Partial, "{:?}", a.withheld(AvatarId::Diablo, DIAB_RUN));
        let name = sequence_name(DIAB_RUN);
        let steps = a.active_actor().sequence(&name).unwrap().to_vec();
        let (run_start, run_loop) = (steps[1].1, steps[1].2);
        let attack = steps[2].2;
        let mut pos = [0f32, 0.];
        let to = [0f32, 120.];
        assert!(matches!(a.cast(DIAB_RUN, [0.; 3], [to[0], 0., to[1]]), CastOutcome::Started { .. }));
        assert_eq!(a.charge().map(|c| c.speed), Some(62.5));
        let dt = 1. / 60.;
        let (mut t, mut first_walk, mut arrived_at, mut attack_at, mut end_at) = (0f32, None, None, None, None);
        while t < 10. {
            let walked = a.charge_walk(|plan, speed| {
                if let Some(p) = plan {
                    assert_eq!(p, to);
                }
                let d = [to[0] - pos[0], to[1] - pos[1]];
                let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
                let s = speed * dt;
                pos = if l <= s { to } else { [pos[0] + d[0] / l * s, pos[1] + d[1] / l * s] };
                pos == to
            });
            if walked && first_walk.is_none() {
                first_walk = Some(t);
            }
            if a.charge().is_some_and(|c| c.arrived) && arrived_at.is_none() {
                arrived_at = Some(t);
            }
            a.set_player([pos[0], 0., pos[1]], false, dt);
            t += dt;
            let clip = a.active_actor().clip_now().map(|c| c.0.to_string());
            if clip.as_deref() == Some("runattack1") && attack_at.is_none() {
                attack_at = Some(t);
            }
            if !a.busy() {
                end_at = Some(t);
                break;
            }
        }
        let (first_walk, arrived_at, attack_at, end_at) = (first_walk.unwrap(), arrived_at.unwrap(), attack_at.unwrap(), end_at.unwrap());
        println!("run step start {run_start:.4} s, run loop {run_loop:.4} s, attack {attack:.4} s; walk {first_walk:.4} -> {arrived_at:.4} s, runattack1 at {attack_at:.4} s, end {end_at:.4} s");
        assert!(first_walk >= run_start - 1e-4 && first_walk < run_start + 2. * dt, "no move before the run step");
        let travel = 120. / 62.5;
        assert!((arrived_at - first_walk - travel).abs() < 3. * dt, "walk time {travel}");
        assert!(arrived_at - first_walk > run_loop, "the run step looped");
        assert!(attack_at - arrived_at < 2. * dt + 1e-4, "runattack1 follows the walk end");
        assert!((end_at - attack_at - attack).abs() < 3. * dt, "runattack1 plays once, then the action ends");
        assert_eq!(pos, to);
        assert!(a.log().iter().any(|l| l.starts_with("906 skill DiabRun charge from")));
    }

    /// The strike rule from table rows (fixture of the installed values).
    #[test]
    fn diab_run_strike_from_rows() {
        let r = |kv: &[(&str, &str)]| kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<String, String>>();
        let skill = r(&[("Param1", "8"), ("Param2", "14"), ("Param3", "5")]);
        let mut monseq: Vec<BTreeMap<String, String>> = (0..22).map(|f| r(&[("sequence", "seq_diablorun"), ("frame", &f.to_string()), ("event", if (5..=13).contains(&f) { "2" } else if f == 18 { "1" } else { "" })])).collect();
        monseq.push(r(&[("sequence", "seq_other"), ("frame", "15"), ("event", "1")]));
        let m2 = r(&[("SizeX", "3"), ("MeleeRng", "3")]);
        let k = diablo_run_strike(&skill, &monseq, "seq_diablorun", &m2).unwrap();
        assert_eq!((k.stop_frame, k.stop_frames, k.event_frame, k.melee_rng, k.size), (14, 8, 18, 3, 3));
        assert!((k.fraction() - 0.5).abs() < 1e-6);
        assert!(diablo_run_strike(&skill, &monseq, "seq_none", &m2).is_err(), "no event 1 -> no strike");
    }

    /// The target is the unit whose disc holds the point, nearest centre first.
    #[test]
    fn diab_run_target_under_the_point() {
        let units = [(1u64, [10., 0., 10.], 3.), (2, [12., 0., 10.], 3.), (3, [40., 0., 40.], 3.)];
        assert_eq!(diab_run_target([11.5, 0., 10.], &units).map(|u| u.0), Some(2));
        assert_eq!(diab_run_target([10., 0., 12.], &units).map(|u| u.0), Some(1));
        assert_eq!(diab_run_target([25., 0., 25.], &units), None);
        assert_eq!(subtile_of([3.9, 0., -0.1]), [1, -1]);
    }

    /// A charge at a registry unit runs to its position
    /// and strikes it once at the runattack1 strike point; a charge with the unit out of reach misses.
    #[test]
    #[ignore]
    fn diab_run_strike_installed() {
        let root = std::env::var("D2R_EXTRACTED").expect("D2R_EXTRACTED");
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(root)).unwrap();
        let mut a = Avatars::load(&mut src).unwrap();
        a.toggle();
        let k = a.diablo_run_strike.expect("strike from the installed tables");
        assert_eq!((k.event_frame, k.melee_rng, k.size), (18, 3, 3));
        let far = [5000f32, 0., 5120.];
        let id = crate::map_units::with_units(|r| {
            let kind = r.add_kind(crate::map_units::UnitKind::hell_bovine());
            r.spawn(kind, far, 0.)
        });
        let hp0 = crate::map_units::unit(id).unwrap().hp;
        let origin = [5000f32, 0., 5000.];
        assert!(matches!(a.cast(DIAB_RUN, origin, far), CastOutcome::Started { .. }));
        assert_eq!(a.charge().and_then(|c| c.target), Some(id));
        let name = sequence_name(DIAB_RUN);
        let steps = a.active_actor().sequence(&name).unwrap().to_vec();
        let mut pos = [origin[0], origin[2]];
        let to = [far[0], far[2]];
        let dt = 1. / 60.;
        let mut t = 0f32;
        let mut strike_at = None;
        while t < 10. && a.busy() {
            a.charge_walk(|_, speed| {
                let d = [to[0] - pos[0], to[1] - pos[1]];
                let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
                let s = speed * dt;
                pos = if l <= s { to } else { [pos[0] + d[0] / l * s, pos[1] + d[1] / l * s] };
                pos == to
            });
            a.set_player([pos[0], 0., pos[1]], false, dt);
            t += dt;
            if strike_at.is_none() && a.charge().is_some_and(|c| c.struck) {
                strike_at = Some(a.active_actor().action_time().unwrap_or(-1.));
            }
        }
        let line = a.log().iter().find(|l| l.starts_with("906 skill DiabRun strike")).cloned().expect("strike line");
        println!("{line}");
        let s = strike_at.expect("struck");
        let expect = steps[2].1 + steps[2].2 * k.fraction();
        assert!(s >= expect - 1e-4 && s < expect + 2. * dt, "strike at {s}, expected {expect}");
        assert!(line.contains("in melee range") && line.contains("hit "), "{line}");
        let u = crate::map_units::unit(id).unwrap();
        assert!(u.hp < hp0 || !u.live(), "the unit took the hit: hp {} -> {}", hp0, u.hp);
        assert_eq!(a.log().iter().filter(|l| l.starts_with("906 skill DiabRun strike")).count(), 1, "one strike per charge");
    }

    #[test]
    fn speed_unit_matches_host_run() {
        assert!((9. * HD_PER_S_PER_VELOCITY - 28.125).abs() < 1e-5);
        assert!((6. * HD_PER_S_PER_VELOCITY - 18.75).abs() < 1e-5);
        assert!((FLAME_CIRCLE_RELEASE_S - 0.32).abs() < 1e-6);
    }

    #[test]
    fn avatar_names_round_trip() {
        for a in AvatarId::ALL {
            assert_eq!(AvatarId::from_name(&a.name().to_lowercase()), Some(a));
            assert_eq!(a.other().other(), a);
        }
    }

    /// Records every original path read (pack input audit).
    struct Recording<'a>(&'a mut dyn AssetSource, Vec<String>);
    impl AssetSource for Recording<'_> {
        fn read(&mut self, p: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
            self.1.push(p.to_string());
            self.0.read(p)
        }
    }

    /// Installed-data probe: every install read of `Avatars::load` (D2R_AVATAR_READS = output
    /// list) and the world heights of each avatar's spine/neck/head bones in the idle and run
    /// clips (chest-height source candidates for orbfly).
    #[test]
    #[ignore]
    fn avatars_reads_and_chest_bones() {
        let root = std::env::var("D2R_EXTRACTED").expect("D2R_EXTRACTED");
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(root)).unwrap();
        let mut rec = Recording(&mut src, Vec::new());
        let a = Avatars::load(&mut rec).unwrap();
        let mut reads = rec.1.clone();
        reads.sort();
        reads.dedup();
        println!("{} distinct install reads", reads.len());
        if let Ok(out) = std::env::var("D2R_AVATAR_READS") {
            std::fs::write(out, reads.join("
") + "
").unwrap();
        }
        for id in AvatarId::ALL {
            let actor = a.actor(id);
            let set = actor.set();
            let (idle, run) = actor.clips();
            let names = set.bone_names();
            for clip in [idle, run] {
                let d = set.duration(clip).unwrap();
                let n = 16;
                let mut sum = vec![[0f32; 3]; names.len()];
                for k in 0..n {
                    let pose = set.pose_matrices(clip, d * k as f32 / n as f32).unwrap();
                    for (i, w) in pose.world.iter().enumerate() {
                        for j in 0..3 {
                            sum[i][j] += w[12 + j] / n as f32;
                        }
                    }
                }
                for (i, nm) in names.iter().enumerate() {
                    let l = nm.to_ascii_lowercase();
                    if ["spine", "chest", "neck", "head", "pelvis", "torso", "rib", "clav"].iter().any(|k| l.contains(k)) {
                        println!("{} {clip} bone {i} {nm}: mean xyz {:.3?}", id.name(), sum[i]);
                    }
                }
            }
        }
    }

    /// Installed-data probe: `D2R_EXTRACTED=<.local/extracted> cargo test -- --ignored avatars_load`.
    #[test]
    #[ignore]
    fn avatars_load_installed_lists_and_casts() {
        let root = std::env::var("D2R_EXTRACTED").expect("D2R_EXTRACTED");
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(root)).unwrap();
        let mut a = Avatars::load(&mut src).unwrap();
        println!("{}", serde_json::to_string_pretty(&a.receipt()).unwrap());
        let sor = a.skills(AvatarId::Sorceress);
        assert_eq!(sor.len(), 30);
        assert_eq!(sor.iter().filter(|s| s.passive).map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Warmth", "Fire Mastery", "Lightning Mastery", "Cold Mastery"]);
        assert!(sor.iter().filter(|s| !s.passive).all(|s| s.clip.as_ref().is_some_and(|c| c.1 == "hth_cast")), "every active Sorceress skill resolves hth_cast");
        assert_eq!(sor.iter().find(|s| s.id == 51).unwrap().icon.as_ref().unwrap().frame, 30);
        let dia = a.skills(AvatarId::Diablo);
        let ids: Vec<u32> = dia.iter().map(|s| s.id).collect();
        assert_eq!(ids, [193, 194, 195, 197, 198, 188, 199]);
        let clip = |id: u32| dia.iter().find(|s| s.id == id).unwrap().clip.clone().map(|c| c.1);
        assert_eq!(clip(195).as_deref(), Some("skill1"));
        assert_eq!(clip(193).as_deref(), Some("cast_start"));
        assert_eq!(clip(194).as_deref(), Some("skill2"));
        assert_eq!(clip(197).as_deref(), Some("skill3"));
        assert_eq!(clip(198).as_deref(), Some("runstart"));
        assert_eq!(dia.iter().find(|s| s.id == 195).unwrap().icon.as_ref().map(|i| (i.frame, i.from_skill)), Some((42, 394)));
        assert!((a.speed_hd_per_s(true) - 28.125).abs() < 1e-4);
        let chest = a.chest_height().expect("Sorceress chest bone");
        assert!((chest - 4.351).abs() < 0.01, "chest {chest}");
        assert_eq!(a.actor(AvatarId::Diablo).set().bone_names().contains(&"chest"), false);
        // Sorceress Fire Bolt: clip plays, cast withheld.
        assert_eq!(a.cast(36, [0.; 3], [10., 0., 0.]), CastOutcome::Withheld { reason: "cast not implemented".into(), clip: Some("hth_cast".into()) });
        assert!(a.busy());
        assert!(matches!(a.cast(37, [0.; 3], [10., 0., 0.]), CastOutcome::Withheld { .. }), "passive");
        a.set_player([0.; 3], false, 10.);
        assert!(!a.busy(), "action ends after its duration");
        a.toggle();
        assert_eq!(a.active(), AvatarId::Diablo);
        // Diablo walks (State_Walk `walk`, monstats Velocity 6 x 2.34375).
        assert!(a.active_actor().walks());
        assert_eq!(a.active_actor().clips(), ("neutral", "walk"));
        assert!((a.speed_hd_per_s(true) - 14.0625).abs() < 1e-4);
        assert_eq!(a.cast(195, [0.; 3], [0., 0., 10.]), CastOutcome::Started { clip: Some("skill1".into()) });
        let p = a.take_casts();
        assert_eq!(p.len(), 1);
        assert_eq!((p[0].skill, p[0].avatar), (195, AvatarId::Diablo));
        a.set_player([0.; 3], false, 10.);
        assert!(matches!(a.cast(197, [0.; 3], [0., 0., 10.]), CastOutcome::Withheld { clip: Some(ref c), .. } if c == "skill3"));
        // DiabLight 193 and DiabRun 198 carry their original step sequences.
        let seq = |id: u32| a.skills(AvatarId::Diablo).iter().find(|s| s.id == id).unwrap().sequence.clone().map(|v| v.into_iter().map(|s| s.clip).collect::<Vec<_>>());
        assert_eq!(seq(193), Some(vec!["cast_start".to_string(), "cast_loop".into()]));
        assert_eq!(seq(198), Some(vec!["runstart".to_string(), "run".into(), "runattack1".into()]));
        assert_eq!(seq(195), None);
        assert!(a.log().iter().any(|l| l == "906 avatar Diablo"));
        assert!(a.log().iter().any(|l| l.starts_with("906 skill DiabWall WITHHELD (cast not implemented)")));
    }
    /// Diablo's on-foot move is his State_Walk `walk` clip at the monster walk speed; the clip
    /// carries the walk step sounds (combined.timelines) and loops; the run clip stays loaded for DiabRun.
    #[test]
    #[ignore]
    fn diablo_walks() {
        let root = std::env::var("D2R_EXTRACTED").expect("D2R_EXTRACTED");
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(&root)).unwrap();
        let mut a = Avatars::load(&mut src).unwrap();
        assert!(!a.active_actor().walks(), "the Sorceress keeps her run");
        a.toggle();
        let actor = a.active_actor();
        assert!(actor.walks());
        assert_eq!(actor.clips(), ("neutral", "walk"));
        let walk = actor.set().duration("walk").unwrap();
        assert!((walk - 0.9333).abs() < 1e-3, "walk clip {walk} s");
        assert!(actor.set().duration("run").is_ok(), "run clip still loaded (DiabRun)");
        assert!((a.speed_hd_per_s(true) - 6. * crate::map_monsters::HD_PER_S_PER_VELOCITY).abs() < 1e-5);
        let tl: Value = serde_json::from_slice(&std::fs::read(std::path::Path::new(&root).join("data/hd/character/enemy/diablo/animation/combined.timelines")).unwrap()).unwrap();
        let ids = |clip: &str| -> Vec<(String, f64)> {
            tl["timelines"][clip]["animationEvents"].as_array().unwrap().iter().filter_map(|e| {
                let v = e["eventParams"].as_array()?.iter().find(|p| p["parameterName"] == "id" || p["parameterName"] == "category")?["value"].clone();
                Some((format!("{} {}", e["type"].as_str()?, v.as_str().map(String::from).unwrap_or(v.to_string())), e["eventTimestamp"].as_f64()?))
            }).collect()
        };
        let w = ids("walk");
        eprintln!("walk events {w:?}; run events {:?}", ids("run"));
        assert!(w.iter().any(|(n, _)| n == "PlaySoundById diablo_walk_step_hd1"), "walk step sound");
        assert!(w.iter().all(|(n, _)| !n.contains("run_step")), "no run step in the walk clip");
    }

    #[test]
    #[ignore]
    fn avatars_footprint_radius() {
        let root = std::env::var("D2R_EXTRACTED").expect("D2R_EXTRACTED");
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(root)).unwrap();
        let mut a = Avatars::load(&mut src).unwrap();
        let sorc = a.footprint_radius_hd().expect("Sorceress footprint");
        a.toggle();
        let dia = a.footprint_radius_hd().expect("Diablo footprint");
        let max = a.max_footprint_radius_hd().expect("max footprint");
        println!("footprint radius HD (idle, 16 samples): Sorceress {sorc:.3} Diablo {dia:.3} max {max:.3}");
        assert!(sorc > 0.2 && sorc < dia, "Sorceress {sorc} < Diablo {dia}");
        assert_eq!(max, dia.max(sorc));
    }

    fn installed_cast_fixture() -> (Avatars, crate::attack::ModeTables) {
        let game = d2r_assets::gamefiles::require();
        let tables = crate::attack::ModeTables::read(|p| game.read(p).map_err(|e| e.to_string())).unwrap();
        let mut src = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
        let a = Avatars::load(&mut src).unwrap();
        assert_eq!(a.active(), AvatarId::Sorceress);
        (a, tables)
    }

    // Before the host applies its effect catalogue, the avatar can only play the clip.
    fn withheld_clip(a: &mut Avatars, result: CastOutcome) -> String {
        let CastOutcome::Withheld { clip: Some(clip), .. } = result else {
            panic!("expected a withheld cast with a clip, got {result:?}");
        };
        assert!(a.take_casts().is_empty(), "a withheld cast must not enqueue an effect");
        clip
    }

    /// Teleport and Chain Lightning without an effect catalogue still play their installed clips.
    /// The gate opens at the classic cycle, a recast restarts the tail and running cuts it.
    #[test]
    #[ignore = "requires installed D2R game files"]
    fn installed_forwarded_cast_rate_teleport_and_chain_lightning() {
        let (mut a, tables) = installed_cast_fixture();
        let dt = 1.0 / 60.0;
        let at = [0.0f32; 3];
        let target = [10.0f32, 0.0, 10.0];
        let mut report = Vec::new();
        for (skill, fcr, action, cycle, rate) in [(54u32, 70u32, 5u32, 9u32, 368.0f32 / 256.0), (54, 0, 7, 13, 1.0), (53, 0, 7, 19, 1.0), (53, 70, 5, 14, 368.0 / 256.0)] {
            let timing = tables.spell_timing_with_fallback(1, skill, "hth", Some(fcr)).unwrap();
            assert_eq!((timing.action_ticks, timing.cycle_ticks, timing.hd_rate), (action, cycle, Some(rate)), "skill {skill} {fcr}% FCR");
            let (action_s, cycle_s) = (timing.action_s, timing.cycle_s);
            // Settle any earlier clip.
            for _ in 0..200 {
                a.set_player(at, false, dt);
            }
            assert!(a.active_actor().action().is_none());
            let started = a.cast_with_timing(skill, at, target, Some(timing), false);
            let clip = withheld_clip(&mut a, started);
            let duration = a.active_actor().set().duration(&clip).unwrap();
            assert_eq!(a.active_actor().forwarded_rate(), Some(rate), "skill {skill} {clip}");
            let (mut t, mut free_at, mut end_at) = (0.0f32, None, None);
            while t < 3.0 {
                a.set_player(at, false, dt);
                t += dt;
                if free_at.is_none() && !a.busy() {
                    free_at = Some(t);
                }
                if a.active_actor().action().is_none() {
                    end_at = Some(t);
                    break;
                }
            }
            let (free_at, end_at) = (free_at.unwrap(), end_at.unwrap());
            let wall = (duration / rate).max(cycle_s);
            report.push(format!("skill {skill} {fcr}% FCR {clip} {duration:.4} s: free {free_at:.4} s (cycle {cycle_s:.4}), clip end {end_at:.4} s (HD/rate {wall:.4}), action {action_s:.4}"));
            assert!((free_at - cycle_s).abs() <= dt + 1e-4, "skill {skill}: gate opens at the classic cycle: {free_at} vs {cycle_s}");
            assert!((end_at - wall).abs() <= dt + 1e-4, "skill {skill}: the HD clip plays to its own end: {end_at} vs {wall}");
        }
        // A recast during the tail starts at once; locomotion cuts the tail.
        let timing = || tables.spell_timing(1, 54, "hth", Some(70)).unwrap();
        let first = a.cast_with_timing(54, at, target, Some(timing()), false);
        let clip = withheld_clip(&mut a, first);
        let mut t = 0.0;
        while a.busy() {
            a.set_player(at, false, dt);
            t += dt;
        }
        assert!(a.active_actor().classic_cycle_done(), "the tail plays after {t:.3} s");
        let serial = a.active_actor().action_serial();
        let recast = a.cast_with_timing(54, at, target, Some(timing()), false);
        assert_eq!(withheld_clip(&mut a, recast), clip);
        assert_ne!(a.active_actor().action_serial(), serial, "the recast restarted the clip");
        assert!(!a.log().iter().rev().take(3).any(|l| l.contains("a cast clip is playing")), "{:?}", &a.log()[a.log().len().saturating_sub(3)..]);
        while a.busy() {
            a.set_player(at, false, dt);
        }
        assert!(a.active_actor().action().is_some());
        a.set_player([1.0, 0.0, 1.0], true, dt);
        assert!(a.active_actor().action().is_none(), "running cuts the tail");
        assert!(a.log().iter().any(|l| l.contains("906 cast-rate skill Teleport (54)") && l.contains("forwarded rate 1.43")), "{:?}", a.log().iter().filter(|l| l.contains("cast-rate")).collect::<Vec<_>>());
        for line in report {
            println!("cast-rate {line}");
        }
    }

    /// Fire Ball uses the accepted actor action. Its installed HD release marker samples the hand,
    /// while the first live missile tick follows the connected SC action on the cast clock.
    /// Reuse this catalogue for Chain Lightning's ticker, Teleport and action replacement.
    #[cfg(feature = "map-particles")]
    #[test]
    #[ignore = "requires installed D2R files and the process-global cast catalogue and clock, run with --test-threads=1"]
    fn installed_forwarded_cast_rate_fire_ball_release() {
        use crate::classfx::fire_ball::{ID, MISSILE};
        use crate::map_particles::{Catalogue, ParticleFrameStats, ParticleStreamer, cast, castapi};
        use crate::map_player_hit::{server_owned_resources, set_server_owned_resources};

        let _waits = crate::runcast::WAIT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (mut a, tables) = installed_cast_fixture();
        let root = std::path::PathBuf::from(std::env::var_os("D2R_ROOT").expect("D2R_ROOT"));
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|e| e.to_string());
        let plan = cast::plan(&read, ID).unwrap();
        assert_eq!(plan.missile, MISSILE);
        assert_eq!(plan.program, "data/hd/vfx/particles/missiles/fireball/vfx_fireball_trail.particles");
        let timelines = cast::json_of(&read, cast::SORC_TIMELINES).unwrap();
        let marker = cast::clip_release(&timelines, "hth_cast").unwrap();
        assert_eq!(marker.bone, "L_weapon_attach");

        // Bind in memory from GameFiles and use the host's admission path, including row validation.
        assert!(crate::prepared::packaging::direct::direct_pvm_on());
        let mut catalogue = Catalogue { effects: BTreeMap::new() };
        cast::Pending::build(&mut catalogue, &root).expect("installed cast catalogue").install();
        cast::status(ID).expect("Fire Ball effect");
        assert!(crate::classfx::uses_actor_release(ID));
        cast::apply(&mut a);
        let mut streamer = ParticleStreamer::new(std::sync::Arc::new(catalogue), BTreeMap::new()).unwrap();

        // As in the connected client, no local mana pool or rank decides whether the missile releases.
        struct RestoreResources(bool);
        impl Drop for RestoreResources {
            fn drop(&mut self) {
                set_server_owned_resources(self.0);
            }
        }
        let _resources = RestoreResources(server_owned_resources());
        set_server_owned_resources(true);
        let view = glam::Mat4::IDENTITY.to_cols_array();
        let projection = glam::Mat4::from_scale(glam::Vec3::splat(1.0 / 256.0)).to_cols_array();
        let (at, target) = ([129., 0., 129.], [129., 0., 159.]);
        let dt = 1.0 / 60.0;
        cast::advance_clock(0.);
        a.set_player(at, false, 0.);
        // SOSCHTH has 14 frames at speed 256 and its action at frame 7.
        for (fcr, action, cycle, step) in [(0, 7u32, 13, 256), (70, 5, 9, 368), (125, 5, 8, 412)] {
            let timing = tables.spell_timing(1, ID, "hth", Some(fcr)).unwrap();
            let rate = step as f32 / 256.;
            assert_eq!((timing.action_ticks, timing.cycle_ticks, timing.hd_rate), (action, cycle, Some(rate)), "{}", timing.source);
            let action_s = action as f32 / GAME_FRAMES_PER_S;
            let start = cast::clock(f64::NAN);
            let result = a.cast_with_timing(ID, at, target, Some(timing), false);
            assert!(matches!(&result, CastOutcome::Started { clip: Some(c) } if c == "hth_cast"), "{result:?}");
            assert_eq!(a.active_actor().forwarded_rate(), Some(rate));
            let [(cast, stamp)]: [_; 1] = a.take_casts_with_actions().try_into().unwrap();
            assert_eq!((cast.avatar, cast.skill, cast.release_delay_s), (a.active(), ID, action_s));
            assert_eq!(stamp.unwrap(), a.active_actor().action_stamp().unwrap());
            cast::attach_actor_cast(&mut streamer, &root, &a, &cast, stamp);
            assert_eq!(crate::runcast::waits(), 1);

            // Count only the missile's Spawn (first live program tick), never the press-time caster overlay.
            let due_frame = (action * 60).div_ceil(25);
            let mut spawns = Vec::new();
            for frame in 1u32..=60 {
                cast::advance_clock(dt);
                a.set_player(at, false, dt);
                cast::release_due(&mut streamer, &root, &a);
                assert_eq!(crate::runcast::waits(), usize::from(frame < due_frame), "{fcr}% FCR frame {frame}");
                let now = cast::clock(f64::NAN);
                streamer.select(now, &view, &projection, &mut ParticleFrameStats::default());
                for event in castapi::take_missile_events() {
                    if event.kind != castapi::MissileEventKind::Spawn || event.missile != MISSILE {
                        continue;
                    }
                    let fx = streamer.casts.iter().find(|f| f.serial() == event.id).expect("live Fire Ball");
                    assert_eq!(fx.report.program, plan.program);
                    assert_eq!(fx.report.release.as_ref(), Some(&marker));
                    assert_eq!(fx.report.live_ticks, 1);
                    let elapsed = now - start;
                    assert!((0.0..f64::from(dt)).contains(&(elapsed - f64::from(action_s))), "{fcr}% FCR: spawn at {elapsed} s, action {action_s} s");
                    spawns.push(frame);
                    println!("cast-rate Fire Ball {fcr}% FCR frame {frame} spawn {elapsed:.4} s, action {action_s:.4} s, HD marker {:.4} s", marker.time);
                }
            }
            assert_eq!(spawns, [due_frame], "{fcr}% FCR: exactly one spawn on the first frame due");
            cast::clear_class_casts(&mut streamer);
            streamer.select(cast::clock(f64::NAN), &view, &projection, &mut ParticleFrameStats::default());
            castapi::take_missile_events();
        }
        super::cast_release::check_releases(&mut a, &tables, &mut streamer, &root, &marker);
    }
}
