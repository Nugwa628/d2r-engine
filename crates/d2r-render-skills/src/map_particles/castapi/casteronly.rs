//! casteronly: Sorceress lightning skills whose no-target cast in the map viewer is the caster overlay alone.
//!
//! The viewer has no monsters, so these skills create nothing beyond their skills.txt `castoverlay` (played by the
//! framework, cast `caster_plan` / `caster_fx`). Per skill (installed skills.txt rows, D2MOO 2eef3a65
//! SkillSor.cpp classic references):
//! - Static Field 42: `srvdofunc` 20, no missile; the target effect (overlay `lightning`, shockhitsm_overlay) needs
//!   monsters in radius. The no-target path plays only the caster overlay `light_cast_1`.
//!   The static145 three-target scene requires live targets in range and runs separately
//!   from the no-target cast.
//! - Telekinesis 43: `srvstfunc` 12 / `srvdofunc` 21, no missile; acts on a target unit (monster, item, object).
//!   The caster overlay `light_cast_2` is shared with Thunder Storm.
//! - Thunder Storm 57: `srvstfunc` 13 / `srvdofunc` 29. Activation requests state 38 without a strike.
//!   Periodic strikes (thunderstorm1 -> lightning_bolt_big) require a target in radius 17.
//!   The caster uses `light_cast_2`. The state overlays play through the state
//!   attach path (sorccold Follow): states.txt thunderstorm `castoverlay` thunderstormcast (activation,
//!   once) and `overlay2` thunderstormback (the persistent foot circle, for the state length), following the
//!   caster's avatar root. stormlife: a recast while the state is up keeps the running foot ring (no fade, no
//!   restart, life to the refreshed state's end) and plays light_cast_2 and thunderstormcast again.
//!   With `D2R_STORM_RING=0`, the recast replaces the ring too. stormclock: the server state
//!   and the strike clock follow the SOURCE recast rule ([`units::StormCast`]).
//! - Teleport 54: `srvdofunc` 27, no missile. The caster overlay `teleport` (teleportoverlay.particles)
//!   has no validated visual reference. The caster is moved at the release by teleport_rules
//!   (D2R_TELEPORT_MOVE=0 off); the overlay follows her and gets the warp-frame owner bit ([`owner_warp_bit`]).
//!
//! With monsters (monster registry, sorclight units):
//! - Static Field (static, Hell difficulty rules): at the release game frame
//!   ([`StaticTicker`]; SOURCE: `srvdofunc` 20 runs at the skill's do frame and hits every target in one
//!   IterateAuraTargets pass) every live unit within aurarangecalc ln12 = Param1 + (lvl - 1) * Param2 sub-tiles
//!   of the caster with a clear `COLLISION_RayTrace` line (aurafilter 0x8783 bit 0x200, mask 4) is a target; a
//!   target at or under the Hell `StaticFieldMin` (difficultylevels.txt Hell 50 %) of its max life is skipped (no
//!   damage event, no overlay); every other target takes 25 % of its current life (monster rule, HP - 1 cap,
//!   lightning resist) and plays the reference target effect (overlay `lightning`).
//! - Telekinesis: the unit under the cursor within aurarangecalc par1 = 25 sub-tiles takes 1 damage at the
//!   release (AUTHORED amount). tkhit (SOURCE SrvDo021, installed row 43): the hit carries ResultFlags
//!   (SUCCESSFULHIT | GETHIT), HitFlags and HitClass; a won `roll % 100 < Param2` (35) adds `|= 9` (KNOCKBACK),
//!   rolled on a HOST POLICY caster seed ([`tk_roll`]). The get-hit runs through the monster route; a
//!   knockback on a surviving unit is handed to collide (`units::take_knockbacks`). No target overlay:
//!   the row names none and SrvDo021 attaches none (SOURCE). `D2R_TK_HIT=0`: no roll, no flags.
//! - Thunder Storm: the periodic SrvDo029 strike on the castapi tick: every strike frame (period
//!   110 game frames at level 1) while the state lasts (auralencalc ln12 = 3600 frames at
//!   level 1). stormclock (SOURCE SrvSt13 / SrvDo029 / ApplyStateEffect / ComputePeriodicRate): the state is
//!   set at the do frame, the strikes stand on the game counter (`(now + d - 1) / d * d + 1`), a recast refreshes
//!   the expiry at its do frame, keeps the grid and does not strike (a periodic event in its windup refreshes and
//!   the do frame strikes); `D2R_STORM_CLOCK=0` keeps the former AUTHORED clock (frames P, 2P, ... after the
//!   cast, a recast restarts it). The next live unit within Param7 = 17 sub-tiles of the caster's current cell by the
//!   FindNextAuraTarget id rule (SOURCE) gets the strike missile `thunderstorm1` (missiles.json -> lightningbolt_big)
//!   and the target overlay `lightning` (ShockHitSm) at its position, and 1 damage at once
//!   (SrvDmgHitHandler on the target, SOURCE; amount AUTHORED). No strike while another avatar is active
//!   (AUTHORED). The strike falls onto the target: client payload raw height 573440, velocity -81920 per 25 Hz
//!   frame (SOURCE) = 28.577 world units over 7 frames ([`Fall`]).
use super::units::{self, impact_plan, impact_unit, in_aura_range, live_targets, schedule_damage, static_deals, static_picks, storm_clock_on, storm_strike_frame, storm_target, telekinesis_target, StormCast, StormClock, StormStep, STORM_CLOCK_ENV, STORM_PERIOD_L1};
use super::blizzard::Still;
use super::state::{plan_of_buff, units_of_buff, BuffPlan, STATES_TXT};
use super::{unit_sub, CastInput, CastSkill, CastTicker, EffectMotion, TickCtx, TickOut, EffectUnit};
use crate::map_particles::buff::avatar_root;
use crate::map_particles::cast::{self, int, json_of, tsv_rows, CasterPlan, Creation, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
use d2r_game::missile_collision::{cell_of, world_to_q16};
use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
use std::sync::{Arc, Mutex, OnceLock};

/// Target numbers of Static Field / Telekinesis, kept from `plan()` (viewer start).
#[derive(Clone, Debug, PartialEq)]
pub struct TargetTables {
    /// Static Field radius (sub-tiles) at the cast level.
    pub static_radius: i64,
    /// Telekinesis reach (sub-tiles).
    pub tk_range: i64,
    /// Target overlay program (overlay `lightning`).
    pub impact: String,
    /// difficultylevels.txt Hell `StaticFieldMin` (static; None: the table was not readable, the monster
    /// floor applies).
    pub hell_floor: Option<i32>,
    /// The row 43 numbers of a Telekinesis unit hit.
    pub tk: TkHit,
}
static TARGETS: OnceLock<TargetTables> = OnceLock::new();

/// What SrvDo021 puts on a unit hit, from the installed skills.txt row 43 (SOURCE: D2MOO 2eef3a65
/// SkillSor.cpp 511-591): `Param2` = knockback chance in percent, `ResultFlags` / `HitFlags` / `HitClass` go into
/// the damage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TkHit {
    pub knockback_pct: i32,
    pub flags: units::HitFlags,
}

/// Off switch of the Telekinesis roll and result flags (ON unless `D2R_TK_HIT=0`).
pub const TK_HIT_ENV: &str = "D2R_TK_HIT";
pub fn tk_hit_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var(TK_HIT_ENV).map_or(true, |v| v.trim() != "0"))
}

/// HOST POLICY caster seed: the original rolls on the caster's unit seed (`ITEMS_RollRandomNumber(&pUnit->pSeed)`),
/// which the host does not model (its other rolls on that seed, e.g. the damage rolls, are not run). One lane seed,
/// `D2Seed::for_unit(TK_SEED_KEY, 0)`, takes one roll per Telekinesis unit hit in cast order.
pub const TK_SEED_KEY: u64 = 43;
static TK_SEED: std::sync::Mutex<Option<crate::map_units::D2Seed>> = std::sync::Mutex::new(None);

/// SOURCE (SrvDo021): `(ITEMS_RollRandomNumber(seed) % 100) < Param2` adds `|= 9` (SUCCESSFULHIT |
/// KNOCKBACK) to the row's result flags. HYPOTHESIS: `ITEMS_RollRandomNumber` returns the low 32 bits of the seed
/// roll, as `SEED_RollRandomNumber`'s callers use it. Returns the flags and the roll.
pub fn tk_roll(t: &TkHit, seed: &mut crate::map_units::D2Seed) -> (units::HitFlags, u32) {
    let roll = (seed.roll() as u32) % 100;
    let mut f = t.flags;
    if (roll as i32) < t.knockback_pct {
        f.result |= units::SUCCESSFULHIT | units::KNOCKBACK;
    }
    (f, roll)
}

fn tk_hit_of(r: &std::collections::BTreeMap<String, String>) -> TkHit {
    let v = |k: &str| int(r, k).unwrap_or(0);
    TkHit { knockback_pct: v("Param2"), flags: units::HitFlags { result: v("ResultFlags") as u16, hit: v("HitFlags") as u32, hit_class: v("HitClass") as u32 } }
}

/// Thunder Storm numbers and the strike plan, kept from `plan()` (viewer start).
#[derive(Clone, Debug)]
pub struct StormTables {
    /// FindNextAuraTarget radius (sub-tiles): skills.txt 57 Param7.
    pub radius: i64,
    /// State length in 25 Hz game frames: auralencalc at the cast level.
    pub duration: u32,
    /// Strike period in game frames ([`STORM_PERIOD_L1`]).
    pub period: u32,
    /// The strike missile (srvmissilea `thunderstorm1`) through the table chain row builder.
    pub strike: MissilePlan,
    /// Target overlay program (overlay `lightning`).
    pub impact: String,
    /// The state overlays (states.txt thunderstorm castoverlay + overlay2) in the state shape.
    pub state: BuffPlan,
}
static STORM: OnceLock<StormTables> = OnceLock::new();

/// Strike start height above the target (world units): client payload raw z 573440 (SOURCE)
/// through the legacy 3D endpoint (projected = raw / 2048, height = projected * sqrt(6) / 24); heights
/// 28.5773811340 .. 0. HYPOTHESIS: the entity
/// matrix unit is the viewer world unit (both 2 per sub-tile horizontally).
pub const STRIKE_HEIGHT: f32 = 28.577_381;
/// The strike falls 4.0824832916 world units per 25 Hz game frame (SOURCE raw velocity -81920).
/// It reaches the ground at frame 7.
pub const STRIKE_STEP: f32 = 4.082_483_3;

/// The strike's owner motion: straight down from [`STRIKE_HEIGHT`] at [`STRIKE_STEP`] per 25 Hz frame to
/// the target floor, then at rest. Fixed steps plus the fractional sample of the original clock give the same
/// positions as this linear path for a constant velocity. Owner rotation is identity
/// (HYPOTHESIS: the endpoint sets a translation only).
#[derive(Clone, Copy, Debug)]
pub struct Fall {
    pub height: f32,
    /// World units per second.
    pub speed: f32,
}
impl Fall {
    pub fn strike() -> Self {
        Self { height: STRIKE_HEIGHT, speed: STRIKE_STEP * crate::map_particles::diablo::CLASSIC_HZ }
    }
}
impl EffectMotion for Fall {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        ([0.0, -(self.speed * t.max(0.0)).min(self.height), 0.0], [0.0, -1.0, 0.0])
    }
    fn speed_at(&self, t: f32) -> f32 {
        if self.speed * t.max(0.0) < self.height { self.speed } else { 0.0 }
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        Some([0.0, 0.0, 0.0, 1.0])
    }
}

/// The pack simulation of the strike program flies the strike's own fall, as the live unit does
/// (cast `step_at` with [`Fall`]: owner pose = the fall offset, velocity straight down while falling, zero
/// after, identity rotation). The default EffectFlight host flies the row's Vel (2 -> 4.6875 world/s along +Z) for
/// the Range: about 1.7 world units, so the distance-emitted layers (zero live particles when
/// stationary) reserve almost no slots and the live fall finds no records to draw them.
#[derive(Clone, Debug)]
pub struct StrikeFall {
    pub sim: InstanceConfig,
    pub fall: Fall,
    /// The unit's life (missiles.txt Range at 25 Hz): moving while t < range_s, as the live step.
    pub range_s: f32,
}
impl crate::prepared::packaging::EffectSimulation for StrikeFall {
    fn instance(&self, program: Arc<d2r_particles::pvm::EffectProgram>) -> Result<d2r_particles::pvm::EffectInstance, String> {
        d2r_particles::pvm::EffectInstance::new(program, self.sim.clone()).map_err(|e| format!("{e:?}"))
    }
    fn before_frame(&self, inst: &mut d2r_particles::pvm::EffectInstance, frame: usize) {
        let t = frame as f32 / 60.0;
        let (s, d) = self.fall.path(t);
        let v = self.fall.speed_at(t);
        inst.set_owner_velocity(if t < self.range_s { d.map(|c| c * v) } else { [0.0; 3] });
        inst.set_owner_pose(s, self.fall.rotation_at(t).unwrap_or([0.0, 0.0, 0.0, 1.0]));
    }
    fn label(&self) -> String {
        format!("strike fall {:?} for {} s, sim {:?}", self.fall, self.range_s, self.sim)
    }
    fn complete_label(&self) -> bool {
        true // `fall`, `range_s` and `sim` are all in `label()`
    }
    // The same fall under the native seed rule with this root word (the pack's
    // seed-variant sampling covers the strike; was the static floor only).
    fn reseeded(&self, root_word: u32) -> Option<crate::prepared::packaging::SimulationHost> {
        let sim = InstanceConfig { seed: d2r_particles::pvm::SeedPolicy::Native { root_word }, ..self.sim.clone() };
        Some(crate::prepared::packaging::SimulationHost(Arc::new(Self { sim, ..self.clone() })))
    }
}
/// Off switch of the strike pack host: D2R_STORM_STRIKE_PACK=0 packs the strike under the default EffectFlight
/// again (5 records, no visible bolt).
pub const STRIKE_PACK_ENV: &str = "D2R_STORM_STRIKE_PACK";
pub fn strike_pack_on() -> bool {
    std::env::var(STRIKE_PACK_ENV).map_or(true, |v| v.trim() != "0")
}
/// The strike's pack host ([`StrikeFall`]) with the cast missile capture settings of `plan`.
pub fn strike_pack_host(plan: &MissilePlan) -> crate::prepared::packaging::SimulationHost {
    let sim = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, missile_frames: Some((plan.range_frames, crate::map_particles::diablo::CLASSIC_HZ)), ..Default::default() };
    crate::prepared::packaging::SimulationHost(Arc::new(StrikeFall { sim, fall: Fall::strike(), range_s: plan.range_s() }))
}

/// Recast label of Thunder Storm (castapi `replaces_running`).
pub const STORM_RECAST: &str = "a recast ends the running Thunder Storm cast overlays; stormlife: the foot ring stays while the state is up (D2R_STORM_RING=0: replace the ring); stormclock: the server state keeps its strike grid, its expiry is refreshed at the recast's do frame and the target cycle restarts (SOURCE SrvSt13 / SrvDo029 / ApplyStateEffect / ComputePeriodicRate; D2R_STORM_CLOCK=0: the strike clock restarts, AUTHORED)";

/// The running Thunder Storm state on the game counter, carried from a cast's ticker to the
/// recast's (cast ends the old ticker at the recast start). One state for the viewer, as cast ends every
/// running Thunder Storm ticker on a recast (HOST POLICY: no per-caster state).
static STORM_RUN: Mutex<Option<StormClock>> = Mutex::new(None);

/// The carried state.
fn storm_run() -> Option<StormClock> {
    STORM_RUN.lock().ok().and_then(|g| *g)
}

fn set_storm_run(c: Option<StormClock>) {
    if let Ok(mut g) = STORM_RUN.lock() {
        *g = c;
    }
}

/// No Thunder Storm state up and the Telekinesis seed
/// stream unseeded (their start values), so the next cast is a fresh cast. Returns whether a state clock was carried.
pub fn reset_run() -> bool {
    let was = storm_run().is_some();
    set_storm_run(None);
    if let Ok(mut g) = TK_SEED.lock() {
        *g = None;
    }
    was
}

/// stormlife off switch: `D2R_STORM_RING=0` = a recast replaces the foot ring as before (the old ring soft
/// stops, the new cast spawns its own).
pub const STORM_RING_ENV: &str = "D2R_STORM_RING";

/// On unless `D2R_STORM_RING=0`.
pub fn storm_ring_on() -> bool {
    std::env::var(STORM_RING_ENV).map_or(true, |v| v.trim() != "0")
}

/// stormlife policy line (console, unit policies).
pub const STORM_RING_RULE: &str = "stormlife: a Thunder Storm recast while the state is up keeps the running foot ring (thunderstormback) until the refreshed state expires, without fading or restarting it. The cast effects replay (light_cast_2 and thunderstormcast). The native client replaces the recast record at the cast overlay transition (appearance UNRESOLVED). D2R_STORM_RING=0: the old ring soft stops and the recast spawns a new one";

/// A Thunder Storm recast that finds the state still up at its do frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StormRecast {
    /// The foot ring program (states.txt overlay2 thunderstormback) that stays.
    pub ring: String,
    /// Game counter of the refreshed state's end (do frame + duration, SOURCE ApplyStateEffect).
    pub expire: u64,
}

impl StormRecast {
    /// Whether the running instance of `program` is the foot ring that stays.
    pub fn keeps(&self, program: &str) -> bool {
        program == self.ring
    }
    /// The kept ring's new life (s of unit age) for a unit started at cast clock `unit_start_s` with release delay
    /// `release_delay_s`: to the refreshed state's end (game counter / 25 Hz, HOST POLICY clock as stormclock).
    pub fn life_s(&self, unit_start_s: f64, release_delay_s: f32) -> f32 {
        let hz = crate::map_particles::diablo::CLASSIC_HZ as f64;
        (self.expire as f64 / hz - unit_start_s - release_delay_s as f64).max(0.0) as f32
    }
}

/// The carried state `run`, a press at game counter `press`, the do frame `do_frame` cast
/// frames later, a state of `duration` frames: Some when the state is still up at the do frame (SOURCE: the do
/// frame's SrvDo029 then refreshes it, ApplyStateEffect keeps the running state), None for a fresh cast.
pub fn storm_recast_of(run: Option<StormClock>, press: u64, do_frame: u32, duration: u32, ring: &str) -> Option<StormRecast> {
    let at = press + do_frame as u64;
    run.filter(|c| at < c.expire).map(|_| StormRecast { ring: ring.to_string(), expire: at + duration as u64 })
}

/// The recast decision of a cast of `skill` pressed at
/// cast clock `press_s` with release `release_s` (game counter = floor(clock x 25), HOST POLICY as
/// stormclock). None: not Thunder Storm, off, the SOURCE clock off (`D2R_STORM_CLOCK=0`), tables not read,
/// or no state up at the do frame.
pub fn storm_recast(skill: u32, press_s: f64, release_s: f32) -> Option<StormRecast> {
    if skill != 57 || !storm_ring_on() || !storm_clock_on() || !press_s.is_finite() {
        return None;
    }
    let t = STORM.get()?;
    let ring = t.state.overlay.as_ref()?;
    let press = (press_s * crate::map_particles::diablo::CLASSIC_HZ as f64 + 1e-6).floor().max(0.0) as u64;
    storm_recast_of(storm_run(), press, release_frame(release_s).0, t.duration, &ring.program)
}

/// The Thunder Storm state overlays: skills.txt 57 aurastate -> states.txt row, `castoverlay` (activation, once)
/// and `overlay2` (the persistent foot circle; overlay1 is empty for this state), through the cast overlay
/// definition reader, in the state [`BuffPlan`] shape (no caster: the caster-only plan has it).
fn storm_state(read: Read, s: &std::collections::BTreeMap<String, String>, frames: u32) -> Result<BuffPlan, String> {
    let name = s.get("skill").cloned().unwrap_or_default();
    let state = s.get("aurastate").filter(|v| !v.is_empty()).cloned().ok_or("skills.txt 57 has no aurastate")?;
    let class = s.get("charclass").cloned().unwrap_or_default();
    let states = tsv_rows(&read(STATES_TXT)?);
    let st = states.iter().find(|r| r.get("state").is_some_and(|v| v.eq_ignore_ascii_case(&state))).ok_or(format!("states.txt has no row {state}"))?;
    let overlay = |col: &str| -> Result<Option<CasterPlan>, String> {
        match st.get(col).filter(|v| !v.is_empty()) {
            Some(o) => {
                let row: std::collections::BTreeMap<String, String> = [("castoverlay".to_string(), o.clone()), ("charclass".to_string(), class.clone())].into_iter().collect();
                cast::caster_plan(read, &row)
            }
            None => Ok(None),
        }
    };
    let persistent = match overlay("overlay1")? {
        Some(o) => Some(o),
        None => overlay("overlay2")?,
    };
    let state_cast = overlay("castoverlay")?;
    if persistent.is_none() && state_cast.is_none() {
        return Err(format!("states.txt {state}: no overlay"));
    }
    let mut not_drawn = Vec::new();
    for col in ["overlay3", "overlay4", "pgsvoverlay", "prgoverlay", "removerlay"] {
        if let Some(v) = st.get(col).filter(|v| !v.is_empty()) {
            not_drawn.push(format!("states {col} {v} (not ported)"));
        }
    }
    Ok(BuffPlan { skill: 57, name, state, overlay: persistent, state_cast, caster: None, caster_withheld: None, frames: frames as i32, formula: s.get("auralencalc").cloned().unwrap_or_default(), not_drawn, hit: None /* Thunder Storm has no state hit overlay */ })
}

impl StormTables {
    /// Whether `plan` is one of the state overlay plans (packed under the state host).
    fn is_state_plan(&self, plan: &MissilePlan) -> bool {
        [self.state.overlay.as_ref(), self.state.state_cast.as_ref()].into_iter().flatten().any(|o| o.definition == plan.entity && o.program == plan.program)
    }
    /// Whether `plan` is the strike plan (srvmissilea `thunderstorm1`, packed under [`StrikeFall`]).
    pub fn is_strike_plan(&self, plan: &MissilePlan) -> bool {
        plan.missile == self.strike.missile && plan.program == self.strike.program
    }
}

/// Thunder Storm tables from the installed rows.
fn storm_tables(read: Read, s: &std::collections::BTreeMap<String, String>) -> Result<StormTables, String> {
    let level = cast::SKILL_LEVEL;
    if level != 1 {
        return Err(format!("Thunder Storm strike period known for level 1 only (cast level {level})"));
    }
    let missile = s.get("srvmissilea").filter(|v| !v.is_empty()).cloned().ok_or("skills.txt 57 has no srvmissilea")?;
    let missiles = tsv_rows(&read(MISSILES_TXT)?);
    let m = missiles.iter().find(|r| r.get("Missile") == Some(&missile)).ok_or(format!("missiles.txt has no row {missile}"))?;
    let map = json_of(read, MISSILES_JSON)?;
    let name = s.get("skill").cloned().unwrap_or_default();
    let strike = cast::missile_unit_plan(read, &map, m, 57, &name, Creation::Single, 0)?;
    let radius = int(s, "Param7").filter(|r| *r > 0).ok_or("skills.txt 57 Param7 (strike radius) missing")? as i64;
    let duration = formula(s, "auralencalc", level)?.clamp(0, u32::MAX as i64) as u32;
    let state = storm_state(read, s, duration)?;
    Ok(StormTables { radius, duration, period: STORM_PERIOD_L1, strike, impact: units::overlay_program(read, units::TARGET_OVERLAY)?, state })
}

/// One running Thunder Storm state: the strike clock and the previous target (skill param1).
pub struct StormTicker {
    pub t: StormTables,
    /// Previous strike target (param1); None = -1 (no target yet or none found last time).
    pub previous: Option<u64>,
    pub strikes: usize,
    /// The SOURCE clock of this cast (None: `D2R_STORM_CLOCK=0`, the AUTHORED clock).
    pub clock: Option<StormCast>,
}

impl StormTicker {
    /// The cast's ticker: with the SOURCE clock, it takes over a running state (recast).
    pub fn new(t: StormTables, cast: &CastInput) -> Self {
        let clock = storm_clock_on().then(|| StormCast::new(release_frame(cast.release.time).0, storm_run()));
        Self { t, previous: None, strikes: 0, clock }
    }
}

impl StormTicker {
    /// The state clock runs as before, the strikes
    /// are the server's (`0xA3`), drawn at the server target's position; no local target pick, no local damage.
    fn server_frame(&mut self, frame: u32, ctx: &TickCtx) -> TickOut {
        if let Some(c) = self.clock.as_mut() {
            let now = super::tick_game_frame().unwrap_or(frame as u64);
            let carried = c.clock;
            let step = c.step(frame, now, self.t.duration, self.t.period);
            set_storm_run(c.clock);
            match step {
                StormStep::Refresh => {
                    let what = if carried.is_some() { "refreshed (recast)" } else { "set" };
                    println!("906 sorclight Thunder Storm: state {what} at game counter {now} (cast frame {frame}); strikes from the server (0xA3, clientsorc)");
                }
                StormStep::Ended => {
                    println!("906 sorclight Thunder Storm: state ended at game counter {now} (cast frame {frame}), {} server strike(s)", self.strikes);
                    return TickOut { units: Vec::new(), done: true };
                }
                StormStep::Wait | StormStep::Strike => {}
            }
        } else if frame >= self.t.duration {
            println!("906 sorclight Thunder Storm: state ended after {} frames, {} server strike(s)", frame, self.strikes);
            return TickOut { units: Vec::new(), done: true };
        }
        let mut units = Vec::new();
        for (id, at) in super::storm_server::take() {
            units.extend(self.strike_units(ctx, id as u64, [at[0], ctx.caster_pos[1], at[2]], frame));
        }
        TickOut { units, done: false }
    }

    /// The strike missile falling onto `at` and the target overlay there (one strike event).
    fn strike_units(&mut self, ctx: &TickCtx, target: u64, at: [f32; 3], frame: u32) -> [EffectUnit; 2] {
        let n = self.strikes;
        let fall = Fall::strike();
        let mut strike = EffectUnit::missile(&self.t.strike, ctx.cast, [at[0], at[1] + fall.height, at[2]], [0.0, -1.0, 0.0], 0.0);
        strike.delay_s = 0.0;
        strike.motion = Arc::new(fall);
        strike.label = format!("{} strike {n}", ctx.plan.skill_name);
        if n == 0 {
            strike.policies = vec![format!(
                "strikes: every {} game frames (level 1 period, original behaviour; counter unit = 25 Hz frame HYPOTHESIS; stormclock phase: on the game counter, (now + d - 1) / d * d + 1, SOURCE ComputePeriodicRate and the native period helper; the counter starts with the viewer's cast clock, HOST POLICY; D2R_STORM_CLOCK=0: frames P, 2P, ... after the cast, AUTHORED) for the state's {} frames (auralencalc ln12) from the do frame; a recast refreshes the expiry and keeps the grid (SOURCE); target = FindNextAuraTarget id rule within {} sub-tiles (Param7) of the caster's current cell (SOURCE); strike missile {} falls onto the target from {} world units at {} per game frame (client payload raw 573440 / -81920, SOURCE; world scale HYPOTHESIS; identity owner rotation HYPOTHESIS) + overlay lightning at the target in the same event; 1 damage at once (SrvDmgHitHandler, AUTHORED amount); no strike while another avatar is active (AUTHORED); strike: its program is packed under the same fall (distance-emitted layers; {}=0 packs the default flight, 5 records, no bolt); HD root rotationOverride 45 deg yaw not applied (UNRESOLVED){}",
                self.t.period, self.t.duration, self.t.radius, self.t.strike.missile, STRIKE_HEIGHT, STRIKE_STEP, STRIKE_PACK_ENV,
                if super::storm_server::on() { "; clientsorc server mode: the period, the target and the damage are the server's (0xA3 per strike, SOURCE SrvDo029 / SUNITMSG_QueueSkillEvent)" } else { "" }
            )];
        }
        let mut hit = impact_unit(&self.t.impact, ctx.cast, at, 0.0, n, &format!("{} target", ctx.plan.skill_name));
        hit.delay_s = 0.0;
        hit.anchor = at;
        self.strikes += 1;
        println!("906 sorclight Thunder Storm: strike {n} on unit {target} at game frame {frame}{}", if super::storm_server::on() { " (server 0xA3)" } else { "" });
        [strike, hit]
    }
}

impl CastTicker for StormTicker {
    fn frame(&mut self, frame: u32, ctx: &TickCtx) -> TickOut {
        if super::storm_server::on() {
            return self.server_frame(frame, ctx);
        }
        if let Some(c) = self.clock.as_mut() {
            // The viewer game counter of this frame (cast); without it, the cast frame
            // counts from 0 (tests).
            let now = super::tick_game_frame().unwrap_or(frame as u64);
            let carried = c.clock;
            let step = c.step(frame, now, self.t.duration, self.t.period);
            set_storm_run(c.clock);
            match step {
                StormStep::Wait => return TickOut::default(),
                StormStep::Refresh => {
                    let c = c.clock.unwrap_or(StormClock { expire: 0, next: 0 });
                    let what = if carried.is_some() { "refreshed (recast)" } else { "set" };
                    println!("906 sorclight Thunder Storm: state {what} at game counter {now} (cast frame {frame}), expires at {}, next strike event {} (stormclock, SOURCE SrvDo029 / ApplyStateEffect / ComputePeriodicRate; {}=0 off)", c.expire, c.next, STORM_CLOCK_ENV);
                    return TickOut::default();
                }
                StormStep::Ended => {
                    println!("906 sorclight Thunder Storm: state ended at game counter {now} (cast frame {frame}), {} strike(s)", self.strikes);
                    return TickOut { units: Vec::new(), done: true };
                }
                StormStep::Strike if !ctx.caster_active => return TickOut::default(),
                StormStep::Strike => {}
            }
        } else {
            if frame >= self.t.duration {
                println!("906 sorclight Thunder Storm: state ended after {} frames, {} strike(s)", frame, self.strikes);
                return TickOut { units: Vec::new(), done: true };
            }
            if !storm_strike_frame(frame, self.t.period, self.t.duration) || !ctx.caster_active {
                return TickOut::default();
            }
        }
        let units = live_targets();
        let caster = cell_of(world_to_q16(ctx.caster_pos[0], ctx.caster_pos[2]));
        let Some(i) = storm_target(&units, caster, self.t.radius, self.previous) else {
            self.previous = None;
            return TickOut::default();
        };
        let u = &units[i];
        self.previous = Some(u.id);
        schedule_damage(0.0, u.id, &ctx.plan.skill_name, Some(&self.t.strike.missile));
        let at = [u.pos[0], ctx.caster_pos[1], u.pos[2]];
        let id = u.id;
        // The strike units come from `strike_units` (shared with the server strikes).
        TickOut { units: self.strike_units(ctx, id, at, frame).into(), done: false }
    }
}

/// One caster-only skill: its id, the classic server functions the port covers and its sources.
pub struct CasterOnly {
    pub id: u32,
    /// skills.txt `srvdofunc` the port was read against (another value refuses the plan).
    pub srvdofunc: i32,
    pub sources: &'static [&'static str],
    /// What the no-target cast leaves out (console + report).
    pub open: &'static str,
}

pub static STATIC_FIELD: CasterOnly = CasterOnly {
    id: 42,
    srvdofunc: 20,
    sources: &[
        "Static Field (light_cast_1 caster and three-target reference scene)",
        "SKILLS_SrvDo020_StaticField",
        "Static Field component review",
        "shared caster group (light_cast_1)",
        "installed tables: skills.txt 42 (aurafilter 34691, aurarangecalc ln12, calc1 par4 = 25, calc2 par3 = 0, EType ltng), difficultylevels.txt Hell StaticFieldMin 50",
        "D2MOO 2eef3a65 (MIT) SkillSor.cpp:418-507 SrvDo020 + AuraCallback_StaticField, Skills.cpp aura filter (0x200 ray trace), D2Collision.cpp COLLISION_RayTrace",
        "original behaviour (native radius boundary, mask 0x8783 branches, victim overlay from the hit class)",
        "Lightning skills on monsters (static)",
    ],
    open: "targets (static, Hell rule): every live unit in radius with line of sight at the release game frame; no hit at or under the Hell StaticFieldMin 50 % (D2R_STATIC_HELL=0 off); 25 % of current life through monster; overlay only on hit units; line of sight D2R_STATIC_LOS=0 off; monster life and resists from monster (Normal rows: HOST POLICY); town rule not applied; per-target hit sound UNRESOLVED",
};

pub static TELEKINESIS: CasterOnly = CasterOnly {
    id: 43,
    srvdofunc: 21,
    sources: &[
        "Telekinesis (shared light_cast_2 caster)",
        "Telekinesis rendering",
        "SKILLS_SrvDo021_Telekinesis",
        "caster grouping with Thunder Storm",
        "installed tables: skills.txt 43",
    ],
    open: "target: the unit under the cursor takes 1 damage at the release (AUTHORED amount) with the SrvDo021 result flags; the 35 % knockback is rolled (HOST POLICY caster seed) and handed to collide, whose movement is not in yet; no target overlay (SOURCE: none); HitClass 109 client use UNRESOLVED; items and objects not handled",
};

pub static THUNDER_STORM: CasterOnly = CasterOnly {
    id: 57,
    srvdofunc: 29,
    sources: &[
        "Thunder Storm (shared light_cast_2 caster; activation creates no strike)",
        "SKILLS_SrvDo029_ThunderStorm",
        "original behaviour (period helper L1 110 / L20 41 / L99 25 counter units)",
        "D2MOO 2eef3a65 (MIT) SkillSor.cpp:944-1003 SrvDo029",
        "original behaviour (strike fall: client payload, heights per step)",
        "original behaviour (projected height sqrt(6)/24, entity XZ = 2 x sub-tile)",
        "Thunder Storm source table (state38 overlay2 thunderstormback, castoverlay thunderstormcast), activation and foot circle components",
        "caster grouping with Telekinesis",
        "installed tables: skills.txt 57, states.txt thunderstorm, missiles.txt thunderstorm1, missiles.json, overlays/common/lightning.json, overlays/sorceress/thunderstormcast.json + thunderstormback.json",
    ],
    open: "state overlays (thunderstormcast once, thunderstormback for the state) follow the avatar root (state attach HYPOTHESIS, no validated full-state recording); a recast keeps the foot ring while the state is up and plays the cast overlays again (stormlife, recast appearance UNRESOLVED); strikes: period 110 frames (level 1) on the game counter (stormclock SOURCE; counter origin HOST POLICY), fall world scale HYPOTHESIS, unit positions from the registry at each strike frame; town rule not applied",
};

pub static TELEPORT: CasterOnly = CasterOnly {
    id: 54,
    srvdofunc: 27,
    sources: &[
        "Teleport (effect-unsupported-or-invisible; no validated visual reference)",
        "SKILLS_SrvDo027_Teleport",
        "caster group (teleport overlay)",
        "installed tables: skills.txt 54",
    ],
    open: "the caster is moved at the release by teleport (D2R_TELEPORT_MOVE=0 off); the teleport overlay goes with the caster (runcast overlay attachment) and gets the owner effect.isTeleporting bit on the warp frame (tele, D2R_TELEPORT_OVERLAY_BIT=0 off); the overlay light position at the warp is UNRESOLVED; NEW WORK without a validated visual reference",
};

/// Off switch of the warp-frame owner bit for caster overlays (`=0`: the bit only for the
/// [`super::EffectMotion::warps_with_player`] units, the teleport_rules state).
pub const TELE_OVERLAY_BIT_ENV: &str = "D2R_TELEPORT_OVERLAY_BIT";
pub fn tele_overlay_bit_on() -> bool {
    // cast-stability 1212: read once (read per instance and tick before).
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(TELE_OVERLAY_BIT_ENV).map_or(true, |v| v.trim() != "0"))
}
/// The owner `effect.isTeleporting` bit (04) of one instance on this tick.
/// - SOURCE (teleport_rules rule): the bit belongs to the effects attached
///   to the warped unit, for the warp frame. A caster overlay is attached to the unit root (overlay definition:
///   child of the unit root entity, runcast), so it is such an effect, as the state overlays are.
/// - The viewer moves a following caster overlay by its anchor (runcast), not by its owner pose. CPU
///   (tests/teleport_overlay.rs, teleportoverlay): anchor move + bit gives per tick the same particles of every
///   drawn layer as the source owner move + bit; without the bit the warp tick keeps 12 MainBranch-ribbon and 9
///   spark particles the source drops.
/// - `follows`: the overlay follows the caster root this frame (`runcast::follow()` set); with the follow
///   off the overlay stays at the cast start and its owner does not warp: no bit.
pub fn owner_warp_bit(warp: bool, motion_warps: bool, overlay: bool, equipment: bool, follows: bool, on: bool) -> bool {
    warp && (motion_warps || (on && overlay && !equipment && follows))
}

/// The plan of a caster-only skill: the skills.txt row and its caster overlay (`caster_plan`), no missile and no
/// program (the framework packs and binds the caster overlay only).
pub fn caster_only_plan(read: Read, k: &CasterOnly) -> Result<MissilePlan, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(k.id as i32)).ok_or(format!("skills.txt has no row {}", k.id))?;
    if int(s, "srvdofunc") != Some(k.srvdofunc) {
        return Err(format!("skills.txt {} srvdofunc {:?}, the port covers {}", k.id, int(s, "srvdofunc"), k.srvdofunc));
    }
    let caster = cast::caster_plan(read, s)?.ok_or(format!("skills.txt {} has no castoverlay", k.id))?;
    Ok(MissilePlan {
        skill: k.id,
        skill_name: s.get("skill").cloned().unwrap_or_default(),
        creation: Creation::Single,
        missile: String::new(),
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames: 0.0,
        accel: 0,
        light: None,
        explosion: None,
        always_explode: false,
        entity: String::new(),
        program: String::new(),
        offset: [0.0; 3],
        programs: Vec::new(),
        track_transition: None,
        subs: Vec::new(),
        caster: Some(caster),
        caster_withheld: None,
        model_missile: false,
    })
}

/// The release game frame of a cast whose release is `release_s` after the cast start: floor(release x 25), at
/// least 1, and the release's fraction of a frame (the Chain Lightning ticker rule).
pub fn release_frame(release_s: f32) -> (u32, f32) {
    let hz = crate::map_particles::diablo::CLASSIC_HZ;
    let release = release_s.max(0.0);
    let f = ((release * hz).floor() as u32).max(1);
    (f, (release - f as f32 / hz).max(0.0))
}

/// skills.txt formula `ln12` = Param1 + (lvl - 1) * Param2, `par1` = Param1 (the forms used by rows 42 / 43).
pub fn formula(s: &std::collections::BTreeMap<String, String>, calc: &str, level: i32) -> Result<i64, String> {
    let p = |k: &str| int(s, k).unwrap_or(0) as i64;
    match s.get(calc).map(String::as_str) {
        Some("ln12") => Ok(p("Param1") + (level as i64 - 1) * p("Param2")),
        Some("par1") => Ok(p("Param1")),
        other => Err(format!("{calc} {other:?}: the port covers ln12 / par1")),
    }
}

/// Static Field / Telekinesis target numbers from the installed rows and the overlay definition.
fn target_tables(read: Read) -> Result<TargetTables, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let row = |id: i32| skills.iter().find(|r| int(r, "*Id") == Some(id)).ok_or(format!("skills.txt has no row {id}"));
    let level = cast::SKILL_LEVEL;
    Ok(TargetTables {
        static_radius: formula(row(42)?, "aurarangecalc", level)?,
        tk_range: formula(row(43)?, "aurarangecalc", level)?,
        tk: tk_hit_of(row(43)?),
        impact: units::overlay_program(read, units::TARGET_OVERLAY)?,
        hell_floor: match read(DIFFICULTYLEVELS_TXT).and_then(|b| units::static_field_min_of(&b, units::STATIC_DIFFICULTY)) {
            Ok(v) => Some(v),
            Err(e) => {
                println!("906 sorclight Static Field: {} floor not read ({e}): monster floor", units::STATIC_DIFFICULTY);
                None
            }
        },
    })
}

/// The installed difficulty table (`StaticFieldMin`).
pub const DIFFICULTYLEVELS_TXT: &str = "data/global/excel/difficultylevels.txt";

/// The floor (percent of max life) this cast uses: the Hell row, or with D2R_STATIC_HELL=0 (or no table)
/// the monster damage tables' floor (Normal 0; 0 without tables).
pub fn static_floor(t: &TargetTables) -> i32 {
    // The floor of the selected difficulty (D2R_STATIC_DIFFICULTY42, classic game 0).
    if let Some((floor, _)) = crate::classfx::static_field::floor() {
        return floor;
    }
    match t.hell_floor.filter(|_| units::static_hell_on()) {
        Some(v) => v,
        None => crate::map_units::with_units(|r| r.damage_tables().map_or(0, |d| d.static_field_min)),
    }
}

/// static: one Static Field cast. At the release game frame (floor(release x 25), at least 1; the hits and
/// overlays wait the release's fraction of a frame, `lag_s`, as the Chain Lightning ticker) the targets are taken
/// from the live registry around the caster's current cell ([`static_picks`]); every hit is dealt through
/// monster (`damage`, the Static Field percent rule) and plays the target overlay. Then the ticker ends.
pub struct StaticTicker {
    pub t: TargetTables,
    pub fg: units::FlightGrid,
    pub release_frame: u32,
    pub lag_s: f32,
}

impl CastTicker for StaticTicker {
    fn frame(&mut self, frame: u32, ctx: &TickCtx) -> TickOut {
        if frame < self.release_frame {
            return TickOut::default();
        }
        let caster = cell_of(world_to_q16(ctx.caster_pos[0], ctx.caster_pos[2]));
        let floor = static_floor(&self.t);
        // The radius at the host skill rank (aurarangecalc ln12), and the floor's row.
        let (radius, level) = crate::classfx::static_field::radius().unwrap_or((self.t.static_radius, cast::SKILL_LEVEL));
        let floor_from = crate::classfx::static_field::floor().map(|(_, from)| from);
        let los = units::static_los_on();
        let (picks, tables) = crate::map_units::with_units(|r| (static_picks(r.units(), caster, radius, floor, los.then_some(&self.fg)), r.damage_tables().is_some()));
        let name = &ctx.plan.skill_name;
        let mut out = Vec::new();
        let mut skipped = 0;
        for p in &picks {
            if p.outcome != units::StaticOutcome::Hit {
                skipped += 1;
                continue;
            }
            if static_deals(tables, p.hp) {
                schedule_damage(self.lag_s, p.id, name, None);
            }
            let n = out.len();
            let mut u = impact_unit(&self.t.impact, ctx.cast, p.pos, 0.0, n, &format!("{name} target"));
            u.delay_s = self.lag_s;
            if n == 0 {
                u.policies = vec![format!(
                    "static targets: live units within {} sub-tiles (ln12, level {}) of the caster cell at the release game frame {} (SOURCE srvdofunc 20, one aura pass); line of sight {} (aurafilter 0x8783 bit 0x200, COLLISION_RayTrace mask 4; unknown or outside cells block: HYPOTHESIS; {}=0 off); floor {} % of max life ({} StaticFieldMin, SOURCE callback: no hit at or under it; {}=0 = monster floor); damage 25 % of current life through monster (HP - 1 cap, resist); overlay lightning only on hit units (static145 program; the overlay follows the damage event: original behaviour); town rule 0x100 UNRESOLVED; seeds = the reference impact seeds (AUTHORED pick)",
                    radius,
                    level,
                    self.release_frame,
                    if los { "on" } else { "off" },
                    units::STATIC_LOS_ENV,
                    floor,
                    floor_from.unwrap_or(if self.t.hell_floor.is_some() && units::static_hell_on() { units::STATIC_DIFFICULTY } else { "monster" }),
                    units::STATIC_HELL_ENV
                )];
            }
            out.push(u);
        }
        println!("906 sorclight Static Field: {} hit(s), {} at or under the {} % floor, within {} sub-tiles at game frame {frame}", out.len(), skipped, floor, radius);
        TickOut { units: out, done: true }
    }
}

impl CastSkill for CasterOnly {
    fn id(&self) -> u32 {
        self.id
    }
    fn sources(&self) -> &'static [&'static str] {
        self.sources
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let mut p = caster_only_plan(read, self)?;
        if self.id == 42 || self.id == 43 {
            let t = target_tables(read)?;
            if self.id == 42 {
                p.subs.push(unit_sub(impact_plan(self.id, &p.skill_name, &t.impact)));
            }
            let _ = TARGETS.set(t);
        }
        if self.id == 54 {
            // The levels.txt Teleport column for the caster's-level rule (SOURCE SrvDo027).
            match read(d2r_game::teleport_rules::LEVELS_TXT).map(|b| d2r_game::teleport_rules::set_levels_txt(&String::from_utf8_lossy(&b))) {
                Ok(Ok(n)) => println!("906 teleport levels.txt Teleport column read ({n} keys)"),
                Ok(Err(e)) | Err(e) => println!("906 teleport levels.txt not read ({e}): HOST POLICY Teleport 1 for every level"),
            }
        }
        if self.id == 57 {
            let skills = tsv_rows(&read(SKILLS_TXT)?);
            let s = skills.iter().find(|r| int(r, "*Id") == Some(57)).ok_or("skills.txt has no row 57")?;
            let t = storm_tables(read, s)?;
            p.subs.push(unit_sub(t.strike.clone()));
            p.subs.push(unit_sub(impact_plan(self.id, &p.skill_name, &t.impact)));
            let mut state = plan_of_buff(&t.state);
            let inner = std::mem::take(&mut state.subs);
            p.subs.push(unit_sub(state));
            p.subs.extend(inner);
            let _ = STORM.set(t);
        }
        Ok(p)
    }
    /// Static Field: the release-frame ticker ([`StaticTicker`]). Thunder Storm: the strike ticker for the
    /// state's length.
    fn ticker(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        if self.id == 42 {
            let t = TARGETS.get()?.clone();
            let (release_frame, lag_s) = release_frame(cast.release.time);
            let fg = units::FlightGrid::new(cast.grid.clone(), cell_of(world_to_q16(cast.origin[0], cast.origin[2])), 200);
            return Some(Box::new(StaticTicker { t, fg, release_frame, lag_s }));
        }
        if self.id != 57 {
            return None;
        }
        let t = STORM.get()?.clone();
        println!("906 sorclight Thunder Storm: state {} frames, strike every {} frames within {} sub-tiles", t.duration, t.period, t.radius);
        Some(Box::new(StormTicker::new(t, cast)))
    }
    /// The target overlay stands at an identity host (Static Field and impact captures).
    /// Thunder Storm's state overlays: the state pack host (identity owner, always running, reference seed).
    fn pack_host(&self, plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
        if self.id == 57 && STORM.get().is_some_and(|t| t.is_state_plan(plan)) {
            let sim = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() };
            return Some(crate::prepared::packaging::SimulationHost(Arc::new(Still { sim })));
        }
        if self.id == 57 && strike_pack_on() && STORM.get().is_some_and(|t| t.is_strike_plan(plan)) {
            return Some(strike_pack_host(plan));
        }
        (plan.entity == units::TARGET_OVERLAY).then(units::impact_pack_host)
    }
    /// Thunder Storm is a state: a recast ends the running overlays and the strike ticker.
    fn replaces_running(&self) -> Option<&'static str> {
        (self.id == 57).then_some(STORM_RECAST)
    }
    /// Static Field: no unit at the cast start (the targets come from [`StaticTicker`] at the release frame).
    /// Telekinesis: 1 damage on the unit under the cursor. Others: no unit (the framework plays the caster overlay
    /// alone).
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if self.id == 57 {
            let Some(t) = STORM.get() else { return Some(Err(format!("{} storm tables not read at viewer start", plan.skill_name))) };
            let mut units = storm_state_units(&t.state, cast);
            // A recast while the state is up spawns no new foot ring (the running one stays).
            if let Some(r) = storm_recast(57, cast::clock(f64::NAN), cast.release.time) {
                let before = units.len();
                let policies = units.first().map(|u| u.policies.clone()).unwrap_or_default();
                units.retain(|u| !r.keeps(&u.program));
                if let Some(first) = units.first_mut() {
                    first.policies = policies;
                    first.policies.push(STORM_RING_RULE.to_string());
                }
                println!("906 sorclight Thunder Storm: recast while the state is up (refreshed state ends at game counter {}): {} new foot ring unit(s) not spawned, the running ring stays ({STORM_RING_ENV}=0 off)", r.expire, before - units.len());
            }
            return Some(Ok(units));
        }
        if self.id == 54 {
            // A release with the caster root in town queues no move (no charge).
            if let Some(refused) = crate::classfx::teleport::release_town(cast.origin) {
                return Some(Err(refused));
            }
            // Queue the move for the release time on the cast clock (the viewer applies it).
            let now = cast::clock(f64::NAN);
            if now.is_finite() {
                d2r_game::teleport_rules::request(cast.origin, cast.target, now + cast.release.time.max(0.0) as f64);
            }
        }
        if self.id != 43 {
            // Static Field 42: the targets come from StaticTicker at the release frame.
            if self.id == 42 && TARGETS.get().is_none() {
                return Some(Err(format!("{} target tables not read at viewer start", plan.skill_name)));
            }
            return Some(Ok(Vec::new()));
        }
        let Some(t) = TARGETS.get() else { return Some(Err(format!("{} target tables not read at viewer start", plan.skill_name))) };
        let units = live_targets();
        let caster = cell_of(world_to_q16(cast.origin[0], cast.origin[2]));
        let release = cast.release.time.max(0.0);
        let cursor = cell_of(world_to_q16(cast.target[0], cast.target[2]));
        // The hostile locked and paid at the press (LEGACY SrvSt12 / SrvDo021 act on
        // the clicked unit); None = this cursor pick. Some(None): the locked unit is gone (no hit).
        let locked = crate::classfx::telekinesis::take_target();
        let pick = match locked {
            Some(id) => id.and_then(|id| units.iter().position(|u| u.id == id)),
            None => telekinesis_target(&units, caster, cursor, t.tk_range),
        };
        if let Some(i) = pick {
            debug_assert!(locked.is_some() || in_aura_range(caster, units[i].cell(), t.tk_range));
            let flags = tk_hit_on().then(|| {
                let mut s = TK_SEED.lock().unwrap_or_else(|e| e.into_inner());
                let seed = s.get_or_insert_with(|| crate::map_units::D2Seed::for_unit(TK_SEED_KEY, 0));
                let (f, roll) = tk_roll(&t.tk, seed);
                println!("906 sorclight Telekinesis: roll {roll} < {}: {} (SOURCE SrvDo021; HOST POLICY caster seed D2Seed::for_unit({TK_SEED_KEY}, 0), one roll per unit hit); result flags 0x{:x}, HitFlags {}, HitClass {} (installed row 43); D2R_TK_HIT=0 off", t.tk.knockback_pct, if f.result & units::KNOCKBACK != 0 { "KNOCKBACK" } else { "no knockback" }, f.result, f.hit, f.hit_class);
                (f, cast.origin)
            });
            units::schedule_hit(release, units[i].id, &plan.skill_name, None, flags);
            println!("906 sorclight Telekinesis: unit {} hit at the release (get-hit through monster; no target overlay, SOURCE)", units[i].id);
        }
        Some(Ok(Vec::new()))
    }
}

/// The state overlay units of one Thunder Storm cast (state units: avatar-root follow, state length), with this
/// skill's policy lines.
pub fn storm_state_units(b: &BuffPlan, cast: &CastInput) -> Vec<EffectUnit> {
    let root = avatar_root();
    let mut out = units_of_buff(b, cast, root);
    let name = |o: Option<&CasterPlan>| o.map_or("none".to_string(), |o| format!("{} -> {}", o.overlay, o.program));
    if let Some(first) = out.first_mut() {
        let mut policies = vec![
            format!("PORT chain: skills.txt 57 aurastate {} -> states.txt overlay2 {} (persistent, {} frames) / castoverlay {} (once)", b.state, name(b.overlay.as_ref()), b.frames, name(b.state_cast.as_ref())),
            format!("attach: state Follow ({}); HYPOTHESIS as for the cold armors", if root.is_some() { "follows the avatar root" } else { "avatar root hook not installed: at the cast origin" }),
            "no validated full-state recording: activation and foot ring rendered separately; enabled by default".to_string(),
            STORM_RECAST.to_string(),
        ];
        if !b.not_drawn.is_empty() {
            policies.push(format!("not drawn: {}", b.not_drawn.join("; ")));
        }
        first.policies = policies;
    }
    println!("906 sorclight Thunder Storm: state overlays {} unit(s) ({} / {})", out.len(), name(b.overlay.as_ref()), name(b.state_cast.as_ref()));
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn caster_overlay_gets_the_warp_bit() {
        // (warp, motion warps, overlay, equipment, follows, on)
        assert!(owner_warp_bit(true, false, true, false, true, true), "following caster overlay on the warp frame");
        assert!(!owner_warp_bit(false, false, true, false, true, true), "no warp, no bit");
        assert!(!owner_warp_bit(true, false, true, false, false, true), "follow off: the overlay stays, its owner does not warp");
        assert!(!owner_warp_bit(true, false, true, true, true, true), "equipment effect of a monster");
        assert!(!owner_warp_bit(true, false, false, false, true, true), "missile");
        assert!(!owner_warp_bit(true, false, true, false, true, false), "off switch");
        assert!(owner_warp_bit(true, true, false, false, false, false), "state overlays keep the teleport rule, also with the switch off");
        assert!(TELEPORT.open.contains(TELE_OVERLAY_BIT_ENV));
    }

    use super::*;

    /// A recast keeps the foot ring if the state is active at the do frame. The ring lasts until
    /// the refreshed expiry while the cast effects play again. A first cast or a cast at or after
    /// expiry starts a new ring.
    #[test]
    fn storm_recast_keeps_the_foot_ring() {
        let ring = "data/hd/vfx/particles/overlays/thundercastoverlayoper.particles";
        // Cast 1 state from do frame 60: expire 3660, as StormCast sets it.
        let run = Some(StormClock { expire: 3660, next: 221 });
        // Recast pressed at counter 200, do frame 6 later: refreshed to 206 + 3600 (order12bb: refreshed at 206, expiry 3806).
        let r = storm_recast_of(run, 200, 6, 3600, ring).expect("state up at the do frame");
        assert_eq!(r.expire, 3806);
        assert!(r.keeps(ring) && !r.keeps("data/hd/vfx/particles/overlays/thundercastoverlay.particles"));
        // The kept ring started at clock 2.0 s with release 0.25 s: its age at the expiry 3806 / 25 = 152.24 s.
        assert!((r.life_s(2.0, 0.25) - (152.24 - 2.25) as f32).abs() < 1e-3, "{}", r.life_s(2.0, 0.25));
        // The state ends at counter 3660: a do frame at 3660 or later finds no state (StormCast::step drops it
        // at now >= expire), so that cast is a fresh one with its own ring.
        assert_eq!(storm_recast_of(run, 3654, 6, 3600, ring), None);
        assert!(storm_recast_of(run, 3653, 6, 3600, ring).is_some());
        assert_eq!(storm_recast_of(None, 200, 6, 3600, ring), None);
        // The decision agrees with the server clock: the recast's StormCast refreshes (no strike) at that do frame.
        let mut c = StormCast::new(6, run);
        for f in 0..6 {
            assert_eq!(c.step(f, 200 + f as u64, 3600, 110), StormStep::Wait);
        }
        assert_eq!(c.step(6, 206, 3600, 110), StormStep::Refresh);
        assert_eq!(c.clock.map(|k| k.expire), Some(r.expire));
        // Not Thunder Storm / no clock: no decision.
        assert_eq!(storm_recast(42, 8.0, 0.25), None);
        assert_eq!(storm_recast(57, f64::NAN, 0.25), None);
    }

    #[test]
    fn strike_falls_onto_the_target_in_seven_game_frames() {
        let f = Fall::strike();
        let hz = crate::map_particles::diablo::CLASSIC_HZ;
        // Expected heights at successive 25 Hz game frames, from launch to ground contact.
        let want = [28.577_381, 24.494_898, 20.412_415, 16.329_933, 12.247_449, 8.164_967, 4.082_483, 0.0];
        for (k, h) in want.iter().enumerate() {
            let (d, dir) = f.path(k as f32 / hz);
            assert!((f.height + d[1] - h).abs() < 1e-3, "step {k}: {} vs {h}", f.height + d[1]);
            assert_eq!(dir, [0.0, -1.0, 0.0]);
        }
        assert_eq!(f.path(1.0).0[1], -f.height);
        assert!(f.speed_at(6.5 / hz) > 0.0);
        assert_eq!(f.speed_at(7.0 / hz), 0.0);
        assert_eq!(f.rotation_at(0.1), Some([0.0, 0.0, 0.0, 1.0]));
        // raw payload through the legacy 3D endpoint
        let h = 573440.0f64 / 2048.0 * 6f64.sqrt() / 24.0;
        assert!((h as f32 - STRIKE_HEIGHT).abs() < 1e-4);
        assert!(((81920.0f64 / 2048.0 * 6f64.sqrt() / 24.0) as f32 - STRIKE_STEP).abs() < 1e-5);
    }

    /// The SrvDo021 roll adds SUCCESSFULHIT | KNOCKBACK exactly when `roll % 100 < Param2`; the row's
    /// own flags stay; about Param2 percent of the rolls win.
    #[test]
    fn telekinesis_roll_adds_knockback_below_param2() {
        use crate::map_units::D2Seed;
        let t = TkHit { knockback_pct: 35, flags: units::HitFlags { result: 5, hit: 2, hit_class: 109 } };
        let mut seed = D2Seed::for_unit(TK_SEED_KEY, 0);
        let mut won = 0;
        for _ in 0..10_000 {
            let mut probe = seed;
            let expect = (probe.roll() as u32) % 100;
            let (f, roll) = tk_roll(&t, &mut seed);
            assert_eq!(roll, expect);
            assert_eq!((f.hit, f.hit_class), (2, 109));
            if roll < 35 {
                assert_eq!(f.result, 5 | 9);
                won += 1;
            } else {
                assert_eq!(f.result, 5);
            }
        }
        assert!((3300..3700).contains(&won), "{won}");
        // Param2 0: never; 100: always.
        let (f, _) = tk_roll(&TkHit { knockback_pct: 0, ..t }, &mut seed);
        assert_eq!(f.result & units::KNOCKBACK, 0);
        let (f, _) = tk_roll(&TkHit { knockback_pct: 100, ..t }, &mut seed);
        assert_ne!(f.result & units::KNOCKBACK, 0);
    }

    /// Hold pre-check: the first rolls of the HOST POLICY seed, in viewer order (one roll
    /// per Telekinesis unit hit from the start of the run), so a hold script knows which cast wins the knockback.
    #[test]
    fn telekinesis_host_seed_first_rolls() {
        use crate::map_units::D2Seed;
        let t = TkHit { knockback_pct: 35, flags: units::HitFlags { result: 5, hit: 2, hit_class: 109 } };
        let mut seed = D2Seed::for_unit(TK_SEED_KEY, 0);
        let rolls: Vec<(u32, bool)> = (0..8).map(|_| tk_roll(&t, &mut seed)).map(|(f, r)| (r, f.result & units::KNOCKBACK != 0)).collect();
        println!("906 sorclight Telekinesis host seed first rolls (roll, knockback): {rolls:?}");
        let mut again = D2Seed::for_unit(TK_SEED_KEY, 0);
        assert_eq!(rolls[0].0, tk_roll(&t, &mut again).1, "the host seed is deterministic");
    }

    /// static damage time: SOURCE srvdofunc 20 runs at the skill's do frame, so the ticker deals nothing before
    /// the release game frame and every hit of the cast at it (one aura pass), each hit and overlay `lag_s` after
    /// that frame (= the release time). Global registry: own kind and cows far from every other test's units.
    #[test]
    fn static_field_hits_at_the_release_frame() {
        use crate::map_units::*;
        assert_eq!(release_frame(0.0), (1, 0.0));
        let (f, lag) = release_frame(0.3333);
        assert_eq!(f, 8);
        assert!((lag - (0.3333 - 0.32)).abs() < 1e-5);
        let base = 40_000.0f32; // world units: sub-tile 20000
        let w = |c: f32| base + c * 2.0 + 1.0;
        // The catalogue overrides the fallback with ln12 (5 + rank - 1). Test both sides
        // of the boundary independently of the ticker's radius calculation.
        let rank = if crate::classfx::static_field::on() {
            crate::map_monsters::skill_level().0
        } else {
            cast::SKILL_LEVEL
        };
        let edge = (5 + rank - 1) as f32;
        struct Cows(Vec<u64>);
        impl Drop for Cows {
            fn drop(&mut self) {
                with_units(|r| {
                    for &id in &self.0 {
                        r.remove(id);
                    }
                });
            }
        }
        let cows = Cows(with_units(|r| {
            let kind = r.add_kind(UnitKind { monstats: "static_cow".into(), hp_range: [1000, 1000], ..UnitKind::hell_bovine() });
            [(2.0, 0.0), (0.0, -edge), (3.0, 4.0), (edge + 1.0, 0.0)].iter().map(|&(x, z)| r.spawn(kind, [w(x), 0.0, w(z)], 0.0)).collect()
        }));
        let ids = &cows.0;
        let tables = with_units(|r| r.damage_tables().is_some());
        let t = TargetTables { static_radius: 5, tk_range: 25, impact: "impact.particles".into(), hell_floor: Some(50), tk: TkHit::default() };
        let (release_frame, lag_s) = release_frame(0.3333);
        let mut tick = StaticTicker { t, fg: units::FlightGrid::new(None, [20_000, 20_000], edge as i64 + 2), release_frame, lag_s };
        let plan = impact_plan(42, "Static Field", "impact.particles");
        let release = cast::Release { time: 0.3333, bone: "x".into(), offset: [0.0; 3] };
        let origin = [w(0.0), 0.0, w(0.0)];
        let cast = CastInput { origin, target: origin, facing: [0.0, 0.0, 1.0], release, release_rel: None, clip: "hth_cast".into(), clip_s: 1.0, caster: None, grid: None };
        for frame in 0..release_frame {
            let ctx = TickCtx { plan: &plan, cast: &cast, t_s: frame as f32 / 25.0, caster_pos: origin, caster_active: true, held: false, held_s: 0.0, input_present: false };
            let out = tick.frame(frame, &ctx);
            assert!(out.units.is_empty() && !out.done, "frame {frame}");
            assert!(ids.iter().all(|id| unit(*id).unwrap().hp == 1000), "no damage before the release frame");
        }
        let ctx = TickCtx { plan: &plan, cast: &cast, t_s: release_frame as f32 / 25.0, caster_pos: origin, caster_active: true, held: false, held_s: 0.0, input_present: false };
        let out = tick.frame(release_frame, &ctx);
        assert!(out.done);
        assert_eq!(out.units.len(), 3, "the three cows inside, one overlay each");
        assert!(out.units.iter().all(|u| (u.delay_s - lag_s).abs() < 1e-6 && u.program == "impact.particles"));
        // No viewer clock in tests: the scheduled hits apply at once (units `now`).
        let hp: Vec<i32> = ids.iter().map(|id| unit(*id).unwrap().hp).collect();
        let hit = if tables { 750 } else { 999 };
        assert_eq!(hp, vec![hit, hit, hit, 1000], "tables {tables}");
    }

    #[test]
    fn caster_only_plans_from_the_tables() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        for (k, overlay) in [(&STATIC_FIELD, "light_cast_1"), (&TELEKINESIS, "light_cast_2"), (&THUNDER_STORM, "light_cast_2"), (&TELEPORT, "teleport")] {
            let p = k.plan(&read).unwrap_or_else(|e| panic!("{}: {e}", k.id));
            assert!(p.program.is_empty());
            assert_eq!(p.subs.len(), match k.id { 42 => 1, 57 => 4, _ => 0 }, "{}", k.id);
            let c = p.caster.as_ref().unwrap();
            assert_eq!(c.overlay, overlay);
            assert!(super::super::lookup_skill(k.id).is_some());
            assert_eq!(cast::unique_programs(std::slice::from_ref(&p)).len(), match k.id { 42 => 1, 57 => 4, _ => 0 }, "{}", k.id);
            eprintln!("{} {}: caster {} -> {} offset {:?}", k.id, p.skill_name, c.overlay, c.program, c.offset);
        }
        let t = TARGETS.get().unwrap();
        assert_eq!((t.static_radius, t.tk_range), (5, 25));
        // The installed row 43 numbers SrvDo021 uses.
        assert_eq!(t.tk, TkHit { knockback_pct: 35, flags: units::HitFlags { result: 5, hit: 2, hit_class: 109 } });
        assert!(t.impact.to_ascii_lowercase().ends_with("shockhitsm_overlay.particles"), "{}", t.impact);
        let st = STORM.get().unwrap();
        assert_eq!((st.radius, st.duration, st.period, st.strike.missile.as_str()), (17, 3600, 110, "thunderstorm1"));
        // Static Field targets and the Thunder Storm struck unit play the lightning hit overlay, which runs
        // with the native19 update context (hook `units::hit_context`) and packs under its own host.
        assert!(units::is_hit_program(&t.impact) && units::is_hit_program(&st.impact), "{} / {}", t.impact, st.impact);
        let static_plan = STATIC_FIELD.plan(&read).unwrap();
        let hit_sub = &static_plan.subs[0].plan;
        assert_eq!(hit_sub.entity, units::TARGET_OVERLAY);
        let host = STATIC_FIELD.pack_host(hit_sub).unwrap();
        assert!(format!("{host:?}").contains("hit update context on"), "{host:?}");
        eprintln!("57 strike: entity {} program {}", st.strike.entity, st.strike.program);
        let o = st.state.overlay.as_ref().unwrap();
        let c = st.state.state_cast.as_ref().unwrap();
        assert_eq!((o.overlay.as_str(), c.overlay.as_str(), st.state.frames), ("thunderstormback", "thunderstormcast", 3600));
        assert!(o.program.to_ascii_lowercase().ends_with("thundercastoverlayoper.particles"), "{}", o.program);
        assert!(c.program.to_ascii_lowercase().ends_with("thundercastoverlay.particles"), "{}", c.program);
        let storm = THUNDER_STORM.plan(&read).unwrap();
        let states: Vec<&MissilePlan> = storm.subs.iter().map(|u| &u.plan).filter(|q| st.is_state_plan(q)).collect();
        assert_eq!(states.len(), 2);
        assert!(THUNDER_STORM.pack_host(states[0]).is_some());
        // The strike packs under its own fall (StrikeFall), not the default EffectFlight.
        let strike = storm.subs.iter().map(|u| &u.plan).find(|q| st.is_strike_plan(q)).expect("strike sub");
        let host = THUNDER_STORM.pack_host(strike).expect("strike pack host");
        assert!(format!("{host:?}").contains("strike fall"), "{host:?}");
        assert_eq!(THUNDER_STORM.replaces_running(), Some(STORM_RECAST));
        assert_eq!(STATIC_FIELD.replaces_running(), None);
        eprintln!("57 state: {} -> {} / {} -> {}", o.overlay, o.program, c.overlay, c.program);
    }

    /// Compare record counts for the default cast flight (EffectFlight, the row's Vel along +Z)
    /// and the strike's own fall ([`StrikeFall`]). The PROBE lines report both totals
    /// and the counts per layer.
    struct StrikeProbe(MissilePlan);
    impl d2r_assets::prepared::Preparer for StrikeProbe {
        fn kind(&self) -> String {
            "strike-probe".into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn label(&self) -> String {
            "strike probe".into()
        }
        fn params(&self) -> Vec<u8> {
            format!("{}{}", self.0.program, crate::prepared::packaging::pack_rev_tag()).into_bytes() // Native vector field / soft ribbon pair (empty when both are off)
        }
        fn prepare(&self, input: &d2r_assets::prepared::Inputs, out: &mut d2r_assets::prepared::Outputs) -> d2r_assets::Result<()> {
            use crate::prepared::packaging::{pack_with, EffectFlight, SimulationHost, PackOptions, Session, EffectSpec};
            let p = &self.0;
            let s = Session::new(input, "strike_probe")?;
            let opt = PackOptions { soft_all_records: true, painted_meshes: true, axial_quads: true, default_mesh_adapter: true, ..Default::default() };
            let sim = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, missile_frames: Some((p.range_frames, crate::map_particles::diablo::CLASSIC_HZ)), ..Default::default() };
            let flight = SimulationHost(Arc::new(EffectFlight { sim: sim.clone(), velocity: [0.0, 0.0, p.speed_world_per_s], q: [0.0, 0.0, 0.0, 1.0], range_s: Some(p.range_s()) }));
            let mut report = Vec::new();
            for (key, host) in [("flight", flight), ("fall", strike_pack_host(p))] {
                let spec = EffectSpec { key: format!("1152strike{key}"), source: p.program.clone(), frames: 600, sim: sim.clone(), soft_ps: true, atlas_screen_aligned: false, lit: false, withhold_capsule_quads: true };
                let opt = PackOptions { host: Some(host), ..opt.clone() };
                report.push(match pack_with(&s, &spec, &opt, out) {
                    Ok(n) => format!("{key}: {n} records"),
                    Err(e) => format!("{key}: refused ({})", e.0),
                });
            }
            out.put("probe.txt", report.join("
").into_bytes())
        }
    }
    #[test]
    fn strike_packs_its_fall() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        THUNDER_STORM.plan(&read).unwrap();
        let strike = STORM.get().unwrap().strike.clone();
        let dir = std::env::temp_dir().join(format!("strike-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let e = cache.ensure(&StrikeProbe(strike.clone()), &d2r_assets::prepared::InstalledGame).unwrap();
        let txt = String::from_utf8(e.read("probe.txt").unwrap().to_vec()).unwrap();
        for key in ["flight", "fall"] {
            if let Ok(b) = e.read(&format!("bundles/fx-1152strike{key}/effect.json")) {
                let j: serde_json::Value = serde_json::from_slice(&b).unwrap();
                let mut per = std::collections::BTreeMap::<String, usize>::new();
                for r in j["records"].as_array().into_iter().flatten() {
                    *per.entry(format!("{}", r.get("layer").cloned().unwrap_or_default())).or_default() += 1;
                }
                eprintln!("PROBE {key} records per layer {per:?} notes {}", j["notes"]);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        for l in txt.lines() {
            eprintln!("PROBE {l}");
        }
        eprintln!("PROBE strike plan: missile {} program {} speed {} world/s Range {} frames ({} s)", strike.missile, strike.program, strike.speed_world_per_s, strike.range_frames, strike.range_s());
        // The fall packs the bolt (ribbon layer 3) and its glow layers: native capture peaks 79 / 22 / 22;
        // the default flight packs 5 records.
        let n: Vec<usize> = txt.lines().map(|l| l.rsplit_once(": ").and_then(|(_, r)| r.strip_suffix(" records")).and_then(|v| v.parse().ok()).expect(l)).collect();
        assert!(n[0] < 10 && n[1] >= 100, "{n:?}");
    }

    /// strike lab tool (no game data): decodes the PNG frame dumps listed in D2R_STRIKE_PNGS (one path per
    /// line) into one raw RGB24 stream D2R_STRIKE_RAW (the bundled ffmpeg has no PNG decoder; ffmpeg encodes the
    /// stream with `-f rawvideo -pix_fmt rgb24`).
    #[test]
    #[ignore = "lab tool: D2R_STRIKE_PNGS / D2R_STRIKE_RAW"]
    fn strike_pngs_to_raw() {
        use std::io::Write;
        let list = std::fs::read_to_string(std::env::var("D2R_STRIKE_PNGS").expect("D2R_STRIKE_PNGS")).unwrap();
        let mut out = std::io::BufWriter::new(std::fs::File::create(std::env::var("D2R_STRIKE_RAW").expect("D2R_STRIKE_RAW")).unwrap());
        let mut size = None;
        for path in list.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let mut dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
            dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
            let mut r = dec.read_info().unwrap();
            let mut buf = vec![0; r.output_buffer_size().unwrap()];
            let info = r.next_frame(&mut buf).unwrap();
            let px = &buf[..info.buffer_size()];
            assert_eq!(*size.get_or_insert((info.width, info.height)), (info.width, info.height), "{path}");
            match info.color_type {
                png::ColorType::Rgb => out.write_all(px).unwrap(),
                png::ColorType::Rgba => out.write_all(&px.chunks_exact(4).flat_map(|c| [c[0], c[1], c[2]]).collect::<Vec<u8>>()).unwrap(),
                c => panic!("{path}: colour type {c:?}"),
            }
        }
        eprintln!("RAW {:?} frames {}", size, list.lines().filter(|l| !l.trim().is_empty()).count());
    }
}
