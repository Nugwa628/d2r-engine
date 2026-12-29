//! The Amazon client do functions that the table chain
//! withholds (`plan` covers srvdofunc 0 / 22 only).
//!
//! SOURCE (redivivus `D2Client/Skills/SkillsAma.cpp`, `Skills.cpp`, `SkillsMon.cpp`, `Unit/Missile.cpp`: legacy code
//! reconstruction of the 1.14d client; D2R parity HYPOTHESIS), with the INSTALLED D2R tables (skills.txt,
//! missiles.txt, missiles.json):
//! - Multiple Shot (12), `cltdofunc` 17 `Skills_CltDoFunc_Ama_MultiShotArrows`: `calc1` arrows (installed
//!   `min(ln12,24)`, ln12 = par1 + (lvl - 1) * par2). Direction = target subtile - caster subtile, scaled up
//!   (`SKILL_ScaleUpVelocityVector`: x4 when |v|^2 < 4, then x2 when |v|^2 < 16), its perpendicular
//!   (`SKILL_ComputePerpendicularUnitVector`: (vy, -vx) halved toward zero while |p|^2 > 3); the first arrow aims at
//!   target - p * count / 2, each next one p further. Missile `cltmissilea` (a bow), `cltmissileb` for any other
//!   weapon class. Installed `multipleshotarrow` -> `arrow.json` / `multipleshotbolt` -> `x_bow_bolt.json`: model
//!   missiles (modelmissile).
//! - Charged Strike (24), `cltdofunc` 19 `Skills_CltDoFunc_Ama_LinearMissileSpray`: only with a confirmed target; `calc1`
//!   bolts (installed `par1+lvl/par2`), each created AT the target and aimed at 2 * target - caster, path
//!   `SKILLSMON_SetMissilePathLinear` (path type 10, total frames clamped to 77, seed low = the path target x + bolt
//!   index, high 666): the approved Charged Bolt mode-10 path (`chargedbolt::ChargedLane`). Installed
//!   `chargedstrikebolt` -> `charged_bolt.json` (the Charged Bolt program).
//! - Poison Javelin (15) / Plague Javelin (25): no client do; the `cltmissile` (installed `poisonjav` /
//!   `plaguejavelin` -> `javelin.json`, a model missile) has missile client do 3 `MISSILE_CltDoFn03_TrailOnStep`:
//!   on every step into a new subtile a `CltSubMissile1` (installed `poisonjavcloud` / `plaguejavcloud` ->
//!   `poison_sparks.json`) at the javelin's subtile; the cloud's client do 4 `MISSILE_CltDoFn04_PoisonCloud` scatters
//!   its `CltSubMissile1` (`poisonpuff` -> `poison_smoke_puff.json`) on frame 0 and on later frames with a seeded
//!   1 / CltParam1 chance.
//!
//! HOST POLICY / UNRESOLVED (also in each cast's policies):
//! - Coordinates: viewer world / 2 = subtile (x -> x, z -> y), as the Charged Bolt port; game map origin UNRESOLVED.
//! - Multiple Shot: the arrows start at the caster root (the modelmissile rule); `nActivateFrame` (calc2, 1 frame)
//!   is not applied (UNRESOLVED); the weapon class comes from the confirmed hand weapons (none: `cltmissilea`).
//! - Charged Strike: the confirmed target is the cast target point; without a distinct target cell nothing is drawn
//!   (the source returns without a target). No unit hits (server authority).
//! - Javelins: the cloud's later random puffs (seeded 1 / CltParam1 roll) are NOT ported (no missile seed source);
//!   the Plague Javelin hit (pCltHitFunc 2, HitSound) is NOT ported. The 8-direction path flag of a step is taken as
//!   "the javelin entered a new subtile on this 25 Hz frame" (HYPOTHESIS).
//! - Skill level: the connected client's noted level of the skill (`war_cry_presentation::local_level`), else 1.
//!
//! - Guided Arrow (22), `cltdofunc` 18: one `guidedarrow` toward the target; its homing (missile client do 7) is NOT
//!   ported (straight flight, UNRESOLVED).
//!
//! Off switch: `D2R_AMAZON=0` (every entry).
use super::{int, json_of, tsv_rows, Read};
use crate::map_particles::cast::{self, Creation, MissilePlan, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
use crate::map_particles::castapi::chargedbolt::{cell_centre_world, charged_bolt_velocity, world_cell, ChargedLane, ChargedPlan, LIFETIME_CAP};
use crate::map_particles::castapi::{unit_sub, CastInput, CastSkill, EffectUnit};
use d2r_game::missile_collision::MissileRow;
use d2r_game::skills::Tsv;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub(crate) const ATTACK: u32 = 0;
pub(crate) const INNER_SIGHT: u32 = 8;
pub(crate) const MULTIPLE_SHOT: u32 = 12;
pub(crate) const POWER_STRIKE: u32 = 14;
pub(crate) const POISON_JAVELIN: u32 = 15;
pub(crate) const SLOW_MISSILES: u32 = 17;
pub(crate) const GUIDED_ARROW: u32 = 22;
pub(crate) const CHARGED_STRIKE: u32 = 24;
pub(crate) const PLAGUE_JAVELIN: u32 = 25;
pub(crate) const STRAFE: u32 = 26;
pub(crate) const DECOY: u32 = 28;
pub(crate) const VALKYRIE: u32 = 32;
pub(crate) const LIGHTNING_STRIKE: u32 = 34;
const OFF_ENV: &str = "D2R_AMAZON";
const WEAPONS_TXT: &str = "data/global/excel/weapons.txt";
/// Classic missile clock (frames per second).
const HZ: f32 = 25.0;

pub(super) static BASIC_BOW_ATTACK_SKILL: BasicBowAttack = BasicBowAttack;
pub(super) static MULTIPLE_SHOT_SKILL: MultipleShot = MultipleShot;
pub(super) static POWER_STRIKE_SKILL: PowerStrike = PowerStrike;
pub(super) static CHARGED_STRIKE_SKILL: ChargedStrike = ChargedStrike;
pub(super) static POISON_JAVELIN_SKILL: Javelin = Javelin(POISON_JAVELIN);
pub(super) static PLAGUE_JAVELIN_SKILL: Javelin = Javelin(PLAGUE_JAVELIN);
pub(super) static GUIDED_ARROW_SKILL: GuidedArrow = GuidedArrow;
pub(super) static STRAFE_SKILL: Strafe = Strafe;
pub(super) static LIGHTNING_STRIKE_SKILL: LightningStrike = LightningStrike;

const SOURCES: &[&str] = &[
    "wiki/Skills/Amazon (Multiple Shot, Charged Strike, Poison Javelin, Plague Javelin)",
    "redivivus SkillsAma.cpp Skills_CltDoFunc_Ama_MultiShotArrows / LinearMissileSpray (legacy code reconstruction)",
    "redivivus Skills.cpp SKILL_ScaleUpVelocityVector / SKILL_ComputePerpendicularUnitVector, SkillsMon.cpp SKILLSMON_SetMissilePathLinear",
    "redivivus Missile.cpp MISSILE_CltDoFn03_TrailOnStep / MISSILE_CltDoFn04_PoisonCloud / MISSILE_SpawnRandomScatter",
    "installed skills.txt, missiles.txt, missiles.json, weapons.txt",
];

pub(crate) fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

/// The registry entry of an Amazon skill of this module.
pub(super) fn skill(skill: u32) -> Option<&'static dyn CastSkill> {
    if !on() {
        return None;
    }
    match skill {
        ATTACK => Some(&BASIC_BOW_ATTACK_SKILL),
        MULTIPLE_SHOT => Some(&MULTIPLE_SHOT_SKILL),
        POWER_STRIKE => Some(&POWER_STRIKE_SKILL),
        CHARGED_STRIKE => Some(&CHARGED_STRIKE_SKILL),
        POISON_JAVELIN => Some(&POISON_JAVELIN_SKILL),
        PLAGUE_JAVELIN => Some(&PLAGUE_JAVELIN_SKILL),
        GUIDED_ARROW => Some(&GUIDED_ARROW_SKILL),
        STRAFE => Some(&STRAFE_SKILL),
        LIGHTNING_STRIKE => Some(&LIGHTNING_STRIKE_SKILL),
        _ => None,
    }
}

/// - Power Strike (14) / Charged Strike (24) / Lightning Strike (34): melee clips name no release point; A1 action frame (`AMA1<STANCE>`).
/// - Inner Sight (8) / Slow Missiles (17): Amazon SC clips (`bow_cast`, `1ht_cast`, `2ht_cast`, `xbw_cast`,
///   `hth_cast`) name no HD release point (`timing::for_state` only covers `hth_cast`); SC action (`AMASC<STANCE>`).
/// - Strafe (26): `bow_sequence` / `xbw_sequence` clips fall back to `AMA1<STANCE>` when no HD release point exists.
pub(super) fn release(skill: u32, clip: &str, clip_s: f32) -> Option<(cast::Release, String)> {
    if !on() {
        return None;
    }
    match skill {
        ATTACK if shooting_clip(clip) => super::timing::mode_action("ama", "A1", "_attack1", clip, clip_s),
        POWER_STRIKE | CHARGED_STRIKE | LIGHTNING_STRIKE => super::timing::mode_action("ama", "A1", "_attack1", clip, clip_s),
        INNER_SIGHT | SLOW_MISSILES | DECOY | VALKYRIE => super::timing::sc_action("ama", clip, clip_s),
        STRAFE => super::timing::mode_action("ama", "A1", "_sequence", clip, clip_s)
            .or_else(|| super::timing::mode_action("ama", "A1", "_attack1", clip, clip_s)),
        _ => None,
    }
}

/// Regular Attack (skill 0) with an equipped bow (`bow_*`) or crossbow (`xbw_*`): launches the installed
/// `arrow` (`arrow.json`) or `bolt` (`x_bow_bolt.json`) model missile at the attack clip's release frame.
/// Melee attacks (non-`bow_`/`xbw_` clips) spawn nothing. Works for every class and both local/remote players.
pub(crate) struct BasicBowAttack;

struct BasicBowSource {
    rows: BTreeMap<String, (i32, i32, Option<MissileRow>)>,
}

static BASIC_BOW: Mutex<Option<Arc<BasicBowSource>>> = Mutex::new(None);

impl CastSkill for BasicBowAttack {
    fn id(&self) -> u32 {
        ATTACK
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_AMAZON=0"))
    }
    fn units_later(&self) -> bool {
        true
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let missile_bytes = read(MISSILES_TXT)?;
        let table = Tsv::parse(&missile_bytes);
        let mut rows = BTreeMap::new();
        for m in ["arrow", "bolt"] {
            let (vel, range) = model_row(read, m)?;
            rows.insert(m.to_string(), (vel, range, MissileRow::find(&table, m)));
        }
        *BASIC_BOW.lock().map_err(|_| "BasicBowAttack lock poisoned")? = Some(Arc::new(BasicBowSource { rows }));
        Ok(empty_plan(ATTACK, "Attack", "arrow"))
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        let missile = if cast.clip.starts_with("bow_") {
            "arrow"
        } else if cast.clip.starts_with("xbw_") {
            "bolt"
        } else {
            return Some(Ok(Vec::new()));
        };
        Some((|| {
            let src = BASIC_BOW.lock().ok().and_then(|s| s.clone()).ok_or("BasicBowAttack source unavailable")?;
            let (vel, range, row) = src.rows.get(missile).ok_or("BasicBowAttack missile not planned")?;
            let speed = crate::map_monster_missile::speed_world_per_s(*vel);
            let dir = floor_dir(cast.origin, cast.target).unwrap_or(cast.facing);
            let life_s = wall_life(cast, row.as_ref(), dir, *range as f32 / HZ);
            let delay = cast.release.time.max(0.0);
            let launched = super::double_throw::push_arrow_launch(row.as_ref(), "Attack", ATTACK, missile, cast.origin, dir, speed, life_s, delay);
            println!(
                "906 amazon: Attack (0) {missile} ({}) from {:?} dir {:?}, {speed:.1} world/s, life {life_s:.3} s, release {delay:.3} s; launched={launched}",
                cast.clip, cast.origin, dir
            );
            Ok(Vec::new())
        })())
    }
}

/// Only bow and crossbow clips launch something in a normal attack. Melee clips name no release point.
pub(crate) fn shooting_clip(clip: &str) -> bool {
    clip.starts_with("bow_") || clip.starts_with("xbw_")
}

/// Guided Arrow (22), `cltdofunc` 18 `Skills_CltDoFunc_Ama_GuidedArrow` + missile client do 7
/// (`MISSMODE_CltDo07_GuidedArrow_BoneSpirit`, redivivus `SkillsAma.cpp` / `MissMode.cpp`, legacy code
/// reconstruction): ONE `guidedarrow` (`safe_arrow`) that steers every `CltParam1` (5) ticks via `MissileTracer` /
/// `aim_to_cell_q12` toward a locked live hostile (either near `cast.target` at cast, or dynamically acquired within
/// `Param2` = 15 subtiles = 30 HD during flight for ground casts), ending on contact with its installed
/// `ExplosionMissile` / `HitSound` if present.
pub(crate) struct GuidedArrow;

struct GuidedArrowSource {
    flight: MissilePlan,
    impact: Option<MissilePlan>,
    row: MissileRow,
    reaim_ticks: i32,
    acquire_radius_hd: f32,
}

static GUIDED_ARROW_SRC: Mutex<Option<Arc<GuidedArrowSource>>> = Mutex::new(None);

#[derive(Clone, Copy)]
struct GuidedSample {
    delta: [f32; 3],
    heading: [f32; 3],
}

struct GuidedFlight {
    tracer: d2r_game::missile_collision::MissileTracer,
    samples: Vec<GuidedSample>,
    target: Option<crate::map_units::UnitId>,
    ext_target: Option<u64>,
    ended: Option<f32>,
}

struct GuidedArrowMotion {
    source: Arc<GuidedArrowSource>,
    grid: Option<Arc<d2r_game::walkability::CollisionGrid>>,
    launch: [f32; 3],
    outcome: Option<crate::map_particles::outcomes::FlightHandle>,
    motion: Mutex<GuidedFlight>,
}

impl Drop for GuidedArrowMotion {
    fn drop(&mut self) {
        if let Some(handle) = self.outcome.take() {
            crate::map_particles::outcomes::unregister_flight(handle);
        }
    }
}

fn ext_hostile_size(u: &crate::map_external_units::ExternalUnit) -> Option<u32> {
    if !u.mode.live()
        || u.life <= 0.0
        || u.color_shift == Some(crate::map_particles::defenders::REVIVED)
        || is_friendly_or_trap(&u.monstats)
    {
        return None;
    }
    if crate::map_particles::defenders::sizes_loaded() {
        crate::map_particles::defenders::attackable_size(&u.monstats).map(u32::from)
    } else {
        Some(2)
    }
}

fn sample_guided(samples: &[GuidedSample], time: f32) -> ([f32; 3], [f32; 3]) {
    let last = samples.len().saturating_sub(1);
    let tick = (time * HZ).clamp(0.0, last as f32);
    let i = tick.floor() as usize;
    let sample = samples[i];
    let next = samples[(i + 1).min(last)];
    let delta = std::array::from_fn(|j| sample.delta[j] + (next.delta[j] - sample.delta[j]) * tick.fract());
    (delta, sample.heading)
}

fn emit_guided_impact(
    source: &GuidedArrowSource,
    floor: [f32; 3],
    dir: [f32; 3],
    target: Option<crate::map_units::UnitId>,
    wall: bool,
) {
    if let Some(impact) = &source.impact {
        let clock = cast::clock(0.0);
        let unit = EffectUnit {
            missile: None,
            program: impact.program.clone(),
            anchor: floor,
            delay_s: 0.0,
            life_s: impact.range_s(),
            offset: impact.offset,
            track: None,
            missile_frames: Some((impact.range_frames, HZ)),
            motion: Arc::new(crate::map_particles::castapi::Fixed { dir }),
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label: "Guided Arrow impact".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        };
        super::ring_presentation::enqueue(super::ring_presentation::Presentation {
            skill: GUIDED_ARROW,
            name: "Guided Arrow",
            missile: Some("teethexplode"),
            event: "guided arrow impact",
            clock: (clock * f64::from(HZ)) as u64,
            target,
            units: vec![unit],
        });
    }
    if !source.row.hit_sound.is_empty() {
        crate::map_particles::castapi::push_hit(crate::map_particles::castapi::HitEvent {
            skill: "Guided Arrow".into(),
            missile: source.flight.missile.clone(),
            after_cast_s: 0.0,
            world: floor,
            hit_sound: Some(source.row.hit_sound.clone()),
            wall,
        });
    }
}

/// Advances `tracer` one 25 Hz tick: on the local collision grid when present (`grid.width > 0 && grid.height > 0`),
/// or open-space (`step_q16` + `entered_cells`) in connected `d2r-client` where `cast.grid` is `None` (passing a
/// 0x0 `CollisionGrid` to `MissileTracer::tick` hits `BlockCause::OutsideGrid` on tick 1 and freezes at origin).
pub(super) fn tick_guided(
    tracer: &mut d2r_game::missile_collision::MissileTracer,
    grid: Option<&d2r_game::walkability::CollisionGrid>,
    mut probe: Option<d2r_game::missile_collision::UnitProbe<'_>>,
) -> d2r_game::missile_collision::TickOutcome {
    use d2r_game::missile_collision::{Contact, End, TickOutcome, UnitQuery, entered_cells, step_q16};
    if let Some(g) = grid.filter(|g| g.width > 0 && g.height > 0) {
        return tracer.tick(g, probe);
    }
    if tracer.done {
        return TickOutcome::Moving(tracer.pos);
    }
    tracer.tick += 1;
    if tracer.accel != 0 {
        tracer.accel_counter += 1;
        if tracer.accel_counter >= 5 {
            tracer.stored_vel = (tracer.stored_vel + tracer.accel).clamp(0, tracer.max_vel);
            tracer.accel_counter = 0;
        }
    }
    let v = step_q16(tracer.dir_q12, tracer.stored_vel);
    let entered = entered_cells(tracer.pos, v);
    tracer.pos = [tracer.pos[0] + v[0], tracer.pos[1] + v[1]];
    tracer.frame -= 1;
    let end = if tracer.frame <= 0 {
        Some(End::RangeEnd { barrier_same_tick: None })
    } else if tracer.frame <= tracer.activate_frame {
        probe.as_mut().and_then(|p| {
            entered.iter().find_map(|&cell| {
                p(UnitQuery {
                    tick: tracer.tick,
                    cell,
                    size: tracer.size,
                    mode_mask: tracer.test_mask,
                })
                .map(End::Unit)
            })
        })
    } else {
        None
    };
    match end {
        Some(end) => {
            tracer.done = !matches!(end, End::Unit(_));
            TickOutcome::Ended(Contact {
                tick: tracer.tick,
                pos_q16: tracer.pos,
                end,
            })
        }
        None => TickOutcome::Moving(tracer.pos),
    }
}

fn guided_heading([x, z]: [i64; 2]) -> [f32; 3] {
    [x as f32 / 4096.0, 0.0, z as f32 / 4096.0]
}

fn guided_footprint_delta(a: [i64; 2], b: [i64; 2], missile: u8, target: u32) -> [i64; 2] {
    let clearance = i64::from(missile / 2) + i64::from(target / 2);
    std::array::from_fn(|i| ((a[i] - b[i]).abs() - clearance).max(0))
}

impl crate::map_particles::castapi::EffectMotion for GuidedArrowMotion {
    fn path(&self, time: f32) -> ([f32; 3], [f32; 3]) {
        let motion = self.motion.lock().unwrap_or_else(|p| p.into_inner());
        sample_guided(&motion.samples, time)
    }

    fn speed_at(&self, _time: f32) -> f32 {
        self.source.flight.speed_world_per_s
    }

    fn end_s(&self) -> Option<f32> {
        self.motion.lock().ok()?.ended
    }

    fn update_outcome_born(&self, born_s: f64) {
        if let Some(handle) = self.outcome {
            crate::map_particles::outcomes::update_born(handle, born_s);
        }
    }

    fn advance_to(&self, age: f32) {
        use d2r_game::missile_collision::{End, TickOutcome, UnitHit, UnitQuery, aim_to_cell_q12, cell_of, q16_to_world, world_to_q16};
        let due = (age * HZ + 1e-6).floor().max(0.0) as u32;
        let Ok(mut flight) = self.motion.lock() else {
            return;
        };
        if flight.ended.is_some() || (self.outcome.is_none() && flight.tracer.tick >= due) {
            return;
        }
        let reaim_ticks = self.source.reaim_ticks.max(1);
        let radius = self.source.acquire_radius_hd;
        let mut outcome_end: Option<f32> = None;
        if flight.tracer.tick < due {
            crate::map_units::with_units(|registry| {
                while flight.tracer.tick < due {
                    let cur_world = q16_to_world(flight.tracer.pos);
                    let mut target_info = flight.target.and_then(|id| {
                        let u = registry.unit(id)?;
                        u.targetable().then(|| (id as u32, cell_of(world_to_q16(u.pos[0], u.pos[2])), u.size[0]))
                    });
                    if target_info.is_none() {
                        target_info = flight.ext_target.and_then(|key| {
                            crate::map_external_units::with_external_units(|store| {
                                let u = store.get(key)?;
                                let size = ext_hostile_size(u)?;
                                Some(((key & 0xFFFF_FFFF) as u32, cell_of(world_to_q16(u.pos[0], u.pos[2])), size))
                            })
                        });
                    }
                    // Ground-cast / lost-target acquisition on re-aim ticks within Param2 (15 subtiles = 30 HD).
                    if target_info.is_none() && flight.tracer.frame > 0 && flight.tracer.frame % reaim_ticks == 0 {
                        if let Some((id, pos, size)) = registry
                            .units()
                            .iter()
                            .filter(|u| u.targetable() && !crate::corpse::in_town(registry, u.pos))
                            .filter_map(|u| {
                                let d = (u.pos[0] - cur_world[0]).hypot(u.pos[2] - cur_world[1]);
                                (d <= radius).then_some((d, u.id, u.pos, u.size[0]))
                            })
                            .min_by(|a, b| a.0.total_cmp(&b.0))
                            .map(|(_, id, pos, size)| (id, pos, size))
                        {
                            flight.target = Some(id);
                            target_info = Some((id as u32, cell_of(world_to_q16(pos[0], pos[2])), size));
                        } else if let Some((key, pos, size)) = crate::map_external_units::with_external_units(|store| {
                            store
                                .iter()
                                .filter_map(|(key, u)| {
                                    let size = ext_hostile_size(u)?;
                                    let d = (u.pos[0] - cur_world[0]).hypot(u.pos[2] - cur_world[1]);
                                    (d <= radius).then_some((d, key, u.pos, size))
                                })
                                .min_by(|a, b| a.0.total_cmp(&b.0))
                                .map(|(_, key, pos, size)| (key, pos, size))
                        }) {
                            flight.ext_target = Some(key);
                            target_info = Some(((key & 0xFFFF_FFFF) as u32, cell_of(world_to_q16(pos[0], pos[2])), size));
                        }
                    }
                    let tracer = &mut flight.tracer;
                    if let Some((_, cell, size)) = target_info {
                        let [x, z] = guided_footprint_delta(cell_of(tracer.pos), cell, tracer.size, size);
                        let distance = (x.max(z) + x.min(z) / 2) as i32;
                        if tracer.frame > 0 && tracer.frame % reaim_ticks == 0 && (1..=24).contains(&distance) {
                            let next_dir = aim_to_cell_q12(tracer.pos, cell);
                            if next_dir != [0; 2] {
                                tracer.dir_q12 = next_dir;
                            }
                        }
                    }
                    let end = if self.outcome.is_some() {
                        tick_guided(tracer, self.grid.as_deref(), None)
                    } else {
                        let mut contact = |query: UnitQuery| {
                            let (id, cell, size) = target_info?;
                            (guided_footprint_delta(query.cell, cell, query.size, size) == [0; 2])
                                .then_some(UnitHit { cell: query.cell, unit: id })
                        };
                        tick_guided(tracer, self.grid.as_deref(), Some(&mut contact))
                    };
                    let [x, z] = q16_to_world(tracer.pos);
                    let dir = guided_heading(tracer.dir_q12);
                    flight.samples.push(GuidedSample {
                        delta: [x - self.launch[0], 0.0, z - self.launch[2]],
                        heading: dir,
                    });
                    let TickOutcome::Ended(end) = end else {
                        continue;
                    };
                    if self.outcome.is_some() {
                        outcome_end = Some(end.tick as f32 / HZ);
                        break;
                    }
                    flight.ended = Some(end.tick as f32 / HZ);
                    let floor = [x, self.launch[1], z];
                    let hit_unit = matches!(end.end, End::Unit(_));
                    let hit_wall = matches!(end.end, End::Barrier(_));
                    if (hit_unit || hit_wall || self.source.row.always_explode) && !crate::corpse::in_town(registry, floor) {
                        emit_guided_impact(&self.source, floor, dir, flight.target, hit_wall);
                    }
                    break;
                }
            });
        }
        if let Some(handle) = self.outcome {
            let launch = self.launch;
            let samples = &flight.samples;
            let pos_at = |t: f32| {
                let (delta, _) = sample_guided(samples, t);
                [launch[0] + delta[0], launch[1] + delta[1], launch[2] + delta[2]]
            };
            for due_out in crate::map_particles::outcomes::poll(handle, age, &pos_at) {
                let floor = [due_out.pos_hd[0], launch[1], due_out.pos_hd[1]];
                let (_, dir) = sample_guided(&flight.samples, due_out.age_s);
                if (due_out.landed || due_out.explode)
                    && !crate::map_units::with_units(|registry| crate::corpse::in_town(registry, floor))
                {
                    emit_guided_impact(&self.source, floor, dir, flight.target, due_out.wall);
                }
                if due_out.stopped {
                    flight.ended = Some(due_out.age_s);
                    break;
                }
            }
            if flight.ended.is_none()
                && let Some(end_s) = outcome_end
            {
                flight.ended = Some(end_s);
            }
        }
    }
}

impl CastSkill for GuidedArrow {
    fn id(&self) -> u32 {
        GUIDED_ARROW
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "0"))
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, GUIDED_ARROW)?;
        let name = text(&s, "skill").to_string();
        let missile = ["cltmissilea", "cltmissileb", "cltmissilec"].iter().map(|c| text(&s, c)).find(|m| !m.is_empty())
            .ok_or("skills.txt Guided Arrow has no cltmissilea")?.to_string();
        let missile_bytes = read(MISSILES_TXT)?;
        let missiles = tsv_rows(&missile_bytes);
        let map = json_of(read, MISSILES_JSON)?;
        let m = missiles.iter().find(|r| text(r, "Missile") == missile).ok_or(format!("missiles.txt has no row {missile}"))?;
        let mut plan = cast::missile_unit_plan(read, &map, m, GUIDED_ARROW, &name, Creation::Single, 0)?;
        let row = MissileRow::find(&Tsv::parse(&missile_bytes), &missile).ok_or(format!("missiles.txt row {missile} unavailable"))?;
        let impact = match text(m, "ExplosionMissile") {
            "" => None,
            exp => cast::explosion_plan(read, &map, &missiles, exp, GUIDED_ARROW, &name).ok(),
        };
        if let Some(imp) = impact.clone() {
            plan.subs.push(cast::SubPlan { role: cast::SubRole::WallHit, plan: imp });
        }
        let reaim_ticks = int(m, "CltParam1").filter(|&t| t > 0).unwrap_or(5);
        let acquire_radius_hd = (int(m, "Param2").filter(|&r| r > 0).unwrap_or(15) as f32) * 2.0;
        *GUIDED_ARROW_SRC.lock().map_err(|_| "Guided Arrow lock poisoned")? = Some(Arc::new(GuidedArrowSource {
            flight: plan.clone(),
            impact,
            row,
            reaim_ticks,
            acquire_radius_hd,
        }));
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        use d2r_game::missile_collision::{MissileTracer, UnknownPolicy, aim_to_cell_q12, cell_of, world_to_q16};
        Some((|| {
            let source = GUIDED_ARROW_SRC.lock().ok().and_then(|s| s.clone()).ok_or("Guided Arrow source unavailable")?;
            let grid = cast.grid.clone().filter(|g| g.width > 0 && g.height > 0);
            let selected = crate::map_units::with_units(|registry| {
                registry
                    .units()
                    .iter()
                    .filter(|u| u.targetable() && !crate::corpse::in_town(registry, u.pos))
                    .filter_map(|u| {
                        let d = (u.pos[0] - cast.target[0]).hypot(u.pos[2] - cast.target[2]);
                        (d <= u.radius_hd.max(6.0)).then_some((d, u.id, u.pos))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            });
            let ext_selected = if selected.is_none() {
                crate::map_external_units::with_external_units(|store| {
                    store
                        .iter()
                        .filter(|(_, u)| ext_hostile_size(u).is_some())
                        .filter_map(|(key, u)| {
                            let d = (u.pos[0] - cast.target[0]).hypot(u.pos[2] - cast.target[2]);
                            (d <= 8.0).then_some((d, key, u.pos))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                })
            } else {
                None
            };
            let from = world_to_q16(cast.origin[0], cast.origin[2]);
            let mut dir = aim_to_cell_q12(from, cell_of(world_to_q16(cast.target[0], cast.target[2])));
            if dir == [0; 2] {
                let fallback_aim = [cast.origin[0] + cast.facing[0] * 10.0, cast.origin[1], cast.origin[2] + cast.facing[2] * 10.0];
                dir = aim_to_cell_q12(from, cell_of(world_to_q16(fallback_aim[0], fallback_aim[2])));
            }
            if dir == [0; 2] {
                return Err("Guided Arrow aim is the caster's subtile".into());
            }
            let init_heading = guided_heading(dir);
            let mut unit = EffectUnit::missile(plan, cast, cast.origin, init_heading, 0.0);
            if std::env::var("D2R_CAST_TRACK").as_deref() != Ok("0") {
                unit.track = plan.track_transition.filter(|&t| t > 0.0).zip(cast.release_rel);
            }
            let unknown = if grid.is_none() {
                UnknownPolicy::UseFlags
            } else {
                UnknownPolicy::Block
            };
            let tracer = MissileTracer::new(&source.row, from, dir, None, unknown);
            let outcome = if crate::map_particles::outcomes::is_active()
                && crate::map_particles::hitend::tracks_missile_row(&source.row)
            {
                cast::player_owner(super::double_throw::context_caster()).and_then(|owner| {
                    let base_s = crate::map_particles::outcomes::current_clock().unwrap_or_else(|| cast::clock(0.0));
                    crate::map_particles::outcomes::register_flight(crate::map_particles::outcomes::FlightMeta {
                        owner,
                        skill_id: GUIDED_ARROW as u16,
                        missile_id: u16::try_from(source.row.id).unwrap_or(0),
                        origin_hd: [cast.origin[0], cast.origin[2]],
                        dir_hd: [init_heading[0], init_heading[2]],
                        speed_hd_per_s: 0.0,
                        born_s: base_s + f64::from(unit.delay_s.max(0.0)),
                        life_s: unit.life_s.max(0.0),
                    })
                })
            } else {
                None
            };
            unit.motion = Arc::new(GuidedArrowMotion {
                source: source.clone(),
                grid,
                launch: cast.origin,
                outcome,
                motion: Mutex::new(GuidedFlight {
                    tracer,
                    samples: vec![GuidedSample { delta: [0.0; 3], heading: init_heading }],
                    target: selected.map(|(_, id, _)| id),
                    ext_target: ext_selected.map(|(_, key, _)| key),
                    ended: None,
                }),
            });
            unit.label = "Guided Arrow".into();
            unit.policies.push(format!(
                "Guided Arrow (cltdofunc 18 + missile Do7 homing every {} ticks, acquire radius {:.0} HD, Range {}): initial aim toward cast.target, locks live hostile and steers via MissileTracer; {OFF_ENV}=0 off",
                source.reaim_ticks, source.acquire_radius_hd, source.row.range
            ));
            println!(
                "906 amazon: Guided Arrow (22) Do7 homing from {:?} toward {:?} (locked_unit={:?}, locked_ext={:?})",
                cast.origin, cast.target, selected.map(|x| x.1), ext_selected.map(|x| x.1)
            );
            Ok(vec![unit])
        })())
    }
}

pub(super) fn text<'a>(row: &'a BTreeMap<String, String>, column: &str) -> &'a str {
    row.get(column).map(|s| s.trim().trim_matches('"')).unwrap_or("")
}

pub(super) fn level(skill: u32) -> i32 {
    i32::from(super::war_cry_presentation::local_level(skill).unwrap_or(1).max(1))
}

pub(super) fn skill_row(read: Read, id: u32) -> Result<BTreeMap<String, String>, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    skills.iter().find(|r| int(r, "*Id") == Some(id as i32)).cloned().ok_or(format!("skills.txt has no row {id}"))
}

/// One planned missile of a model (no particle program): the modelmissile row is registered for drawing.
fn model_row(read: Read, missile: &str) -> Result<(i32, i32), String> {
    match crate::map_particles::castapi::modelmissile::model_rows(read, &[missile.to_string()]).pop().map(|r| r.1) {
        Some(Ok(m)) => {
            let out = (m.vel, m.range);
            crate::map_particles::castapi::modelmissile::add_thrown_rows(vec![m]);
            Ok(out)
        }
        Some(Err(e)) => Err(format!("{missile}: not a model missile ({e})")),
        None => Err(format!("{missile}: no model row")),
    }
}

/// The wall-limited flight time of a straight missile (missile_collision trace on the plan grid).
pub(super) fn wall_life(cast: &CastInput, row: Option<&MissileRow>, dir: [f32; 3], life_s: f32) -> f32 {
    match (cast.grid.as_ref(), row) {
        (Some(grid), Some(row)) => {
            let contact = cast::trace_dirs(grid, row, cast.origin, &[dir]).into_iter().next();
            cast::wall_range_s(contact.as_ref(), life_s)
        }
        _ => life_s,
    }
}

pub(super) fn floor_dir(from: [f32; 3], to: [f32; 3]) -> Option<[f32; 3]> {
    let (dx, dz) = (to[0] - from[0], to[2] - from[2]);
    let n = (dx * dx + dz * dz).sqrt();
    (n > 1e-4).then(|| [dx / n, 0.0, dz / n])
}

// ---------------------------------------------------------------------------------------------------------------
// Multiple Shot (12)
// ---------------------------------------------------------------------------------------------------------------

/// `SKILL_ScaleUpVelocityVector`.
fn scale_up(v: [i32; 2]) -> [i32; 2] {
    let [mut x, mut y] = v;
    let mut m = x * x + y * y;
    if m < 4 {
        x *= 4;
        y *= 4;
        m = x * x + y * y;
    }
    if m >= 16 {
        return [x, y];
    }
    [x * 2, y * 2]
}

/// `SKILL_ComputePerpendicularUnitVector`: (vy, -vx) halved (toward zero) while its squared length exceeds 3.
fn perpendicular(v: [i32; 2]) -> [i32; 2] {
    let (mut ny, mut nx) = (v[1], -v[0]);
    while nx * nx + ny * ny > 3 {
        ny /= 2;
        nx /= 2;
    }
    [ny, nx]
}

/// The aim subtiles of the `count` arrows of a Multiple Shot from caster subtile `c` at target subtile `t`.
pub(crate) fn fan(c: [i32; 2], t: [i32; 2], count: i32) -> Vec<[i32; 2]> {
    let p = perpendicular(scale_up([t[0] - c[0], t[1] - c[1]]));
    let mut at = [t[0] - p[0] * count / 2, t[1] - p[1] * count / 2];
    (0..count.max(0))
        .map(|_| {
            let here = at;
            at = [at[0] + p[0], at[1] + p[1]];
            here
        })
        .collect()
}

/// `min(ln12, 24)` with ln12 = par1 + (lvl - 1) * par2.
fn multiple_count(p1: i32, p2: i32, level: i32) -> i32 {
    (p1 + (level - 1) * p2).min(24)
}

struct ShotSource {
    p1: i32,
    p2: i32,
    /// cltmissilea, cltmissileb
    missiles: [String; 2],
    /// weapons.txt code -> wclass
    wclass: BTreeMap<String, String>,
    /// missile -> (Vel, Range, TravelSound, collision row)
    rows: BTreeMap<String, (i32, i32, String, Option<MissileRow>)>,
}
static SHOT: Mutex<Option<Arc<ShotSource>>> = Mutex::new(None);

pub struct MultipleShot;

impl CastSkill for MultipleShot {
    fn id(&self) -> u32 {
        MULTIPLE_SHOT
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_AMAZON=0"))
    }
    /// The arrows are model missiles (scene model instances), not cast units.
    fn units_later(&self) -> bool {
        true
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, MULTIPLE_SHOT)?;
        if int(&s, "cltdofunc") != Some(17) {
            return Err(format!("Multiple Shot cltdofunc {:?}, the port is 17", int(&s, "cltdofunc")));
        }
        let calc = text(&s, "calc1").replace(' ', "");
        if calc != "min(ln12,24)" && calc != "min(24,ln12)" {
            return Err(format!("Multiple Shot calc1 {calc:?}, the port covers min(ln12,24)"));
        }
        let missile_bytes = read(MISSILES_TXT)?;
        let missiles = tsv_rows(&missile_bytes);
        let table = Tsv::parse(&missile_bytes);
        let a = text(&s, "cltmissilea").to_string();
        let b = Some(text(&s, "cltmissileb").to_string()).filter(|b| !b.is_empty()).unwrap_or_else(|| a.clone());
        let mut rows = BTreeMap::new();
        for m in [&a, &b] {
            let row = missiles.iter().find(|r| text(r, "Missile") == m.as_str()).ok_or(format!("missiles.txt has no row {m}"))?;
            let (vel, range) = model_row(read, m)?;
            rows.insert(m.clone(), (vel, range, text(row, "TravelSound").to_string(), MissileRow::find(&table, m)));
        }
        let wclass = tsv_rows(&read(WEAPONS_TXT)?).iter().map(|w| (text(w, "code").to_string(), text(w, "wclass").to_string())).filter(|(c, _)| !c.is_empty()).collect();
        // The cast plan: the first arrow row through the table chain (its HD definition is a model: no program; the
        // units are model launches, the plan only names the skill).
        let map = json_of(read, MISSILES_JSON)?;
        let row = missiles.iter().find(|r| text(r, "Missile") == a.as_str()).ok_or("no arrow row")?;
        let plan = cast::missile_unit_plan(read, &map, row, MULTIPLE_SHOT, text(&s, "skill"), Creation::Single, 0).unwrap_or_else(|_| empty_plan(MULTIPLE_SHOT, text(&s, "skill"), &a));
        *SHOT.lock().map_err(|_| "Multiple Shot lock poisoned")? = Some(Arc::new(ShotSource { p1: int(&s, "Param1").unwrap_or(0), p2: int(&s, "Param2").unwrap_or(0), missiles: [a, b], wclass, rows }));
        Ok(plan)
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let src = SHOT.lock().ok().and_then(|s| s.clone()).ok_or("Multiple Shot source unavailable")?;
            let level = level(MULTIPLE_SHOT);
            let count = multiple_count(src.p1, src.p2, level);
            // weapon class 1 (bow) shoots cltmissilea, any other class cltmissileb; fall back to clip prefix when arms are empty.
            let arms = super::double_throw::arms_of(super::double_throw::context_caster());
            let bow = arms
                .iter()
                .flatten()
                .find_map(|code| src.wclass.get(code).filter(|w| *w == "bow" || *w == "xbw"))
                .map_or(!cast.clip.starts_with("xbw_"), |w| w == "bow");
            let missile = &src.missiles[if bow { 0 } else { 1 }];
            let (vel, range, travel, row) = src.rows.get(missile).ok_or("Multiple Shot missile not planned")?;
            let speed = crate::map_monster_missile::speed_world_per_s(*vel);
            let (c, t) = (world_cell(cast.origin), world_cell(cast.target));
            let aims = fan(c, t, count);
            let delay = cast.release.time.max(0.0);
            let mut launched = 0;
            for aim in &aims {
                let dir = floor_dir(cast.origin, cell_centre_world(*aim, cast.origin[1])).unwrap_or(cast.facing);
                let life_s = wall_life(cast, row.as_ref(), dir, *range as f32 / HZ);
                if super::double_throw::push_arrow_launch(row.as_ref(), "Multiple Shot", MULTIPLE_SHOT, missile, cast.origin, dir, speed, life_s, delay) {
                    launched += 1;
                }
            }
            if launched > 0 && !travel.is_empty() {
                super::double_throw::queue_travel(travel, delay);
            }
            println!(
                "906 amazon: Multiple Shot level {level}: {count} {missile} arrows (cltdofunc 17) from subtile {c:?} at {t:?}, aims {aims:?}, {speed:.1} world/s, release {delay:.3} s; {launched} launched"
            );
            Ok(Vec::new())
        })())
    }
}

/// A plan that only names the skill and missile (model-missile skills: no particle program).
fn empty_plan(skill: u32, name: &str, missile: &str) -> MissilePlan {
    MissilePlan {
        skill,
        skill_name: name.to_string(),
        creation: Creation::Single,
        missile: missile.to_string(),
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
        caster: None,
        caster_withheld: None,
        model_missile: false,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Charged Strike (24)
// ---------------------------------------------------------------------------------------------------------------

/// Installed `par1+lvl/par2`.
fn strike_count(p1: i32, p2: i32, level: i32) -> usize {
    (p1 + if p2 != 0 { level / p2 } else { 0 }).clamp(0, 24) as usize
}

/// The bolts of a Charged Strike on target subtile `t` from caster subtile `o`: created at the target, aimed at
/// 2 * target - caster (falling back one subtile along `facing` when `o == t` on a point-blank strike).
#[cfg(test)]
pub(crate) fn strike_lanes(plan: &ChargedPlan, o: [i32; 2], t: [i32; 2]) -> Vec<ChargedLane> {
    strike_lanes_with_facing(plan, o, t, [1.0, 0.0, 0.0])
}

pub(crate) fn strike_lanes_with_facing(plan: &ChargedPlan, o: [i32; 2], t: [i32; 2], facing: [f32; 3]) -> Vec<ChargedLane> {
    let aim = if o == t {
        let dx = facing[0].round() as i32;
        let dz = facing[2].round() as i32;
        if dx == 0 && dz == 0 { [t[0] + 1, t[1]] } else { [t[0] + dx, t[1] + dz] }
    } else {
        [2 * t[0] - o[0], 2 * t[1] - o[1]]
    };
    (0..plan.count).map(|lane| ChargedLane::new(plan, lane, t, aim)).collect()
}

struct StrikeSource {
    p1: i32,
    p2: i32,
    base: ChargedPlan,
    velev: i32,
    size: u8,
    hit_flash: Option<(MissilePlan, f32, bool)>,
}
static STRIKE: Mutex<Option<Arc<StrikeSource>>> = Mutex::new(None);

pub struct ChargedStrike;

impl CastSkill for ChargedStrike {
    fn id(&self) -> u32 {
        CHARGED_STRIKE
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_AMAZON=0"))
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, CHARGED_STRIKE)?;
        if int(&s, "cltdofunc") != Some(19) {
            return Err(format!("Charged Strike cltdofunc {:?}, the port is 19", int(&s, "cltdofunc")));
        }
        let calc = text(&s, "calc1").replace(' ', "");
        if calc != "par1+lvl/par2" {
            return Err(format!("Charged Strike calc1 {calc:?}, the port covers par1+lvl/par2"));
        }
        let missile = Some(text(&s, "cltmissilea")).filter(|m| !m.is_empty()).or(Some(text(&s, "cltmissile")).filter(|m| !m.is_empty())).ok_or("Charged Strike has no client missile")?.to_string();
        let missile_bytes = read(MISSILES_TXT)?;
        let missiles = tsv_rows(&missile_bytes);
        let m = missiles.iter().find(|r| text(r, "Missile") == missile.as_str()).ok_or(format!("missiles.txt has no row {missile}"))?;
        let map = json_of(read, MISSILES_JSON)?;
        let name = text(&s, "skill");
        let mut plan = cast::missile_unit_plan(read, &map, m, CHARGED_STRIKE, name, Creation::Single, 0)?;
        let hit_flash = lightning_hit_plan(read, CHARGED_STRIKE, name).ok();
        if let Some((hp, _, _)) = hit_flash.clone() {
            plan.subs.push(unit_sub(hp));
        }
        let range_frames = int(m, "Range").unwrap_or(0);
        let vel = int(m, "Vel").unwrap_or(0);
        let base = ChargedPlan {
            skill_name: name.to_string(),
            level: 1,
            count: 0,
            missile: missile.clone(),
            vel,
            stored_vel: charged_bolt_velocity(vel),
            range_frames,
            lifetime_ticks: (range_frames.max(0) as u32).min(LIFETIME_CAP),
            light: int(m, "Light"),
            entity: map.get(missile.to_ascii_lowercase()).and_then(|v| v.as_str()).unwrap_or("").to_string(),
            program: plan.program.clone(),
            offset: plan.offset,
        };
        let size = MissileRow::find(&Tsv::parse(&missile_bytes), &missile).map_or(1, |r| r.size);
        *STRIKE.lock().map_err(|_| "Charged Strike lock poisoned")? =
            Some(Arc::new(StrikeSource { p1: int(&s, "Param1").unwrap_or(0), p2: int(&s, "Param2").unwrap_or(0), base, velev: int(m, "VelLev").unwrap_or(0), size, hit_flash }));
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let src = STRIKE.lock().ok().and_then(|s| s.clone()).ok_or("Charged Strike source unavailable")?;
            let level = level(CHARGED_STRIKE);
            let mut c = src.base.clone();
            c.level = level;
            c.count = strike_count(src.p1, src.p2, level);
            c.vel = src.base.vel + level * src.velev / 8;
            c.stored_vel = charged_bolt_velocity(c.vel);
            let (o, t) = (world_cell(cast.origin), world_cell(cast.target));
            let aim_cell = if o == t {
                let dx = cast.facing[0].round() as i32;
                let dz = cast.facing[2].round() as i32;
                if dx == 0 && dz == 0 { [t[0] + 1, t[1]] } else { [t[0] + dx, t[1] + dz] }
            } else {
                [2 * t[0] - o[0], 2 * t[1] - o[1]]
            };
            let mut lanes = strike_lanes_with_facing(&c, o, t, cast.facing);
            super::charged_bolt_path::wall_stops(&mut lanes, src.size);
            let anchor = cell_centre_world(t, cast.origin[1]);
            let aim_world = cell_centre_world(aim_cell, cast.origin[1]);
            let delay = cast.release.time.max(0.0);
            println!("906 amazon: Charged Strike level {level}: {} {} bolts (cltdofunc 19) at subtile {t:?} toward {aim_cell:?}, release {delay:.3} s", c.count, c.missile);
            let policy = format!(
                "Charged Strike (redivivus cltdofunc 19 LinearMissileSpray, legacy code reconstruction): {} bolts = par1 + lvl / par2 at level {level} (connected client's noted level, else 1), created at the target subtile and aimed at 2 * target - caster; SKILLSMON_SetMissilePathLinear = the approved Charged Bolt mode-10 path (seed low = path target x + bolt index, high 666, lifetime min(Range {}, 77)); program {} (installed {} -> {}); HOST POLICY coordinates viewer world / 2; no unit hits (server authority); {OFF_ENV}=0 off",
                c.count, c.range_frames, c.program, c.missile, c.entity
            );
            let mut units: Vec<EffectUnit> = lanes
                .into_iter()
                .map(|lane| {
                    let n = lane.lane;
                    EffectUnit {
                        missile: None,
                        program: plan.program.clone(),
                        anchor,
                        delay_s: delay,
                        life_s: lane.life_s(),
                        offset: plan.offset,
                        track: None,
                        missile_frames: Some(c.missile_frames()),
                        motion: super::charged_bolt_path::motion(lane, anchor, aim_world, c.stored_vel),
                        running_for_life: false,
                        hide_at_end: false,
                        light: true,
                        label: format!("{} {n}", c.skill_name),
                        policies: if n == 0 { vec![policy.clone()] } else { Vec::new() },
                        host_ints: Vec::new(),
                        seed: Some(n as u32 + 1),
                        model_missile: false,
                    }
                })
                .collect();
            // EType = ltng melee hit spark flash (`overlay.txt` `lightning` -> `ShockhitSm_overlay.particles`) at target.
            if let Some((hp, life_s, hard_kill)) = &src.hit_flash {
                let dir = floor_dir(cast.origin, cast.target).unwrap_or(cast.facing);
                let mut flash = EffectUnit::ground(hp, cast, anchor, 0.0, *life_s);
                flash.motion = Arc::new(crate::map_particles::castapi::Fixed { dir });
                flash.hide_at_end = *hard_kill;
                flash.light = true;
                flash.label = "Charged Strike lightning hit".into();
                units.push(flash);
            }
            // EType = ltng melee impact crack (`impact_lightning_1`) at target on A1 release.
            crate::map_particles::castapi::push_hit(crate::map_particles::castapi::HitEvent {
                skill: "Charged Strike".into(),
                missile: c.missile.clone(),
                after_cast_s: delay,
                world: anchor,
                hit_sound: Some("impact_lightning_1".into()),
                wall: false,
            });
            Ok(units)
        })())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Poison Javelin (15) / Plague Javelin (25)
// ---------------------------------------------------------------------------------------------------------------

/// The 25 Hz frames (1-based) on which a straight missile from `origin` along `dir` at `speed` world/s enters a new
/// subtile within `frames` frames, with that subtile.
pub(crate) fn trail_steps(origin: [f32; 3], dir: [f32; 3], speed: f32, frames: u32) -> Vec<(u32, [i32; 2])> {
    let mut last = world_cell(origin);
    let mut out = Vec::new();
    for k in 1..=frames {
        let d = speed * k as f32 / HZ;
        let cell = world_cell([origin[0] + dir[0] * d, origin[1], origin[2] + dir[2] * d]);
        if cell != last {
            out.push((k, cell));
            last = cell;
        }
    }
    out
}

struct JavelinSource {
    missile: String,
    vel: i32,
    range: i32,
    travel: String,
    hit_sound: String,
    clt_hit_func: i32,
    row: Option<MissileRow>,
    cloud: MissilePlan,
    cloud_frames: i32,
    puff: Option<MissilePlan>,
}
static JAVELINS: Mutex<BTreeMap<u32, Arc<JavelinSource>>> = Mutex::new(BTreeMap::new());

/// Earliest 25 Hz frame (1..=max_frames) on which a straight missile from `origin` along `dir` at `speed`
/// passes within `2.4` HD of a live hostile external or offline unit.
fn javelin_unit_hit_frame(origin: [f32; 3], dir: [f32; 3], speed: f32, max_frames: u32) -> Option<u32> {
    let mut hostiles: Vec<[f32; 3]> = Vec::new();
    crate::map_units::with_units(|reg| {
        for u in reg.units().iter().filter(|u| u.targetable()) {
            hostiles.push(u.pos);
        }
    });
    crate::map_external_units::with_external_units(|store| {
        for (_, u) in store.iter() {
            if u.mode.live() && u.life > 0.0 && !is_friendly_or_trap(&u.monstats) {
                hostiles.push(u.pos);
            }
        }
    });
    if hostiles.is_empty() {
        return None;
    }
    for k in 1..=max_frames {
        let d = speed * k as f32 / HZ;
        let px = origin[0] + dir[0] * d;
        let pz = origin[2] + dir[2] * d;
        if hostiles.iter().any(|h| (h[0] - px).hypot(h[2] - pz) <= 2.4) {
            return Some(k);
        }
    }
    None
}

pub struct Javelin(u32);

impl CastSkill for Javelin {
    fn id(&self) -> u32 {
        self.0
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_AMAZON=0"))
    }
    /// The javelin itself is a model missile (scene model instances); the trail clouds are cast units.
    fn units_later(&self) -> bool {
        true
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, self.0)?;
        let missile = text(&s, "cltmissile").to_string();
        if missile.is_empty() {
            return Err(format!("skills.txt {} has no cltmissile", self.0));
        }
        let missile_bytes = read(MISSILES_TXT)?;
        let missiles = tsv_rows(&missile_bytes);
        let row = |name: &str| missiles.iter().find(|r| text(r, "Missile") == name).cloned().ok_or(format!("missiles.txt has no row {name}"));
        let m = row(&missile)?;
        if int(&m, "pCltDoFunc") != Some(3) {
            return Err(format!("{missile} pCltDoFunc {:?}, the port covers 3 (trail on step)", int(&m, "pCltDoFunc")));
        }
        let (vel, range) = model_row(read, &missile)?;
        let map = json_of(read, MISSILES_JSON)?;
        let name = text(&s, "skill").to_string();
        let cloud_name = text(&m, "CltSubMissile1").to_string();
        let cloud_row = row(&cloud_name)?;
        // The cloud and its puffs are standing missiles (installed Vel 0): planned as standing units at their cell, the
        // Range of their row as the missile clock (`explosion_plan`, amasn GPU round: `missile_unit_plan` refused Vel 0).
        let mut cloud = cast::explosion_plan(read, &map, &missiles, &cloud_name, self.0, &name)?;
        let puff = match text(&cloud_row, "CltSubMissile1") {
            "" => None,
            p => match cast::explosion_plan(read, &map, &missiles, p, self.0, &name) {
                Ok(plan) => Some(plan),
                Err(e) => {
                    println!("906 amazon: {name} cloud puff {p} not planned: {e}");
                    None
                }
            },
        };
        if int(&cloud_row, "pCltDoFunc") != Some(4) {
            println!("906 amazon: {name} cloud {cloud_name} pCltDoFunc {:?} (the puff port covers 4): no puffs", int(&cloud_row, "pCltDoFunc"));
        }
        let puff = puff.filter(|_| int(&cloud_row, "pCltDoFunc") == Some(4));
        if let Some(p) = puff.clone() {
            cloud.subs.push(unit_sub(p));
        }
        let source = JavelinSource {
            travel: text(&m, "TravelSound").to_string(),
            hit_sound: text(&m, "HitSound").to_string(),
            clt_hit_func: int(&m, "pCltHitFunc").unwrap_or(0),
            row: MissileRow::find(&Tsv::parse(&missile_bytes), &missile),
            missile,
            vel,
            range,
            cloud_frames: int(&cloud_row, "Range").unwrap_or(0),
            cloud: cloud.clone(),
            puff,
        };
        JAVELINS.lock().map_err(|_| "javelin lock poisoned")?.insert(self.0, Arc::new(source));
        Ok(cloud)
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let src = JAVELINS.lock().ok().and_then(|j| j.get(&self.0).cloned()).ok_or("javelin source unavailable")?;
            let dir = floor_dir(cast.origin, cast.target).unwrap_or(cast.facing);
            let speed = crate::map_monster_missile::speed_world_per_s(src.vel);
            let mut life_s = wall_life(cast, src.row.as_ref(), dir, src.range as f32 / HZ);
            let max_frames = (life_s * HZ).round().max(1.0) as u32;
            if self.0 == PLAGUE_JAVELIN {
                if let Some(hit_k) = javelin_unit_hit_frame(cast.origin, dir, speed, max_frames) {
                    life_s = hit_k as f32 / HZ;
                }
            }
            let delay = cast.release.time.max(0.0);
            let launched = super::double_throw::push_model_launch(&src.missile, cast.origin, dir, speed, life_s, delay);
            if !src.travel.is_empty() {
                super::double_throw::queue_travel(&src.travel, delay);
            }
            let frames = (life_s * HZ).round().max(0.0) as u32;
            let steps = trail_steps(cast.origin, dir, speed, frames);
            let cloud_s = src.cloud_frames.max(0) as f32 / HZ;
            let mut units = Vec::new();
            for (i, (k, cell)) in steps.iter().enumerate() {
                let anchor = cell_centre_world(*cell, cast.origin[1]);
                let after = *k as f32 / HZ;
                let mut cloud = EffectUnit::ground(&src.cloud, cast, anchor, after, cloud_s);
                cloud.label = format!("{} cloud {i}", src.cloud.skill_name);
                cloud.seed = Some(i as u32 + 1);
                if i == 0 {
                    cloud.policies.push(format!(
                        "{} (missile client do 3 TrailOnStep, redivivus Missile.cpp, legacy code reconstruction): javelin {} (model missile, {speed:.1} world/s for {life_s:.2} s) leaves a {} cloud ({cloud_s:.2} s) on each new subtile ({} steps); cloud client do 4: one {} puff at its frame 0; HOST POLICY coordinates viewer world / 2; {OFF_ENV}=0 off",
                        src.cloud.skill_name, src.missile, src.cloud.missile, steps.len(), src.puff.as_ref().map_or("no", |p| p.missile.as_str())
                    ));
                }
                units.push(cloud);
                if let Some(p) = &src.puff {
                    let mut puff = EffectUnit::ground(p, cast, anchor, after, p.range_s());
                    puff.label = format!("{} puff {i}", p.skill_name);
                    puff.seed = Some(i as u32 + 1);
                    units.push(puff);
                }
            }
            // Plague Javelin (25) pCltHitFunc 2 (MISSILE_CltHitFn02_PlagueJavelin): radial poison cloud burst +
            // HitSound (`explosion_large_1`) at impact or end of flight (AlwaysExplode = 1).
            let mut burst_clouds = 0usize;
            if self.0 == PLAGUE_JAVELIN && src.clt_hit_func == 2 {
                let d = speed * life_s;
                let hit_pos = [cast.origin[0] + dir[0] * d, cast.origin[1], cast.origin[2] + dir[2] * d];
                if !src.hit_sound.is_empty() {
                    crate::map_particles::castapi::push_hit(crate::map_particles::castapi::HitEvent {
                        skill: src.cloud.skill_name.clone(),
                        missile: src.missile.clone(),
                        after_cast_s: delay + life_s,
                        world: hit_pos,
                        hit_sound: Some(src.hit_sound.clone()),
                        wall: false,
                    });
                }
                // 16 radial directions matching classic MISSMODE_SrvHit02_PlagueJavelin / CltHit02 expanding cloud ring
                // (inner ring at 2.0 HD, outer ring at 4.5 HD staggered +0.12 s, plus center puff).
                const RING_N: usize = 16;
                for ring in 0..2usize {
                    let (r, dt_ring) = if ring == 0 { (2.0f32, 0.0f32) } else { (4.5f32, 0.12f32) };
                    for bi in 0..RING_N {
                        let a = (bi as f32) * (std::f32::consts::TAU / RING_N as f32) + if ring == 1 { std::f32::consts::PI / RING_N as f32 } else { 0.0 };
                        let pos = [hit_pos[0] + a.cos() * r, hit_pos[1], hit_pos[2] + a.sin() * r];
                        let after = life_s + dt_ring;
                        let mut cloud = EffectUnit::ground(&src.cloud, cast, pos, after, cloud_s);
                        cloud.light = ring == 0 && bi == 0;
                        cloud.label = format!("Plague Javelin burst {ring}:{bi}");
                        cloud.seed = Some((100 + ring * 32 + bi) as u32);
                        units.push(cloud);
                        if let Some(p) = &src.puff {
                            if bi % 2 == 0 {
                                let mut puff = EffectUnit::ground(p, cast, pos, after, p.range_s());
                                puff.light = false;
                                puff.label = format!("Plague Javelin burst puff {ring}:{bi}");
                                puff.seed = Some((200 + ring * 32 + bi) as u32);
                                units.push(puff);
                            }
                        }
                        burst_clouds += 1;
                    }
                }
            }
            println!(
                "906 amazon: {} javelin {} launched {launched}, {} trail clouds, {burst_clouds} burst clouds, hit_sound={:?}, release {delay:.3} s",
                src.cloud.skill_name, src.missile, steps.len(), src.hit_sound
            );
            Ok(units)
        })())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Strafe (26)
// ---------------------------------------------------------------------------------------------------------------

/// Whether an external unit `monstats` id is a player summon, hireling, or trap (excluded from Strafe auto-aim
/// and connected missile visual hits).
pub(crate) fn is_friendly_or_trap(monstats: &str) -> bool {
    let m = monstats.trim().to_ascii_lowercase();
    matches!(
        m.as_str(),
        "dopplezon" | "valkyrie" | "bladecreeper"
            | "chargeboltsentry" | "lightningsentry" | "deathsentry" | "infernosentry" | "wakeofdestruction"
            | "roguehire" | "act2hire" | "act3hire" | "act5hire1" | "act5hire2"
            | "shadowwarrior" | "shadowmaster"
            | "necroskeleton" | "necromage" | "claygolem" | "bloodgolem" | "irongolem" | "firegolem"
            | "raven" | "spiritwolf" | "fenris" | "grizzly" | "oaksage" | "heartofwolverine" | "spiritofbarbs"
            | "plaguepoppy" | "cycleoflife" | "vinecreature"
    ) || m.starts_with("hydra") || m.ends_with("hire")
}

/// `min(par3 + lvl - 1, par4)` (max targets/arrows) and `2 + lvl / 4` (min arrows) for Strafe (26).
pub(crate) fn strafe_bounds(p3: i32, p4: i32, level: i32) -> (usize, usize) {
    let max_a = (p3 + level - 1).min(p4).max(1) as usize;
    let min_a = (2 + level / 4).clamp(1, max_a as i32) as usize;
    (min_a, max_a)
}

struct StrafeSource {
    p3: i32,
    p4: i32,
    radius_hd: f32,
    missiles: [String; 2],
    wclass: BTreeMap<String, String>,
    rows: BTreeMap<String, (i32, i32, String, Option<MissileRow>)>,
}
static STRAFE_SRC: Mutex<Option<Arc<StrafeSource>>> = Mutex::new(None);

/// Strafe (26), `cltdofunc` 20 (`Skills_CltDoFunc_Ama_Strafe`, redivivus SkillsAma.cpp, legacy code reconstruction):
/// fires `calc3..=calc1` (`2+lvl/4` .. `min(par3+lvl-1, par4)`) `multipleshotarrow`/`multipleshotbolt` model
/// arrows cycling over nearby hostile units within `aurarangecalc` (`par5` subtiles), staggered at the 3-frame
/// (0.12 s) volley step (HOST POLICY: external units from `ExternalUnits`, fallback to `cast.target` when no
/// hostile is in range; no attack speed scaling).
pub struct Strafe;

impl CastSkill for Strafe {
    fn id(&self) -> u32 {
        STRAFE
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_AMAZON=0"))
    }
    fn units_later(&self) -> bool {
        true
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, STRAFE)?;
        if int(&s, "cltdofunc") != Some(20) {
            return Err(format!("Strafe cltdofunc {:?}, the port is 20", int(&s, "cltdofunc")));
        }
        let missile_bytes = read(MISSILES_TXT)?;
        let missiles = tsv_rows(&missile_bytes);
        let table = Tsv::parse(&missile_bytes);
        let a = text(&s, "cltmissilea").to_string();
        let b = Some(text(&s, "cltmissileb").to_string()).filter(|b| !b.is_empty()).unwrap_or_else(|| a.clone());
        let mut rows = BTreeMap::new();
        for m in [&a, &b] {
            let row = missiles.iter().find(|r| text(r, "Missile") == m.as_str()).ok_or(format!("missiles.txt has no row {m}"))?;
            let (vel, range) = model_row(read, m)?;
            rows.insert(m.clone(), (vel, range, text(row, "TravelSound").to_string(), MissileRow::find(&table, m)));
        }
        let wclass = tsv_rows(&read(WEAPONS_TXT)?).iter().map(|w| (text(w, "code").to_string(), text(w, "wclass").to_string())).filter(|(c, _)| !c.is_empty()).collect();
        let map = json_of(read, MISSILES_JSON)?;
        let row = missiles.iter().find(|r| text(r, "Missile") == a.as_str()).ok_or("no strafe arrow row")?;
        let plan = cast::missile_unit_plan(read, &map, row, STRAFE, text(&s, "skill"), Creation::Single, 0).unwrap_or_else(|_| empty_plan(STRAFE, text(&s, "skill"), &a));
        let p3 = int(&s, "Param3").unwrap_or(4);
        let p4 = int(&s, "Param4").unwrap_or(10);
        let p5 = int(&s, "Param5").unwrap_or(25).max(1);
        *STRAFE_SRC.lock().map_err(|_| "Strafe lock poisoned")? = Some(Arc::new(StrafeSource {
            p3, p4, radius_hd: p5 as f32 * 2.0, missiles: [a, b], wclass, rows,
        }));
        Ok(plan)
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let src = STRAFE_SRC.lock().ok().and_then(|s| s.clone()).ok_or("Strafe source unavailable")?;
            let level = level(STRAFE);
            let (min_a, max_a) = strafe_bounds(src.p3, src.p4, level);
            let arms = super::double_throw::arms_of(super::double_throw::context_caster());
            let bow = arms
                .iter()
                .flatten()
                .find_map(|code| src.wclass.get(code).filter(|w| *w == "bow" || *w == "xbw"))
                .map_or(!cast.clip.starts_with("xbw_"), |w| w == "bow");
            let missile = &src.missiles[if bow { 0 } else { 1 }];
            let (vel, range, travel, row) = src.rows.get(missile).ok_or("Strafe missile not planned")?;
            let speed = crate::map_monster_missile::speed_world_per_s(*vel);
            // Collect live hostile monsters (connected ExternalUnits + offline UnitRegistry) within radius_hd, ordered nearest first.
            let mut targets: Vec<(f32, [f32; 3])> = Vec::new();
            crate::map_external_units::with_external_units(|store| {
                for (_, u) in store.iter() {
                    if matches!(u.mode, crate::map_units::UnitMode::Death | crate::map_units::UnitMode::Dead)
                        || u.life <= 0.0
                        || u.color_shift == Some(crate::map_particles::defenders::REVIVED)
                        || is_friendly_or_trap(&u.monstats)
                    {
                        continue;
                    }
                    let d = (u.pos[0] - cast.origin[0]).hypot(u.pos[2] - cast.origin[2]);
                    if d <= src.radius_hd && d > 1e-3 {
                        targets.push((d, u.pos));
                    }
                }
            });
            crate::map_units::with_units(|reg| {
                for u in reg.units().iter().filter(|u| u.targetable() && !crate::corpse::in_town(reg, u.pos)) {
                    let d = (u.pos[0] - cast.origin[0]).hypot(u.pos[2] - cast.origin[2]);
                    if d <= src.radius_hd && d > 1e-3 {
                        targets.push((d, u.pos));
                    }
                }
            });
            targets.sort_by(|a, b| a.0.total_cmp(&b.0));
            let count = targets.len().clamp(min_a, max_a);
            let base_delay = cast.release.time.max(0.0);
            let step_s = 3.0 / HZ;
            let mut launched = 0;
            for i in 0..count {
                let aim = if targets.is_empty() { cast.target } else { targets[i % targets.len()].1 };
                let dir = floor_dir(cast.origin, aim).unwrap_or(cast.facing);
                let life_s = wall_life(cast, row.as_ref(), dir, *range as f32 / HZ);
                let delay = base_delay + i as f32 * step_s;
                if super::double_throw::push_arrow_launch(row.as_ref(), "Strafe", STRAFE, missile, cast.origin, dir, speed, life_s, delay) {
                    launched += 1;
                }
                if !travel.is_empty() {
                    super::double_throw::queue_travel(travel, delay);
                }
            }
            println!(
                "906 amazon: Strafe level {level}: {count} {missile} arrows (cltdofunc 20, {} targets in {:.0} HD, min {min_a} max {max_a}), {speed:.1} world/s, release {base_delay:.3} s; {launched} launched",
                targets.len(), src.radius_hd
            );
            Ok(Vec::new())
        })())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Power Strike (14) — lightning elemental melee hit burst (ShockhitSm_overlay.particles)
// ---------------------------------------------------------------------------------------------------------------

pub(crate) fn lightning_hit_plan(read: Read, skill: u32, name: &str) -> Result<(MissilePlan, f32, bool), String> {
    let overlays = tsv_rows(&read(crate::map_particles::castapi::castoverlay::OVERLAY_TXT)?);
    let ov = super::named_overlay(read, "lightning", &overlays)?;
    let frames = overlays
        .iter()
        .find(|r| r.get("overlay").is_some_and(|n| n.eq_ignore_ascii_case("lightning")))
        .and_then(|r| int(r, "*Frames"))
        .filter(|&f| f > 0)
        .unwrap_or(20);
    let life_s = frames as f32 / HZ;
    let mut plan = super::clip_plan(skill, name, &ov.program, life_s);
    plan.missile = "lightning".into();
    plan.range_frames = frames as f32;
    plan.offset = ov.offset;
    Ok((plan, life_s, ov.hard_kill_on_destroy))
}

struct PowerStrikeSource {
    plan: MissilePlan,
    life_s: f32,
    hard_kill: bool,
}
static POWER_STRIKE_SRC: Mutex<Option<Arc<PowerStrikeSource>>> = Mutex::new(None);

/// Power Strike (14), `srvdofunc` 2, `EType = ltng`: melee spear thrust with the installed `lightning` elemental
/// hit overlay (`overlay.txt` `*ID 1` `lightning` -> `data/hd/overlays/common/lightning.json` ->
/// `ShockhitSm_overlay.particles`, `*Frames 20` = 0.8 s, preloaded by `valkyrie.json`).
/// HOST POLICY: fires on the A1 action frame at `cast.target`; no server hit outcome check (presentation only).
pub struct PowerStrike;

impl CastSkill for PowerStrike {
    fn id(&self) -> u32 {
        POWER_STRIKE
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_AMAZON=0"))
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, POWER_STRIKE)?;
        let name = text(&s, "skill").to_string();
        let (plan, life_s, hard_kill) = lightning_hit_plan(read, POWER_STRIKE, &name)?;
        *POWER_STRIKE_SRC.lock().map_err(|_| "Power Strike lock poisoned")? =
            Some(Arc::new(PowerStrikeSource { plan: plan.clone(), life_s, hard_kill }));
        Ok(plan)
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let src = POWER_STRIKE_SRC.lock().ok().and_then(|s| s.clone()).ok_or("Power Strike source unavailable")?;
            let dir = floor_dir(cast.origin, cast.target).unwrap_or(cast.facing);
            let mut unit = EffectUnit::ground(&src.plan, cast, cast.target, 0.0, src.life_s);
            unit.motion = Arc::new(crate::map_particles::castapi::Fixed { dir });
            unit.hide_at_end = src.hard_kill;
            unit.light = true;
            unit.label = "Power Strike lightning hit".into();
            unit.policies.push(format!(
                "Power Strike (skills.txt 14 EType ltng -> overlay.txt lightning -> ShockhitSm_overlay.particles, {:.2} s): melee lightning hit overlay at target on A1 release; HOST POLICY no server hit gate; {OFF_ENV}=0 off",
                src.life_s
            ));
            // EType = ltng melee impact crack (`impact_lightning_1` -> `impact_lightning_hd_1`) at target on A1 release.
            crate::map_particles::castapi::push_hit(crate::map_particles::castapi::HitEvent {
                skill: "Power Strike".into(),
                missile: "lightning".into(),
                after_cast_s: cast.release.time.max(0.0),
                world: cast.target,
                hit_sound: Some("impact_lightning_1".into()),
                wall: false,
            });
            println!(
                "906 amazon: Power Strike lightning hit at [{:.1}, {:.1}], release {:.3} s",
                cast.target[0], cast.target[2], cast.release.time.max(0.0)
            );
            Ok(vec![unit])
        })())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Lightning Strike (34) — srvdofunc 14 chaining lightningstrike bolts across nearby hostiles
// ---------------------------------------------------------------------------------------------------------------

/// `calc2 = ln34` (`Param3 + (lvl - 1) * Param4`) total hits for Lightning Strike (34).
pub(crate) fn lightning_strike_hits(p3: i32, p4: i32, level: i32) -> usize {
    (p3 + (level - 1) * p4).clamp(1, 24) as usize
}

/// Builds up to `max_jumps` chain hops starting from `start`, each hop picking the nearest live hostile within
/// `radius_hd` of the current node (preferring unvisited targets before bouncing back to a previously hit unit
/// other than the immediate current unit).
pub(crate) fn lightning_chain_hops(start: [f32; 3], candidates: &[(u64, [f32; 3])], radius_hd: f32, max_jumps: usize) -> Vec<([f32; 3], [f32; 3])> {
    if max_jumps == 0 || candidates.is_empty() {
        return Vec::new();
    }
    let mut visited = std::collections::BTreeSet::new();
    let mut last_id = candidates
        .iter()
        .filter_map(|&(id, pos)| {
            let d = (pos[0] - start[0]).hypot(pos[2] - start[2]);
            (d <= 2.5).then_some((d, id))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, id)| id);
    if let Some(id) = last_id {
        visited.insert(id);
    }
    let mut cur = start;
    let mut hops = Vec::new();
    for _ in 0..max_jumps {
        let pick = |allow_revisit: bool| {
            candidates
                .iter()
                .filter(|&&(id, _)| Some(id) != last_id && (allow_revisit || !visited.contains(&id)))
                .filter_map(|&(id, pos)| {
                    let d = (pos[0] - cur[0]).hypot(pos[2] - cur[2]);
                    (d > 0.25 && d <= radius_hd).then_some((d, id, pos))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let Some((_, next_id, next_pos)) = pick(false).or_else(|| pick(true)) else {
            break;
        };
        hops.push((cur, next_pos));
        visited.insert(next_id);
        last_id = Some(next_id);
        cur = next_pos;
    }
    hops
}

struct LightningStrikeSource {
    p3: i32,
    p4: i32,
    radius_hd: f32,
    plan: MissilePlan,
    hit_plan: MissilePlan,
    hit_life_s: f32,
    hit_hard_kill: bool,
}
static LIGHTNING_STRIKE_SRC: Mutex<Option<Arc<LightningStrikeSource>>> = Mutex::new(None);

/// Lightning Strike (34), `srvdofunc` 14 (`SKILLS_SrvDo014_LightningStrike`, D2MOO legacy code reconstruction;
/// D2R parity HYPOTHESIS): melee strike triggers `cltmissilea` = `lightningstrike`
/// (`data/hd/missiles/lightningstrike.json` -> `Lightning_lightningStrike.particles`, Vel 30, Range 25,
/// TravelSound `sorceress_lightning_1`) chaining across up to `calc2 = ln34` (`Param3 + (lvl - 1) * Param4`)
/// targets within `aurarangecalc = par1` (`20` subtiles = `40` HD) plus `ShockhitSm_overlay.particles` on each
/// struck target. HOST POLICY: targets come from live hostile `ExternalUnits`.
pub struct LightningStrike;

impl CastSkill for LightningStrike {
    fn id(&self) -> u32 {
        LIGHTNING_STRIKE
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_AMAZON=0"))
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, LIGHTNING_STRIKE)?;
        if int(&s, "srvdofunc") != Some(14) {
            return Err(format!("Lightning Strike srvdofunc {:?}, the port is 14", int(&s, "srvdofunc")));
        }
        let name = text(&s, "skill").to_string();
        let missile = text(&s, "cltmissilea").to_string();
        if missile.is_empty() {
            return Err("skills.txt Lightning Strike has no cltmissilea".into());
        }
        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let m = missiles.iter().find(|r| text(r, "Missile") == missile.as_str()).ok_or(format!("missiles.txt has no row {missile}"))?;
        let map = json_of(read, MISSILES_JSON)?;
        let mut plan = cast::missile_unit_plan(read, &map, m, LIGHTNING_STRIKE, &name, Creation::Single, 0)?;
        let (hit_plan, hit_life_s, hit_hard_kill) = lightning_hit_plan(read, LIGHTNING_STRIKE, &name)?;
        plan.subs.push(unit_sub(hit_plan.clone()));
        let p1 = int(&s, "Param1").unwrap_or(20).max(1);
        let p3 = int(&s, "Param3").unwrap_or(2);
        let p4 = int(&s, "Param4").unwrap_or(1);
        *LIGHTNING_STRIKE_SRC.lock().map_err(|_| "Lightning Strike lock poisoned")? = Some(Arc::new(LightningStrikeSource {
            p3,
            p4,
            radius_hd: p1 as f32 * 2.0,
            plan: plan.clone(),
            hit_plan,
            hit_life_s,
            hit_hard_kill,
        }));
        Ok(plan)
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let src = LIGHTNING_STRIKE_SRC.lock().ok().and_then(|s| s.clone()).ok_or("Lightning Strike source unavailable")?;
            let level = level(LIGHTNING_STRIKE);
            let total_hits = lightning_strike_hits(src.p3, src.p4, level);
            let mut candidates: Vec<(u64, [f32; 3])> = Vec::new();
            crate::map_external_units::with_external_units(|store| {
                for (id, u) in store.iter() {
                    if matches!(u.mode, crate::map_units::UnitMode::Death | crate::map_units::UnitMode::Dead)
                        || u.life <= 0.0
                        || is_friendly_or_trap(&u.monstats)
                    {
                        continue;
                    }
                    candidates.push((id, u.pos));
                }
            });
            crate::map_units::with_units(|reg| {
                for u in reg.units().iter().filter(|u| u.targetable() && !crate::corpse::in_town(reg, u.pos)) {
                    candidates.push((u.id | (1u64 << 63), u.pos));
                }
            });
            let hops = lightning_chain_hops(cast.target, &candidates, src.radius_hd, total_hits.saturating_sub(1));
            let release = cast.release.time.max(0.0);
            let speed = src.plan.speed_world_per_s.max(1.0);
            let range_s = src.plan.range_s().max(0.08);
            let mut units = Vec::new();
            // Initial melee hit lightning flash at cast.target.
            let dir0 = floor_dir(cast.origin, cast.target).unwrap_or(cast.facing);
            let mut hit0 = EffectUnit::ground(&src.hit_plan, cast, cast.target, 0.0, src.hit_life_s);
            hit0.motion = Arc::new(crate::map_particles::castapi::Fixed { dir: dir0 });
            hit0.hide_at_end = src.hit_hard_kill;
            hit0.light = true;
            hit0.label = "Lightning Strike hit 0".into();
            hit0.policies.push(format!(
                "Lightning Strike (srvdofunc 14, D2MOO legacy code reconstruction): level {level}, up to {total_hits} hits (ln34), {} chain hops via {} ({}) within {:.0} HD; HOST POLICY targets from ExternalUnits; {OFF_ENV}=0 off",
                hops.len(), src.plan.missile, src.plan.program, src.radius_hd
            ));
            units.push(hit0);
            // initial melee lightning impact crack at cast.target (audible even on single-target strikes).
            crate::map_particles::castapi::push_hit(crate::map_particles::castapi::HitEvent {
                skill: "Lightning Strike".into(),
                missile: "lightningstrike".into(),
                after_cast_s: release,
                world: cast.target,
                hit_sound: Some("impact_lightning_1".into()),
                wall: false,
            });
            let mut elapsed = 0.0f32;
            for (i, (from, to)) in hops.iter().enumerate() {
                let dir = floor_dir(*from, *to).unwrap_or(dir0);
                let dist = (to[0] - from[0]).hypot(to[2] - from[2]);
                let hop_s = (dist / speed).clamp(0.08, range_s);
                let hop_speed = (dist / hop_s).min(speed);
                let mut bolt = EffectUnit::ground(&src.plan, cast, *from, elapsed, hop_s);
                bolt.missile_frames = Some((hop_s * HZ, HZ));
                bolt.motion = Arc::new(crate::map_particles::castapi::Straight { dir, speed: hop_speed, range_s: hop_s });
                bolt.light = true;
                bolt.label = format!("Lightning Strike hop {}", i + 1);
                bolt.seed = Some(i as u32 + 1);
                units.push(bolt);
                // chain hop `sorceress_lightning_1` (Loop=1) flows through `cast` -> `host_cast_missiles`
                // with exact 3D placement and `hop_s` stop timer instead of leaking via `queue_travel`.
                elapsed += hop_s;
                let mut hit = EffectUnit::ground(&src.hit_plan, cast, *to, elapsed, src.hit_life_s);
                hit.motion = Arc::new(crate::map_particles::castapi::Fixed { dir });
                hit.hide_at_end = src.hit_hard_kill;
                hit.light = true;
                hit.label = format!("Lightning Strike hit {}", i + 1);
                hit.seed = Some(i as u32 + 1);
                units.push(hit);
            }
            println!(
                "906 amazon: Lightning Strike level {level}: {total_hits} max hits, {} chain hops ({} candidates in world), release {release:.3} s",
                hops.len(), candidates.len()
            );
            Ok(units)
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiple_shot_fan_follows_the_perpendicular_rule() {
        // east target 10 subtiles away: v = (10, 0) (no scale up), perpendicular (0, -10) halved to (0, -1)
        assert_eq!(perpendicular(scale_up([10, 0])), [0, -1]);
        // three arrows: first at target - p * 3 / 2 = target - (0, -1) (integer: -3 / 2 = -1)
        assert_eq!(fan([0, 0], [10, 0], 3), vec![[10, 1], [10, 0], [10, -1]]);
        // |v|^2 < 4: x4 (then 16 or more: no x2); 4 <= |v|^2 < 16: x2
        assert_eq!(scale_up([1, 0]), [4, 0]);
        assert_eq!(scale_up([1, 1]), [4, 4]);
        assert_eq!(scale_up([2, 1]), [4, 2]);
        assert_eq!(scale_up([2, 2]), [4, 4]);
        assert_eq!(scale_up([3, 3]), [3, 3]);
        // diagonal (5, 5): perpendicular (5, -5) -> (2, -2) -> (1, -1)
        assert_eq!(perpendicular([5, 5]), [1, -1]);
        assert_eq!(fan([0, 0], [5, 5], 2), vec![[4, 6], [5, 5]]);
        assert!(fan([0, 0], [5, 5], 0).is_empty());
        // the caster on the target: no perpendicular, every arrow at the target
        assert_eq!(fan([3, 3], [3, 3], 2), vec![[3, 3], [3, 3]]);
        assert_eq!(multiple_count(2, 1, 1), 2);
        assert_eq!(multiple_count(2, 1, 30), 24);
    }

    #[test]
    fn charged_strike_bolts_start_at_the_target() {
        use crate::map_particles::castapi::chargedbolt::PROGRAM;
        assert_eq!(strike_count(3, 5, 1), 3);
        assert_eq!(strike_count(3, 5, 5), 4);
        assert_eq!(strike_count(3, 5, 20), 7);
        let plan = ChargedPlan { skill_name: "Charged Strike".into(), level: 1, count: 3, missile: "chargedstrikebolt".into(), vel: 12, stored_vel: charged_bolt_velocity(12), range_frames: 98, lifetime_ticks: 77, light: Some(3), entity: "charged_bolt".into(), program: PROGRAM.into(), offset: [0.0, -0.25, 0.0] };
        let lanes = strike_lanes(&plan, [0, 0], [6, 2]);
        assert_eq!(lanes.len(), 3);
        for (i, l) in lanes.iter().enumerate() {
            assert_eq!(l.lane, i);
            assert_eq!(l.origin_cell, [6, 2]);
            assert_eq!(l.target_cell, [12, 4]);
        }
        // the seed low is the path target x + bolt index: different lanes take different paths
        assert_ne!(lanes[0].path.points, lanes[1].path.points);
        // point-blank strike (o == t): falls back one subtile along facing instead of withholding bolts
        let pb = strike_lanes_with_facing(&plan, [6, 2], [6, 2], [0.0, 0.0, 1.0]);
        assert_eq!(pb.len(), 3);
        assert_eq!(pb[0].origin_cell, [6, 2]);
        assert_eq!(pb[0].target_cell, [6, 3]);
    }

    #[test]
    fn javelin_trail_marks_each_new_subtile() {
        // 56.25 world/s = 1.125 subtiles per frame along +x from the centre of cell 0 (world x 1.0)
        let steps = trail_steps([1.0, 0.0, 1.0], [1.0, 0.0, 0.0], 56.25, 4);
        assert_eq!(steps, vec![(1, [1, 0]), (2, [2, 0]), (3, [3, 0]), (4, [5, 0])]);
        // slower than a subtile a frame: some frames enter no new subtile
        let slow = trail_steps([1.0, 0.0, 1.0], [1.0, 0.0, 0.0], 25.0, 4);
        assert_eq!(slow, vec![(1, [1, 0]), (3, [2, 0])]);
    }

    #[test]
    fn strafe_bounds_and_friendly_filter() {
        assert_eq!(strafe_bounds(4, 10, 1), (2, 4));
        assert_eq!(strafe_bounds(4, 10, 3), (2, 6));
        assert_eq!(strafe_bounds(4, 10, 7), (3, 10));
        assert_eq!(strafe_bounds(4, 10, 20), (7, 10));
        assert!(is_friendly_or_trap("dopplezon"));
        assert!(is_friendly_or_trap("valkyrie"));
        assert!(is_friendly_or_trap("act2hire"));
        assert!(is_friendly_or_trap("chargeboltsentry"));
        assert!(!is_friendly_or_trap("fallen1"));
        assert!(!is_friendly_or_trap("zombie1"));
    }

    #[test]
    fn lightning_strike_hits_and_chain_hops() {
        assert_eq!(lightning_strike_hits(2, 1, 1), 2);
        assert_eq!(lightning_strike_hits(2, 1, 3), 4);
        assert_eq!(lightning_strike_hits(2, 1, 20), 21);
        let cands = vec![(10, [0.0, 0.0, 0.0]), (20, [6.0, 0.0, 0.0]), (30, [14.0, 0.0, 0.0])];
        let hops = lightning_chain_hops([0.0, 0.0, 0.0], &cands, 40.0, 3);
        assert_eq!(hops.len(), 3);
        assert_eq!(hops[0], ([0.0, 0.0, 0.0], [6.0, 0.0, 0.0]));
        assert_eq!(hops[1], ([6.0, 0.0, 0.0], [14.0, 0.0, 0.0]));
        // Third hop bounces back to nearest != last (20 at x=6) once all are visited.
        assert_eq!(hops[2], ([14.0, 0.0, 0.0], [6.0, 0.0, 0.0]));
        // Solo target: no self-hop.
        assert!(lightning_chain_hops([0.0, 0.0, 0.0], &[(10, [0.0, 0.0, 0.0])], 40.0, 3).is_empty());
    }

    #[test]
    fn guided_arrow_bound_to_outcomes_defers_stop_to_server_contact() {
        use crate::map_particles::castapi::EffectMotion;
        use crate::map_particles::outcomes::{
            self, ClientOutcomeEvent, FLAG_LANDED, FLAG_STOPPED, FlightMeta, OWNER_MONSTER, OWNER_PLAYER, OwnerRef,
        };
        use d2r_game::missile_collision::{MissileTracer, UnknownPolicy, aim_to_cell_q12, cell_of, world_to_q16};

        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                outcomes::set_active(false);
            }
        }
        let _mm_lock = crate::map_particles::castapi::modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lock = outcomes::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _reset = Reset;
        outcomes::set_active(true);
        outcomes::set_local_player(Some(99));
        let owner = OwnerRef { kind: OWNER_PLAYER, id: 99 };
        let target = OwnerRef { kind: OWNER_MONSTER, id: 700 };

        let row = MissileRow {
            name: "guidedarrow".into(),
            id: 22,
            vel: 24,
            max_vel: 24,
            range: 60,
            collide_type: 3,
            collide_kill: true,
            size: 1,
            hit_sound: "arrow_hit".into(),
            ..Default::default()
        };
        let source = Arc::new(GuidedArrowSource {
            flight: empty_plan(GUIDED_ARROW, "Guided Arrow", "guidedarrow"),
            impact: None,
            row: row.clone(),
            reaim_ticks: 5,
            acquire_radius_hd: 30.0,
        });
        let launch = [10.0, 0.0, 10.0];
        let from = world_to_q16(launch[0], launch[2]);
        let dir_q12 = aim_to_cell_q12(from, cell_of(world_to_q16(50.0, 10.0)));
        let heading = guided_heading(dir_q12);
        let make_motion = |born_s: f64| -> GuidedArrowMotion {
            let handle = outcomes::register_flight(FlightMeta {
                owner,
                skill_id: GUIDED_ARROW as u16,
                missile_id: row.id as u16,
                origin_hd: [launch[0], launch[2]],
                dir_hd: [heading[0], heading[2]],
                speed_hd_per_s: 0.0,
                born_s,
                life_s: 2.4,
            });
            GuidedArrowMotion {
                source: source.clone(),
                grid: None,
                launch,
                outcome: handle,
                motion: Mutex::new(GuidedFlight {
                    tracer: MissileTracer::new(&row, from, dir_q12, None, UnknownPolicy::UseFlags),
                    samples: vec![GuidedSample { delta: [0.0; 3], heading }],
                    target: None,
                    ext_target: None,
                    ended: None,
                }),
            }
        };

        // 1. Does not stop locally while outcomes is active, then stops with HitSound on STOPPED | LANDED.
        let _ = crate::map_particles::castapi::take_hit_events();
        let motion = make_motion(300.0);
        outcomes::push_events_at(
            300.0,
            &[ClientOutcomeEvent::Launch {
                guid: 9301,
                owner,
                skill_id: GUIDED_ARROW as u16,
                missile_id: 22,
                origin_hd: [10.0, 10.0],
                dir_hd: [1.0, 0.0],
                pierce_budget: 0,
            }],
        );
        motion.advance_to(0.4);
        assert_eq!(motion.end_s(), None, "must not stop locally when outcomes is active");

        let (delta, _) = motion.path(0.4);
        let cur_hd = [launch[0] + delta[0], launch[2] + delta[2]];
        outcomes::push_events_at(
            300.4,
            &[ClientOutcomeEvent::Contact {
                guid: 9301,
                target,
                cell_hd: cur_hd,
                flags: FLAG_STOPPED | FLAG_LANDED,
            }],
        );
        motion.advance_to(0.44);
        assert!(motion.end_s().is_some(), "must stop on Contact(STOPPED)");
        let sounds: Vec<_> = crate::map_particles::castapi::take_hit_events()
            .into_iter()
            .filter(|e| e.skill == "Guided Arrow")
            .collect();
        assert_eq!(sounds.len(), 1);

        // 2. Silent STOPPED (!LANDED && !EXPLODE) stops without emitting HitSound.
        let silent = make_motion(301.0);
        outcomes::push_events_at(
            301.0,
            &[ClientOutcomeEvent::Launch {
                guid: 9302,
                owner,
                skill_id: GUIDED_ARROW as u16,
                missile_id: 22,
                origin_hd: [10.0, 10.0],
                dir_hd: [1.0, 0.0],
                pierce_budget: 0,
            }],
        );
        silent.advance_to(0.2);
        let (sdelta, _) = silent.path(0.2);
        outcomes::push_events_at(
            301.2,
            &[ClientOutcomeEvent::Contact {
                guid: 9302,
                target,
                cell_hd: [launch[0] + sdelta[0], launch[2] + sdelta[2]],
                flags: FLAG_STOPPED,
            }],
        );
        silent.advance_to(0.24);
        assert!(silent.end_s().is_some(), "must stop on silent Contact(STOPPED)");
        let silent_sounds: Vec<_> = crate::map_particles::castapi::take_hit_events()
            .into_iter()
            .filter(|e| e.skill == "Guided Arrow")
            .collect();
        assert!(silent_sounds.is_empty(), "silent stop must not emit HitSound: {silent_sounds:?}");

        // 3. Rebased born_s after an idle gap binds via EffectMotion::update_outcome_born.
        let delayed = make_motion(302.0);
        outcomes::push_events_at(
            310.0,
            &[ClientOutcomeEvent::Launch {
                guid: 9303,
                owner,
                skill_id: GUIDED_ARROW as u16,
                missile_id: 22,
                origin_hd: [10.0, 10.0],
                dir_hd: [1.0, 0.0],
                pierce_budget: 0,
            }],
        );
        delayed.update_outcome_born(310.02);
        delayed.advance_to(0.2);
        let (ddelta, _) = delayed.path(0.2);
        outcomes::push_events_at(
            310.22,
            &[ClientOutcomeEvent::Contact {
                guid: 9303,
                target,
                cell_hd: [launch[0] + ddelta[0], launch[2] + ddelta[2]],
                flags: FLAG_STOPPED | FLAG_LANDED,
            }],
        );
        delayed.advance_to(0.24);
        assert!(delayed.end_s().is_some(), "rebased GuidedArrowMotion must bind and stop");
        let rebased_sounds: Vec<_> = crate::map_particles::castapi::take_hit_events()
            .into_iter()
            .filter(|e| e.skill == "Guided Arrow")
            .collect();
        assert_eq!(rebased_sounds.len(), 1);
    }
}

#[cfg(test)]
mod installed_plans {
    /// Each Amazon / Assassin port plans
    /// from the installed files through `class_plans`.
    #[test]
    #[ignore = "requires installed game files (D2R_GAME_FILES)"]
    fn installed_ports_plan() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|error| error.to_string());
        let plans: std::collections::BTreeMap<u32, Result<crate::map_particles::cast::MissilePlan, String>> =
            crate::classfx::class_plans(&read, false).into_iter().collect();
        let mut bad = Vec::new();
        for id in [12, 14, 15, 22, 24, 25, 26, 34, 251, 256, 266] {
            match plans.get(&id) {
                Some(Ok(p)) => println!("installed skill {id}: {} -> {} (+ {} subs)", p.missile, p.program, p.subs.len()),
                Some(Err(e)) => bad.push(format!("{id}: {e}")),
                None => bad.push(format!("{id}: no plan")),
            }
        }
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    #[ignore = "requires installed game files (D2R_GAME_FILES)"]
    fn inspect_amazon_tables() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|error| error.to_string());
        let missiles = super::tsv_rows(&read(super::MISSILES_TXT).unwrap());
        let map = super::json_of(&read, super::MISSILES_JSON).unwrap();
        for (m, skill) in [
            ("immolationfire", "Immolation Arrow"),
            ("firewall", "Immolation Arrow"),
            ("firesmall", "Immolation Arrow"),
            ("firemedium", "Immolation Arrow"),
            ("furylightning", "Lightning Fury"),
            ("explodingarrowexp", "Exploding Arrow"),
            ("freezingarrowexp1", "Freezing Arrow"),
        ] {
            let ep = super::cast::entity_program(&read, &map, m, skill);
            println!("EP {m:20} ({skill}): {ep:?}");
        }
        for m in ["poisonjavcloud", "plaguejavcloud"] {
            if let Some(r) = missiles.iter().find(|r| super::text(r, "Missile") == m) {
                println!("CLOUD {m}: CltParam1={} CltParam2={} Range={} pCltDo={}", super::text(r, "CltParam1"), super::text(r, "CltParam2"), super::text(r, "Range"), super::text(r, "pCltDoFunc"));
            }
        }
        // Check overlay_effects plans for cast_innersight (47), innersight (48), cast_slowmissiles (49), valkyriestart (165), valkyrie (166)
        let ov_plans = crate::map_particles::cast::unit_overlay_plans_test(&read);
        for (k, r) in &ov_plans {
            let id = k - 0x1100_0000;
            if matches!(id, 47 | 48 | 49 | 165 | 166) {
                println!("OVPLAN {id}: {:?}", r.as_ref().map(|p| (&p.missile, &p.program, p.range_frames)));
                assert!(r.is_ok(), "overlay {id} failed: {r:?}");
            }
        }
        // Check dopplezon & valkyrie hireling/summon clip loading
        for id in ["dopplezon", "valkyrie"] {
            let res = crate::map_cows::test_load_summon_clips(&read, id);
            println!("SUMMON {id}: {res:?}");
            assert!(res.is_ok(), "summon {id} failed: {res:?}");
        }
        // Check Immolation Arrow (27) has immolationfire WallHit sub & Lightning Fury (35) has furylightning WallHit sub
        let all_plans: std::collections::BTreeMap<u32, Result<crate::map_particles::cast::MissilePlan, String>> =
            crate::classfx::class_plans(&read, false).into_iter().collect();
        let immo = all_plans.get(&27).and_then(|r| r.as_ref().ok()).expect("Immolation Arrow plan");
        assert!(immo.subs.iter().any(|s| s.plan.missile == "immolationfire"), "Immolation Arrow missing immolationfire sub: {:?}", immo.subs.iter().map(|s| &s.plan.missile).collect::<Vec<_>>());
        println!("IMMO27 subs: {:?}", immo.subs.iter().map(|s| (&s.plan.missile, &s.plan.program)).collect::<Vec<_>>());
        let fury = all_plans.get(&35).and_then(|r| r.as_ref().ok()).expect("Lightning Fury plan");
        assert!(fury.subs.iter().any(|s| s.plan.missile == "furylightning"), "Lightning Fury missing furylightning sub: {:?}", fury.subs.iter().map(|s| &s.plan.missile).collect::<Vec<_>>());
        assert!(fury.subs.iter().any(|s| s.plan.missile == "lightning"), "Lightning Fury missing lightning hit sub: {:?}", fury.subs.iter().map(|s| &s.plan.missile).collect::<Vec<_>>());
        println!("FURY35 subs: {:?}", fury.subs.iter().map(|s| (&s.plan.missile, &s.plan.program)).collect::<Vec<_>>());
    }

    #[test]
    #[ignore = "requires installed game files (D2R_GAME_FILES)"]
    fn safe_arrow_and_amazon_batch() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|error| error.to_string());
        // Verify Safe_arrow.particles (skills 6 Magic Arrow and 22 Guided Arrow) plans and ticks cleanly!
        let plan6 = crate::map_particles::cast::plan(&read, 6).expect("Magic Arrow (6) plan");
        let plan20 = crate::map_particles::cast::plan(&read, 20).expect("Lightning Bolt (20) plan");
        let all_plans: std::collections::BTreeMap<u32, Result<crate::map_particles::cast::MissilePlan, String>> =
            crate::classfx::class_plans(&read, false).into_iter().collect();
        let plan22 = all_plans.get(&22).expect("Guided Arrow (22) registered").as_ref().expect("Guided Arrow (22) plan");
        let plan24 = all_plans.get(&24).expect("Charged Strike (24) registered").as_ref().expect("Charged Strike (24) plan");
        let plan25 = all_plans.get(&25).expect("Plague Javelin (25) registered").as_ref().expect("Plague Javelin (25) plan");
        println!("SKILL 6 : {} -> {} subs={:?}", plan6.missile, plan6.program, plan6.subs.iter().map(|s| &s.plan.missile).collect::<Vec<_>>());
        println!("SKILL 22: {} -> {} subs={:?}", plan22.missile, plan22.program, plan22.subs.iter().map(|s| &s.plan.missile).collect::<Vec<_>>());
        println!("SKILL 20: {} -> {} subs={:?}", plan20.missile, plan20.program, plan20.subs.iter().map(|s| &s.plan.missile).collect::<Vec<_>>());
        println!("SKILL 24: {} -> {} subs={:?}", plan24.missile, plan24.program, plan24.subs.iter().map(|s| &s.plan.missile).collect::<Vec<_>>());
        println!("SKILL 25: {} -> {} subs={:?}", plan25.missile, plan25.program, plan25.subs.iter().map(|s| &s.plan.missile).collect::<Vec<_>>());
        assert!(plan20.subs.iter().any(|s| s.plan.missile == "lightning"), "Lightning Bolt (20) missing lightning hit sub");
        assert!(plan24.subs.iter().any(|s| s.plan.missile == "lightning"), "Charged Strike (24) missing lightning hit sub");
        // Actually run Safe_arrow.particles through d2r_particles with the EffectFlight owner pose + velocity (mask 19)!
        let safe_bytes = read(&plan6.program).expect("read Safe_arrow.particles");
        let safe_prog = std::sync::Arc::new(d2r_particles::pvm::EffectProgram::bind(&safe_bytes).expect("bind Safe_arrow.particles"));
        let cap_plans = d2r_particles::pvm::capture::plan(&safe_prog).expect("capture plan");
        let cfg = d2r_particles::pvm::InstanceConfig {
            seed: d2r_particles::pvm::SeedPolicy::Native { root_word: 1 },
            slot_rule: d2r_particles::pvm::SlotRule::Native,
            allow_reference_stubs: true,
            native_axes: true,
            missile_frames: Some((plan6.range_frames, super::HZ)),
            ..Default::default()
        };
        let mut inst = d2r_particles::pvm::EffectInstance::new(safe_prog.clone(), cfg).expect("new Safe_arrow instance");
        let mut max_x = 0.0f32;
        for f in 0..30 {
            let x = f as f32 * 1.25;
            inst.set_owner_pose([x, 4.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
            inst.set_owner_velocity([75.0, 0.0, 0.0]);
            inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("Safe_arrow tick {f} failed: {e:?}"));
            if f == 20 {
                for (li, lp) in cap_plans.iter().enumerate() {
                    let Some(pos_slot) = lp.inputs.iter().find(|i| i.semantic == 0).and_then(|i| i.slot) else { continue };
                    let pool = &inst.pools[li];
                    let ec = pool.ext_count;
                    for (pi, p) in pool.particles.iter().enumerate() {
                        if !p.is_dead() {
                            max_x = max_x.max(f32::from_bits(pool.ext[pi * ec + pos_slot as usize].l[0]));
                        }
                    }
                }
            }
        }
        assert!(max_x > 24.0, "Safe_arrow particles did not follow moving owner (max_x={max_x})");
        // Verify Guided Arrow open-space tracer (connected client: grid=None) flies instead of hitting OutsideGrid on tick 1.
        let mbytes = read(super::MISSILES_TXT).unwrap();
        let g_row = d2r_game::missile_collision::MissileRow::find(&d2r_game::skills::Tsv::parse(&mbytes), "guidedarrow").unwrap();
        let from = d2r_game::missile_collision::world_to_q16(1000.0, 1000.0);
        let dir = d2r_game::missile_collision::aim_to_cell_q12(from, d2r_game::missile_collision::cell_of(d2r_game::missile_collision::world_to_q16(1040.0, 1000.0)));
        let mut tracer = d2r_game::missile_collision::MissileTracer::new(&g_row, from, dir, None, d2r_game::missile_collision::UnknownPolicy::UseFlags);
        for _ in 0..15 {
            assert!(matches!(super::tick_guided(&mut tracer, None, None), d2r_game::missile_collision::TickOutcome::Moving(_)));
        }
        let end_w = d2r_game::missile_collision::q16_to_world(tracer.pos);
        assert!(end_w[0] - 1000.0 > 30.0, "Guided Arrow open-space flight did not advance: {end_w:?}");
        // Verify Fend (30), Jab (10), Impale (19) resolve clips in equip for 1ht and 2ht!
        let sm: serde_json::Value = serde_json::from_slice(&read("data/hd/character/player/amazon/amazon_state_machine.json").unwrap()).unwrap();
        let plrmode = super::tsv_rows(&read("data/global/excel/plrmode.txt").unwrap());
        for (id, mode, fam) in [(10, "SQ", "1ht"), (10, "SQ", "2ht"), (19, "SQ", "1ht"), (19, "SQ", "2ht"), (30, "SQ", "1ht"), (30, "SQ", "2ht")] {
            let act = crate::equip::skill_action(&sm, &plrmode, id, mode, fam);
            println!("EQUIP skill {id} ({fam}): {act:?}");
            assert!(act.is_ok(), "skill {id} ({fam}) withheld: {act:?}");
        }
    }
}
