//! Sorceress state skills as castapi skills: Energy Shield (58), Frozen Armor (40),
//! Shiver Armor (50), Chilling Armor (60) and Enchant (52), from the installed tables.
//!
//! Chain ([`buff_plan`]):
//! - skills.txt row: `aurastate` (the state), `auralencalc` (duration in 25 Hz frames), `castoverlay` (caster overlay,
//!   played by the framework: on the caster from the cast start, isRunning for the cast clip).
//! - states.txt row of the state: `overlay1` = the overlay drawn on the unit while the state lasts
//!   (data/hd/overlays/<class>/<name>.json -> one program, `hardKillOnDestroy`); `castoverlay` = the overlay played
//!   once when the state is applied (Enchant).
//!
//! The Energy Shield orb port follows a reference recording of energyshield_Overlay.particles on the actor
//! root with an identity overlay transform, starting at release (0.333 s). It shares the light_cast_2 caster.
//! The armors and Enchant use the same chain from installed tables without validated visual references.
//!
//! castapi mapping: the state overlay is a [`EffectUnit`] whose motion is [`Follow`] (the avatar root of
//! `buff::set_avatar_root`, the scene hook); `life_s` = the state duration with `running_for_life`
//! (effect.isRunning while the state lasts) and `hide_at_end` = hardKillOnDestroy; a recast of the same skill
//! ends the running instances first ([`CastSkill::replaces_running`]). Pack host: `Still` (identity owner,
//! always running, the old buff pack settings).
//!
//! Host policies and open differences (console line of the first cast of each program):
//! - start: the state starts at the cast release (reference clip: orb from the release); level 1 (AUTHORED).
//! - duration: `lnXY` = ParamX + (lvl - 1) * ParamY frames at 25 Hz; in this form other skills' levels are 0 (the
//!   viewer has no other skill levels, AUTHORED). Energy Shield 3600 frames = 144 s; armors 3600 = 144 s.
//! - attach: the overlay owner follows the avatar root (position, yaw about +Y); owner velocity = the root's
//!   displacement over the viewer clock; the entity root rotation of the actor is not applied (HYPOTHESIS, as
//!   the cast casters). Without the hook it stays at the cast origin with the cast facing.
//! - live program for the whole state (the reference clip looped a 3 s capture: difference listed).
//! - recast or a cast of the same states.txt group ends the running overlays: soft stop when the
//!   overlay definition has hardKillOnDestroy false (effect.isRunning false, born particles run out,
//!   HYPOTHESIS, [`SOFT_STOP_RULE`]), released at once when true; `D2R_SOFT_STOP=0` cuts all.
//! - not drawn: hit overlays (energyshieldhit_*, *armor_hit: need attacks, no monsters), Chilling Armor bolts
//!   (need attackers), Enchant weapon colour (states itemtrans cred on the weapon: item colour path not ported),
//!   the Energy Shield gold Standard-mesh pass if packaging omits it (report line).
use super::super::buff::{avatar_motion, avatar_root, AvatarRoot};
use super::super::cast::{caster_plan, tsv_rows, CasterPlan, Creation, MissilePlan, Read, SKILLS_TXT};
use super::blizzard::Still;
use super::{unit_sub, CastInput, CastSkill, CastTicker, EffectMotion, TickCtx, TickOut, EffectUnit};
use crate::map_avatar::AvatarId;
use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Shatter port: frozen deaths -> icebreak missiles.
#[path = "shatter.rs"]
pub mod shatter;
/// Whirlwind / Berserk state durations (SOURCE SkillBar.cpp, Barbarian rows only).
#[path = "barb_state.rs"]
pub(crate) mod barb_state;
/// The authored screen-aligned / lit pack of the overlay dust program (Leap landing, Siege Beast Stomp).
#[path = "dust.rs"]
pub(crate) mod dust;

pub const STATES_TXT: &str = "data/global/excel/states.txt";
pub const OVERLAY_TXT: &str = "data/global/excel/overlay.txt";
/// Skill level (AUTHORED: the viewer has no character level).
pub const LEVEL: i32 = 1;
pub const OFF_STATE: &str = "turned off by D2R_BUFF=0";
/// Recast label (castapi `replaces_running`).
pub const RECAST: &str = "UNRESOLVED: a recast replaces the running state (classic state refresh); whether the overlay restarts is not stated by any page";

const COMMON: [&str; 3] = [
    "installed tables: skills.txt (aurastate, auralencalc, castoverlay), states.txt (overlay1, castoverlay), data/hd/overlays/sorceress/*.json",
    "Skill casts (caster overlay port)",
    "shared light_cast_2 caster overlay reference",
];

/// One state skill of this module.
pub struct State {
    pub id: u32,
    pub sources: &'static [&'static str],
}

pub static ENERGY_SHIELD: State = State {
    id: 58,
    sources: &[
        "Energy Shield",
        "orb package (identity overlay transform at the actor root from release)",
        "stored-mip reference recording from cardinal views (1080p60)",
        "Energy Shield release timing (0.333 s)",
        COMMON[0],
        COMMON[1],
        COMMON[2],
    ],
};
pub static FROZEN_ARMOR: State = State { id: 40, sources: &["Frozen Armor (no validated visual reference: new work from the tables)", COMMON[0], COMMON[1]] };
pub static SHIVER_ARMOR: State = State { id: 50, sources: &["Shiver Armor (no validated visual reference: new work from the tables)", COMMON[0], COMMON[1]] };
pub static CHILLING_ARMOR: State = State { id: 60, sources: &["Chilling Armor (no validated visual reference: new work from the tables)", COMMON[0], COMMON[1]] };
pub static ENCHANT: State = State { id: 52, sources: &["Enchant (no validated visual reference: new work from the tables)", COMMON[0], COMMON[1]] };

/// Every state skill of this module (registry lines).
pub const STATE_SKILLS: [u32; 5] = [58, 40, 50, 60, 52];

/// The table plan of each state skill at the last [`CastSkill::plan`] call (viewer start), read by `spawn`.
static PLANS: Mutex<BTreeMap<u32, BuffPlan>> = Mutex::new(BTreeMap::new());
/// The states.txt group of each state skill at the last `plan` call (None: the skill's cast removes no group).
static GROUPS: Mutex<BTreeMap<u32, Option<StateGroup>>> = Mutex::new(BTreeMap::new());

/// `D2R_STATE_GROUP=0` turns the group replacement off (each armour then runs on its own).
pub const STATE_GROUP_ENV: &str = "D2R_STATE_GROUP";
pub fn state_group_on() -> bool {
    !std::env::var(STATE_GROUP_ENV).is_ok_and(|v| v.trim() == "0")
}
/// skills.txt `srvdofunc` of SOURCE `SKILLS_SrvDo018_DefensiveBuff` (classic D2MOO 2eef3a65 SkillSor.cpp), the server
/// start of Frozen / Shiver / Chilling Armor (and Bone / Cyclone Armor): before the new state it calls
/// `SKILLS_RemoveStatesInGroup(pUnit, nAuraState, 1)`.
pub const DEFENSIVE_BUFF_SRVDO: i32 = 18;
/// Label of the group replacement (console, reports).
pub const STATE_GROUP_RULE: &str = "SOURCE SKILLS_SrvDo018_DefensiveBuff -> SKILLS_RemoveStatesInGroup(nAuraState, 1): every state of the unit whose states.txt group equals the new aurastate's group is toggled off and its stat list expired; the expire runs the remove callback SKILLS_CurseStateCallback_DefensiveBuff (SUNITEVENT_Unregister of the state's events, STATES_ToggleState off)";

/// The states.txt group a cast of this skill clears (SOURCE `SKILLS_RemoveStatesInGroup`).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct StateGroup {
    /// states.txt `group` of the skill's aurastate (non-zero).
    pub group: i32,
    /// Every other skills.txt row whose aurastate is in the same group: (`*Id`, `skill`, `aurastate`). A cast of
    /// this skill ends their running states (`bIncludeState` 1 also ends its own: castapi `replaces_running`).
    pub others: Vec<(u32, String, String)>,
}

/// The group rule of skills.txt row `s`: `srvdofunc` 18 (`SKILLS_SrvDo018_DefensiveBuff`, the only caller of
/// `SKILLS_RemoveStatesInGroup` in the pinned SkillSor.cpp) and an aurastate whose states.txt `group` is non-zero
/// (`if (pStatesTxtRecord && pStatesTxtRecord->wGroup)`). None otherwise.
pub fn state_group(skills: &[BTreeMap<String, String>], states: &[BTreeMap<String, String>], s: &BTreeMap<String, String>) -> Option<StateGroup> {
    if int_of(s, "srvdofunc") != Some(DEFENSIVE_BUFF_SRVDO) {
        return None;
    }
    let group_of = |state: &str| states.iter().find(|r| r.get("state").is_some_and(|v| v.eq_ignore_ascii_case(state))).and_then(|r| int_of(r, "group")).filter(|g| *g != 0);
    let group = group_of(s.get("aurastate").filter(|v| !v.is_empty())?)?;
    let own = int_of(s, "*Id");
    let others = skills
        .iter()
        .filter(|r| int_of(r, "*Id") != own)
        .filter_map(|r| {
            let st = r.get("aurastate").filter(|v| !v.is_empty())?;
            if group_of(st) != Some(group) {
                return None;
            }
            Some((u32::try_from(int_of(r, "*Id")?).ok()?, r.get("skill").cloned().unwrap_or_default(), st.clone()))
        })
        .collect();
    Some(StateGroup { group, others })
}
fn group_plan(read: Read, skill: u32) -> std::result::Result<Option<StateGroup>, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let states = tsv_rows(&read(STATES_TXT)?);
    let s = skills.iter().find(|r| int_of(r, "*Id") == Some(skill as i32)).ok_or(format!("skills.txt has no row {skill}"))?;
    Ok(state_group(&skills, &states, s))
}

/// The newest cast holding each states.txt group (group -> serial). A hit watch whose serial is no longer its
/// group's holder was ended by a later cast of the group.
static GROUP_HOLDER: Mutex<BTreeMap<i32, u64>> = Mutex::new(BTreeMap::new());
static GROUP_SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
/// A new cast of a group skill takes its group (the earlier holder's state ends). Returns the cast's serial.
pub fn take_group(group: i32) -> u64 {
    let serial = GROUP_SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut g) = GROUP_HOLDER.lock() {
        g.insert(group, serial);
    }
    serial
}
/// The cast `serial` still holds `group`.
pub fn holds_group(group: i32, serial: u64) -> bool {
    GROUP_HOLDER.lock().map_or(true, |g| g.get(&group).is_none_or(|s| *s == serial))
}
/// reset (reset key, AUTHORED test feature): no cast holds a states.txt group any more (the start value).
/// Returns how many holders were forgotten.
pub fn reset_groups() -> usize {
    GROUP_HOLDER.lock().map(|mut g| std::mem::take(&mut *g).len()).unwrap_or(0)
}

/// The console line when the cast hook drops the ticker of a state ended by a later cast of its states.txt
/// group (the same line as the hit watch's own guard in [`HitTicker`]). None when `new_skill` clears no group.
pub fn group_end_line(new_skill: u32, ended: &str) -> Option<String> {
    let g = GROUPS.lock().ok()?.get(&new_skill).cloned().flatten()?;
    state_group_on().then(|| format!("906 sorccold {ended}: state ended by a later cast of states.txt group {} ({STATE_GROUP_RULE}; off: {STATE_GROUP_ENV}=0)", g.group))
}

/// `D2R_SOFT_STOP=0` cuts every ended overlay at once.
pub const SOFT_STOP_ENV: &str = "D2R_SOFT_STOP";
pub fn soft_stop_on() -> bool {
    !std::env::var(SOFT_STOP_ENV).is_ok_and(|v| v.trim() == "0")
}
/// Label of the end rule of a running overlay that a later cast ends (recast or states.txt group).
pub const SOFT_STOP_RULE: &str = "original behaviour (entity removal to the original VFX soft stop, original bytes under declared services): an HD effect entity removed with hardKillOnDestroy false and a valid owner moves to a new entity with effect.isRunning false, born particles finish by the program; hardKillOnDestroy true is released at once. HYPOTHESIS: the state removed by the later cast removes its overlay entity in that frame, live delay field = the constructor default (no delay), the run-out stays on the owner (attachment transfer UNRESOLVED)";

/// `hardKillOnDestroy` of every overlay program read from an HD overlay definition (cast `caster_plan`,
/// the reader of every caster, state and castoverlay definition), by lower-case program path.
static HARD_KILL: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());
pub fn note_hard_kill(program: &str, hard: bool) {
    if let Ok(mut g) = HARD_KILL.lock() {
        g.insert(program.to_ascii_lowercase(), hard);
    }
}
pub fn hard_kill_of(program: &str) -> Option<bool> {
    HARD_KILL.lock().ok()?.get(&program.to_ascii_lowercase()).copied()
}

/// How a running instance ends when a later cast ends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndMode {
    /// Released at once (hardKillOnDestroy true, no overlay definition known, or the switch off).
    Cut,
    /// effect.isRunning false from now, born particles run out.
    SoftStop,
}
/// The end rule from the definition's `hardKillOnDestroy` (None = no overlay definition: cut, as before).
pub fn end_mode_of(hard_kill: Option<bool>, on: bool) -> EndMode {
    if on && hard_kill == Some(false) { EndMode::SoftStop } else { EndMode::Cut }
}
/// [`end_mode_of`] for a program (registry + switch).
pub fn end_mode(program: &str) -> EndMode {
    end_mode_of(hard_kill_of(program), soft_stop_on())
}

impl CastSkill for State {
    fn id(&self) -> u32 {
        self.id
    }
    fn sources(&self) -> &'static [&'static str] {
        self.sources
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some(("D2R_BUFF", OFF_STATE))
    }
    /// Top plan = the state overlay (else the state cast overlay); the state cast overlay as a unit sub-plan; the
    /// skill's caster overlay for the framework.
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        let b = buff_plan(read, self.id)?;
        let top = plan_of_buff(&b);
        // The group rule; a table error only drops the rule (one line), not the skill.
        let group = group_plan(read, self.id).unwrap_or_else(|e| {
            println!("906 sorccold {}: state group rule WITHHELD ({e})", b.name);
            None
        });
        if let Ok(mut g) = GROUPS.lock() {
            g.insert(self.id, group);
        }
        if let Ok(mut g) = PLANS.lock() {
            g.insert(self.id, b);
        }
        Ok(top)
    }
    fn pack_host(&self, _plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
        // The old buff pack settings: reference seed and slot rule, reference stubs, no missile clock.
        let sim = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() };
        Some(crate::prepared::packaging::SimulationHost(Arc::new(Still { sim })))
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        let plan = PLANS.lock().ok().and_then(|g| g.get(&self.id).cloned());
        // CL1.skill-52: the Enchant state's stats start at the cast release (map_units::enchant).
        if crate::skill_identity::retail(self.id) && self.id == crate::map_units::enchant::SKILL_ID && plan.is_some() {
            crate::map_units::enchant::note_cast(cast.release.time);
        }
        // Frozen Armor's state units at the skill rank (None: this path).
        Some(plan.ok_or_else(|| format!("skill {} plan not read at viewer start", self.id)).map(|b| crate::classfx::frozen_armor::units(&b, cast, avatar_root()).unwrap_or_else(|| units_of_buff(&b, cast, avatar_root()))))
    }
    fn replaces_running(&self) -> Option<&'static str> {
        Some(RECAST)
    }
    /// Hit overlays: a state with a hit event watches monster's PlayerAttacked events
    /// for the state duration ([`HitTicker`]). `D2R_HIT=0` turns them off.
    fn ticker(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        // Every cast of a group skill takes its group first (also when it has no hit watch), so the earlier
        // armour's hit watch ends here.
        let group = self.group().filter(|_| state_group_on()).map(|g| (g.group, take_group(g.group)));
        let plan = PLANS.lock().ok().and_then(|g| g.get(&self.id).cloned());
        // Frozen Armor's rank defence state and gated hit watch (None: this path).
        if let Some(own) = crate::classfx::frozen_armor::ticker(self.id, plan.as_ref(), cast, group) {
            return own;
        }
        if std::env::var(HIT_ENV).is_ok_and(|v| v == "0") {
            return None;
        }
        let b = plan?;
        let hit = b.hit.clone()?;
        Some(Box::new(HitTicker::new(&b, hit, cast).in_group(group)))
    }
    /// The other state skills of the group (their running overlays and tickers end at this cast).
    fn ends_other_running(&self) -> Vec<u32> {
        if !state_group_on() {
            return Vec::new();
        }
        self.group().map(|g| g.others.iter().map(|o| o.0).collect()).unwrap_or_default()
    }
}

impl State {
    /// The group rule read at the last `plan` call.
    pub fn group(&self) -> Option<StateGroup> {
        GROUPS.lock().ok().and_then(|g| g.get(&self.id).cloned()).flatten()
    }
}

/// The castapi plan of a state skill: overlay program (top), state cast overlay (unit sub), caster overlay.
pub fn plan_of_buff(b: &BuffPlan) -> MissilePlan {
    let row = |o: &CasterPlan, missile: String| MissilePlan {
        skill: b.skill,
        skill_name: b.name.clone(),
        creation: Creation::Single,
        missile,
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames: b.frames as f32,
        accel: 0,
        light: None,
        explosion: None,
        always_explode: false,
        entity: o.definition.clone(),
        program: o.program.clone(),
        offset: o.offset,
        programs: Vec::new(),
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    };
    // Bundle keys "1137<state>_overlay" / "1137<state>_castoverlay" (no missiles.txt row: sound finds none).
    let overlay = b.overlay.as_ref().map(|o| row(o, format!("{}_overlay", b.state.to_ascii_lowercase())));
    let state_cast = b.state_cast.as_ref().map(|o| row(o, format!("{}_castoverlay", b.state.to_ascii_lowercase())));
    let mut top = match (overlay, state_cast) {
        (Some(mut o), Some(c)) => {
            if !o.program.eq_ignore_ascii_case(&c.program) {
                o.subs.push(unit_sub(c));
            }
            o
        }
        (Some(o), None) | (None, Some(o)) => o,
        (None, None) => unreachable!("buff_plan refuses a state without an overlay"),
    };
    // Hit overlays as unit sub-plans (bound at start, started by the ticker): keys "1137<state>_hit<i>".
    if let Some(h) = b.hit.as_ref() {
        for (i, o) in h.overlays.iter().enumerate() {
            if !top.all().iter().any(|p| p.program.eq_ignore_ascii_case(&o.program)) {
                top.subs.push(unit_sub(row(o, format!("{}_hit{i}", b.state.to_ascii_lowercase()))));
            }
        }
    }
    top.caster = b.caster.clone();
    top.caster_withheld = b.caster_withheld.clone();
    top
}

/// Owner motion of a state overlay: the avatar root of this frame minus the unit anchor, the avatar yaw about +Y,
/// the root's velocity. Another avatar's root (switch) keeps the caster's last root at rest.
pub struct Follow {
    pub anchor: [f32; 3],
    /// The caster's avatar (the active one at the cast); None = the hook was not installed at the cast.
    pub avatar: Option<AvatarId>,
    /// The caster's last root (position, yaw); starts at the cast origin with the cast facing.
    last: Mutex<([f32; 3], f32)>,
}
impl Follow {
    pub fn new(anchor: [f32; 3], yaw: f32, root: Option<AvatarRoot>) -> Self {
        let (at, yaw) = root.map_or((anchor, yaw), |r| (r.at, r.yaw));
        Self { anchor, avatar: root.map(|r| r.avatar), last: Mutex::new((at, yaw)) }
    }
    /// (position, yaw, velocity) of the caster's root now.
    fn root(&self) -> ([f32; 3], f32, [f32; 3]) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        match avatar_motion() {
            Some((r, v)) if self.avatar.map_or(true, |a| a == r.avatar) => {
                *last = (r.at, r.yaw);
                (r.at, r.yaw, v)
            }
            _ => (last.0, last.1, [0.0; 3]),
        }
    }
}
impl EffectMotion for Follow {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let (at, yaw, v) = self.root();
        let speed = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        let dir = if speed > 1e-6 { v.map(|c| c / speed) } else { [yaw.sin(), 0.0, yaw.cos()] };
        (std::array::from_fn(|j| at[j] - self.anchor[j]), dir)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        let v = self.root().2;
        (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        let (s, c) = (self.root().1 * 0.5).sin_cos();
        Some([0.0, s, 0.0, c])
    }
    /// A state overlay is attached to the caster's avatar, which a Teleport warps.
    fn warps_with_player(&self) -> bool {
        true
    }
}

/// `D2R_ENCHANT_TARGET=0`
/// restores the former self-only Enchant anchor (`cast.origin` / `Follow`).
pub const ENCHANT_TARGET_ENV: &str = "D2R_ENCHANT_TARGET";
pub fn enchant_target_on() -> bool {
    std::env::var(ENCHANT_TARGET_ENV).map_or(true, |v| v.trim() != "0")
}

static ENCHANT_TARGET: Mutex<Option<(u8, u32)>> = Mutex::new(None);

/// Record the typed unit target `(unit_type, unit_id)` of the local Enchant (52) cast just sent
/// (`None` for a ground / self cast). Consumed once by [`units_of_buff`].
pub fn note_enchant_target(target: Option<(u8, u32)>) {
    *ENCHANT_TARGET.lock().unwrap_or_else(|e| e.into_inner()) = target;
}

fn take_enchant_target() -> Option<(u8, u32)> {
    let target = ENCHANT_TARGET.lock().unwrap_or_else(|e| e.into_inner()).take();
    enchant_target_on().then_some(target).flatten()
}

fn external_unit_pose(unit_id: u32) -> Option<([f32; 3], f32)> {
    #[cfg(feature = "map-viewer")]
    {
        crate::map_external_units::with_external_units(|store| {
            store.iter().find_map(|(key, u)| {
                ((key & 0xFFFF_FFFF) as u32 == unit_id).then_some((u.pos, u.facing.unwrap_or(0.0)))
            })
        })
    }
    #[cfg(not(feature = "map-viewer"))]
    {
        let _ = unit_id;
        None
    }
}

/// Follows an external server unit (e.g. owned mercenary/pet) in `ExternalUnits` by its
/// server unit id so Enchant swirls stay on the merc rather than the local player.
pub struct FollowExternal {
    unit_id: u32,
    anchor: [f32; 3],
    last: Mutex<([f32; 3], f32)>,
}

impl FollowExternal {
    pub fn new(unit_id: u32, anchor: [f32; 3], facing: f32) -> Self {
        Self { unit_id, anchor, last: Mutex::new((anchor, facing)) }
    }
    fn pose(&self) -> ([f32; 3], f32) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(live) = external_unit_pose(self.unit_id) {
            *last = live;
        }
        *last
    }
}

impl EffectMotion for FollowExternal {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let (at, facing) = self.pose();
        (std::array::from_fn(|j| at[j] - self.anchor[j]), [facing.cos(), 0.0, facing.sin()])
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn warps_with_player(&self) -> bool {
        false
    }
}

/// The units of one cast: the state overlay (following the avatar for the state duration) and the state cast
/// overlay (once, on the unit); the framework adds the caster overlay. Policies ride on the first unit.
pub fn units_of_buff(b: &BuffPlan, cast: &CastInput, root: Option<AvatarRoot>) -> Vec<EffectUnit> {
    let release = cast.release.time.max(0.0);
    let yaw = cast.facing[0].atan2(cast.facing[2]);
    let enchant_target = (crate::skill_identity::retail(b.skill) && b.skill == 52).then(take_enchant_target).flatten();
    let (anchor, motion): ([f32; 3], Arc<dyn EffectMotion>) = match enchant_target {
        Some((1, unit_id)) => {
            let (at, facing) = external_unit_pose(unit_id).unwrap_or((cast.target, yaw));
            (at, Arc::new(FollowExternal::new(unit_id, at, facing)))
        }
        Some((0, _)) => (cast.target, Arc::new(super::Fixed { dir: cast.facing })),
        _ => (cast.origin, Arc::new(Follow::new(cast.origin, yaw, root))),
    };
    let unit = |o: &CasterPlan, life_s: f32, hide: bool| EffectUnit {
        missile: None,
        program: o.program.clone(),
        anchor,
        delay_s: release,
        life_s,
        offset: o.offset,
        track: None,
        missile_frames: None,
        motion: motion.clone(),
        running_for_life: true,
        hide_at_end: hide,
        light: true,
        label: b.name.clone(),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    };
    let mut out = Vec::new();
    if let Some(o) = b.overlay.as_ref() {
        out.push(unit(o, b.duration_s(), o.hard_kill_on_destroy));
    }
    if let Some(o) = b.state_cast.as_ref() {
        // Once at the state start: running for the cast clip (as a caster overlay), then to its own end.
        out.push(unit(o, cast.clip_s, false));
    }
    let hook = if root.is_some() { "follows the avatar root (buff set_avatar_root scene hook)" } else { "avatar root hook not installed: stays at the cast origin" };
    let (start, duration) = if crate::skill_identity::retail(b.skill) && b.skill == ELDRITCH_BLAST {
        (
            format!("PORT start: the cast release {release} s ({})", cast.clip),
            format!("PORT duration: auralencalc {} = {} frames = {} s", b.formula, b.frames, b.duration_s()),
        )
    } else {
        (
            format!("PORT start: the cast release {release} s ({}); AUTHORED level {LEVEL}", cast.clip),
            format!("PORT duration: auralencalc {} = {} frames = {} s; AUTHORED other skill levels 0", b.formula, b.frames, b.duration_s()),
        )
    };
    let policies = vec![
        format!("PORT chain: skills.txt aurastate {} -> states.txt overlay1 {} / castoverlay {}", b.state, b.overlay.as_ref().map_or("none".into(), |o| format!("{} -> {} (hardKillOnDestroy {})", o.overlay, o.program, o.hard_kill_on_destroy)), b.state_cast.as_ref().map_or("none".into(), |o| format!("{} -> {}", o.overlay, o.program))),
        start,
        duration,
        format!("HYPOTHESIS attach: overlay owner {hook}, yaw about +Y, owner velocity from the root over the viewer clock; entity root rotation not applied"),
        format!("AUTHORED state cast overlay: isRunning for the cast clip {} s, then to its own end, at most {} s more", cast.clip_s, super::super::cast::AFTER_RANGE_CAP_S),
        "difference: live program for the whole state (the reference Energy Shield clip looped a 3 s capture)".into(),
        format!("{RECAST}; the armors do not remove each other (UNRESOLVED)"),
        format!("not drawn: {}", if b.not_drawn.is_empty() { "nothing".to_string() } else { b.not_drawn.join("; ") }),
    ];
    if let Some(first) = out.first_mut() {
        first.policies = policies;
    }
    out
}

fn int_of(r: &BTreeMap<String, String>, k: &str) -> Option<i32> {
    r.get(k).map(|v| v.trim()).filter(|v| !v.is_empty()).and_then(|v| v.parse().ok())
}

/// Viewer hold of a state without expiry (10 minutes at 25 Hz).
pub const NO_EXPIRY_FRAMES: i32 = 25 * 600;

const ELDRITCH_BLAST: u32 = 384;
const ELDRITCH_BLAST_CALC: &str = "par3 + skill('Psychic Ward'.blvl) * par4";

/// Inputs from a `skills.txt` row needed to evaluate `auralencalc` at any skill level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillDurationCalc {
    pub formula: String,
    pub params: [i32; 8],
    pub emin: i32,
    pub emax: i32,
    pub emin_lev: [i32; 5],
    pub emax_lev: [i32; 5],
    pub hit_shift: i32,
}

impl SkillDurationCalc {
    /// Extracts `auralencalc`, `Param1..8`, and elemental damage columns from a `skills.txt` row.
    pub fn from_skill_row(s: &BTreeMap<String, String>) -> Self {
        let elem_lev = |primary: &str, alt: &str| -> [i32; 5] {
            std::array::from_fn(|k| {
                int_of(s, &format!("{primary}{}", k + 1))
                    .or_else(|| int_of(s, &format!("{alt}{}", k + 1)))
                    .unwrap_or(0)
            })
        };
        Self {
            formula: s.get("auralencalc").cloned().unwrap_or_default(),
            params: std::array::from_fn(|k| int_of(s, &format!("Param{}", k + 1)).unwrap_or(0)),
            emin: int_of(s, "EMin").unwrap_or(0),
            emax: int_of(s, "EMax").unwrap_or(0),
            emin_lev: elem_lev("EMinLev", "ELevMin"),
            emax_lev: elem_lev("EMaxLev", "ELevMax"),
            hit_shift: int_of(s, "HitShift").unwrap_or(8),
        }
    }

    /// True when `formula` is empty after trimming optional whitespace and a single outer quote pair.
    pub fn is_empty(&self) -> bool {
        let trimmed = self.formula.trim();
        let unquoted = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(trimmed).trim();
        unquoted.is_empty()
    }

    /// Evaluates `auralencalc` in 25 Hz frames at `level`, rejecting empty or non-positive results.
    pub fn eval_frames(&self, level: i32) -> std::result::Result<i32, String> {
        if self.is_empty() {
            return Err(format!("auralencalc {:?}: empty duration formula", self.formula));
        }
        let trimmed = self.formula.trim();
        let edmn = d2r_game::missile_unit_hit::skill_elem_damage_token(self.emin, self.emin_lev, self.hit_shift, level);
        let edmx = d2r_game::missile_unit_hit::skill_elem_damage_token(self.emax, self.emax_lev, self.hit_shift, level);
        let env = d2r_game::missile_unit_hit::SkillCalcEnv {
            skill: &|_| Some(0),
            stat: &|_, _| Some(0),
            edmn: Some(edmn),
            edmx: Some(edmx),
        };
        let frames = d2r_game::missile_unit_hit::eval_skill_calc_env(trimmed, &self.params, level, &env)
            .map_err(|e| format!("auralencalc {:?}: {e}", self.formula))?;
        if frames <= 0 {
            return Err(format!("auralencalc {:?}: non-positive frame count {frames}", self.formula));
        }
        Ok(frames)
    }
}

/// Viewer durations without a confirmed caster, evaluating `auralencalc` at [`LEVEL`] with zero external skills/stats; Eldritch Blast requires [`duration_frames_with_ward`].
pub fn duration_frames(s: &BTreeMap<String, String>) -> std::result::Result<(i32, String), String> {
    duration_frames_with_ward(s, None)
}

/// Evaluates state duration in 25 Hz frames via `eval_skill_calc_env` (with confirmed Psychic Ward hard points required for Eldritch Blast).
pub fn duration_frames_with_ward(
    s: &BTreeMap<String, String>,
    psychic_ward_blvl: Option<u8>,
) -> std::result::Result<(i32, String), String> {
    let is_eldritch_id = int_of(s, "*Id") == Some(ELDRITCH_BLAST as i32);
    let is_eldritch_name = s.get("skill").is_some_and(|name| name.eq_ignore_ascii_case("Eldritch Blast"));
    if (is_eldritch_id || is_eldritch_name) && crate::skill_identity::retail(ELDRITCH_BLAST) {
        let formula = s.get("auralencalc").map_or("", String::as_str);
        if !is_eldritch_id
            || !is_eldritch_name
            || !formula.trim().eq_ignore_ascii_case(ELDRITCH_BLAST_CALC)
        {
            return Err(format!("unsupported Eldritch Blast row or auralencalc {formula:?}"));
        }
        let rank = psychic_ward_blvl.ok_or("Eldritch Blast requires confirmed Psychic Ward hard points")?;
        let base = int_of(s, "Param3").ok_or("Eldritch Blast missing or invalid Param3")?;
        let per_rank = int_of(s, "Param4").ok_or("Eldritch Blast missing or invalid Param4")?;
        let frames = per_rank
            .checked_mul(i32::from(rank))
            .and_then(|extra| base.checked_add(extra))
            .filter(|&frames| frames > 0)
            .ok_or("Eldritch Blast duration overflow or non-positive frame count")?;
        return Ok((frames, formula.to_owned()));
    }
    if let Some(barbarian) = barb_state::duration(s, LEVEL) {
        return barbarian;
    }
    let calc = SkillDurationCalc::from_skill_row(s);
    if calc.is_empty() {
        return match int_of(s, "srvdofunc") {
            Some(18) => Ok((NO_EXPIRY_FRAMES, format!("(empty: no expiry, SrvDo018; viewer holds {} s, HOST POLICY)", NO_EXPIRY_FRAMES / 25))),
            Some(82) => Ok((NO_EXPIRY_FRAMES, format!("(empty: no expiry, SrvDo082; viewer holds {} s, HOST POLICY)", NO_EXPIRY_FRAMES / 25))),
            _ => Err(format!("auralencalc {:?}: empty duration formula", calc.formula)),
        };
    }
    let frames = calc.eval_frames(LEVEL)?;
    Ok((frames, calc.formula))
}

/// One state skill from the installed tables.
#[derive(Clone, Debug, serde::Serialize)]
pub struct BuffPlan {
    pub skill: u32,
    pub name: String,
    pub state: String,
    /// states.txt overlay1: on the unit for the state duration.
    pub overlay: Option<CasterPlan>,
    /// states.txt castoverlay: once at the state start (Enchant).
    pub state_cast: Option<CasterPlan>,
    /// skills.txt castoverlay (caster).
    pub caster: Option<CasterPlan>,
    pub caster_withheld: Option<String>,
    pub frames: i32,
    pub formula: String,
    /// Parts named in the tables that are not drawn (with the reason).
    pub not_drawn: Vec<String>,
    /// skills.txt auraevent1 hit overlays; None = no hit event or nothing to draw.
    pub hit: Option<Hit>,
}
impl BuffPlan {
    pub fn duration_s(&self) -> f32 {
        self.frames as f32 / 25.0
    }
}

/// An overlay definition by name through the cast caster reader (same OverlayDefinition rule).
fn overlay_of(read: Read, name: &str, charclass: &str) -> std::result::Result<Option<CasterPlan>, String> {
    let row: BTreeMap<String, String> = [("castoverlay".to_string(), name.to_string()), ("charclass".to_string(), charclass.to_string())].into_iter().collect();
    caster_plan(read, &row)
}

pub fn buff_plan(read: Read, skill: u32) -> std::result::Result<BuffPlan, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int_of(r, "*Id") == Some(skill as i32)).ok_or(format!("skills.txt has no row {skill}"))?;
    let name = s.get("skill").cloned().unwrap_or_default();
    let state = s.get("aurastate").filter(|v| !v.is_empty()).cloned().ok_or(format!("{name}: no aurastate (passive or not a state skill)"))?;
    let class = s.get("charclass").cloned().unwrap_or_default();
    let states = tsv_rows(&read(STATES_TXT)?);
    let st = states.iter().find(|r| r.get("state").is_some_and(|v| v.eq_ignore_ascii_case(&state))).ok_or(format!("states.txt has no row {state}"))?;
    let (frames, formula) = duration_frames(s)?;
    let overlay = match st.get("overlay1").filter(|v| !v.is_empty()) {
        Some(o) => match overlay_of(read, o, &class) {
            // StateSetFn08 adds overlay1 with the next overlay.txt row; an empty HD
            // definition for overlay1 (cyclonearmor_1front) leaves the next row (cyclonearmor_1back) as the drawn one.
            Err(e) if e.ends_with(": no program") && int_of(st, "setfunc") == Some(8) => {
                let next = super::druid::next_overlay(read, o)?;
                overlay_of(read, &next, &class)?
            }
            r => r?,
        },
        None => None,
    };
    let state_cast = match st.get("castoverlay").filter(|v| !v.is_empty()) {
        Some(o) => overlay_of(read, o, &class)?,
        None => None,
    };
    if overlay.is_none() && state_cast.is_none() {
        return Err(format!("states.txt {state}: no overlay (nothing visible)"));
    }
    let mut not_drawn = Vec::new();
    for col in ["overlay2", "overlay3", "overlay4", "pgsvoverlay", "prgoverlay", "removerlay"] {
        if let Some(v) = st.get(col).filter(|v| !v.is_empty()) {
            not_drawn.push(format!("states {col} {v} (not ported)"));
        }
    }
    if let Some(t) = st.get("itemtrans").filter(|v| !v.is_empty()) {
        not_drawn.push(format!("states itemtrans {t} on {} (item colour path not ported)", st.get("itemtype").map_or("", String::as_str)));
    }
    for col in ["srvmissilea", "cltmissilea"] {
        if let Some(v) = s.get(col).filter(|v| !v.is_empty()) {
            not_drawn.push(format!("skills {col} {v} (needs attacks or hits: no monsters)"));
        }
    }
    let (caster, caster_withheld) = match caster_plan(read, s) {
        Ok(c) => (c, None),
        Err(e) => (None, Some(e)),
    };
    let hit = match hit_plan(read, s, &class) {
        Ok(h) => h,
        Err(e) => {
            not_drawn.push(format!("hit overlay: {e}"));
            None
        }
    };
    Ok(BuffPlan { skill, name, state, overlay, state_cast, caster, caster_withheld, frames, formula, not_drawn, hit })
}

/// `D2R_HIT=0` turns the hit overlays off.
pub const HIT_ENV: &str = "D2R_HIT";

/// Who a hit overlay is set on (classic D2MOO SkillSor.cpp, pinned in wiki/Logic/SKILLS_EventFunc24_EnergyShield, and
/// the EventFunc02 / EventFunc03 sources of the same file).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum HitOn {
    /// `UNITS_SetOverlay(pUnit, wCltOverlayA)`: the attacking unit (Frozen Armor 02, Shiver Armor 03).
    Attacker,
    /// `UNITS_SetOverlay(owner, D2Common_11053(direction owner -> attacker) + wPrgOverlay)` (Energy Shield 24).
    OwnerByDirection,
}

/// The hit overlays of one state skill (skills.txt auraevent1 / auraeventfunc1 / cltoverlaya / prgoverlay).
#[derive(Clone, Debug, serde::Serialize)]
pub struct Hit {
    pub event: String,
    pub func: i32,
    pub on: HitOn,
    /// One overlay (on the attacker), or the 8 direction overlays (Energy Shield) in overlay.txt row order.
    pub overlays: Vec<CasterPlan>,
    /// Frozen Armor (EventFunc02): the attacker's freeze; None for the other event functions.
    #[serde(skip_serializing)]
    pub freeze: Option<FreezeOnHit>,
    /// Shiver Armor (EventFunc03): the attacker's cold state and cold damage; None for the others.
    #[serde(skip_serializing)]
    pub chill: Option<ChillOnHit>,
}

/// `D2R_ARMOR_CHILL=0` turns Shiver Armor's cold hit on the melee attacker off (the hit overlay stays).
pub const ARMOR_CHILL_ENV: &str = "D2R_ARMOR_CHILL";
pub fn armor_chill_on() -> bool {
    !std::env::var(ARMOR_CHILL_ENV).is_ok_and(|v| v.trim() == "0")
}

/// Shiver Armor's cold hit on the unit that attacked in melee (SOURCE, D2MOO 2eef3a65 SkillSor.cpp
/// `SKILLS_EventFunc03_ShiverArmor` 1288-1318): `D2GAME_RollElementalDamage` (Skills.cpp 3894: the skill's EMin..EMax
/// roll, `SKILLS_AddElementalDamage` with the skill's `EType` and `SKILLS_GetElementalLength`: EType cold -> dwColdLen),
/// then `SUNITDMG_ExecuteEvents(.., bMissile 1, ..)` (SUnitDmg.cpp 1076-1386: `CalculateTotalDamage` applies the cold
/// resist to the length, `ApplyColdState` runs outside the hit-success test) and `SUNITDMG_ExecuteMissileDamage` (the
/// hit-point damage). No physical-damage gate (unlike Frozen Armor): every melee attack triggers it. HOST: the other
/// skills' levels in `ELenSymPerCalc` / `EDmgSymPerCalc` are 0.
#[derive(Clone, Debug)]
pub struct ChillOnHit {
    /// skills.txt `skill` (the registry's damage rule reads the row's EMin / EMax / HitShift by it).
    pub skill: String,
    pub etype: String,
    /// `SKILLS_GetElementalLength` at [`LEVEL`] (frames before the resist), or why it is not known.
    pub length: std::result::Result<i32, String>,
    pub tables: std::result::Result<crate::map_particles::hitend::ColdTables, String>,
}
impl ChillOnHit {
    pub fn from_tables(read: Read, s: &BTreeMap<String, String>) -> Self {
        use d2r_game::missile_unit_hit::{eval_skill_calc, skill_elemental_length};
        let params: [i32; 8] = std::array::from_fn(|k| int_of(s, &format!("Param{}", k + 1)).unwrap_or(0));
        let sym = s.get("ELenSymPerCalc").map(|v| v.trim().to_string()).unwrap_or_default();
        let bonus = if sym.is_empty() { Ok(0) } else { eval_skill_calc(&sym, &params, LEVEL, &|_| Some(0)).map_err(|e| format!("ELenSymPerCalc {sym}: {e}")) };
        let lev = [int_of(s, "ELevLen1").unwrap_or(0), int_of(s, "ELevLen2").unwrap_or(0), int_of(s, "ELevLen3").unwrap_or(0)];
        let length = bonus.map(|b| skill_elemental_length(int_of(s, "ELen").unwrap_or(0), lev, b, LEVEL));
        Self { skill: s.get("skill").cloned().unwrap_or_default(), etype: s.get("EType").cloned().unwrap_or_default(), length, tables: cold_tables_of(read) }
    }
    /// The state the cold hit gives an attacker of monstats row `monstats`.
    pub fn outcome(&self, monstats: &str) -> std::result::Result<d2r_game::missile_unit_hit::ColdOutcome, String> {
        self.outcome_with_resist(monstats, None)
    }
    fn outcome_with_resist(&self, monstats: &str, resist: Option<i32>) -> std::result::Result<d2r_game::missile_unit_hit::ColdOutcome, String> {
        use d2r_game::missile_unit_hit::{cold_outcome, freeze_outcome, length_after_cold_resist};
        let len = self.length.clone()?;
        let t = self.tables.as_ref().map_err(|e| e.clone())?;
        let target = t.targets.get(&monstats.to_ascii_lowercase()).ok_or(format!("monstats.txt has no row {monstats}"))?;
        let len = length_after_cold_resist(len, resist.unwrap_or(target.res_cold));
        match self.etype.as_str() {
            "cold" => Ok(cold_outcome(len, target, t.cold_div)),
            "frze" => Ok(freeze_outcome(len, target, t.freeze_div, t.cold_div)),
            e => Err(format!("{}: EType {e:?} carries no cold length", self.skill)),
        }
    }
}

fn cold_tables_of(read: Read) -> std::result::Result<crate::map_particles::hitend::ColdTables, String> {
    read("data/global/excel/monstats.txt")
        .and_then(|ms| Ok((ms, read("data/global/excel/difficultylevels.txt")?)))
        .and_then(|(ms, dl)| crate::map_particles::hitend::ColdTables::parse(&ms, &dl))
}

/// Chilling Armor's returned bolt (SOURCE, D2MOO 2eef3a65 SkillSor.cpp `SKILLS_EventFunc01_ChillingArmor`
/// 1204-1250, event `hitbymissile`): when a missile of a hostile owner hits the state's owner and that missile's
/// missiles.txt row has `ReturnFire` 1, the skill's `srvmissilea` is created with the state owner as owner and
/// origin, aimed at the missile owner's position, at the skill level; no overlay. The bolt's damage and cold come from
/// its own row (`Skill` Chilling Armor: the skill's EMin / EMax and cold length).
#[derive(Clone, Debug)]
pub struct ReturnBolt {
    pub event: String,
    /// skills.txt `srvmissilea` (`chillingarmorbolt`).
    pub missile: String,
    pub row: d2r_game::missile_collision::MissileRow,
}
pub fn return_bolt_plan(read: Read, s: &BTreeMap<String, String>) -> std::result::Result<Option<ReturnBolt>, String> {
    if int_of(s, "auraeventfunc1") != Some(1) {
        return Ok(None);
    }
    let event = s.get("auraevent1").map(|v| v.to_ascii_lowercase()).unwrap_or_default();
    let missile = s.get("srvmissilea").filter(|v| !v.is_empty()).ok_or(format!("{event} eventfunc 1: no srvmissilea"))?.clone();
    let tsv = d2r_game::skills::Tsv::parse(&read(super::super::cast::MISSILES_TXT)?);
    let row = d2r_game::missile_collision::MissileRow::find(&tsv, &missile).ok_or(format!("missiles.txt has no row {missile}"))?;
    Ok(Some(ReturnBolt { event, missile, row }))
}
/// Whether a hit by missiles.txt row `incoming` triggers the returned bolt (its `ReturnFire` column).
pub fn returns_fire(missiles: &d2r_game::skills::Tsv, incoming: &str) -> std::result::Result<bool, String> {
    let r = missiles.rows.iter().find(|r| missiles.get(r, "Missile").eq_ignore_ascii_case(incoming)).ok_or(format!("missiles.txt has no row {incoming}"))?;
    Ok(missiles.get(r, "ReturnFire").trim() == "1")
}

/// `D2R_ARMOR_FREEZE=0` turns Frozen Armor's freeze of the attacker off (the hit overlay stays).
pub const ARMOR_FREEZE_ENV: &str = "D2R_ARMOR_FREEZE";
pub fn armor_freeze_on() -> bool {
    !std::env::var(ARMOR_FREEZE_ENV).is_ok_and(|v| v.trim() == "0")
}

/// Frozen Armor's freeze of a melee attacker (SOURCE, D2MOO 2eef3a65 SkillSor.cpp `SKILLS_EventFunc02_FrozenArmor`:
/// when the blow dealt physical damage, a damage with `dwFrzLen` = skills.txt `calc1` at the skill level goes through
/// `SUNITDMG_ExecuteEvents(.., bMissile 1, ..)`, so `SUNITDMG_CalculateTotalDamage` applies the attacker's cold
/// resist to the length and `SUNITDMG_ApplyFreezeState` freezes it: `MonsterFreezeDivisor`, coldeffect >= 0 never,
/// a boss gets the cold state instead). HOST: the other skills' levels in `calc1` are 0, as in the state duration.
#[derive(Clone, Debug)]
pub struct FreezeOnHit {
    /// `calc1` at [`LEVEL`] (frames before the resist), or why it is not known.
    pub length: std::result::Result<i32, String>,
    pub formula: String,
    /// The installed monstats.txt / difficultylevels.txt cold columns (Normal).
    pub tables: std::result::Result<crate::map_particles::hitend::ColdTables, String>,
}
impl FreezeOnHit {
    pub fn from_tables(read: Read, s: &BTreeMap<String, String>) -> Self {
        let formula = s.get("calc1").cloned().unwrap_or_default();
        let params: [i32; 8] = std::array::from_fn(|k| int_of(s, &format!("Param{}", k + 1)).unwrap_or(0));
        let length = d2r_game::missile_unit_hit::eval_skill_calc(&formula, &params, LEVEL, &|_| Some(0));
        let tables = read("data/global/excel/monstats.txt")
            .and_then(|ms| Ok((ms, read("data/global/excel/difficultylevels.txt")?)))
            .and_then(|(ms, dl)| crate::map_particles::hitend::ColdTables::parse(&ms, &dl));
        Self { length, formula, tables }
    }
    /// The state the freeze gives an attacker of monstats row `monstats`.
    pub fn outcome(&self, monstats: &str) -> std::result::Result<d2r_game::missile_unit_hit::ColdOutcome, String> {
        self.outcome_with_resist(monstats, None)
    }
    fn outcome_with_resist(&self, monstats: &str, resist: Option<i32>) -> std::result::Result<d2r_game::missile_unit_hit::ColdOutcome, String> {
        use d2r_game::missile_unit_hit::{freeze_outcome, length_after_cold_resist};
        let len = self.length.clone().map_err(|e| format!("calc1 {:?}: {e}", self.formula))?;
        let t = self.tables.as_ref().map_err(|e| e.clone())?;
        let target = t.targets.get(&monstats.to_ascii_lowercase()).ok_or(format!("monstats.txt has no row {monstats}"))?;
        Ok(freeze_outcome(length_after_cold_resist(len, resist.unwrap_or(target.res_cold)), target, t.freeze_div, t.cold_div))
    }
}
impl Hit {
    /// Whether a PlayerAttacked event triggers the skill's event (labels in [`hit_policy`]).
    pub fn triggers(&self, melee: bool) -> bool {
        match self.event.as_str() {
            "damagedinmelee" | "attackedinmelee" => melee,
            "hitbymissile" => !melee,
            "absorbdamage" => true,
            _ => false,
        }
    }
}

/// The label line of a hit event (console policy of the first hit).
pub fn hit_policy(h: &Hit) -> String {
    let ev = match h.event.as_str() {
        "attackedinmelee" => "PORT trigger attackedinmelee: every PlayerAttacked melee blow".to_string(),
        "damagedinmelee" => "HYPOTHESIS trigger damagedinmelee: a PlayerAttacked melee blow counts as physical melee damage (EventFunc02 needs dwPhysDamage > 0; no damage is dealt here)".to_string(),
        "absorbdamage" => "HYPOTHESIS trigger absorbdamage: every PlayerAttacked blow counts as absorbed damage (no damage or mana model; EventFunc24 sets the overlay only when it absorbed more than 0)".to_string(),
        e => format!("trigger {e}"),
    };
    let on = match h.on {
        HitOn::Attacker => "PORT target: the overlay is set on the attacking monster (UNITS_SetOverlay(pUnit, cltoverlaya)) and follows it".to_string(),
        HitOn::OwnerByDirection => format!(
            "PORT target: the overlay is set on the shield owner, prgoverlay + a direction index; HYPOTHESIS D2Common_11053 maps 64 to 8 directions over the rows {} in table order; UNRESOLVED direction zero and handedness: index = round(angle owner -> attacker, atan2(dz, dx) from world +X, / 45 deg) mod 8",
            h.overlays.iter().map(|o| o.overlay.as_str()).collect::<Vec<_>>().join(", ")
        ),
    };
    format!("hit overlay {} (eventfunc {}): {ev}; {on}; AUTHORED isRunning for one game frame (the overlay is set once), then to its own end, at most {} s", h.event, h.func, super::super::cast::AFTER_RANGE_CAP_S)
}

/// An overlay.txt name to its HD definition: the exact name, else the HD file name with `_` before the trailing
/// digits (overlay.txt `energyshieldhit0` -> data/hd/overlays/sorceress/energyshieldhit_0.json, whose `name` is
/// `energyshieldhit_0`; HYPOTHESIS, no table maps the two).
fn hit_overlay_of(read: Read, name: &str, class: &str) -> std::result::Result<CasterPlan, String> {
    if let Ok(Some(o)) = overlay_of(read, name, class) {
        return Ok(o);
    }
    let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return overlay_of(read, name, class)?.ok_or(format!("{name}: no overlay"));
    }
    let hd = format!("{}_{}", &name[..name.len() - digits], &name[name.len() - digits..]);
    let mut o = overlay_of(read, &hd, class)?.ok_or(format!("{name} / {hd}: no overlay"))?;
    o.overlay = name.to_string();
    Ok(o)
}

/// skills.txt hit event of a state skill: auraevent1 + auraeventfunc1; overlay cltoverlaya (on the attacker) or
/// prgoverlay + the next overlay.txt rows (Energy Shield: 8 direction overlays). Ok(None) = no hit event.
pub fn hit_plan(read: Read, s: &BTreeMap<String, String>, class: &str) -> std::result::Result<Option<Hit>, String> {
    let Some(event) = s.get("auraevent1").filter(|v| !v.is_empty()).map(|v| v.to_ascii_lowercase()) else { return Ok(None) };
    let func = int_of(s, "auraeventfunc1").unwrap_or(0);
    match func {
        2 | 3 => {
            let name = s.get("cltoverlaya").filter(|v| !v.is_empty()).ok_or(format!("{event} eventfunc {func}: no cltoverlaya"))?;
            let freeze = (func == 2).then(|| FreezeOnHit::from_tables(read, s));
            let chill = (func == 3).then(|| ChillOnHit::from_tables(read, s));
            Ok(Some(Hit { event, func, on: HitOn::Attacker, overlays: vec![hit_overlay_of(read, name, class)?], freeze, chill }))
        }
        24 => {
            let first = s.get("prgoverlay").filter(|v| !v.is_empty()).ok_or(format!("{event} eventfunc 24: no prgoverlay"))?;
            let rows = tsv_rows(&read(OVERLAY_TXT)?);
            let at = rows.iter().position(|r| r.get("overlay").is_some_and(|v| v.eq_ignore_ascii_case(first))).ok_or(format!("overlay.txt has no row {first}"))?;
            let names: Vec<String> = rows.iter().skip(at).take(8).filter_map(|r| r.get("overlay").cloned()).collect();
            if names.len() != 8 {
                return Err(format!("overlay.txt: fewer than 8 rows from {first}"));
            }
            let overlays = names.iter().map(|n| hit_overlay_of(read, n, class)).collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(Some(Hit { event, func, on: HitOn::OwnerByDirection, overlays, freeze: None, chill: None }))
        }
        // Chilling Armor (01): EventFunc01 fires srvmissilea back at a missile attacker and sets no overlay;
        // cltoverlaya chillarmor_hit is not set by it. The bolt's plan and trigger rule are
        // return_bolt_plan / returns_fire; no viewer monster attacks with a missile, so nothing fires it.
        f => Err(format!("{event} eventfunc {f}: the classic event function sets no overlay (returned bolt: return_bolt_plan; no ranged attacker in the viewer)")),
    }
}

/// The direction index of Energy Shield's hit overlay: `angle` = atan2(dz, dx) from the owner toward the attacker
/// (HYPOTHESIS mapping, see [`hit_policy`]).
pub fn direction_index(angle: f32) -> usize {
    let step = std::f32::consts::TAU / 8.0;
    ((angle / step).round() as i64).rem_euclid(8) as usize
}

/// Owner motion of a hit overlay on a monster: the unit's ground position of this frame minus the anchor, its
/// facing; the last seen position once the unit is gone.
pub struct FollowUnit {
    pub id: crate::map_units::UnitId,
    pub anchor: [f32; 3],
    life_generation: Option<u64>,
    last: Mutex<([f32; 3], f32)>,
}
impl FollowUnit {
    pub fn new(id: crate::map_units::UnitId, at: [f32; 3], facing: f32) -> Self {
        Self { id, anchor: at, life_generation: None, last: Mutex::new((at, facing)) }
    }
    pub(crate) fn for_life(unit: &crate::map_units::Unit) -> Self {
        Self { life_generation: Some(unit.life_generation), ..Self::new(unit.id, unit.pos, unit.facing) }
    }
    fn now(&self) -> ([f32; 3], f32) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(u) = crate::map_units::unit(self.id)
            .filter(|u| self.life_generation.is_none_or(|life| life == u.life_generation)) {
            *last = (u.pos, u.facing);
        }
        *last
    }
}
impl EffectMotion for FollowUnit {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let (at, f) = self.now();
        (std::array::from_fn(|j| at[j] - self.anchor[j]), [f.cos(), 0.0, f.sin()])
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        // facing atan2(dz, dx) -> yaw about +Y with forward [sin yaw, 0, cos yaw].
        let f = self.now().1;
        let yaw = f.cos().atan2(f.sin());
        let (s, c) = (yaw * 0.5).sin_cos();
        Some([0.0, s, 0.0, c])
    }
}

/// The hit watch of one state cast: from the release for the state duration, every PlayerAttacked event
/// (monster `take_unit_events`, own cursor) that triggers the skill's event starts its hit overlay unit.
pub struct HitTicker {
    hit: Hit,
    name: String,
    cursor: u64,
    start_s: f32,
    until_s: f32,
    policy_said: bool,
    freeze_said: bool,
    chill_said: bool,
    /// (states.txt group, this cast's serial) of a group skill ([`take_group`]).
    group: Option<(i32, u64)>,
}
impl HitTicker {
    /// The watch belongs to `group` (from [`take_group`]); a later cast of the group ends it.
    pub fn in_group(mut self, group: Option<(i32, u64)>) -> Self {
        self.group = group;
        self
    }
    /// False once a later cast of the same states.txt group took the group.
    pub fn holds_state(&self) -> bool {
        self.group.is_none_or(|(g, s)| holds_group(g, s))
    }
    /// Shiver Armor: the cold state ([`ChillOnHit`]) on collide's chill registry (the slow and the
    /// blue look are monster's and map_cold's), then the table cold damage through monster's registry
    /// (`damage` with `SKILL_DAMAGE`: the skill row's EMin..EMax << HitShift, the cold resist), in the source
    /// order (`ExecuteEvents`, then `ExecuteMissileDamage`). A living attacker only.
    fn chill_attacker(&mut self, attacker: crate::map_units::UnitId, monstats: &str) {
        use d2r_game::missile_unit_hit::ColdOutcome;
        let Some(c) = &self.hit.chill else { return };
        if !armor_chill_on() {
            return;
        }
        if !crate::map_units::unit(attacker).is_some_and(|u| u.live()) {
            return;
        }
        let resist = crate::map_units::with_units(|reg| reg.sorceress_cold_resist(attacker, &c.skill));
        let state = match c.outcome_with_resist(monstats, resist) {
            Ok(ColdOutcome::Cold { frames, cold_effect }) => {
                crate::map_particles::hitend::skill_chill_now(attacker, &c.skill, frames, cold_effect);
                format!("cold {frames} frames ({cold_effect} %)")
            }
            Ok(ColdOutcome::Freeze { frames }) => {
                let applied = crate::map_units::with_units(|r| r.freeze(attacker, frames));
                format!("freeze {frames} frames{}", if applied { "" } else { " not applied" })
            }
            Ok(ColdOutcome::None(why)) => format!("no cold state ({why})"),
            Err(e) => format!("cold state WITHHELD ({e})"),
        };
        let hit = crate::map_units::damage(attacker, crate::map_units::SKILL_DAMAGE, &c.skill, None);
        if !self.chill_said || matches!(hit, crate::map_units::UnitHitResult::Killed) {
            println!(
                "906 sorccold {}: attacker {attacker} ({monstats}) {state}, damage {hit:?} (SOURCE SKILLS_EventFunc03_ShiverArmor: RollElementalDamage, ExecuteEvents, ExecuteMissileDamage; off: {ARMOR_CHILL_ENV}=0)",
                self.name
            );
            self.chill_said = true;
        }
    }
    pub fn new(b: &BuffPlan, hit: Hit, cast: &CastInput) -> Self {
        // Events before the cast are not this state's: the cursor starts at the newest event.
        let mut cursor = 0;
        let _ = crate::map_units::take_unit_events(&mut cursor);
        let start_s = cast.release.time.max(0.0);
        Self { hit, name: b.name.clone(), cursor, start_s, until_s: start_s + b.duration_s(), policy_said: false, freeze_said: false, chill_said: false, group: None }
    }
    fn unit(&self, o: &CasterPlan, anchor: [f32; 3], motion: Arc<dyn EffectMotion>, label: String) -> EffectUnit {
        EffectUnit {
            missile: None,
            program: o.program.clone(),
            anchor,
            delay_s: 0.0,
            life_s: 1.0 / 25.0,
            offset: o.offset,
            track: None,
            missile_frames: None,
            motion,
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label,
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        }
    }
    /// Frozen Armor: freeze the attacker ([`FreezeOnHit`]) through monster's registry
    /// (`UnitRegistry::freeze`: the stop, the held clip and the thaw are theirs; the look is map_cold's).
    fn freeze_attacker(&mut self, attacker: crate::map_units::UnitId, monstats: &str) {
        use d2r_game::missile_unit_hit::ColdOutcome;
        let Some(f) = &self.hit.freeze else { return };
        if !armor_freeze_on() {
            return;
        }
        let resist = crate::map_units::with_units(|reg| reg.sorceress_cold_resist(attacker, &self.name));
        match f.outcome_with_resist(monstats, resist) {
            Ok(ColdOutcome::Freeze { frames }) => {
                // Frozen Armor deals no damage: only a living attacker is frozen (the registry's corpse path is
                // for a unit that dies from the freezing hit itself).
                let applied = crate::map_units::with_units(|r| r.unit(attacker).is_some_and(|u| u.live()) && r.freeze(attacker, frames));
                println!(
                    "906 sorccold {}: attacker {attacker} ({monstats}) {} {frames} frames (SOURCE SKILLS_EventFunc02_FrozenArmor: calc1 {} -> dwFrzLen, cold resist, ApplyFreezeState; off: {ARMOR_FREEZE_ENV}=0)",
                    self.name,
                    if applied { "frozen" } else { "not frozen (registry: no live unit or D2R_MONSTER_FREEZE=0)" },
                    f.formula
                );
            }
            Ok(o) if !self.freeze_said => {
                println!("906 sorccold {}: attacker {attacker} ({monstats}) not frozen: {o:?} (the cold state of a boss is not applied here)", self.name);
                self.freeze_said = true;
            }
            Err(e) if !self.freeze_said => {
                println!("906 sorccold {}: attacker freeze WITHHELD ({e})", self.name);
                self.freeze_said = true;
            }
            _ => {}
        }
    }
    /// The units of one PlayerAttacked event (`world` = the attacker's ground position).
    pub fn units_of(&mut self, attacker: crate::map_units::UnitId, monstats: &str, world: [f32; 3], direction: f32, melee: bool, caster_pos: [f32; 3]) -> Vec<EffectUnit> {
        if !self.hit.triggers(melee) {
            return Vec::new();
        }
        let mut u = match self.hit.on {
            HitOn::Attacker => {
                let o = &self.hit.overlays[0];
                let facing = crate::map_units::unit(attacker).map_or(direction, |u| u.facing);
                self.unit(o, world, Arc::new(FollowUnit::new(attacker, world, facing)), format!("{} {} on {monstats} {attacker:?}", self.name, o.overlay))
            }
            HitOn::OwnerByDirection => {
                let i = direction_index(direction + std::f32::consts::PI);
                let o = &self.hit.overlays[i];
                let root = avatar_root();
                let yaw = root.map_or(0.0, |r| r.yaw);
                super::push_hit(super::HitEvent {
                    skill: self.name.clone(),
                    missile: "energyshield".into(),
                    after_cast_s: 0.0,
                    world: caster_pos,
                    hit_sound: Some("sorceress_energyshield_hit_1".into()),
                    wall: false,
                });
                self.unit(o, caster_pos, Arc::new(Follow::new(caster_pos, yaw, root)), format!("{} {} (direction {i})", self.name, o.overlay))
            }
        };
        if !self.policy_said {
            u.policies = vec![hit_policy(&self.hit)];
            self.policy_said = true;
        }
        vec![u]
    }
}
impl CastTicker for HitTicker {
    fn frame(&mut self, _frame: u32, ctx: &TickCtx) -> TickOut {
        let events = crate::map_units::take_unit_events(&mut self.cursor);
        if !self.holds_state() {
            // The state was removed by a later cast of its group: no more hits, the watch ends.
            println!("906 sorccold {}: state ended by a later cast of states.txt group {} ({STATE_GROUP_RULE}; off: {STATE_GROUP_ENV}=0)", self.name, self.group.map_or(0, |g| g.0));
            return TickOut { units: Vec::new(), done: true };
        }
        let mut units = Vec::new();
        if ctx.t_s >= self.start_s && ctx.caster_active {
            for e in events {
                if let crate::map_units::UnitEventKind::PlayerAttacked { attacker, direction, melee, .. } = &e.kind {
                    if self.hit.triggers(*melee) {
                        self.freeze_attacker(*attacker, &e.monstats);
                        self.chill_attacker(*attacker, &e.monstats);
                    }
                    units.extend(self.units_of(*attacker, &e.monstats, e.world, *direction, *melee, ctx.caster_pos));
                }
            }
        }
        TickOut { units, done: ctx.t_s >= self.until_s }
    }
}

/// Label of a withheld Default-Mesh record.
pub const WITHHELD_DEFAULT_MESH: &str = "WITHHELD: Standard-mesh adapter not ported";
/// `D2R_DEFAULT_MESH=beta` keeps the retained beta binding (Uber base shaders, white textures) drawn.
pub const DEFAULT_MESH_ENV: &str = "D2R_DEFAULT_MESH";

/// The records of a packed cast bundle that the 862 packer bound with the retained beta binding for the
/// `Diablo_Default_Mesh.pkma` family (effect.json `featureSetPath` = that family, `alphaBinding`
/// "legacy-unverified"): their folders. The reference Energy Shield package draws this family with the
/// Default-mesh adapter from the legacy Python material tool, which packaging does not have; the beta binding draws it
/// as an opaque white surface.
pub fn default_mesh_folders(effect_json: &serde_json::Value) -> Vec<String> {
    effect_json["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["featureSetPath"].as_str().is_some_and(|f| f.ends_with("Diablo_Default_Mesh.pkma")) && r["alphaBinding"] == "legacy-unverified")
        .filter_map(|r| r["folder"].as_str().map(str::to_string))
        .collect()
}

/// The effect without its beta-bound Default-Mesh records
/// ([`WITHHELD_DEFAULT_MESH`], ON by default; `D2R_DEFAULT_MESH=beta` keeps them). The prepared pack is
/// unchanged (withheld at load, not at pack). An effect whose every record is of that family is kept whole.
/// Withholding applies to Energy Shield only. Ice Blast, Glacial Spike and Blizzard impact
/// keep their Default-Mesh records until the adapter is compared with their reference frames.
pub const WITHHOLD_PROGRAMS: [&str; 1] = ["data/hd/vfx/particles/overlays/sorceress/energyshield/energyshield_Overlay.particles"];
pub fn withhold_default_mesh(e: Arc<crate::map_particles::ParticleEffect>, who: &str) -> Arc<crate::map_particles::ParticleEffect> {
    if !WITHHOLD_PROGRAMS.iter().any(|p| e.key.eq_ignore_ascii_case(p)) {
        return e;
    }
    let beta = std::env::var(DEFAULT_MESH_ENV).is_ok_and(|v| v.eq_ignore_ascii_case("beta"));
    let keep: Vec<usize> = if let Some(d) = &e.direct_pvm {
        (0..e.records.len()).filter(|&i| !d.templates.get(i).is_some_and(|t| t.beta_default_mesh)).collect()
    } else {
        let json = match crate::map_particles::pack::read_file(&e.bundle.join("effect.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) {
            Some(j) => j,
            None => return e,
        };
        let folders = default_mesh_folders(&json);
        let hit = |f: &std::path::Path| folders.iter().any(|d| f.ends_with(std::path::Path::new(d)));
        (0..e.records.len()).filter(|&i| !hit(&e.records[i].folder)).collect()
    };
    let n = e.records.len() - keep.len();
    if n == 0 {
        return e;
    }
    if beta {
        println!("906 cast {who} {}: {n} Diablo_Default_Mesh record(s) drawn with the retained beta binding ({DEFAULT_MESH_ENV}=beta)", e.key);
        return e;
    }
    if keep.is_empty() {
        println!("906 cast {who} {}: every record is Diablo_Default_Mesh; kept with the retained beta binding (withholding would leave nothing)", e.key);
        return e;
    }
    println!("906 cast {who} {}: {n} Diablo_Default_Mesh record(s) {WITHHELD_DEFAULT_MESH} (retained beta binding draws white; {DEFAULT_MESH_ENV}=beta shows it)", e.key);
    let pick = |i: &usize| *i;
    let direct_pvm = e.direct_pvm.as_ref().map(|d| {
        Arc::new(crate::map_particles::DirectEffect {
            legacy: d.legacy.clone(),
            program: d.program.clone(),
            templates: keep.iter().map(|&i| d.templates[i].clone()).collect(),
        })
    });
    Arc::new(crate::map_particles::ParticleEffect {
        key: e.key.clone(),
        bundle: e.bundle.clone(),
        duration: e.duration,
        bounds: e.bounds,
        records: keep.iter().map(pick).map(|i| e.records[i].clone()).collect(),
        geometry: keep.iter().map(pick).map(|i| e.geometry[i].clone()).collect(),
        textures: keep.iter().map(pick).map(|i| e.textures[i].clone()).collect(),
        atlas_tiles: keep.iter().map(pick).map(|i| e.atlas_tiles[i]).collect(),
        direct_pvm,
    })
}

/// Per-layer isolation
/// of the Ice Blast hit program. `D2R_ICEISO=<entry>,<entry>,...`: the n-th instance of the program draws only the
/// layers of entry n (`6`, `6+8`; `all` or an empty entry = every layer); instances past the list draw every layer.
/// Only the drawn record set is filtered; no source value, particle or simulation changes.
pub const ICE_ISO_ENV: &str = "D2R_ICEISO";
/// The isolated program (missiles.txt freezingarrowexp1, the Ice Blast ExplosionMissile).
pub const ICE_ISO_PROGRAM: &str = "fx_ice_freeze_explode_center";
/// Draw calls of an instance at which its per-layer record line prints (1 = the first drawn frame).
/// `D2R_ICEISO_PROGRAM=<program stem>` isolates another program (e.g. `fx_ice_arrow_explode`, the Ice
/// Bolt impact); unset = the Ice Blast hit program above.
pub const ICE_ISO_PROGRAM_ENV: &str = "D2R_ICEISO_PROGRAM";
fn ice_iso_program() -> &'static str {
    static P: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    P.get_or_init(|| std::env::var(ICE_ISO_PROGRAM_ENV).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| ICE_ISO_PROGRAM.to_string()))
}
const ICE_ISO_LOG_AT: [u32; 10] = [1, 4, 8, 12, 18, 24, 36, 48, 90, 150];

/// The parsed plan: entry n = the layers the n-th instance draws (None = every layer).
pub fn parse_ice_iso(s: &str) -> Vec<Option<Vec<usize>>> {
    s.split(',')
        .map(|e| {
            let e = e.trim();
            (!e.is_empty() && !e.eq_ignore_ascii_case("all")).then(|| e.split('+').filter_map(|x| x.trim().parse().ok()).collect())
        })
        .collect()
}

fn ice_iso_plan() -> Option<&'static [Option<Vec<usize>>]> {
    static PLAN: std::sync::OnceLock<Option<Vec<Option<Vec<usize>>>>> = std::sync::OnceLock::new();
    PLAN.get_or_init(|| {
        let s = std::env::var(ICE_ISO_ENV).ok().filter(|s| !s.trim().is_empty())?;
        let plan = parse_ice_iso(&s);
        println!("906 sorccold iceiso DIAGNOSTIC {ICE_ISO_ENV}={s}: instance n of {} draws only the layers {plan:?} (None = every layer; later instances every layer); records filtered only, no source value changed", ice_iso_program());
        Some(plan)
    })
    .as_deref()
}

/// Depth diagnostic (default off): `D2R_ICEISO_NODEPTH=1` builds
/// every map particle pipeline with the depth test off (compare ALWAYS; depth writes unchanged). Used with
/// [`ICE_ISO_ENV`] to show whether isolated layers are hidden by depth or faint. The original binds depth test on,
/// no write, GREATER for these renderers; this switch is not a port value.
pub const ICE_ISO_NODEPTH_ENV: &str = "D2R_ICEISO_NODEPTH";
/// `compare` unless [`ICE_ISO_NODEPTH_ENV`]=1.
pub fn iso_depth_compare(compare: wgpu::CompareFunction) -> wgpu::CompareFunction {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = std::env::var(ICE_ISO_NODEPTH_ENV).is_ok_and(|v| v.trim() == "1");
        if on {
            println!("906 sorccold iceiso DIAGNOSTIC {ICE_ISO_NODEPTH_ENV}=1: map particle pipelines draw with the depth test off (ALWAYS); not a source value");
        }
        on
    });
    if on { wgpu::CompareFunction::Always } else { compare }
}

/// For Ice Bolt contact, the hit-explosion heading port showed no visible gain. The previous puff looked closer to
/// the in-game effect. `D2R_HIT_HEADING=1` turns the port on. The default keeps the
/// old rotation (the contact facing, entity offset added unrotated).
pub const HIT_HEADING_ENV: &str = "D2R_HIT_HEADING";
/// Heading 0 of a created unit as a world floor direction: `pi/4 - 0 * pi/32` -> local +Z (0.7071, 0, 0.7071)
/// (the stored 45-degree rotationOverride of
/// the hit explosion definitions is the same rotation, unused while doNotInheritRotation is false).
pub const HEADING0_DIR: [f32; 3] = [std::f32::consts::FRAC_1_SQRT_2, 0.0, std::f32::consts::FRAC_1_SQRT_2];
/// Whether the heading port is on (default OFF, parked; `=1` turns it on).
pub fn hit_heading_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(HIT_HEADING_ENV).map_or(false, |v| v.trim() == "1"))
}
/// The root direction and the entity offset of one client hit unit (the
/// ExplosionMissile and the client hit sub-missiles). SOURCE: the client contact leaves the missile where its step
/// ended and requests the explosion with flags 0x20 (children 0x201); the created unit keeps the allocator heading 0
/// (no velocity, no random-facing / coordinate-heading flag), and its entity transform (`inheritOnlyPosition`
/// false) is composed under that root rotation. Off: `(facing, offset)` unchanged.
pub fn hit_root(facing: [f32; 3], offset: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    if !hit_heading_on() {
        return (facing, offset);
    }
    hit_root_heading0(offset)
}
/// The heading-0 root and the rotated entity offset of `hit_root` when the switch is on.
pub fn hit_root_heading0(offset: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let q = super::super::diablo::heading_quat(HEADING0_DIR);
    (HEADING0_DIR, quat_rotate(q, offset))
}
/// Unit quaternion (x, y, z, w) applied to `v`.
pub fn quat_rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let t = [2.0 * (y * v[2] - z * v[1]), 2.0 * (z * v[0] - x * v[2]), 2.0 * (x * v[1] - y * v[0])];
    [v[0] + w * t[0] + (y * t[2] - z * t[1]), v[1] + w * t[1] + (z * t[0] - x * t[2]), v[2] + w * t[2] + (x * t[1] - y * t[0])]
}

/// Instance serials of the program in first-draw order, with their draw-call counts.
static ICE_ISO_SEEN: Mutex<Vec<(u64, u32)>> = Mutex::new(Vec::new());

/// Per-layer summary of drawn records: (layer, count, mean Color.Color rgba, mean size xy, ExposureMultiplier,
/// PhysicalIntensity). Sample layout: position 0..16, size 16..32, rotation 32..48, Uber fields from 48 (live_particles FIELDS).
pub fn ice_iso_summary(layer_of: &dyn Fn(usize) -> Option<usize>, recs: &[(usize, crate::map_particles::ParticleFrame)]) -> Vec<(usize, usize, [f32; 4], [f32; 2], f32, f32)> {
    let f = |s: &[u8], o: usize| f32::from_le_bytes(s[o..o + 4].try_into().unwrap());
    let mut acc: BTreeMap<usize, (usize, [f32; 4], [f32; 2], f32, f32)> = BTreeMap::new();
    for (r, fr) in recs {
        let s = &fr.sample[..];
        let e = acc.entry(layer_of(*r).unwrap_or(usize::MAX)).or_default();
        e.0 += 1;
        for k in 0..4 {
            e.1[k] += f(s, 48 + 64 + 4 * k);
        }
        e.2[0] += f(s, 16);
        e.2[1] += f(s, 20);
        e.3 = f(s, 48 + 156);
        e.4 = f(s, 48 + 160);
    }
    acc.into_iter().map(|(l, (n, c, z, x, p))| (l, n, c.map(|v| v / n as f32), z.map(|v| v / n as f32), x, p)).collect()
}

/// Keeps only the isolated layers' records of the program's n-th instance.
pub fn ice_iso(key: &str, serial: u64, layer_of: &dyn Fn(usize) -> Option<usize>, recs: &mut Vec<(usize, crate::map_particles::ParticleFrame)>) {
    let Some(plan) = ice_iso_plan() else { return };
    if !key.contains(ice_iso_program()) {
        return;
    }
    let (n, calls) = {
        let mut seen = ICE_ISO_SEEN.lock().unwrap_or_else(|p| p.into_inner());
        let n = seen.iter().position(|(s, _)| *s == serial).unwrap_or_else(|| {
            seen.push((serial, 0));
            seen.len() - 1
        });
        seen[n].1 += 1;
        (n, seen[n].1)
    };
    let keep = plan.get(n).cloned().flatten();
    if ICE_ISO_LOG_AT.contains(&calls) {
        let all = ice_iso_summary(layer_of, recs);
        // Mean sample position (effect space, sample 0..12) per layer, to place the flash quads.
        let f = |s: &[u8], o: usize| f32::from_le_bytes(s[o..o + 4].try_into().unwrap());
        let mut pos: BTreeMap<usize, ([f32; 3], usize)> = BTreeMap::new();
        for (r, fr) in recs.iter() {
            let e = pos.entry(layer_of(*r).unwrap_or(usize::MAX)).or_default();
            for k in 0..3 {
                e.0[k] += f(&fr.sample, 4 * k);
            }
            e.1 += 1;
        }
        let lines: Vec<String> = all
            .iter()
            .map(|(l, c, col, sz, x, p)| {
                let (ps, pn) = pos.get(l).copied().unwrap_or_default();
                let m = ps.map(|v| v / pn.max(1) as f32);
                format!("L{l} n{c} col({:.3},{:.3},{:.3},{:.3}) size({:.3},{:.3}) exp{x:.3} phys{p:.3} pos({:.2},{:.2},{:.2})", col[0], col[1], col[2], col[3], sz[0], sz[1], m[0], m[1], m[2])
            })
            .collect();
        println!("906 sorccold iceiso instance {n} (serial {serial}) draw {calls}: drawing {}; records by layer: {}", keep.as_ref().map_or("every layer".to_string(), |k| format!("layers {k:?} only")), lines.join("; "));
    }
    if let Some(k) = keep {
        ice_iso_retain(&k, layer_of, recs);
    }
}

/// Keeps the records whose program layer is in `keep`.
pub fn ice_iso_retain(keep: &[usize], layer_of: &dyn Fn(usize) -> Option<usize>, recs: &mut Vec<(usize, crate::map_particles::ParticleFrame)>) {
    recs.retain(|(r, _)| layer_of(*r).is_some_and(|l| keep.contains(&l)));
}

/// Ice Blast hit atlas billboards face the CURRENT camera.
/// SOURCE: the fx_ice_freeze_explode_center billboard layers (6 SmokeRing, 8, 16, 27) are
/// BillboardingMode 0 (screen aligned) atlas quads. HOST POLICY (package / POLICIES, as camp):
/// `screen-aligned.d12` for atlas mode-0 quads, the basis built from the current eye at draw time. The cast
/// packs left it off, so these records kept the quaternion live_particles bakes toward a fixed inspection camera and
/// isolating layer 6 showed tall edge-on quads where the capture has round puffs. No source value changes.
/// `D2R_ICE_SCREEN_ALIGNED=0` = the former pack (own params key).
pub const ICE_SA_ENV: &str = "D2R_ICE_SCREEN_ALIGNED";
pub fn ice_sa_on() -> bool {
    std::env::var(ICE_SA_ENV).map_or(true, |v| v.trim() != "0")
}
/// A/B diagnostic (default OFF, not in the README): `D2R_ATLAS_SCREEN_ALIGNED_ALL=1` packs the atlas
/// mode-0 quads of EVERY cast program (missiles, sub-missiles, hits, caster overlays) screen aligned, own params key.
/// Pending visual comparison, only the Ice Blast hit changes.
pub const ATLAS_SA_ALL_ENV: &str = "D2R_ATLAS_SCREEN_ALIGNED_ALL";
pub fn atlas_sa_all() -> bool {
    std::env::var(ATLAS_SA_ALL_ENV).is_ok_and(|v| v.trim() == "1")
}
/// The cast pack spec flag for `program` (a .particles path or stem).
pub fn atlas_screen_aligned(program: &str) -> bool {
    let stem = program.rsplit(['/', '\\']).next().unwrap_or(program).trim_end_matches(".particles");
    atlas_sa_all()
        || (ice_sa_on() && stem.eq_ignore_ascii_case(ICE_ISO_PROGRAM))
        || (icebolt_impact_on() && stem.eq_ignore_ascii_case(ICEBOLT_IMPACT_PROGRAM))
}
/// The cast pack params suffix of the Ice Blast / Ice Bolt switches (an own cache key per setting).
pub fn atlas_sa_params() -> String {
    format!(
        "{}{}{}",
        if ice_sa_on() { "" } else { " icesa-off" },
        if icebolt_impact_on() { " ib1" } else { "" },
        if atlas_sa_all() { " atlas-sa-all" } else { "" }
    ) + if icebolt_nohit_on() { " ib1-nohit" } else { "" }
        + shatter::params()
}
/// The Ice Bolt impact appeared as a vertical plane
/// (missiles.txt `iceexplode` -> fx_ice_arrow_explode; also Cold Arrow, Ice Arrow, Blades of Ice). SOURCE: its layer 39
/// `Ice` (4 records) is a BillboardingMode 0 (ScreenAligned) atlas quad; the cast pack left atlas mode-0 quads off
/// `screen-aligned.d12`, so live_particles baked a quaternion toward the fixed inspection camera (3,2,-8): from the game
/// camera a fixed, mostly upright plane. Same HOST POLICY as icesa (basis from the current eye at draw time); no
/// source value changes. `D2R_ICEBOLT_IMPACT=0` = the former pack (own params key).
pub const ICEBOLT_IMPACT_PROGRAM: &str = "fx_ice_arrow_explode";
pub const ICEBOLT_IMPACT_ENV: &str = "D2R_ICEBOLT_IMPACT";
pub fn icebolt_impact_on() -> bool {
    std::env::var(ICEBOLT_IMPACT_ENV).map_or(true, |v| v.trim() != "0")
}

/// Ice Bolt reference frames (observed sequence: a bright disc on the ground, then a large round cloud around the post, then
/// a fading puff; ours only a small puff). CPU (`ice_bolt_impact_layers`): fx_ice_arrow_explode layers L33 `Mesh`
/// (the ice shard meshes) and L39 `Ice` (four lit smoke puffs) call `scene.intersect` and `self.kill`; the reference
/// stub answers "hit at distance 0" (the all-zero result, wiki Nova source spark evidence: the original checks
/// IsFinite(w)), so both layers die on their first update and never draw. HOST POLICY (HYPOTHESIS, the same one
/// hitend uses for fireexplode, units for Thunder Storm and enchant for Enchant): no scene geometry is
/// fed to particles, so `scene.intersect` answers "no hit" (w = +inf) for this program. Without a ground the shards
/// do not stop at the floor (no bounce); the original scene provider stays UNRESOLVED. No source value changes.
/// `D2R_ICEBOLT_NOHIT=0` = the reference stub (own pack params key).
pub const ICEBOLT_NOHIT_ENV: &str = "D2R_ICEBOLT_NOHIT";
pub fn icebolt_nohit_on() -> bool {
    std::env::var(ICEBOLT_NOHIT_ENV).map_or(true, |v| v.trim() != "0")
}
/// The no-hit scene for the Ice Bolt impact.
pub fn ice_impact_host(program: &str, cfg: &mut InstanceConfig) {
    let stem = program.rsplit(['/', '\\']).next().unwrap_or(program).trim_end_matches(".particles");
    if icebolt_nohit_on() && stem.eq_ignore_ascii_case(ICEBOLT_IMPACT_PROGRAM) {
        cfg.no_scene_hit = true;
    }
    // Shatter port: the icebreak programs' host profile (D2R_SHATTER=0 off).
    shatter::shatter_host(stem, cfg);
}

#[cfg(test)]
mod tests {
    use super::super::super::buff::set_root_at;
    use super::super::super::cast::Release;
    use super::*;
    use std::path::{Path, PathBuf};
    fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }
    fn row(kv: &[(&str, &str)]) -> BTreeMap<String, String> {
        kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }
    fn overlay(name: &str, program: &str, hard: bool) -> CasterPlan {
        CasterPlan { overlay: name.into(), definition: format!("data/hd/overlays/sorceress/{name}.json"), program: program.into(), offset: [0.0; 3], hard_kill_on_destroy: hard }
    }
    fn fixture(skill: u32, overlay1: Option<CasterPlan>, state_cast: Option<CasterPlan>) -> BuffPlan {
        BuffPlan { skill, name: "Energy Shield".into(), state: "energyshield".into(), overlay: overlay1, state_cast, caster: Some(overlay("light_cast_2", "lc2.particles", false)), caster_withheld: None, frames: 3600, formula: "ln12".into(), not_drawn: Vec::new(), hit: None }
    }
    fn cast() -> CastInput {
        CastInput {
            origin: [10.0, 0.0, 20.0],
            target: [10.0, 0.0, 50.0],
            facing: [0.0, 0.0, 1.0],
            release: Release { time: 0.333, bone: "rhand".into(), offset: [0.0; 3] },
            release_rel: None,
            clip: "hth_cast".into(),
            clip_s: 0.9,
            caster: None,
            grid: None,
        }
    }
    #[test]
    fn duration_formulas() {
        assert_eq!(duration_frames(&row(&[("auralencalc", "ln12"), ("Param1", "3600"), ("Param2", "600")])).unwrap().0, 3600);
        let armor = row(&[("auralencalc", "ln34+(skill('Shiver Armor'.blvl)+skill('Chilling Armor'.blvl))*par7"), ("Param3", "3600"), ("Param4", "300"), ("Param7", "250")]);
        assert_eq!(duration_frames(&armor).unwrap().0, 3600);
        assert_eq!(duration_frames(&row(&[("auralencalc", "min(ln12,5)"), ("Param1", "10")])).unwrap().0, 5);
        assert_eq!(duration_frames(&row(&[("auralencalc", "max(par1, 25)"), ("Param1", "10")])).unwrap().0, 25);
        assert_eq!(duration_frames(&row(&[("auralencalc", "ln12*2"), ("Param1", "1")])).unwrap().0, 2);
        assert_eq!(duration_frames(&row(&[("auralencalc", "200")])).unwrap().0, 200);
        assert_eq!(duration_frames(&row(&[("auralencalc", "\"200\"")])).unwrap().0, 200);
        assert!(duration_frames(&row(&[("auralencalc", "\"\"200\"\"")])).is_err());
        assert!(duration_frames(&row(&[("auralencalc", "\"200")])).is_err());
        assert_eq!(duration_frames(&row(&[("auralencalc", "par8"), ("Param8", "125")])).unwrap().0, 125);
        assert_eq!(duration_frames(&row(&[("auralencalc", "dm12"), ("Param1", "50"), ("Param2", "500")])).unwrap().0, 117);
        assert_eq!(duration_frames(&row(&[("auralencalc", "dm34"), ("Param3", "10"), ("Param4", "90")])).unwrap().0, 22);
        assert_eq!(duration_frames(&row(&[("auralencalc", "dm56"), ("Param5", "100"), ("Param6", "300")])).unwrap().0, 130);
        assert_eq!(duration_frames(&row(&[("auralencalc", "dm78"), ("Param7", "25"), ("Param8", "125")])).unwrap().0, 40);
        let stat_mod = row(&[("auralencalc", "(ln56*(100+stat('some_duration_mod'.accr)))/100"), ("Param5", "250"), ("Param6", "25")]);
        assert_eq!(duration_frames(&stat_mod).unwrap().0, 250);
        assert_eq!(duration_frames(&row(&[("auralencalc", "100 + stat('x'.base) + stat('x'.mod)")])).unwrap().0, 100);
        assert_eq!(duration_frames(&row(&[("auralencalc", "edmx"), ("EMax", "150"), ("HitShift", "8")])).unwrap().0, 150);
        assert_eq!(duration_frames(&row(&[("auralencalc", "edmn"), ("EMin", "80")])).unwrap().0, 80);
        assert_eq!(duration_frames(&row(&[("auralencalc", ""), ("srvdofunc", "18")])).unwrap().0, NO_EXPIRY_FRAMES);
        assert_eq!(duration_frames(&row(&[("auralencalc", ""), ("srvdofunc", "82")])).unwrap().0, NO_EXPIRY_FRAMES);
        assert!(duration_frames(&row(&[("auralencalc", ""), ("srvdofunc", "1")])).is_err());
        assert!(duration_frames(&row(&[("auralencalc", "min(ln12,5)")])).is_err());
        assert!(duration_frames(&row(&[("auralencalc", "0")])).is_err());
        assert!(duration_frames(&row(&[("auralencalc", "-25")])).is_err());
        assert!(duration_frames(&row(&[("auralencalc", "par1 - par2"), ("Param1", "10"), ("Param2", "50")])).is_err());
        assert!(duration_frames(&row(&[("auralencalc", "unknown_tok")])).is_err());
    }
    #[test]
    fn eldritch_blast_duration_requires_confirmed_ward_points() {
        let blast = row(&[
            ("*Id", "384"), ("skill", "Eldritch Blast"), ("auralencalc", ELDRITCH_BLAST_CALC),
            ("Param3", "123"), ("Param4", "7"),
        ]);
        assert!(duration_frames(&blast).unwrap_err().contains("Psychic Ward"));
        for (rank, frames) in [(0, 123), (3, 144), (20, 263)] {
            let result = duration_frames_with_ward(&blast, Some(rank)).unwrap();
            assert_eq!(result, (frames, blast["auralencalc"].clone()));
        }
        assert!(duration_frames_with_ward(&blast, None).is_err());
        for (field, value) in [
            ("*Id", "387"), ("skill", "Psychic Ward"),
            ("auralencalc", "par3 + skill('Psychic Ward'.lvl) * par4"),
            ("auralencalc", "par3 + skill('Psychic Ward'.blvl) * par4 + 1"),
            ("Param3", ""), ("Param4", "invalid"), ("Param3", "-14"),
            ("Param3", "2147483647"), ("Param4", "2147483647"),
        ] {
            let mut bad = blast.clone();
            bad.insert(field.into(), value.into());
            assert!(duration_frames_with_ward(&bad, Some(2)).is_err(), "{field} = {value:?}");
        }
        let armor = row(&[("auralencalc", "ln12"), ("Param1", "3600")]);
        assert_eq!(duration_frames_with_ward(&armor, Some(3)), duration_frames(&armor));
    }

    #[test]
    #[ignore = "reads installed skills.txt through GameFiles"]
    fn eldritch_blast_duration_from_installed_skills() {
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let skill = |id| skills.iter().find(|r| int_of(r, "*Id") == Some(id)).unwrap();
        let blast = skill(384);
        assert_eq!(skill(387)["skill"], "Psychic Ward");
        assert!(duration_frames(blast).is_err());
        for (rank, frames) in [(0, 1000), (1, 1050), (20, 2000)] {
            assert_eq!(duration_frames_with_ward(blast, Some(rank)).unwrap().0, frames);
        }
    }

    /// Every state skill replaces its running instances; Blizzard (a field of missiles) overlaps.
    #[test]
    fn state_skills_replace_their_running_overlay() {
        for id in STATE_SKILLS {
            let k = super::super::lookup_skill(id).unwrap_or_else(|| panic!("{id} on the registry"));
            assert_eq!(k.replaces_running(), Some(RECAST), "{id}");
            assert_eq!(k.off_switch().map(|o| o.0), Some("D2R_BUFF"));
        }
        assert_eq!(super::super::lookup_skill(59).unwrap().replaces_running(), None);
    }
    /// Plan: overlay on top, state cast overlay as a unit sub (when it is another program), caster for the framework.
    #[test]
    fn plan_lists_every_program_once() {
        let es = plan_of_buff(&fixture(58, Some(overlay("energyshield", "es.particles", true)), None));
        assert_eq!((es.program.as_str(), es.missile.as_str(), es.subs.len()), ("es.particles", "energyshield_overlay", 0));
        assert_eq!(es.caster.as_ref().unwrap().program, "lc2.particles");
        assert_eq!(es.range_frames, 3600.0);
        let en = plan_of_buff(&fixture(52, None, Some(overlay("enchant", "en.particles", false))));
        assert_eq!((en.program.as_str(), en.missile.as_str()), ("en.particles", "energyshield_castoverlay"));
        let both = plan_of_buff(&fixture(52, Some(overlay("a", "a.particles", false)), Some(overlay("b", "b.particles", false))));
        assert_eq!(both.all().iter().map(|p| p.program.as_str()).collect::<Vec<_>>(), vec!["a.particles", "b.particles"]);
    }
    /// Units: the state overlay from the release for the state duration (isRunning while it lasts, hardKill ->
    /// hidden at the end), the state cast overlay for the cast clip; labels = the skill (recast match).
    #[test]
    fn units_follow_the_state() {
        let units = units_of_buff(&fixture(58, Some(overlay("energyshield", "es.particles", true)), Some(overlay("enchant", "en.particles", false))), &cast(), None);
        assert_eq!(units.len(), 2);
        let (o, c) = (&units[0], &units[1]);
        assert_eq!((o.delay_s, o.life_s, o.running_for_life, o.hide_at_end), (0.333, 144.0, true, true));
        assert_eq!((c.delay_s, c.life_s, c.running_for_life, c.hide_at_end), (0.333, 0.9, true, false));
        assert!(units.iter().all(|u| u.label == "Energy Shield" && u.anchor == [10.0, 0.0, 20.0] && u.missile_frames.is_none()));
        assert!(!o.policies.is_empty() && c.policies.is_empty());
        // No hook: at the cast origin, heading the cast facing, at rest.
        assert_eq!(o.motion.speed_at(0.0), 0.0);
    }
    /// Enchant (52) cast on a merc anchors at the merc (or cast.target) and does not warp
    /// with the local player; a ground/self Enchant stays on cast.origin with Follow.
    #[test]
    fn enchant_targets_external_unit_when_noted() {
        let mut c = cast();
        c.target = [25.0, 0.0, 35.0];
        let plan = fixture(52, None, Some(overlay("enchant", "en.particles", false)));
        note_enchant_target(Some((1, 4242)));
        let merc_units = units_of_buff(&plan, &c, None);
        assert_eq!(merc_units.len(), 1);
        assert_eq!(merc_units[0].anchor, [25.0, 0.0, 35.0], "merc Enchant anchors at target, not player origin");
        assert!(!merc_units[0].motion.warps_with_player(), "merc Enchant does not warp with player");
        // Next self-Enchant (None) reverts cleanly to cast.origin with Follow.
        note_enchant_target(None);
        let self_units = units_of_buff(&plan, &c, None);
        assert_eq!(self_units.len(), 1);
        assert_eq!(self_units[0].anchor, [10.0, 0.0, 20.0], "self Enchant anchors at caster origin");
        assert!(self_units[0].motion.warps_with_player());
    }
    /// Follow motion: the caster's avatar root minus the anchor, its yaw, its velocity over the clock; another
    /// avatar's root keeps the caster's last root at rest. One test: the root is process global.
    #[test]
    fn follow_motion_tracks_the_caster_avatar() {
        let sorc = AvatarId::Sorceress;
        set_root_at(sorc, [10.0, 0.0, 20.0], 0.0, 100.0);
        let m = Follow::new([10.0, 0.0, 20.0], 0.0, avatar_root());
        assert_eq!(m.path(0.0).0, [0.0; 3]);
        set_root_at(sorc, [13.0, 0.0, 24.0], std::f32::consts::FRAC_PI_2, 100.5);
        let (d, dir) = m.path(1.0);
        assert_eq!(d, [3.0, 0.0, 4.0]);
        assert!((dir[0] - 0.6).abs() < 1e-6 && (dir[2] - 0.8).abs() < 1e-6, "{dir:?}");
        assert!((m.speed_at(1.0) - 10.0).abs() < 1e-4);
        let q = m.rotation_at(1.0).unwrap();
        assert!((q[1] - (std::f32::consts::FRAC_PI_4).sin()).abs() < 1e-6 && (q[3] - (std::f32::consts::FRAC_PI_4).cos()).abs() < 1e-6);
        // Switch to Diablo: the Sorceress' overlay stays at her last root, at rest.
        set_root_at(AvatarId::Diablo, [50.0, 0.0, 50.0], 1.0, 101.0);
        assert_eq!(m.path(2.0).0, [3.0, 0.0, 4.0]);
        assert_eq!(m.speed_at(2.0), 0.0);
        // Back to the Sorceress: velocity restarts at zero (avatar changed), then follows.
        set_root_at(sorc, [13.0, 0.0, 24.0], 0.0, 101.5);
        assert_eq!(m.speed_at(3.0), 0.0);
        assert_eq!(m.path(3.0).0, [3.0, 0.0, 4.0]);
    }
    #[test]
    fn default_mesh_records_from_effect_json() {
        let j = serde_json::json!({"records": [
            {"part": 0, "folder": "bundles/fx-a/0", "featureSetPath": "vfx/materials/Diablo_Uber_Mesh.pkma", "alphaBinding": "source-material-name"},
            {"part": 1, "folder": "bundles/fx-a/1", "featureSetPath": "vfx/materials/Diablo_Default_Mesh.pkma", "alphaBinding": "legacy-unverified"},
            {"part": 2, "folder": "bundles/fx-a/2", "featureSetPath": "vfx/materials/Diablo_Default_Mesh.pkma", "alphaBinding": "default-mesh-source-fields-v1"},
            {"part": 3, "folder": "bundles/fx-a/3", "featureSetPath": "vfx/materials/Diablo_Standard_Mesh.pkma", "alphaBinding": "legacy-unverified"}
        ]});
        assert_eq!(default_mesh_folders(&j), vec!["bundles/fx-a/1".to_string()]);
    }
    /// The live cast pack of every admitted skill; per bundle the Default-Mesh records bound
    /// with the retained beta binding, and the effect after [`withhold_default_mesh`] still binds (Energy
    /// Shield: the swirl record only). Prints the inventory for the report.
    #[test]
    #[ignore = "packs the installed programs"]
    fn default_mesh_bound_in_the_cast_pack() {
        // The cast pack binds Diablo_Default_Mesh records with the Default-mesh adapter; the load-time
        // withhold then matches nothing.
        use super::super::super::cast::{admitted, CastSorc};
        use super::super::super::default_mesh::{bound_record, is_family, SIDECAR};
        let dir = std::env::temp_dir().join(format!("dmesh-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(".local/extracted")]);
        let mut skills = admitted();
        skills.sort();
        let entry = cache.ensure(&CastSorc(skills), &src).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let mut es = None;
        for r in report.iter().filter(|r| r["refused"].is_null()) {
            let (Some(key), Some(source)) = (r["key"].as_str(), r["source"].as_str()) else { continue };
            let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
            let json: serde_json::Value = serde_json::from_slice(&crate::map_particles::pack::read_file(&bundle.join("effect.json")).unwrap()).unwrap();
            let recs = json["records"].as_array().unwrap();
            let family: Vec<&serde_json::Value> = recs.iter().filter(|x| x["featureSetPath"].as_str().is_some_and(is_family)).collect();
            if family.is_empty() {
                continue;
            }
            let bound: Vec<&&serde_json::Value> = family.iter().filter(|x| bound_record(x)).collect();
            let mut modes = BTreeMap::<String, usize>::new();
            for x in &bound {
                *modes.entry(format!("mode {} additive {}", x["shaderTransparencyMode"], x["additive"])).or_default() += 1;
                // The sidecar may be inside the bundle's in-entry pack.
                let has = |p: std::path::PathBuf| crate::map_particles::pack::read_file(&p).is_ok();
                assert!(has(bundle.join(format!("{}", x["part"])).join(SIDECAR)) || has(entry.dir.join(x["folder"].as_str().unwrap()).join(SIDECAR)), "{source}: sidecar");
            }
            let not_applied: Vec<&str> = json["notes"].as_array().unwrap().iter().filter_map(|n| n.as_str()).filter(|n| n.starts_with("Default Mesh adapter not applied")).collect();
            eprintln!("default-mesh inventory: skill {} {source}: {} of {} family records bound ({} of {} records); {modes:?}; not applied: {not_applied:?}", r["skill"], bound.len(), family.len(), family.len(), recs.len());
            let e = crate::map_particles::ParticleEffect::load(source, &bundle, &entry.dir).unwrap();
            let kept = withhold_default_mesh(e.clone(), "test");
            assert_eq!(kept.records.len(), e.records.len(), "adapter-bound records are not withheld ({source})");
            if r["skill"] == 58 && r["caster"].is_null() {
                es = Some((e, bound.len(), family.len()));
            }
        }
        let (e, bound, family) = es.expect("Energy Shield overlay bundle has a Default-Mesh record");
        assert_eq!((e.records.len(), bound, family), (2, 1, 1), "Energy Shield: the disc is adapter-bound");
        crate::map_particles::native_particles::NativeEffect::load(&repo().join(".local/extracted"), e).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    #[ignore = "reads the installed tables"]
    fn state_skills_from_the_tables() {
        let es = buff_plan(&read, 58).unwrap();
        assert_eq!((es.state.as_str(), es.frames), ("energyshield", 3600));
        let o = es.overlay.as_ref().unwrap();
        assert_eq!(o.program, "data/hd/vfx/particles/overlays/sorceress/energyshield/energyshield_Overlay.particles");
        assert!(o.hard_kill_on_destroy);
        assert_eq!(o.offset, [0.0; 3], "Energy Shield reference: identity overlay transform");
        assert_eq!(es.caster.as_ref().unwrap().overlay, "light_cast_2");
        for (id, cast) in [(40, "ice_cast_1"), (50, "ice_cast_2"), (60, "ice_cast_3")] {
            let p = buff_plan(&read, id).unwrap();
            assert_eq!(p.frames, 3600, "{id}");
            let o = p.overlay.as_ref().unwrap();
            assert_eq!(o.program, "data/hd/vfx/particles/overlays/sorceress/shiverarmor/fx_ice_shivern_armor.particles");
            assert!(!o.hard_kill_on_destroy);
            assert_eq!(p.caster.as_ref().unwrap().overlay, cast);
            eprintln!("{id}: overlay offset {:?}", o.offset);
        }
        let en = buff_plan(&read, 52).unwrap();
        assert!(en.overlay.is_none());
        assert_eq!(en.state_cast.as_ref().unwrap().program, "data/hd/vfx/particles/overlays/sorceress/enchant/vfx_enchant.particles");
        assert!(en.not_drawn.iter().any(|n| n.contains("itemtrans cred")));
        assert!(en.caster.is_none() && en.caster_withheld.is_none(), "skills.txt names no Enchant castoverlay");
        // Warmth: passive, no state.
        assert!(buff_plan(&read, 37).is_err());
        // The registry plans: every program once, caster overlays for the framework.
        for id in STATE_SKILLS {
            let p = super::super::plan_of(&read, id).unwrap();
            assert!(!p.program.is_empty() && (p.caster.is_some() || id == 52), "{id}");
        }
    }
    fn hit(event: &str, func: i32, on: HitOn, n: usize) -> Hit {
        Hit { event: event.into(), func, on, overlays: (0..n).map(|i| overlay(&format!("energyshieldhit{i}"), &format!("dir{i}.particles"), false)).collect(), freeze: None, chill: None }
    }
    #[test]
    fn hit_events_trigger_on_their_blow() {
        assert!(hit("damagedinmelee", 2, HitOn::Attacker, 1).triggers(true));
        assert!(!hit("damagedinmelee", 2, HitOn::Attacker, 1).triggers(false));
        assert!(hit("attackedinmelee", 3, HitOn::Attacker, 1).triggers(true));
        assert!(hit("absorbdamage", 24, HitOn::OwnerByDirection, 8).triggers(false));
        assert!(!hit("hitbymissile", 1, HitOn::Attacker, 1).triggers(true));
    }
    /// Frozen Armor's attacker freeze from the cold columns: the resist shortens it, a boss gets cold instead,
    /// coldeffect >= 0 is never frozen, the difficulty divisor divides it.
    #[test]
    fn frozen_armor_freeze_follows_the_cold_rules() {
        let ms = b"Id\tcoldeffect\tResCo\tboss\nhellbovine\t-50\t\t\nresist\t-50\t50\t\nboss\t-50\t\t1\nwarm\t0\t\t\n";
        let dl = b"Name\tMonsterFreezeDivisor\tMonsterColdDivisor\nNormal\t1\t1\n";
        let f = FreezeOnHit { length: Ok(30), formula: "calc1".into(), tables: crate::map_particles::hitend::ColdTables::parse(ms, dl) };
        use d2r_game::missile_unit_hit::ColdOutcome as C;
        assert_eq!(f.outcome("hellbovine"), Ok(C::Freeze { frames: 30 }));
        assert_eq!(f.outcome("Resist"), Ok(C::Freeze { frames: 15 }));
        assert_eq!(f.outcome("boss"), Ok(C::Cold { frames: 30, cold_effect: -50 }));
        assert!(matches!(f.outcome("warm"), Ok(C::None(_))));
        assert!(f.outcome("nosuch").is_err());
        let g = FreezeOnHit { length: Err("x".into()), ..f };
        assert!(g.outcome("hellbovine").is_err());
    }
    /// Shiver Armor's cold hit from the cold columns: the resist shortens the length, MonsterColdDivisor
    /// divides it, coldeffect 0 gives no state, a boss is chilled too (cold, not freeze), a non-cold EType is an error.
    #[test]
    fn shiver_armor_chill_follows_the_cold_rules() {
        let ms = b"Id	coldeffect	ResCo	boss
hellbovine	-50		
resist	-50	50	
boss	-30		1
warm	0		
";
        let dl = |div: i32| format!("Name	MonsterFreezeDivisor	MonsterColdDivisor
Normal	1	{div}
");
        let c = |div: i32| ChillOnHit { skill: "Shiver Armor".into(), etype: "cold".into(), length: Ok(100), tables: crate::map_particles::hitend::ColdTables::parse(ms, dl(div).as_bytes()) };
        use d2r_game::missile_unit_hit::ColdOutcome as C;
        assert_eq!(c(1).outcome("hellbovine"), Ok(C::Cold { frames: 100, cold_effect: -50 }));
        assert_eq!(c(1).outcome("resist"), Ok(C::Cold { frames: 50, cold_effect: -50 }));
        assert_eq!(c(2).outcome("hellbovine"), Ok(C::Cold { frames: 50, cold_effect: -50 }));
        assert_eq!(c(1).outcome("boss"), Ok(C::Cold { frames: 100, cold_effect: -30 }));
        assert!(matches!(c(1).outcome("warm"), Ok(C::None(_))));
        assert!(c(1).outcome("nosuch").is_err());
        assert!(ChillOnHit { etype: "fire".into(), ..c(1) }.outcome("hellbovine").is_err());
    }
    #[test]
    fn direction_index_rounds_to_eight() {
        use std::f32::consts::{FRAC_PI_4, PI};
        assert_eq!(direction_index(0.0), 0);
        assert_eq!(direction_index(FRAC_PI_4), 1);
        assert_eq!(direction_index(PI), 4);
        assert_eq!(direction_index(-FRAC_PI_4), 7);
        assert_eq!(direction_index(0.3), 0);
        assert_eq!(direction_index(2.0 * PI), 0);
    }
    #[test]
    fn hit_units_go_on_attacker_or_owner() {
        let b = fixture(58, None, None);
        let mut t = HitTicker::new(&b, hit("damagedinmelee", 2, HitOn::Attacker, 1), &cast());
        assert!(t.units_of(7, "cow", [1.0, 0.0, 2.0], 0.0, false, [0.0; 3]).is_empty(), "missile blow: no melee event");
        let u = t.units_of(7, "cow", [1.0, 0.0, 2.0], 0.0, true, [0.0; 3]);
        assert_eq!(u.len(), 1);
        assert_eq!((u[0].anchor, u[0].delay_s, u[0].running_for_life, u[0].hide_at_end), ([1.0, 0.0, 2.0], 0.0, true, false));
        assert_eq!(u[0].policies.len(), 1, "policy on the first hit");
        assert!(t.units_of(7, "cow", [1.0, 0.0, 2.0], 0.0, true, [0.0; 3])[0].policies.is_empty(), "policy once");
        // Energy Shield: attacker west of the owner -> the event direction (attacker -> owner) points +X; the owner ->
        // attacker angle is PI -> row 4.
        let mut t = HitTicker::new(&b, hit("absorbdamage", 24, HitOn::OwnerByDirection, 8), &cast());
        let u = t.units_of(7, "cow", [-5.0, 0.0, 0.0], 0.0, true, [3.0, 0.0, 4.0]);
        assert_eq!(u[0].program, "dir4.particles");
        assert_eq!(u[0].anchor, [3.0, 0.0, 4.0]);
        assert_eq!(t.until_s, t.start_s + b.duration_s());
    }
    #[test]
    #[ignore = "reads the installed tables"]
    fn hit_overlays_from_the_tables() {
        let es = buff_plan(&read, 58).unwrap().hit.unwrap();
        assert_eq!((es.event.as_str(), es.func, es.on), ("absorbdamage", 24, HitOn::OwnerByDirection));
        assert_eq!(es.overlays.len(), 8);
        for (i, o) in es.overlays.iter().enumerate() {
            assert_eq!(o.overlay, format!("energyshieldhit{i}"));
            eprintln!("ES hit {i}: {} offset {:?}", o.program, o.offset);
        }
        let fa = buff_plan(&read, 40).unwrap();
        let h = fa.hit.as_ref().unwrap();
        assert_eq!((h.event.as_str(), h.func, h.on, h.overlays[0].overlay.as_str()), ("damagedinmelee", 2, HitOn::Attacker, "frozenarmor_hit"));
        eprintln!("FA hit: {} offset {:?}", h.overlays[0].program, h.overlays[0].offset);
        // Frozen Armor freezes the melee attacker: calc1 ln56 * (100 + synergies * par8) / 100 at level 1 = Param5.
        let fz = h.freeze.as_ref().expect("Frozen Armor freeze");
        let s = tsv_rows(&read(SKILLS_TXT).unwrap()).into_iter().find(|r| int_of(r, "*Id") == Some(40)).unwrap();
        assert_eq!(fz.length, Ok(int_of(&s, "Param5").unwrap()), "{}", fz.formula);
        let len = *fz.length.as_ref().unwrap();
        eprintln!("FA freeze: {} = {len} frames at level 1", fz.formula);
        assert_eq!(fz.outcome("hellbovine"), Ok(d2r_game::missile_unit_hit::ColdOutcome::Freeze { frames: len }));
        let sh = buff_plan(&read, 50).unwrap();
        let h = sh.hit.as_ref().unwrap();
        assert_eq!((h.event.as_str(), h.func, h.on, h.overlays[0].overlay.as_str()), ("attackedinmelee", 3, HitOn::Attacker, "shiverarmor_hit"));
        eprintln!("SA hit: {} offset {:?}", h.overlays[0].program, h.overlays[0].offset);
        // Shiver Armor chills the melee attacker: EType cold, ELen 100 at level 1 (ELevLen1 empty).
        assert!(h.freeze.is_none());
        let ch = h.chill.as_ref().expect("Shiver Armor chill");
        assert_eq!((ch.skill.as_str(), ch.etype.as_str(), ch.length.clone()), ("Shiver Armor", "cold", Ok(100)));
        let o = ch.outcome("hellbovine").unwrap();
        eprintln!("SA chill: hellbovine {o:?}");
        assert!(matches!(o, d2r_game::missile_unit_hit::ColdOutcome::Cold { frames: 100, .. }), "{o:?}");
        assert!(fa.hit.as_ref().unwrap().chill.is_none());
        // Chilling Armor's returned bolt plan.
        let s60 = tsv_rows(&read(SKILLS_TXT).unwrap()).into_iter().find(|r| int_of(r, "*Id") == Some(60)).unwrap();
        let rb = return_bolt_plan(&read, &s60).unwrap().expect("Chilling Armor eventfunc 1");
        assert_eq!((rb.event.as_str(), rb.missile.as_str(), rb.row.vel, rb.row.range), ("hitbymissile", "chillingarmorbolt", 18, 25));
        assert!(return_bolt_plan(&read, &s).unwrap().is_none(), "Frozen Armor has no returned bolt");
        let ca = buff_plan(&read, 60).unwrap();
        assert!(ca.hit.is_none());
        assert!(ca.not_drawn.iter().any(|n| n.contains("hit overlay") && n.contains("eventfunc 1")), "{:?}", ca.not_drawn);
        // The plan binds every hit program as a sub (bound at the cast start).
        let p = plan_of_buff(&buff_plan(&read, 58).unwrap());
        let all = p.all();
        for o in &es.overlays {
            assert!(all.iter().any(|q| q.program == o.program), "{}", o.program);
        }
    }

    /// The group rule from rows: srvdofunc 18 + a non-zero states.txt group; the other rows of the group.
    /// Every overlay program a recast or group cast ends (state overlay, state cast overlay, caster overlay of
    /// the state skills 40 / 50 / 60 / 58 / 52 and Thunder Storm 57) with its definition's hardKillOnDestroy. A soft
    /// stop after 3 s of running: no layer spawns more than one tick after the stop (printed: alive per layer at the
    /// stop, +1, +4, +10 and +17 s, and when the last particle died). hardKillOnDestroy true programs end as Cut.
    #[test]
    #[ignore = "reads the installed tables and programs"]
    fn ended_overlays_run_out_without_new_births() {
        use d2r_particles::pvm::EffectProgram;
        let mut seen = std::collections::BTreeSet::new();
        for id in [40, 50, 60, 58, 52, 57] {
            let b = buff_plan(&read, id).unwrap_or_else(|e| panic!("{id}: {e}"));
            for (role, o) in [("state overlay", &b.overlay), ("state castoverlay", &b.state_cast), ("caster overlay", &b.caster)] {
                let Some(o) = o.as_ref() else { continue };
                if !seen.insert(o.program.clone()) {
                    continue;
                }
                assert_eq!(hard_kill_of(&o.program), Some(o.hard_kill_on_destroy), "{} registry", o.program);
                let mode = end_mode_of(Some(o.hard_kill_on_destroy), true);
                eprintln!("PROGRAM {id} {} {role} {} -> {} hardKillOnDestroy {} -> {mode:?}", b.name, o.overlay, o.program, o.hard_kill_on_destroy);
                if mode == EndMode::Cut {
                    assert!(o.hard_kill_on_destroy);
                    continue;
                }
                let program = Arc::new(EffectProgram::bind(&read(&o.program).unwrap()).unwrap());
                let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, native_axes: true, ..Default::default() };
                let mut inst = super::super::super::cast::new_instance(program, cfg).unwrap();
                let stop = 3 * 60;
                let (mut alive_at_stop, mut spawned_after, mut last_alive, mut grew) = (0usize, Vec::new(), 0usize, Vec::new());
                let mut layers_at = BTreeMap::new();
                for k in 0..(20 * 60) {
                    inst.set_owner_pose([0.0; 3], [0.0, 0.0, 0.0, 1.0]);
                    if k == stop {
                        inst.stop_effect();
                    }
                    inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("{}: tick {k}: {}", o.program, e.0));
                    let alive: usize = (0..inst.layer_count()).map(|l| inst.alive(l)).sum();
                    if k == stop {
                        alive_at_stop = alive;
                    }
                    if k == stop + 1 {
                        spawned_after = inst.spawned_totals.clone();
                    }
                    if k > stop + 1 && grew.is_empty() && inst.spawned_totals != spawned_after {
                        grew = (0..spawned_after.len()).filter(|&l| inst.spawned_totals[l] != spawned_after[l]).collect();
                    }
                    if alive > 0 {
                        last_alive = k;
                    }
                    if [stop, stop + 60, stop + 240, stop + 600, 20 * 60 - 1].contains(&k) {
                        layers_at.insert(k, (0..inst.layer_count()).map(|l| inst.alive(l)).collect::<Vec<_>>());
                    }
                }
                for (k, v) in &layers_at {
                    eprintln!("RUNOUT {} +{:.1} s: alive per layer {v:?}", o.program, (*k as f32 - stop as f32) / 60.0);
                }
                let out_s = (last_alive as f32 + 1.0 - stop as f32) / 60.0;
                eprintln!("RUNOUT {}: alive at the stop {alive_at_stop}, last particle {out_s:.3} s after the stop, layers spawning after the stop {grew:?}", o.program);
                assert!(alive_at_stop > 0, "{}: nothing alive while running", o.program);
                assert!(grew.is_empty(), "{}: births after the soft stop in layers {grew:?}", o.program);
                // Layers whose particles outlive 17 s after the stop are listed (RUNOUT lines), not failed: what ends
                // them in the game is UNRESOLVED (the viewer ends the run-out by AFTER_RANGE_CAP_S, AUTHORED).
            }
        }
        assert!(!seen.is_empty());
    }
    /// Soft stop only for a known definition with hardKillOnDestroy false and the switch on.
    #[test]
    fn end_mode_from_hard_kill() {
        assert_eq!(end_mode_of(Some(false), true), EndMode::SoftStop);
        assert_eq!(end_mode_of(Some(true), true), EndMode::Cut);
        assert_eq!(end_mode_of(None, true), EndMode::Cut);
        assert_eq!(end_mode_of(Some(false), false), EndMode::Cut);
        note_hard_kill("Data/HD/test_soft.particles", false);
        note_hard_kill("data/hd/test_hard.particles", true);
        assert_eq!(hard_kill_of("data/hd/test_soft.particles"), Some(false));
        if soft_stop_on() {
            assert_eq!(end_mode("data/hd/test_soft.particles"), EndMode::SoftStop);
        }
        assert_eq!(end_mode("DATA/HD/TEST_HARD.particles"), EndMode::Cut);
        assert_eq!(end_mode("data/hd/never_read.particles"), EndMode::Cut);
    }
    #[test]
    fn state_group_from_rows() {
        let skills = vec![
            row(&[("*Id", "40"), ("skill", "Frozen Armor"), ("aurastate", "frozenarmor"), ("srvdofunc", "18")]),
            row(&[("*Id", "50"), ("skill", "Shiver Armor"), ("aurastate", "shiverarmor"), ("srvdofunc", "18")]),
            row(&[("*Id", "58"), ("skill", "Energy Shield"), ("aurastate", "energyshield"), ("srvdofunc", "23")]),
            row(&[("*Id", "68"), ("skill", "Bone Armor"), ("aurastate", "bonearmor"), ("srvdofunc", "18")]),
            row(&[("*Id", "99"), ("skill", "Loner"), ("aurastate", "loner"), ("srvdofunc", "18")]),
        ];
        let states = vec![
            row(&[("state", "frozenarmor"), ("group", "1")]),
            row(&[("state", "shiverarmor"), ("group", "1")]),
            row(&[("state", "energyshield"), ("group", "")]),
            row(&[("state", "bonearmor"), ("group", "1")]),
            row(&[("state", "loner"), ("group", "")]),
        ];
        let g = state_group(&skills, &states, &skills[1]).unwrap();
        assert_eq!(g.group, 1);
        assert_eq!(g.others.iter().map(|o| o.0).collect::<Vec<_>>(), vec![40, 68]);
        assert_eq!(state_group(&skills, &states, &skills[2]), None, "srvdofunc 23 removes no group");
        assert_eq!(state_group(&skills, &states, &skills[4]), None, "group 0: SKILLS_RemoveStatesInGroup does nothing");
        let mut es = skills[2].clone();
        es.insert("srvdofunc".into(), "18".into());
        assert_eq!(state_group(&skills, &states, &es), None, "energyshield has no group");
    }

    /// Shiver Armor cast after Frozen Armor: the Frozen Armor hit watch ends (no more freezes, the watch is
    /// done), Shiver Armor chills the next attacker and does not freeze it. CPU, global unit registry.
    #[test]
    fn shiver_cast_after_frozen_armor_ends_the_freeze() {
        use crate::map_monsters::{chill_now, frozen_now};
        use crate::map_units::{UnitKind, with_units};
        use d2r_game::missile_unit_hit::ColdOutcome;
        let ms = b"Id\tcoldeffect\tResCo\tboss\nhellbovine\t-50\t\t\n";
        let dl = b"Name\tMonsterFreezeDivisor\tMonsterColdDivisor\nNormal\t1\t1\n";
        let tables = || crate::map_particles::hitend::ColdTables::parse(ms, dl);
        let mut frozen_hit = hit("damagedinmelee", 2, HitOn::Attacker, 1);
        frozen_hit.freeze = Some(FreezeOnHit { length: Ok(30), formula: "calc1".into(), tables: tables() });
        let mut shiver_hit = hit("attackedinmelee", 3, HitOn::Attacker, 1);
        shiver_hit.chill = Some(ChillOnHit { skill: "Shiver Armor".into(), etype: "cold".into(), length: Ok(100), tables: tables() });
        assert_eq!(shiver_hit.chill.as_ref().unwrap().outcome("hellbovine"), Ok(ColdOutcome::Cold { frames: 100, cold_effect: -50 }));
        let mut fa = fixture(40, None, None);
        fa.name = "Frozen Armor".into();
        let mut sa = fixture(50, None, None);
        sa.name = "Shiver Armor".into();
        let (a, b) = with_units(|r| {
            let k = r.add_kind(UnitKind { monstats: "hellbovine".into(), hp_range: [100_000, 100_000], ..UnitKind::hell_bovine() });
            (r.spawn(k, [9101.0, 0.0, 9101.0], 0.0), r.spawn(k, [9111.0, 0.0, 9101.0], 0.0))
        });
        let c = cast();
        let plan = plan_of_buff(&fixture(58, Some(overlay("x", "x.particles", false)), None));
        let ctx = |t: f32| TickCtx { plan: &plan, cast: &c, t_s: t, caster_pos: c.origin, caster_active: true, held: false, held_s: 0.0, input_present: false };
        let group = 1153_001; // a test-only group number (the global holder map is shared with other tests)
        let mut frozen = HitTicker::new(&fa, frozen_hit, &c).in_group(Some((group, take_group(group))));
        // Frozen Armor up: cow a hits in melee -> frozen.
        with_units(|r| r.player_attacked(a, 0.0, true, c.origin));
        let out = frozen.frame(25, &ctx(1.0));
        assert!(!out.done && !out.units.is_empty(), "Frozen Armor hit overlay on the attacker");
        assert!(frozen_now(a).is_some(), "Frozen Armor froze the attacker");
        // Shiver Armor cast: takes the group (SKILLS_RemoveStatesInGroup), its own watch starts after this.
        let mut shiver = HitTicker::new(&sa, shiver_hit, &c).in_group(Some((group, take_group(group))));
        assert!(!frozen.holds_state() && shiver.holds_state());
        // Cow b hits in melee: Frozen Armor's watch is done and draws / freezes nothing; Shiver Armor chills b.
        with_units(|r| r.player_attacked(b, 0.0, true, c.origin));
        let out = frozen.frame(50, &ctx(2.0));
        assert!(out.done && out.units.is_empty(), "the ended Frozen Armor watch is done");
        let out = shiver.frame(50, &ctx(2.0));
        assert!(!out.units.is_empty(), "Shiver Armor hit overlay on the attacker");
        assert_eq!(frozen_now(b), None, "no freeze after the Shiver Armor cast");
        assert_eq!(chill_now(b), Some(-50), "Shiver Armor chill");
        // Off switch semantics: without a group the watch never ends by a cast of another skill.
        let free = HitTicker::new(&fa, hit("damagedinmelee", 2, HitOn::Attacker, 1), &c);
        assert!(free.holds_state());
    }

    /// The installed tables: states.txt group 1 = frozenarmor, shiverarmor, chillingarmor, bonearmor; the
    /// three armours start with srvdofunc 18. Energy Shield, Enchant and Thunder Storm (other srvdofuncs, no group)
    /// end nothing.
    #[test]
    #[ignore = "reads the installed tables"]
    fn armour_group_from_the_tables() {
        for (id, others) in [(40, vec![50, 60, 68]), (50, vec![40, 60, 68]), (60, vec![40, 50, 68])] {
            let g = group_plan(&read, id).unwrap().unwrap_or_else(|| panic!("{id}: no group"));
            assert_eq!(g.group, 1, "{id}");
            let mut got: Vec<u32> = g.others.iter().map(|o| o.0).collect();
            got.sort();
            assert!(others.iter().all(|o| got.contains(o)), "{id}: {got:?} / {:?}", g.others);
            eprintln!("{id} group {}: ends {:?}", g.group, g.others);
        }
        for id in [58, 52, 57] {
            assert_eq!(group_plan(&read, id).unwrap(), None, "{id}");
        }
    }
    /// Ice Blast impact diagnostic (evidence only): per-layer alive timeline of the Ice Blast hit program
    /// (freezingarrowexp1 -> fx_ice_freeze_explode_center) in this runtime, (a) always running, as in the reference
    /// impact capture (240 frames, no missile frames), and (b) as the viewer plays it
    /// (missiles.txt Range 16 at 25 Hz, effect not running after 0.64 s). Printed for the comparison with the
    /// capture's own per-layer counts; asserts only that the program binds and runs.
    #[test]
    #[ignore = "reads an installed program"]
    fn ice_blast_hit_center_timeline() {
        use d2r_particles::pvm::EffectProgram;
        let src = "data/hd/vfx/particles/missiles/ice_IceFreezeExplodeCenter/fx_ice_freeze_explode_center.particles";
        let program = Arc::new(EffectProgram::bind(&read(src).unwrap()).unwrap());
        // First numeric word of the exposure / blend / lighting properties of every drawn layer (native_particles reader).
        for li in 0..program.layers.len() {
            let Ok(props) = super::super::super::native_particles::renderer_properties(&program, li, 0) else { continue };
            let kv: Vec<String> = props.iter().filter(|(k, _)| k.contains("Exposure") || k.contains("Soft") || k.contains("Transparent.Type") || k.contains("Lit") || k.contains("Emissive") || k.contains("Intensity") || k.contains("BillboardingMode")).map(|(k, v)| if *v < 0x100 { format!("{k}={v}") } else { format!("{k}={}", f32::from_bits(*v)) }).collect();
            eprintln!("ICEHIT props layer {li}: {}", kv.join(" | "));
        }
        for (label, frames) in [("always running", None), ("viewer Range 16 at 25 Hz", Some((16.0f32, 25.0f32)))] {
            let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, native_axes: true, missile_frames: frames, ..Default::default() };
            let mut inst = super::super::super::cast::new_instance(program.clone(), cfg).unwrap();
            let n = inst.layer_count();
            let (mut first, mut last, mut peak) = (vec![-1i32; n], vec![-1i32; n], vec![0usize; n]);
            for f in 0..240 {
                inst.tick_frame(1.0 / 60.0).unwrap();
                let alive: Vec<usize> = (0..n).map(|l| inst.alive(l)).collect();
                for l in 0..n {
                    if alive[l] > 0 {
                        if first[l] < 0 {
                            first[l] = f;
                        }
                        last[l] = f;
                        peak[l] = peak[l].max(alive[l]);
                    }
                }
                if [0, 3, 6, 12, 18, 24, 30, 36, 48, 60, 90, 120, 180, 239].contains(&f) {
                    eprintln!("ICEHIT {label} frame {f}: {alive:?}");
                }
            }
            for l in 0..n {
                if peak[l] > 0 {
                    eprintln!("ICEHIT {label} L {l} first {} last {} peak {}", first[l], last[l], peak[l]);
                }
            }
        }
    }

    /// Per-layer timeline of the Ice Bolt impact (fx_ice_arrow_explode) from the packed
    /// Sorceress entry: live records, mean / max size, mean Color.Color, mean height and the widest horizontal offset per
    /// layer, always running and under the viewer's Range 16 at 25 Hz. Diagnostic print only (which layers make the game's
    /// ground disc and round cloud); asserts only that the program runs.
    #[test]
    #[ignore = "packs the installed programs"]
    fn ice_bolt_impact_layers() {
        use super::super::super::cast::{admitted, new_instance, CastSorc};
        use super::super::super::native_particles::NativeEffect;
        let dir = std::env::temp_dir().join(format!("iblayers-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(".local/extracted")]);
        let mut skills = admitted();
        skills.sort();
        let entry = cache.ensure(&CastSorc(skills), &src).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let f = |s: &[u8], o: usize| f32::from_le_bytes(s[o..o + 4].try_into().unwrap());
        let mut ran = 0;
        for key in ["1137iceexplode", "1137freezingarrowexp1"] {
            let Some(r) = report.iter().find(|r| r["refused"].is_null() && r["key"].as_str() == Some(key)) else { continue };
            let source = r["source"].as_str().unwrap();
            let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
            let e = crate::map_particles::ParticleEffect::load(source, &bundle, &entry.dir).unwrap();
            let n = NativeEffect::load(&repo().join(".local/extracted"), e).unwrap();
            // Event wiring of the source program: which layer kicks which channel, which channel spawns which layer.
            for (li, l) in n.program.layers.iter().enumerate() {
                let kicks: Vec<String> = l.kicked_events.iter().map(|k| format!("{} ({} el)", k.channel, k.elements.len())).collect();
                let funcs: Vec<String> = l.scopes().iter().flat_map(|sc| sc.functions.iter().map(|f| f.symbol.clone())).filter(|f| f.contains("trigger") || f.contains("kill") || f.contains("intersect") || f.contains("isRunning") || f.contains("event")).collect();
                eprintln!("IBWIRE	{key}	L{li}	renderers {}	root_event {}	kicks [{}]	funcs [{}]", l.renderers.len(), l.root_event.len(), kicks.join(", "), funcs.join(", "));
            }
            for r in &n.program.routes {
                eprintln!("IBWIRE	{key}	route channel {} -> L{} (global event {})", r.channel, r.target, r.global_event);
            }
            eprintln!("IBWIRE	{key}	unresolved {:?} stubs {:?} host {:?}", n.program.unresolved_functions, n.program.reference_stubs, n.program.probe_host_functions);
            // Also with `scene.intersect` answering "no hit" (the hitend / units / enchant host
            // policy), against the reference stub's hit at distance 0.
            for (label, frames, no_hit) in [("always", None, false), ("range16@25", Some((16.0f32, 25.0f32)), false), ("always nohit", None, true), ("range16@25 nohit", Some((16.0f32, 25.0f32)), true)] {
                let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, native_axes: true, missile_frames: frames, camera_position: [-16.26, 19.28, -16.26], no_scene_hit: no_hit, ..Default::default() };
                let mut inst = new_instance(n.program.clone(), cfg).unwrap();
                inst.set_owner_pose([0.0; 3], super::super::super::diablo::heading_quat([1.0, 0.0, 0.0]));
                for fr_i in 0..150 {
                    inst.tick_frame(1.0 / 60.0).unwrap();
                    if ![2, 6, 12, 18, 24, 30, 39, 48, 60, 75, 90, 120, 149].contains(&fr_i) {
                        continue;
                    }
                    let frames = n.frames(&inst).unwrap();
                    // layer -> (count, sum size x, max size, sum rgba, sum y, max horizontal radius)
                    let mut acc = BTreeMap::<usize, (usize, f32, f32, [f32; 4], f32, f32)>::new();
                    for (c, fr) in n.configs.iter().zip(&frames) {
                        let s = &fr.sample[..];
                        if s[304..308] == [0; 4] {
                            continue;
                        }
                        let a = acc.entry(c.layer).or_insert((0, 0.0, 0.0, [0.0; 4], 0.0, 0.0));
                        a.0 += 1;
                        a.1 += f(s, 16);
                        a.2 = a.2.max(f(s, 16)).max(f(s, 20));
                        for k in 0..4 {
                            a.3[k] += f(s, 48 + 64 + 4 * k);
                        }
                        a.4 += f(s, 4);
                        a.5 = a.5.max(f(s, 0).hypot(f(s, 8)));
                    }
                    let row: Vec<String> = acc.iter().map(|(l, (k, sx, mx, c, y, rad))| {
                        let k1 = *k as f32;
                        format!("L{l} n{k} size {:.2}/{:.2} rgba [{:.2},{:.2},{:.2},{:.2}] y {:.2} r {:.2}", sx / k1, mx, c[0] / k1, c[1] / k1, c[2] / k1, c[3] / k1, y / k1, rad)
                    }).collect();
                    eprintln!("IBLAYERS	{key}	{label}	frame {fr_i} ({:.2} s)	{}", (fr_i + 1) as f32 / 60.0, row.join(" | "));
                }
                ran += 1;
            }
        }
        assert!(ran > 0, "no Ice Bolt impact bundle in the pack");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Diagnose why the big flash quads L11 `Flash_Core` / L26 `flash_Center` draw nothing on the GPU while L31 `Smoke`
    /// (same billboard pair family, same screen-aligned export) does. Live frames of the impact (no-hit host policy) are
    /// exported with `export_frame_at` under a map-like camera (eye at the pack's camera direction, 16:9, reversed
    /// infinite depth), and the billboard VS position math (`o0 = (v0 * cb3[5..8]) * cb3[13..16]`)
    /// is applied to each record's VFX76 corners. Prints the live sample fields (pos, size, Color, UV scale/offset,
    /// contributions, fade, exposure) and the clip / NDC corners. Diagnostic only; no source value is changed.
    #[test]
    #[ignore = "packs the installed programs"]
    fn ice_bolt_flash_clip() {
        use super::super::super::cast::{admitted, new_instance, CastSorc};
        use super::super::super::native_particles::NativeEffect;
        use crate::map_particles::{export_frame_at, mat, translate};
        let dir = std::env::temp_dir().join(format!("ibclip-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(".local/extracted")]);
        let mut skills = admitted();
        skills.sort();
        let entry = cache.ensure(&CastSorc(skills), &src).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let key = "1137iceexplode";
        let r = report.iter().find(|r| r["refused"].is_null() && r["key"].as_str() == Some(key)).expect("impact bundle");
        let source = r["source"].as_str().unwrap();
        let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
        let e = crate::map_particles::ParticleEffect::load(source, &bundle, &entry.dir).unwrap();
        let n = NativeEffect::load(&repo().join(".local/extracted"), e).unwrap();
        let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, native_axes: true, missile_frames: Some((16.0, 25.0)), camera_position: [-16.26, 19.28, -16.26], no_scene_hit: true, ..Default::default() };
        let mut inst = new_instance(n.program.clone(), cfg).unwrap();
        inst.set_owner_pose([0.0; 3], super::super::super::diablo::heading_quat([1.0, 0.0, 0.0]));
        // Map-like camera: LH row-vector look-to (map_viewer::look_to_original form) toward the hit, 16:9.
        let target = [0.0f32, 5.0, 1.5];
        let eye = [target[0] - 16.26, target[1] + 19.28, target[2] - 16.26];
        let nrm = |v: [f32; 3]| {
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            [v[0] / l, v[1] / l, v[2] / l]
        };
        let cr = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let dt = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let z = nrm([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
        let x = nrm(cr(z, [0., 1., 0.]));
        let y = cr(x, z);
        let view = [x[0], y[0], z[0], 0., x[1], y[1], z[1], 0., x[2], y[2], z[2], 0., -dt(x, eye), -dt(y, eye), -dt(z, eye), 1.];
        let p11 = 1.0 / (25f32.to_radians()).tan();
        let projection = [p11 * 9.0 / 16.0, 0., 0., 0., 0., p11, 0., 0., 0., 0., 0., 1., 0., 0., 0.1, 0.];
        let world = translate(target);
        let f = |s: &[u8], o: usize| f32::from_le_bytes(s[o..o + 4].try_into().unwrap());
        for fr_i in 0..14 {
            inst.tick_frame(1.0 / 60.0).unwrap();
            if ![3, 6, 10].contains(&fr_i) {
                continue;
            }
            let frames = n.frames(&inst).unwrap();
            for (ri, (c, fr)) in n.configs.iter().zip(&frames).enumerate() {
                if ![11, 26, 31].contains(&c.layer) || fr.sample[304..308] == [0; 4] {
                    continue;
                }
                let s = &fr.sample[..];
                let fl = |o: usize, k: usize| (0..k).map(|i| format!("{:.3}", f(s, o + 4 * i))).collect::<Vec<_>>().join(",");
                eprintln!("IBCLIP frame {fr_i} L{} rec {ri}: pos [{}] size [{}] rot [{}] | Color [{}] BaseUV [{}] BlendUV [{}] MaskUV [{}] AlphaUV [{}] contrib [{}] fade {:.3} exp {:.3} phys {:.3} | side {:?}", c.layer, fl(0, 4), fl(16, 4), fl(32, 4), fl(112, 4), fl(128, 4), fl(144, 4), fl(160, 4), fl(176, 4), fl(192, 2), f(s, 200), f(s, 204), f(s, 208), fr.side.keys().collect::<Vec<_>>());
                let rec = &n.effect.records[ri];
                match export_frame_at(rec, fr, &world, &view, &projection, [1920, 1080]) {
                    Err(e) => eprintln!("IBCLIP   export error {e}"),
                    Ok((cb, _stream)) => {
                        let m = |at: usize| -> [f32; 16] { std::array::from_fn(|i| f(&cb[..], at + 4 * i)) };
                        let (mvf, fp) = (m(80), m(208));
                        let total = mat(&mvf, &fp);
                        let vb = &n.effect.geometry[ri].0;
                        let mut corners = Vec::new();
                        for v in vb.chunks_exact(76) {
                            let p = [f(v, 0), f(v, 4), f(v, 8), 1.0];
                            let clip: [f32; 4] = std::array::from_fn(|j| (0..4).map(|k| p[k] * total[k * 4 + j]).sum());
                            let vs: [f32; 4] = std::array::from_fn(|j| (0..4).map(|k| p[k] * mvf[k * 4 + j]).sum());
                            corners.push(format!("v({:.2},{:.2},{:.2}) view z {:.2} ndc({:.3},{:.3}) depth {:.5}", p[0], p[1], p[2], vs[2], clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]));
                        }
                        eprintln!("IBCLIP   {} corners: {}", vb.len() / 76, corners.join(" | "));
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only the Ice Bolt impact program gets the no-hit scene (pack and live instance, through the
    /// hitend hook); other cold programs keep the reference stub.
    #[test]
    fn icebolt_impact_no_scene_hit() {
        let mut c = InstanceConfig::default();
        crate::map_particles::hitend::impact_host_pack("data/hd/vfx/particles/missiles/Ice_IceArrowExplode/fx_ice_arrow_explode.particles", &mut c);
        assert!(c.no_scene_hit);
        for other in ["data/hd/vfx/particles/missiles/ice_IceFreezeExplodeCenter/fx_ice_freeze_explode_center.particles", "data/hd/vfx/particles/missiles/ice_bolt/fx_ice_projectile_bolt_fr_a.particles"] {
            let mut c = InstanceConfig::default();
            crate::map_particles::hitend::impact_host_pack(other, &mut c);
            assert!(!c.no_scene_hit, "{other}");
        }
        assert!(atlas_sa_params().contains("ib1-nohit"));
    }

    #[test]
    fn ice_iso_plan_and_layer_filter() {
        use crate::map_particles::ParticleFrame;
        assert_eq!(parse_ice_iso("all,6,8+16, ,27"), vec![None, Some(vec![6]), Some(vec![8, 16]), None, Some(vec![27])]);
        let frame = |size: f32, a: f32| {
            let mut sample = [0u8; 308];
            sample[16..20].copy_from_slice(&size.to_le_bytes());
            sample[48 + 64 + 12..48 + 64 + 16].copy_from_slice(&a.to_le_bytes());
            ParticleFrame { sample, side: Default::default() }
        };
        let layers = [6usize, 6, 8, 16, 20];
        let layer_of = |r: usize| layers.get(r).copied();
        let mut recs: Vec<(usize, ParticleFrame)> = (0..5).map(|r| (r, frame(r as f32 + 1.0, 0.5))).collect();
        let sum = ice_iso_summary(&layer_of, &recs);
        assert_eq!(sum[0].0, 6);
        assert_eq!(sum[0].1, 2);
        assert!((sum[0].3[0] - 1.5).abs() < 1e-6 && (sum[0].2[3] - 0.5).abs() < 1e-6);
        ice_iso_retain(&[6, 16], &layer_of, &mut recs);
        assert_eq!(recs.iter().map(|(r, _)| *r).collect::<Vec<_>>(), vec![0, 1, 3]);
    }

    #[test]
    fn ice_sa_program_match() {
        // Only the Ice Blast hit program packs its atlas mode-0 quads screen aligned.
        assert!(atlas_screen_aligned("data/hd/vfx/particles/missiles/ice_IceFreezeExplodeCenter/fx_ice_freeze_explode_center.particles"));
        assert!(atlas_screen_aligned("fx_ice_freeze_explode_center"));
        assert!(!atlas_screen_aligned("data/hd/vfx/particles/missiles/ice_IceBolt/fx_ice_bolt.particles"));
        assert!(!atlas_screen_aligned("fx_ice_freeze_explode_center_x"));
        // The Ice Bolt impact program too (D2R_ICEBOLT_IMPACT=0 off).
        assert!(atlas_screen_aligned("data/hd/vfx/particles/missiles/Ice_IceArrowExplode/fx_ice_arrow_explode.particles"));
        assert!(!atlas_screen_aligned("fx_ice_arrow_explode_x"));
    }
    /// In the packed Sorceress entry every atlas mode-0 quad record of the Ice Blast hit bundle on layers 6, 8,
    /// 16 and 27 carries `screen-aligned.d12` (the runtime then builds the basis from the current eye); atlas
    /// quads of the other programs keep the former pack. Prints the per-layer inventory for the report.
    #[test]
    #[ignore = "packs the installed programs"]
    fn ice_blast_hit_quads_pack_screen_aligned() {
        use super::super::super::cast::{admitted, CastSorc};
        let dir = std::env::temp_dir().join(format!("icesa-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(".local/extracted")]);
        let mut skills = admitted();
        skills.sort();
        let entry = cache.ensure(&CastSorc(skills), &src).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let (mut ice, mut bolt, mut other_atlas, mut other_sa) = (None, None, 0usize, 0usize);
        let mut seen = std::collections::BTreeSet::new();
        for r in report.iter().filter(|r| r["refused"].is_null()) {
            let (Some(key), Some(source)) = (r["key"].as_str(), r["source"].as_str()) else { continue };
            if !seen.insert(key.to_string()) {
                continue;
            }
            let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
            let e = crate::map_particles::ParticleEffect::load(source, &bundle, &entry.dir).unwrap();
            let n = crate::map_particles::native_particles::NativeEffect::load(&repo().join(".local/extracted"), e).unwrap();
            if atlas_screen_aligned(source) {
                if source.to_ascii_lowercase().contains(ICEBOLT_IMPACT_PROGRAM) {
                    bolt = Some(n); // The Ice Bolt impact (iceexplode)
                } else {
                    ice = Some(n);
                }
                continue;
            }
            for c in n.configs.iter().filter(|c| !c.mesh && c.atlas.is_some() && c.mode == 0) {
                other_atlas += 1;
                other_sa += c.screen_aligned as usize;
            }
        }
        let n = ice.expect("Ice Blast hit bundle packed");
        let mut by_layer = BTreeMap::<usize, (usize, usize)>::new();
        for c in n.configs.iter().filter(|c| !c.mesh && c.atlas.is_some() && c.mode == 0) {
            let e = by_layer.entry(c.layer).or_default();
            e.0 += 1;
            e.1 += c.screen_aligned as usize;
        }
        eprintln!("icesa Ice Blast hit atlas mode-0 quads by layer (records, screen aligned): {by_layer:?}; other programs' atlas mode-0 quads: {other_atlas}, screen aligned {other_sa}");
        for l in [6, 8, 16, 27] {
            let (all, sa) = by_layer[&l];
            assert!(all > 0 && sa == all, "layer {l}: {sa} of {all} atlas mode-0 quad records screen aligned");
        }
        assert_eq!(other_sa, 0, "other programs keep the former pack");
        // The Ice Bolt impact layer 39 `Ice` (4 atlas mode-0 records) is screen aligned too.
        let b = bolt.expect("Ice Bolt impact bundle packed");
        let l39: Vec<_> = b.configs.iter().filter(|c| c.layer == 39 && !c.mesh).collect();
        eprintln!("IB1 Ice Bolt impact L39 records {}, atlas mode 0 {}, screen aligned {}", l39.len(), l39.iter().filter(|c| c.atlas.is_some() && c.mode == 0).count(), l39.iter().filter(|c| c.screen_aligned).count());
        assert!(!l39.is_empty() && l39.iter().all(|c| c.atlas.is_some() && c.mode == 0 && c.screen_aligned), "Ice Bolt impact L39 screen aligned");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Atlas census: per cast program of the packed Sorceress entry, the atlas mode-0 quad records by layer, the
    /// source renderer's `General.*` properties (what decides the orientation) and whether the record is screen
    /// aligned. With `D2R_ATLAS_SCREEN_ALIGNED_ALL=1` set, every such record must be screen aligned; without
    /// it, only the Ice Blast hit. Rows go to stderr as `CENSUS` lines.
    #[test]
    #[ignore = "packs the installed programs"]
    fn atlas_mode0_census() {
        use super::super::super::cast::{admitted, CastSorc};
        use super::super::super::native_particles::{renderer_properties, NativeEffect};
        let all = atlas_sa_all();
        let dir = std::env::temp_dir().join(format!("census-pack-{}-{}", all as u8, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(".local/extracted")]);
        let mut skills = admitted();
        skills.sort();
        let entry = cache.ensure(&CastSorc(skills), &src).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        let (mut total, mut aligned) = (0usize, 0usize);
        for r in report.iter().filter(|r| r["refused"].is_null()) {
            let (Some(key), Some(source)) = (r["key"].as_str(), r["source"].as_str()) else { continue };
            if !seen.insert(key.to_string()) {
                continue;
            }
            let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
            let e = crate::map_particles::ParticleEffect::load(source, &bundle, &entry.dir).unwrap();
            let n = NativeEffect::load(&repo().join(".local/extracted"), e).unwrap();
            let mut rows = BTreeMap::<(usize, u64), (usize, usize, String)>::new();
            for c in n.configs.iter().filter(|c| !c.mesh && c.atlas.is_some() && c.mode == 0) {
                let row = rows.entry((c.layer, c.renderer)).or_insert_with(|| {
                    let props = renderer_properties(&n.program, c.layer, c.renderer).unwrap_or_default();
                    let g: Vec<String> = props.iter().filter(|(k, _)| k.starts_with("General.")).map(|(k, v)| if *v < 0x100 { format!("{k}={v}") } else { format!("{k}={}", f32::from_bits(*v)) }).collect();
                    (0, 0, g.join(" "))
                });
                row.0 += 1;
                row.1 += c.screen_aligned as usize;
            }
            let ice = atlas_screen_aligned(source) && !all;
            for ((l, ri), (count, sa, g)) in &rows {
                eprintln!("CENSUS\t{}\t{}\t{key}\t{source}\tL{l}\tR{ri}\t{count}\t{sa}\t{g}", r["skill"], r["caster"].as_str().unwrap_or("-"));
                total += count;
                aligned += sa;
                assert_eq!(*sa, if all || ice { *count } else { 0 }, "{source} L{l}: {sa} of {count} screen aligned (all switch {all})");
            }
        }
        eprintln!("CENSUS total atlas mode-0 quad records {total}, screen aligned {aligned} (D2R_ATLAS_SCREEN_ALIGNED_ALL {})", all as u8);
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// Ice Bolt impact drawn as a vertical 2D plane: every record of the cold
    /// impact programs in the packed Sorceress entry, grouped by (layer, renderer): the source orientation
    /// (`General.BillboardingMode` and the axis / plane properties) and the orientation path the pack gives the draw
    /// (mesh, screen-aligned.d12, source-plane5.d12, axis-camera.d12, or none = the inspection-camera quaternion).
    /// Rows go to stderr as `ORIENT` lines.
    #[test]
    #[ignore = "packs the installed programs"]
    fn cold_impact_orientation() {
        use super::super::super::cast::{admitted, CastSorc};
        use super::super::super::native_particles::{renderer_properties, NativeEffect};
        let dir = std::env::temp_dir().join(format!("orient-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(".local/extracted")]);
        let mut skills = admitted();
        skills.sort();
        let entry = cache.ensure(&CastSorc(skills), &src).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        let mut programs = 0;
        for r in report.iter().filter(|r| r["refused"].is_null()) {
            let (Some(key), Some(source)) = (r["key"].as_str(), r["source"].as_str()) else { continue };
            let low = source.to_ascii_lowercase();
            if !low.contains("/missiles/ice") && !low.contains("/missiles/frost_nova") || !seen.insert(key.to_string()) {
                continue;
            }
            programs += 1;
            let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
            let e = crate::map_particles::ParticleEffect::load(source, &bundle, &entry.dir).unwrap();
            let n = NativeEffect::load(&repo().join(".local/extracted"), e).unwrap();
            let mut rows = BTreeMap::<(usize, u64), (usize, String, String)>::new();
            for c in &n.configs {
                let path = if c.mesh {
                    "mesh"
                } else if c.plane5 {
                    "source-plane5"
                } else if c.screen_aligned {
                    "screen-aligned"
                } else if c.axis_camera {
                    "axis-camera"
                } else {
                    "INSPECTION-QUATERNION"
                };
                let row = rows.entry((c.layer, c.renderer)).or_insert_with(|| {
                    let props = renderer_properties(&n.program, c.layer, c.renderer).unwrap_or_default();
                    let g: Vec<String> = props
                        .iter()
                        .filter(|(k, _)| k.starts_with("General.") || k.contains("Axis") || k.contains("Plane") || k.contains("Align") || k.contains("Normal"))
                        .map(|(k, v)| if *v < 0x100 { format!("{k}={v}") } else { format!("{k}={}", f32::from_bits(*v)) })
                        .collect();
                    let model = n.program.model();
                    let uid = &n.program.layers[c.layer].source_uid;
                    let name = model.objects.iter().find(|o| o.uid_is(uid)).map(|o| o.string("LayerName").to_owned()).unwrap_or_default();
                    (0, format!("{name}	mode {} atlas {} size2d {} -> {path}", c.mode, c.atlas.is_some(), c.size2d as u8), g.join(" "))
                });
                row.0 += 1;
            }
            for ((l, ri), (count, how, g)) in &rows {
                eprintln!("ORIENT	{}	{key}	{source}	L{l}	R{ri}	{count}	{how}	{g}", r["skill"]);
            }
        }
        assert!(programs >= 6, "cold impact programs packed: {programs}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// The source programs of the Ice Bolt impact layers that the plane / quaternion paths draw
    /// (fx_ice_arrow_explode L28, L37, L39): layer name, renderer inputs (semantic, storage, name), and per scope the
    /// externals, the called functions and the raw instructions (opcode numbers as `vm::Ins`). Rows go to stderr
    /// as `PROG` lines. SOURCE listing only; no interpretation in the test.
    #[test]
    #[ignore = "packs the installed programs"]
    fn ice_impact_programs() {
        use super::super::super::cast::{admitted, CastSorc};
        use super::super::super::native_particles::NativeEffect;
        let dir = std::env::temp_dir().join(format!("prog-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(".local/extracted")]);
        let mut skills = admitted();
        skills.sort();
        let entry = cache.ensure(&CastSorc(skills), &src).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let r = report.iter().find(|r| r["key"].as_str() == Some("1137iceexplode") && r["refused"].is_null()).expect("iceexplode packed");
        let (key, source) = (r["key"].as_str().unwrap(), r["source"].as_str().unwrap());
        let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
        let e = crate::map_particles::ParticleEffect::load(source, &bundle, &entry.dir).unwrap();
        let n = NativeEffect::load(&repo().join(".local/extracted"), e).unwrap();
        let model = n.program.model();
        for li in [28usize, 37, 39] {
            let l = &n.program.layers[li];
            let name = model.objects.iter().find(|o| o.uid_is(&l.source_uid)).map(|o| o.string("LayerName").to_owned()).unwrap_or_default();
            eprintln!("PROG	L{li}	name {name}");
            for (ri, rr) in l.renderers.iter().enumerate() {
                for i in &rr.inputs {
                    eprintln!("PROG	L{li}	R{ri} input semantic {} storage {:#x} {}", i.semantic, i.storage, i.name);
                }
            }
            for (sn, sc) in ["init", "physics", "timeFixed", "timeVarying"].iter().zip(l.scopes()) {
                if !sc.has_code {
                    continue;
                }
                let ex: Vec<String> = sc.externals.iter().map(|b| format!("{}@{}/{}", b.name, b.slot, b.canonical)).collect();
                let fns: Vec<String> = sc.functions.iter().map(|f| f.symbol.clone()).collect();
                eprintln!("PROG	L{li}	{sn} externals {}", ex.join(" "));
                eprintln!("PROG	L{li}	{sn} functions {}", fns.join(" "));
                let words: Vec<String> = sc.constants.chunks(4).map(|c| format!("{:08x}", u32::from_le_bytes([c[0], c[1], c[2], c.get(3).copied().unwrap_or(0)]))).collect();
                eprintln!("PROG	L{li}	{sn} constants {}", words.join(" "));
                for ins in &sc.instructions {
                    let o: Vec<String> = ins.o[..ins.argc.min(5) as usize].iter().map(|v| format!("{v:x}")).collect();
                    let x: Vec<String> = ins.extra.iter().map(|v| format!("{v:x}")).collect();
                    eprintln!("PROG	L{li}	{sn} op {} {} | {}", ins.op, o.join(" "), x.join(" "));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// The live plane-aligned (mode 5) records of the cold impacts: for each `source-plane5.d12` frame, the
    /// quad normal (Axis1, as the draw builds it) in the simulation (world) basis. |n.y| near 1 = a ground plane, near 0 =
    /// an upright plane. Owner at the origin, heading +X (heading_quat, as the cast draw), native axes, seed 7.
    /// Rows go to stderr as `PLANE` lines.
    #[test]
    #[ignore = "packs the installed programs"]
    fn cold_impact_planes() {
        use super::super::super::cast::{admitted, new_instance, CastSorc};
        use super::super::super::native_particles::NativeEffect;
        let dir = std::env::temp_dir().join(format!("planes-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(".local/extracted")]);
        let mut skills = admitted();
        skills.sort();
        let entry = cache.ensure(&CastSorc(skills), &src).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let wanted = ["1137iceexplode", "1137icebolt", "1137frostnova", "1137freezingarrowexp1", "1137glacialspike", "1137frozenorb", "1137blizzardexplode1"];
        let mut done = std::collections::BTreeSet::new();
        for r in report.iter().filter(|r| r["refused"].is_null()) {
            let (Some(key), Some(source)) = (r["key"].as_str(), r["source"].as_str()) else { continue };
            if !wanted.contains(&key) || !done.insert(key.to_string()) {
                continue;
            }
            let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
            let e = crate::map_particles::ParticleEffect::load(source, &bundle, &entry.dir).unwrap();
            let n = NativeEffect::load(&repo().join(".local/extracted"), e).unwrap();
            // Pass 0: the probe camera (3,2,-8) (runtime default); pass 1: a game-like eye, 30 units away at the chase
            // pitch 40 degrees, azimuth 45 degrees. A camera-dependent source axis follows the eye between the passes.
            for (pass, cam) in [(0, [3.0f32, 2.0, -8.0]), (1, [-16.26, 19.28, -16.26])] {
                let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, native_axes: true, camera_position: cam, ..Default::default() };
                let mut inst = new_instance(n.program.clone(), cfg).unwrap();
                inst.set_owner_pose([0.0; 3], super::super::super::diablo::heading_quat([1.0, 0.0, 0.0]));
                // per layer: live plane frames, min/max |n.y|, sum |n.y|, sum |n . to_camera|
                let mut stats = BTreeMap::<usize, (usize, f32, f32, f32, f32)>::new();
                for f in 0..90 {
                    inst.tick_frame(1.0 / 60.0).unwrap();
                    let frames = n.frames(&inst).unwrap();
                    for (c, fr) in n.configs.iter().zip(&frames) {
                        let Some(p) = fr.side.get("source-plane5.d12") else { continue };
                        if fr.sample[304..308] == [0; 4] || p.len() < 28 {
                            continue;
                        }
                        let v: Vec<f32> = (0..7).map(|i| f32::from_le_bytes(p[i * 4..4 + i * 4].try_into().unwrap())).collect();
                        let (a, b) = ([v[0], v[1], v[2]], [v[3], v[4], v[5]]);
                        // The draw (map_particles source-plane5 branch) spans the quad by cross(Axis0, Axis1) and the part of
                        // Axis0 normal to Axis1: the quad normal is Axis1.
                        let len = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
                        if !(len > 0.0) {
                            continue;
                        }
                        let nn = b.map(|x| x / len);
                        let cl = (cam[0] * cam[0] + cam[1] * cam[1] + cam[2] * cam[2]).sqrt();
                        let facing = ((nn[0] * cam[0] + nn[1] * cam[1] + nn[2] * cam[2]) / cl).abs();
                        let ny = nn[1].abs();
                        let st = stats.entry(c.layer).or_insert((0, f32::MAX, f32::MIN, 0.0, 0.0));
                        st.0 += 1;
                        st.1 = st.1.min(ny);
                        st.2 = st.2.max(ny);
                        st.3 += ny;
                        st.4 += facing;
                        if pass == 1 && f % 15 == 0 && c.particle < 3 {
                            eprintln!("PLANE	{key}	frame {f}	L{}	R{}	p{}	axis0 {:?}	axis1 {:?}	angle {:.3}	|n.y| {ny:.3}	|n.cam| {facing:.3}", c.layer, c.renderer, c.particle, a, b, v[6]);
                        }
                    }
                }
                for (l, (k, lo, hi, sy, sf)) in &stats {
                    let k1 = (*k).max(1) as f32;
                    eprintln!("PLANE SUMMARY	pass {pass} cam {cam:?}	{key}	L{l}	{k} live plane frames	|n.y| {lo:.3}..{hi:.3} mean {:.3}	mean |n.to_camera| {:.3}", sy / k1, sf / k1);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// Ice Bolt scene query: the event slots of the programs with `scene.intersect` (name, parent
    /// layer, layer targets, broadcast targets) and the graph's broadcast slots with every field. Diagnostic print
    /// only: which layer an `__e_EventCollide` reaches (a layer route or a host broadcast).
    #[test]
    #[ignore = "reads the installed programs"]
    fn scene_query_event_slots() {
        use d2r_particles::pvm::asset::Model;
        let base = repo().join(".local/extracted/data/hd/vfx/particles");
        let progs = std::env::var("D2R_EVSLOT_PROGRAMS").unwrap_or_else(|_| "missiles/Ice_IceArrowExplode/fx_ice_arrow_explode.particles".into());
        for rel in progs.split(';') {
            let Ok(bytes) = std::fs::read(base.join(rel)) else {
                eprintln!("EVSLOT	{rel}	not extracted");
                continue;
            };
            let model = Model::read(&bytes).unwrap();
            let effect = model.objects.iter().find(|o| o.kind == "CParticleEffect").unwrap();
            let graph = effect.links("LayerGraphCompileCaches").into_iter().filter_map(|u| model.object(u)).find(|o| o.kind == "CLayerGraphCompileCache" && o.string("BuildVersionName") == "PC")
                .or_else(|| effect.link("LayerGraphCompileCache").and_then(|u| model.object(u)))
                .or_else(|| effect.links("LayerGraphCompileCaches").into_iter().filter_map(|u| model.object(u)).find(|o| o.kind == "CLayerGraphCompileCache"))
                .unwrap();
            let dump = |o: &d2r_particles::pvm::asset::Object| -> String {
                o.fields.iter().map(|f| {
                    let v = if !f.string.is_empty() { f.string.as_str().to_owned() } else if !f.strings.is_empty() { format!("{:?}", f.strings) } else if f.kind.ends_with("[]") { format!("{:?}", o.uints(f.name)) } else { format!("{:02x?}", &f.bytes[..f.bytes.len().min(16)]) };
                    format!("{}:{}={}", f.name, f.kind, v)
                }).collect::<Vec<_>>().join(" ")
            };
            let mut evs = graph.links("EventSlots");
            if evs.is_empty() {
                evs = graph.uints("EventSlots");
            }
            for (g, u) in evs.iter().enumerate() {
                if let Some(e) = model.object(*u) {
                    eprintln!("EVSLOT	{rel}	event {g}	{}	parent {:?}	layers {:?}	broad {:?}", e.string("EventName"), e.int("ParentLayerSlot"), e.uints("LayerTargets"), e.uints("BroadTargets"));
                }
            }
            for (b, u) in graph.links("BroadSlots").iter().enumerate() {
                if let Some(o) = model.object(*u) {
                    eprintln!("EVSLOT	{rel}	broad {b}	{}	{}", o.kind, dump(o));
                    for f in &o.fields {
                        if f.kind == "link" || f.kind == "link[]" {
                            for l in o.uints(f.name).into_iter().chain(o.link(f.name)) {
                                if let Some(x) = model.object(l) {
                                    eprintln!("EVSLOT	{rel}	broad {b} -> {}	{}	{}", f.name, x.kind, dump(x));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    /// Shatter port feasibility: the icebreak / icebreaksmoke / melt programs bind and run in the source VM
    /// (live particles per layer over 3 s at 60 Hz, native seed, reference no-hit host). Diagnostic print only.
    #[test]
    #[ignore = "reads the installed programs"]
    fn shatter_programs_run() {
        use d2r_particles::pvm::{EffectInstance, EffectProgram, InstanceConfig, SeedPolicy, SlotRule};
        let base = repo().join(".local/extracted/data/hd/vfx/particles/missiles");
        for rel in ["ice_break_small/fx_ice_break_sml.particles", "ice_icebreaklarge/fx_ice_break_large.particles", "ice_break_smoke/fx_ice_break_smoke.particles", "ice_break_small_melt/fx_ice_break_sml_melt.particles", "ice_break_large_melt/fx_ice_break_large_melt.particles"] {
            if std::env::var("D2R_SHATTER_ONLY").is_ok_and(|o| !rel.contains(o.as_str())) {
                continue;
            }
            let Ok(bytes) = std::fs::read(base.join(rel)) else {
                eprintln!("SHATTER	{rel}	not extracted");
                continue;
            };
            let program = match EffectProgram::bind(&bytes) {
                Ok(p) => std::sync::Arc::new(p),
                Err(e) => {
                    eprintln!("SHATTER	{rel}	bind refused {e:?}");
                    // Why: the object kinds and the graph / layer slot wiring of the file.
                    let model = d2r_particles::pvm::asset::Model::read(&bytes).unwrap();
                    let mut kinds = BTreeMap::<String, usize>::new();
                    for o in &model.objects {
                        *kinds.entry(o.kind.as_ref().to_owned()).or_default() += 1;
                    }
                    eprintln!("SHATTER	{rel}	kinds {kinds:?}");
                    for o in model.objects.iter().filter(|o| o.kind == "CLayerGraphCompileCache" || o.kind == "CParticleEffect") {
                        let f: Vec<String> = o.fields.iter().map(|f| format!("{}:{}={}", f.name, f.kind, if !f.string.is_empty() { f.string.as_str().to_owned() } else { format!("{:?}", o.uints(f.name)) })).collect();
                        eprintln!("SHATTER	{rel}	{} {}", o.kind, f.join(" "));
                    }
                    for o in model.objects.iter().filter(|o| o.kind == "CLayerGraphCompileCache_LayerSlot") {
                        let lc = o.link("LayerCache").and_then(|u| model.object(u)).map(|x| x.kind.clone());
                        eprintln!("SHATTER	{rel}	layer slot cache {lc:?}");
                    }
                    continue;
                }
            };
            eprintln!("SHATTER	{rel}	layers {}	unresolved {:?}	stubs {:?}", program.layers.len(), program.unresolved_functions, program.reference_stubs);
            // Host attributes (`__a_*` externals) with their declared defaults, and the call list of the first layers.
            let mut attrs = BTreeMap::<String, String>::new();
            for l in &program.layers {
                for sc in l.scopes() {
                    for b in sc.externals.iter().filter(|b| b.name.starts_with("__a_") || b.name.starts_with("_a_")) {
                        let d = l.attribute_defaults.iter().find(|d| d.0 == b.name).map(|d| format!("{:?}", d.1)).unwrap_or_else(|| "-".into());
                        attrs.entry(b.name.clone()).or_insert(format!("type {} default {d} (first L{})", b.native_type, l.id));
                    }
                }
            }
            eprintln!("SHATTER	{rel}	attrs {attrs:?}");
            for (li, l) in program.layers.iter().enumerate().take(10) {
                let funcs: std::collections::BTreeSet<String> = l.scopes().iter().flat_map(|sc| sc.functions.iter().map(|f| f.symbol.clone())).collect();
                eprintln!("SHATTER	{rel}	L{li} kicks {:?} funcs {funcs:?}", l.kicked_events.iter().map(|k| k.channel.clone()).collect::<Vec<_>>());
            }
            // Host int variants: the declared defaults, then `D2R_SHATTER_INTS` (`;`-separated `name=v,name=v` sets).
            let sets: Vec<Vec<(String, i32)>> = std::iter::once(Vec::new())
                .chain(std::env::var("D2R_SHATTER_INTS").unwrap_or_default().split(';').filter(|s| !s.is_empty()).map(|set| set.split(',').filter_map(|kv| kv.split_once('=').and_then(|(k, v)| Some((k.trim().to_string(), v.trim().parse().ok()?)))).collect()))
                .collect();
            for (no_hit, ints) in [true, false].into_iter().flat_map(|h| sets.iter().map(move |s| (h, s.clone()))) {
                let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, native_axes: true, no_scene_hit: no_hit, allow_reference_stubs: true, camera_position: [-16.26, 19.28, -16.26], host_ints: ints.clone(), ..Default::default() };
                let mut inst = match EffectInstance::new(program.clone(), cfg) {
                    Ok(i) => i,
                    Err(e) => {
                        eprintln!("SHATTER	{rel}	instance refused {e:?}");
                        break;
                    }
                };
                let mut line = Vec::new();
                for fr in 0..180 {
                    if let Err(e) = inst.tick_frame(1.0 / 60.0) {
                        line.push(format!("f{fr} error {e:?}"));
                        break;
                    }
                    if [1, 6, 15, 30, 60, 90, 120, 179].contains(&fr) {
                        let live: Vec<String> = (0..inst.layer_count()).filter(|&l| inst.alive(l) > 0).map(|l| format!("L{l}:{}", inst.alive(l))).collect();
                        line.push(format!("f{fr} [{}]", live.join(" ")));
                    }
                }
                eprintln!("SHATTER	{rel}	nohit {no_hit} ints {ints:?}	{}", line.join(" | "));
            }
        }
    }

    /// Exposure and intensity of additive records: every source renderer of the listed programs
    /// with its material properties (name = numeric words as u32 and f32, string) and the renderer inputs the layer
    /// program feeds. Proves which exposure / intensity / colour words a record takes from the material and which
    /// from the particle program, side by side for the Ice Bolt flash, lightning and torch programs.
    #[test]
    #[ignore = "reads the installed programs"]
    fn renderer_exposure_props() {
        use d2r_particles::pvm::EffectProgram;
        let base = repo().join(".local/extracted/data/hd/vfx/particles");
        let progs = std::env::var("D2R_RPROPS_PROGRAMS").unwrap_or_else(|_| {
            ["missiles/ice_icearrowexplode/fx_ice_arrow_explode.particles", "missiles/lightning_strike/lightning_lightningstrike.particles", "missiles/electric_nova/electric_nova_missile.particles", "objects/braziers/rogue_torch_1/vfx_roguetorch1_neutral.particles"].join(";")
        });
        for rel in progs.split(';') {
            let Ok(bytes) = std::fs::read(base.join(rel)) else {
                eprintln!("RPROPS	{rel}	not extracted");
                continue;
            };
            let program = match EffectProgram::bind(&bytes) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("RPROPS	{rel}	bind error {e:?}");
                    continue;
                }
            };
            let model = program.model();
            let mut attrs = std::collections::BTreeMap::<String, (Vec<usize>, [u32; 4])>::new();
            for (li, layer) in program.layers.iter().enumerate() {
                for (n, w) in &layer.attribute_defaults {
                    attrs.entry(n.clone()).or_insert((Vec::new(), *w)).0.push(li);
                }
            }
            for (n, (ls, w)) in &attrs {
                eprintln!("RATTR	{rel}	{n}	default [{:#x},{:#x},{:#x},{:#x}] f32 {:?}	layers {ls:?}", w[0], w[1], w[2], w[3], w.map(f32::from_bits));
            }
            for (li, layer) in program.layers.iter().enumerate() {
                let Some(cache) = model.objects.iter().find(|o| o.uid_is(&layer.source_uid)) else { continue };
                let lname = ["Name", "LayerName", "DisplayName"].iter().map(|n| cache.string(n)).find(|s| !s.is_empty()).unwrap_or("");
                for (ri, rid) in cache.links("Renderers").into_iter().enumerate() {
                    let Some(rr) = model.object(rid) else { continue };
                    let mut props = Vec::new();
                    for u in rr.links("Properties") {
                        let Some(o) = model.object(u) else { continue };
                        let b = o.bytes("PropertyValueNumeric");
                        let w: Vec<String> = b.chunks_exact(4).map(|c| {
                            let x = u32::from_le_bytes(c.try_into().unwrap());
                            format!("{x:#x}/{}", f32::from_bits(x))
                        }).collect();
                        let st = o.string("PropertyValueStr");
                        props.push(format!("{}=[{}]{}", o.string("PropertyName"), w.join(","), if st.is_empty() { String::new() } else { format!("'{st}'") }));
                    }
                    let inputs: Vec<String> = layer.renderers.get(ri).map(|r| r.inputs.iter().map(|i| if i.name.is_empty() { format!("sem{}", i.semantic) } else { i.name.clone() }).collect()).unwrap_or_default();
                    eprintln!("RPROPS	{rel}	L{li} '{lname}' r{ri}	{}	inputs {}	props {}", rr.string("FeatureSetPath"), inputs.join(","), props.join(" "));
                }
            }
        }
    }

    /// The raw renderer inputs of the live Ice Bolt impact (before live_particles's defaults and
    /// range guard): ExposureMultiplier / PhysicalIntensity / Color of the flash and smoke layers, and the particle
    /// light layer (Light.Color / Power / Range as light1124 reads them). Keys from `D2R_RAWIN_KEYS`.
    #[test]
    #[ignore = "packs the Sorceress cast effects from the installed game"]
    fn impact_raw_inputs() {
        use super::super::super::cast::{admitted, new_instance, CastSorc};
        use super::super::super::native_particles::NativeEffect;
        let dir = std::env::temp_dir().join(format!("rawin-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(".local/extracted")]);
        let mut skills = admitted();
        skills.sort();
        let entry = cache.ensure(&CastSorc(skills), &src).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        for r in &report {
            eprintln!("RAWIN key {} refused {} source {}", r["key"], r["refused"], r["source"]);
        }
        let keys = std::env::var("D2R_RAWIN_KEYS").unwrap_or_else(|_| "1137iceexplode".into());
        let want: Vec<String> = ["Exposure.ExposureMultiplier", "Exposure.PhysicalIntensity", "Color.Color", "Blend.BaseContribution", "Blend.BlendContribution", "MonsterFade.Fade", "Light.Color", "Light.Power", "LightAttenuation.Range"].iter().map(|s| s.to_string()).collect();
        for key in keys.split(';') {
            let Some(r) = report.iter().find(|r| r["refused"].is_null() && r["key"].as_str() == Some(key)) else {
                eprintln!("RAWIN {key}: no bundle");
                continue;
            };
            let source = r["source"].as_str().unwrap();
            let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
            let e = crate::map_particles::ParticleEffect::load(source, &bundle, &entry.dir).unwrap();
            let n = NativeEffect::load(&repo().join(".local/extracted"), e).unwrap();
            let lights = crate::map_particle_lights::light_renderers(&n.program, &n.plans);
            eprintln!("RAWIN {key}: light renderers {lights:?}");
            let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, native_axes: true, missile_frames: Some((16.0, 25.0)), camera_position: [-16.26, 19.28, -16.26], no_scene_hit: true, ..Default::default() };
            let mut inst = new_instance(n.program.clone(), cfg).unwrap();
            inst.set_owner_pose([0.0; 3], super::super::super::diablo::heading_quat([1.0, 0.0, 0.0]));
            let world = crate::map_particles::translate([0.0, 5.0, 1.5]);
            for fr in 0..40 {
                inst.tick_frame(1.0 / 60.0).unwrap();
                if ![1, 3, 6, 10, 20, 39].contains(&fr) {
                    continue;
                }
                if let Ok(l) = &lights {
                    for s in crate::map_particle_lights::light_samples(&inst, &n.plans, l, &world).iter().take(4) {
                        eprintln!("RAWIN {key} frame {fr} LIGHT L{} p{} pos {:?} color {:?} power {} range {} steep {}", s.layer, s.particle, s.position, s.color, s.power, s.range, s.steepness);
                    }
                }
                for (li, pool) in inst.pools.iter().enumerate() {
                    let ec = pool.ext_count;
                    let live: Vec<usize> = (0..pool.particles.len()).filter(|&i| !pool.particles[i].is_dead()).collect();
                    if live.is_empty() {
                        continue;
                    }
                    for &pi in live.iter().take(2) {
                        let ext = &pool.ext[pi * ec..(pi + 1) * ec];
                        let row: Vec<String> = n.plans[li].inputs.iter().filter(|i| want.contains(&i.name)).map(|i| {
                            let (how, w) = match (i.slot.filter(|x| (*x as usize) < ec), i.constant) {
                                (Some(x), _) => ("slot", ext[x as usize].l),
                                (None, Some(c)) => ("const", c),
                                _ => ("UNRESOLVED", [0; 4]),
                            };
                            format!("r{} {}={how}[{:.4},{:.4},{:.4},{:.4}]", i.renderer, i.name, f32::from_bits(w[0]), f32::from_bits(w[1]), f32::from_bits(w[2]), f32::from_bits(w[3]))
                        }).collect();
                        if !row.is_empty() {
                            eprintln!("RAWIN {key} frame {fr} L{li} live {} p{pi}: {}", live.len(), row.join(" "));
                        }
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// Every renderer input (position, size, facing, colour, ...) of the live particles of
    /// the impact layers `D2R_POS_LAYERS` (default 11,26,31) at the 60 Hz frames `D2R_POS_FRAMES` (default
    /// 1,3,6,9,12,15,20,30) in effect space, with the same instance config as `impact_raw_inputs`.
    #[test]
    #[ignore = "packs the Sorceress cast effects from the installed game"]
    fn impact_layer_positions() {
        use super::super::super::cast::{admitted, new_instance, CastSorc};
        use super::super::super::native_particles::NativeEffect;
        let dir = std::env::temp_dir().join(format!("pos-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(".local/extracted")]);
        let mut skills = admitted();
        skills.sort();
        let entry = cache.ensure(&CastSorc(skills), &src).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let list = |k: &str, d: &str| -> Vec<usize> { std::env::var(k).unwrap_or_else(|_| d.into()).split(',').filter_map(|s| s.trim().parse().ok()).collect() };
        let layers = list("D2R_POS_LAYERS", "11,26,31");
        let frames = list("D2R_POS_FRAMES", "1,3,6,9,12,15,20,30");
        let key = std::env::var("D2R_RAWIN_KEYS").unwrap_or_else(|_| "1137iceexplode".into());
        let r = report.iter().find(|r| r["refused"].is_null() && r["key"].as_str() == Some(key.as_str())).expect("bundle");
        let source = r["source"].as_str().unwrap();
        let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
        let e = crate::map_particles::ParticleEffect::load(source, &bundle, &entry.dir).unwrap();
        let n = NativeEffect::load(&repo().join(".local/extracted"), e).unwrap();
        let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, native_axes: true, missile_frames: Some((16.0, 25.0)), camera_position: [-16.26, 19.28, -16.26], no_scene_hit: true, ..Default::default() };
        let mut inst = new_instance(n.program.clone(), cfg).unwrap();
        inst.set_owner_pose([0.0; 3], super::super::super::diablo::heading_quat([1.0, 0.0, 0.0]));
        for (ri, c) in n.configs.iter().enumerate().filter(|(_, c)| layers.contains(&c.layer)) {
            eprintln!("POS {key} rec {ri} L{} mode {} size2d {} screen_aligned {} plane5 {} mesh {} soft {:?}", c.layer, c.mode, c.size2d, c.screen_aligned, c.plane5, c.mesh, n.effect.records[ri].soft_distance());
        }
        for fr in 0..=*frames.iter().max().unwrap_or(&30) {
            inst.tick_frame(1.0 / 60.0).unwrap();
            if !frames.contains(&fr) {
                continue;
            }
            for &li in &layers {
                let Some(pool) = inst.pools.get(li) else { continue };
                let ec = pool.ext_count;
                let live: Vec<usize> = (0..pool.particles.len()).filter(|&i| !pool.particles[i].is_dead()).collect();
                eprintln!("POS {key} frame {fr} L{li} live {}", live.len());
                for &pi in live.iter().take(3) {
                    let ext = &pool.ext[pi * ec..(pi + 1) * ec];
                    let row: Vec<String> = n.plans[li].inputs.iter().map(|i| {
                        let w = match (i.slot.filter(|x| (*x as usize) < ec), i.constant) {
                            (Some(x), _) => ext[x as usize].l,
                            (None, Some(c)) => c,
                            _ => [0; 4],
                        };
                        let name = if i.name.is_empty() { format!("sem{}", i.semantic) } else { i.name.clone() };
                        format!("{name}({})=[{:.3},{:.3},{:.3},{:.3}]", i.field, f32::from_bits(w[0]), f32::from_bits(w[1]), f32::from_bits(w[2]), f32::from_bits(w[3]))
                    }).collect();
                    eprintln!("POS {key} frame {fr} L{li} p{pi}: {}", row.join(" "));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ice Bolt contact: heading 0 turns local +Z to (0.7071, 0, 0.7071) and the ice_arrow_explode entity offset
    /// (0, 5, 1.5) to (1.0607, 5, 1.0607), whatever the contact facing (switch parked OFF; tests the ON path).
    #[test]
    fn hit_root_heading0_test() {
        let (d, o) = hit_root_heading0([0.0, 5.0, 1.5]);
        assert_eq!(d, HEADING0_DIR);
        let z = quat_rotate(super::super::super::diablo::heading_quat(d), [0.0, 0.0, 1.0]);
        assert!((z[0] - 0.70711).abs() < 1e-4 && z[1].abs() < 1e-6 && (z[2] - 0.70711).abs() < 1e-4, "{z:?}");
        assert!((o[0] - 1.06066).abs() < 1e-4 && (o[1] - 5.0).abs() < 1e-6 && (o[2] - 1.06066).abs() < 1e-4, "{o:?}");
    }

    /// Simulated Ice Bolt contact with a Hell Bovine (origin
    /// [467, 0, 691], direction (-0.308, 0, 0.951); cow at [464.1, 0, 699.9], monstats2 SizeX 2) and where the impact
    /// flash L26 / smoke L31 particles land under our explosion rotation (the bolt heading, entity offset added
    /// unrotated) and under the original zero heading (allocator heading 0 -> local +Z (0.707, 0, 0.707), entity offset
    /// rotated with the root), each against the cow's footprint radius (3 HD, plus shape of SizeX 2) along the
    /// orthographic camera ray (map_viewer ORIGINAL_MODE1_OFFSET). Diagnostic print only.
    #[test]
    #[ignore = "reads the installed tables and packs the Sorceress cast effects"]
    fn ib1_contact_cow() {
        use super::super::super::cast::{admitted, new_instance, CastSorc};
        use super::super::super::diablo::heading_quat;
        use super::super::super::hitend::{UnitFlight, Units};
        use super::super::super::native_particles::NativeEffect;
        use d2r_game::missile_collision::{cell_of, world_to_q16, MissileRow};
        use d2r_game::missile_unit_hit::TargetUnit;
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        struct Cow(Vec<TargetUnit>);
        impl Units for Cow {
            fn targets(&self) -> Vec<TargetUnit> {
                self.0.iter().filter(|u| u.alive).cloned().collect()
            }
            fn damage(&mut self, _: u32, _: &str, _: &str) -> bool {
                true
            }
        }
        let tsv = d2r_game::skills::Tsv::parse(&read(super::super::super::cast::MISSILES_TXT).unwrap());
        let row = MissileRow::find(&tsv, "icebolt").expect("icebolt row");
        let (w, h) = (512u32, 512u32);
        let mut b = b"BMCOL151".to_vec();
        b.extend(w.to_le_bytes());
        b.extend(h.to_le_bytes());
        b.extend(vec![0u8; (w * h) as usize]);
        b.extend(vec![1u8; (w * h) as usize]);
        let grid = std::sync::Arc::new(d2r_game::walkability::CollisionGrid::from_bmcol(&b).unwrap());
        let origin = [467.0f32, 0.0, 691.0];
        let dir = [-0.308_218_96f32, 0.0, 0.951_315_46];
        let cow_world = [464.1f32, 0.0, 699.9];
        let cow_cell = cell_of(world_to_q16(cow_world[0], cow_world[2]));
        let cow_centre = [(2 * cow_cell[0] + 1) as f32, 0.0, (2 * cow_cell[1] + 1) as f32];
        let mut units = Cow(vec![TargetUnit::monster(1, cow_cell, 2)]);
        let mut f = UnitFlight::straight(std::sync::Arc::new(row.clone()), grid, origin, dir, "Ice Bolt", 39);
        let floor = |_: f32| [0.0f32; 3];
        let mut strike = None;
        for t in 1..=60 {
            if let Some(s) = f.advance(t as f32 / 25.0, 0, &mut units, &floor).into_iter().next() {
                strike = Some(s);
                break;
            }
        }
        let s = strike.expect("the bolt meets the cow");
        eprintln!("CONTACT row icebolt vel {} size {} | cow cell {cow_cell:?} centre {cow_centre:?} | strike tick {} cell {:?} world {:?} removed {}", row.vel, row.size, s.tick, s.cell, s.world, s.removed);
        // Orthographic camera: forward = -normalize(ORIGINAL_MODE1_OFFSET).
        let o = crate::map_viewer::ORIGINAL_MODE1_OFFSET;
        let l = (o[0] * o[0] + o[1] * o[1] + o[2] * o[2]).sqrt();
        let fwd = [-o[0] / l, -o[1] / l, -o[2] / l];
        // Distance along the camera ray from p back to the front of a vertical cylinder (radius r, around the cow
        // axis): positive = p lies behind the front surface (hidden if the body is there at that height); None = the
        // ray misses the cylinder.
        let behind = |p: [f32; 3], r: f32| -> Option<f32> {
            let (dx, dz) = (p[0] - cow_centre[0], p[2] - cow_centre[2]);
            let (fx, fz) = (fwd[0], fwd[2]);
            let a = fx * fx + fz * fz;
            let bq = -2.0 * (dx * fx + dz * fz);
            let c = dx * dx + dz * dz - r * r;
            let disc = bq * bq - 4.0 * a * c;
            if disc < 0.0 {
                return None;
            }
            Some((-bq + disc.sqrt()) / (2.0 * a))
        };
        let toward_cam = |p: [f32; 3]| -((p[0] - cow_centre[0]) * fwd[0] + (p[2] - cow_centre[2]) * fwd[2]) / (fwd[0] * fwd[0] + fwd[2] * fwd[2]).sqrt();
        eprintln!("CONTACT camera forward {fwd:?}; contact horizontal offset from the cow axis toward the camera {:.3} HD (negative = far side), behind the r=3 front {:?}", toward_cam(s.world), behind(s.world, 3.0));
        // The impact program on the two root rotations.
        let dirp = std::env::temp_dir().join(format!("contact-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dirp);
        let cache = d2r_assets::prepared::Cache::open(&dirp, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(".local/extracted")]);
        let mut skills = admitted();
        skills.sort();
        let entry = cache.ensure(&CastSorc(skills), &src).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let key = "1137iceexplode";
        let r = report.iter().find(|r| r["refused"].is_null() && r["key"].as_str() == Some(key)).expect("bundle");
        let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
        let e = crate::map_particles::ParticleEffect::load(r["source"].as_str().unwrap(), &bundle, &entry.dir).unwrap();
        let n = NativeEffect::load(&repo().join(".local/extracted"), e).unwrap();
        let offset = [0.0f32, 5.0, 1.5]; // data/hd/missiles/ice_arrow_explode.json TransformDefinitionComponent position
        let rot = |q: [f32; 4], v: [f32; 3]| -> [f32; 3] {
            // Unit quaternion (x, y, z, w) applied to v.
            let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
            let t = [2.0 * (y * v[2] - z * v[1]), 2.0 * (z * v[0] - x * v[2]), 2.0 * (x * v[1] - y * v[0])];
            [v[0] + w * t[0] + (y * t[2] - z * t[1]), v[1] + w * t[1] + (z * t[0] - x * t[2]), v[2] + w * t[2] + (x * t[1] - y * t[0])]
        };
        let zero = [std::f32::consts::FRAC_1_SQRT_2, 0.0, std::f32::consts::FRAC_1_SQRT_2];
        for (name, heading, rotate_offset) in [("ours (bolt heading, offset unrotated)", dir, false), ("original (heading 0, offset rotated)", zero, true)] {
            let q = heading_quat(heading);
            let off = if rotate_offset { rot(q, offset) } else { offset };
            let root = [s.world[0] + off[0], s.world[1] + off[1], s.world[2] + off[2]];
            let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, native_axes: true, missile_frames: Some((16.0, 25.0)), camera_position: [-16.26, 19.28, -16.26], no_scene_hit: true, ..Default::default() };
            let mut inst = new_instance(n.program.clone(), cfg).unwrap();
            inst.set_owner_pose([0.0; 3], q);
            eprintln!("CONTACT {name}: q {q:?} local +Z -> {:?}; effect root {root:?} (offset {off:?}), root toward camera {:.3} HD, root behind the r=3 front {:?}", rot(q, [0.0, 0.0, 1.0]), toward_cam(root), behind(root, 3.0));
            for fr in 0..=15 {
                inst.tick_frame(1.0 / 60.0).unwrap();
                if fr != 9 && fr != 15 {
                    continue;
                }
                for li in [26usize, 31] {
                    let Some(pool) = inst.pools.get(li) else { continue };
                    let ec = pool.ext_count;
                    let Some(pos_in) = n.plans[li].inputs.iter().find(|i| i.name.is_empty() && i.semantic == 0) else { continue };
                    for pi in (0..pool.particles.len()).filter(|&i| !pool.particles[i].is_dead()).take(3) {
                        let ext = &pool.ext[pi * ec..(pi + 1) * ec];
                        let wv = match (pos_in.slot.filter(|x| (*x as usize) < ec), pos_in.constant) {
                            (Some(x), _) => ext[x as usize].l,
                            (None, Some(c)) => c,
                            _ => [0; 4],
                        };
                        let lp = [f32::from_bits(wv[0]), f32::from_bits(wv[1]), f32::from_bits(wv[2])];
                        // The position input is already in world axes (y up): L31's y does not change between the
                        // two root rotations while x / z do (observed in contact logs and checked by recomputation).
                        let wp = [root[0] + lp[0], root[1] + lp[1], root[2] + lp[2]];
                        eprintln!("CONTACT {name}: frame {fr} L{li} p{pi} particle {lp:?} -> world {wp:?}: height {:.2}, toward camera {:.3} HD, behind the r=3 front {:?} HD", wp[1], toward_cam(wp), behind(wp, 3.0));
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dirp);
    }

    /// Shatter: raw IR of chosen layers of an installed program (op, operands, the externals and
    /// functions each scope binds, the scope constants as f32 / i32 words), to read the L1 `__e_Index = 0` trigger
    /// condition of fx_ice_break_large by hand against vm.rs. Program `D2R_IRDUMP_PROGRAM` (default the large
    /// shatter program), layers `D2R_IRDUMP_LAYERS` (default 0,1,2). Diagnostic print only.
    #[test]
    #[ignore = "reads the installed programs"]
    fn ir_dump() {
        use d2r_particles::pvm::EffectProgram;
        let rel = std::env::var("D2R_IRDUMP_PROGRAM").unwrap_or_else(|_| "missiles/ice_icebreaklarge/fx_ice_break_large.particles".into());
        let layers: Vec<usize> = std::env::var("D2R_IRDUMP_LAYERS").unwrap_or_else(|_| "0,1,2".into()).split(',').filter_map(|s| s.trim().parse().ok()).collect();
        let bytes = std::fs::read(repo().join(".local/extracted/data/hd/vfx/particles").join(&rel)).expect("program");
        let p = EffectProgram::bind(&bytes).expect("bind");
        for &li in &layers {
            let Some(l) = p.layers.get(li) else { continue };
            eprintln!("IRDUMP {rel} L{li} id {} attribute defaults {:?}", l.id, l.attribute_defaults);
            for (si, sc) in l.scopes().iter().enumerate() {
                if !sc.has_code {
                    continue;
                }
                let ext: Vec<String> = sc.externals.iter().map(|b| format!("{}->{}:{}(t{})", b.slot, b.resolved_slot(), b.name, b.native_type)).collect();
                let fun: Vec<String> = sc.functions.iter().enumerate().map(|(i, f)| format!("{i}:{}", f.symbol)).collect();
                let words: Vec<String> = sc.constants.chunks_exact(4).map(|c| { let w = u32::from_le_bytes([c[0], c[1], c[2], c[3]]); format!("{w:08x}({})", f32::from_bits(w)) }).collect();
                eprintln!("IRDUMP L{li} scope {si} regs {:?} externals [{}]", sc.register_counts, ext.join(" "));
                eprintln!("IRDUMP L{li} scope {si} functions [{}]", fun.join(" "));
                eprintln!("IRDUMP L{li} scope {si} constants [{}]", words.join(" "));
                for (ii, ins) in sc.instructions.iter().enumerate() {
                    eprintln!("IRDUMP L{li} scope {si} #{ii:03} op {:#04x} argc {} o [{:08x} {:08x} {:08x} {:08x} {:08x}] extra {:?}", ins.op, ins.argc, ins.o[0], ins.o[1], ins.o[2], ins.o[3], ins.o[4], ins.extra);
                }
            }
        }
    }

    /// The textures each impact record of the isolated flash / smoke layers binds (t10..t19 from
    /// textures.d12) and per-channel mean / max of the decoded PNG, to see whether a mask decodes near zero.
    /// Layers from `D2R_TEXSTATS_LAYERS` (default 11,26,31), key from `D2R_RAWIN_KEYS` (default 1137iceexplode).
    #[test]
    #[ignore = "packs the Sorceress cast effects from the installed game"]
    fn impact_texture_stats() {
        use super::super::super::cast::{admitted, CastSorc};
        use super::super::super::native_particles::NativeEffect;
        let dir = std::env::temp_dir().join(format!("texstats-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(".local/extracted")]);
        let mut skills = admitted();
        skills.sort();
        let entry = cache.ensure(&CastSorc(skills), &src).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let layers: Vec<usize> = std::env::var("D2R_TEXSTATS_LAYERS").unwrap_or_else(|_| "11,26,31".into()).split(',').filter_map(|s| s.trim().parse().ok()).collect();
        let keys = std::env::var("D2R_RAWIN_KEYS").unwrap_or_else(|_| "1137iceexplode".into());
        for key in keys.split(';') {
            let Some(r) = report.iter().find(|r| r["refused"].is_null() && r["key"].as_str() == Some(key)) else {
                eprintln!("TEX {key}: no bundle");
                continue;
            };
            let source = r["source"].as_str().unwrap();
            let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
            let e = crate::map_particles::ParticleEffect::load(source, &bundle, &entry.dir).unwrap();
            let n = NativeEffect::load(&repo().join(".local/extracted"), e).unwrap();
            eprintln!("TEX {key}: {} records", n.effect.records.len());
            for (ri, rec) in n.effect.records.iter().enumerate() {
                let c = &n.configs[ri];
                eprintln!("TEX {key} rec {ri} L{} renderer {} mode {} additive {} physical {} folder {}", c.layer, c.renderer, c.mode, rec.additive, rec.physical, rec.folder.display());
                if !layers.contains(&c.layer) {
                    continue;
                }
                for (ti, path) in n.effect.textures[ri].iter().enumerate() {
                    let stats = match std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| crate::map_particles::particle_gpu::decode_texture_pixels(&b).map_err(|e| e.to_string())) {
                        Ok(px) => {
                            let count = (px.width * px.height) as f64;
                            let mut sum = [0f64; 4];
                            let mut max = [0u8; 4];
                            for p in px.rgba.chunks_exact(4) {
                                for ch in 0..4 {
                                    sum[ch] += p[ch] as f64;
                                    max[ch] = max[ch].max(p[ch]);
                                }
                            }
                            let mean: Vec<String> = sum.iter().map(|s| format!("{:.1}", s / count)).collect();
                            format!("{}x{} mean rgba [{}] max {:?}", px.width, px.height, mean.join(","), max)
                        }
                        Err(e) => format!("unreadable: {e}"),
                    };
                    eprintln!("TEX {key} rec {ri} L{} t{} {} {stats}", c.layer, 10 + ti, path.display());
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
