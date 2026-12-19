//! enchant (monfx part 2):
//! the missiles of the fire / lightning / cold enchanted unique-monster mods, drawn from the original programs.
//!
//! # SOURCE rules (D2MOO 2eef3a65, MIT, `MonsterUnique.cpp` sha256 1fc971e9..., `SkillSor.cpp`, `Skills.cpp`,
//! `Event.cpp`; fetched to `.local/research/d2moo/`)
//! - The unit's umods run callbacks by table column (`MONSTERUNIQUE_ExecuteUModCallbacks`): 1 = mode change, 2 = the
//!   MONUMOD event, 4 = damaged. `bUnique` = the unit's type flag MONTYPEFLAG_UNIQUE (0x08).
//! - Fire enchanted (monumod 9): mode change to DEATH (unique) -> MONUMOD event at game frame + 4.
//! - Lightning enchanted (17): mode change to GETHIT (unique) -> MONUMOD event at + 2; damaged while not in GETHIT
//!   -> `CastLightUniqueMissile` at once (column 4, `CastLightUniqueMissileIfNotGetHit`).
//! - Cold enchanted (18): mode change to DEATH and (unique or umod != 18) -> MONUMOD event at + 4.
//! - A MONUMOD event runs column 2 of **every** umod of the unit (`EVENT_ScheduleTimer` adds a timer per call, no
//!   replacement): 9 -> `CastCorpseExplode` (no unique check), 17 -> `CastLightUniqueMissile`, 18 ->
//!   `CastColdUniqueMissile` (unique only). D2R equivalence of the event table UNVERIFIED (D2MOO reconstruction).
//! - `CastCorpseExplode`: missile `monstercorpseexplode` at the unit position (`SKILLS_CreateMissileAtOffset`).
//! - `CastLightUniqueMissile` (unique): skipped within 10 game frames of the unit's last cast; else 8 missiles
//!   `lightunique` with the Charged Bolt initializer: targets = the unit cell + (0,-1), (1,0), (0,1), (-1,0), two per
//!   target with init argument j = 0, 1 (`SKILLS_MissileInit_ChargedBolt`: lifetime min(frames, 77), path seed low =
//!   j + the first path point x, PATHTYPE_CHARGEDBOLT): the approved sorclight Charged Bolt path and motion port.
//! - `CastColdUniqueMissile` (unique): `SKILLS_CreateMissileRing` of `coldunique`: 64 missiles along the ring offset
//!   tables, velocity = the `frostnova` row Vel (flag 4).
//! - Programs: missiles.json -> `corpse_explode_guts` (vfx_corpse_explosion), `frost_nova` (fx_ice_frost_nova, local Y
//!   1), `charged_bolt` (ChragedBolt, local Y -0.25), through the cast plan builders (SOURCE tables).
//!
//! # Host policies and open items
//! - HOST POLICY clock: the game frame = floor(cast clock x 25); the event fires on the first frame at or after it.
//! - HOST POLICY mode: the monster unit mode (`UnitMode::Death` / `GetHit`); a unit first seen already dying
//!   schedules nothing. The first lightning cast of a unit is never locked out (the classic last frame starts at 0).
//! - HOST POLICY place: the unit position when the event fires (ground height), facing the unit facing.
//! - HOST POLICY particle seeds of the bolts: lane i x 2 + j + 1 (the approved Charged Bolt rule lane + 1).
//! - Visuals only: the damage (corpse explosion maxHP x MonsterCEDmgPercent, bolt / ring damage), the hit tests, the
//!   ring's per-missile collision and the travel sounds are NOT ported (UNRESOLVED; damage belongs to the monster
//!   damage seam).
//! - Which units are enchanted, in this order: [`set_enchant`] (monster seam, minions with
//!   [`super::superunique::Tables::minion_enchant`]); the unit class (monfx part 3): a
//!   `UnitClass::SuperUnique(hcIdx)` unit gets its superuniques.txt spawn umods, Blood Raven 12 + 22 (SOURCE
//!   rules in superunique); then the HOST TEST switch `D2R_MONFX_ENCHANT_TEST=9,17,18` (every other unit
//!   as a unique with these umods; default off; for proofs only). monster spawns no superunique yet.
//! - Damaged column: monster `Hit` events (own event cursor) and [`damaged`]; the mode before the hit = the
//!   unit mode of the previous frame (HOST POLICY).
//! - Off: `D2R_MONFX_ENCHANT=0`.
//! - monfx part 5: umod 7 (curse) on column 3 (successful hit = monster `PlayerAttacked`, same cursor) draws
//!   the Amplify Damage state on the character ([`super::curse`], off `D2R_MONFX_CURSE=0`).
//!
//! New work: no approval fixture covers a monster enchant. Human approval: none.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use super::super::cast::{explosion_plan, int, json_of, tsv_rows, missile_unit_plan, Creation, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT};
use super::chargedbolt::{cell_centre_world, charged_bolt_velocity, world_cell, ChargedLane, ChargedMotion, ChargedPlan, LIFETIME_CAP};
use super::{Fixed, EffectMotion, Straight, EffectUnit};
use crate::map_particles::diablo::{classic_subtiles_per_frame, ring_dir, CLASSIC_HZ, RING_X};

/// Off switch of the enchant effects.
pub const OFF_ENV_ENCHANT: &str = "D2R_MONFX_ENCHANT";
/// HOST TEST switch: comma-separated monumod ids every unit without its own entry gets (as a unique).
pub const TEST_ENV_ENCHANT: &str = "D2R_MONFX_ENCHANT_TEST";
/// monumod.txt ids (SOURCE).
pub const UMOD_FIRE: u8 = 9;
pub const UMOD_LIGHT: u8 = 17;
pub const UMOD_COLD: u8 = 18;
/// Act II Scarab Lightning Beetle innate charged-bolt burst on hit (monumod.txt row 20 `scarab`).
pub const UMOD_SCARAB: u8 = 20;
/// MONUMOD event delays after the mode change (game frames, SOURCE).
pub const DEATH_DELAY: u32 = 4;
pub const GETHIT_DELAY: u32 = 2;
/// `CastLightUniqueMissile` lockout (game frames, SOURCE).
pub const LIGHT_LOCKOUT: u64 = 10;
/// Target offsets of the lightning bolts (subtiles, SOURCE), two bolts each.
pub const LIGHT_TARGETS: [[i32; 2]; 4] = [[0, -1], [1, 0], [0, 1], [-1, 0]];
/// The enchant missiles (missiles.txt rows, SOURCE).
pub const CORPSE_MISSILE: &str = "monstercorpseexplode";
pub const COLD_MISSILE: &str = "coldunique";
pub const LIGHT_MISSILE: &str = "lightunique";
/// The ring velocity row (`DATATBLS_GetMissileVelocityFromMissilesTxt(MISSILE_FROSTNOVA, 0)`).
pub const RING_VEL_ROW: &str = "frostnova";
/// Plan keys: base + missiles.txt *ID.
pub const ENCHANT_KEY_BASE: u32 = 0x1160_d000;

pub fn enchant_on() -> bool {
    std::env::var(OFF_ENV_ENCHANT).map_or(true, |v| v != "0")
}

/// The umods of one unit and its MONTYPEFLAG_UNIQUE bit.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Enchant {
    pub umods: Vec<u8>,
    pub unique: bool,
}

/// The unit mode as the umod callbacks see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Death,
    GetHit,
    Other,
}

/// A column-2 / column-4 cast.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cast {
    CorpseExplode,
    LightBolts,
    ColdRing,
}

/// Column 1 (mode change): the MONUMOD event delays it schedules, one per scheduling umod (SOURCE).
pub fn mode_events(e: &Enchant, mode: Mode) -> Vec<u32> {
    let mut out = Vec::new();
    for &u in &e.umods {
        match (u, mode) {
            (UMOD_FIRE, Mode::Death) if e.unique => out.push(DEATH_DELAY),
            (UMOD_LIGHT, Mode::GetHit) if e.unique => out.push(GETHIT_DELAY),
            (UMOD_SCARAB, Mode::GetHit) => out.push(GETHIT_DELAY),
            // `(bUnique || nUMod != 18)`: nUMod is 18 here, so unique only.
            (UMOD_COLD, Mode::Death) if e.unique || u != UMOD_COLD => out.push(DEATH_DELAY),
            _ => {}
        }
    }
    out
}

/// Column 2 (the MONUMOD event): the casts of every umod in umod order (SOURCE). The lightning lockout is applied by
/// the caller ([`LightLock`]).
pub fn event_casts(e: &Enchant) -> Vec<Cast> {
    e.umods
        .iter()
        .filter_map(|&u| match u {
            UMOD_FIRE => Some(Cast::CorpseExplode),
            UMOD_LIGHT if e.unique => Some(Cast::LightBolts),
            UMOD_SCARAB => Some(Cast::LightBolts),
            UMOD_COLD if e.unique => Some(Cast::ColdRing),
            _ => None,
        })
        .collect()
}

/// Column 4 (damaged): lightning enchanted (unique) or Scarab beetle (any rank) casts unless in GETHIT (SOURCE).
pub fn damaged_casts(e: &Enchant, mode: Mode) -> Vec<Cast> {
    if mode != Mode::GetHit
        && ((e.unique && e.umods.contains(&UMOD_LIGHT)) || e.umods.contains(&UMOD_SCARAB))
    {
        vec![Cast::LightBolts]
    } else {
        Vec::new()
    }
}

/// The per-unit lightning lockout (`dwDurielFlag` = the last cast frame).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LightLock {
    pub last: Option<u64>,
}
impl LightLock {
    /// True when the bolts fire at `frame` (and records it); false within [`LIGHT_LOCKOUT`] frames.
    pub fn try_fire(&mut self, frame: u64) -> bool {
        if let Some(l) = self.last {
            if frame.abs_diff(l) < LIGHT_LOCKOUT {
                return false;
            }
        }
        self.last = Some(frame);
        true
    }
}

/// The 8 bolts: (target index i, init argument j, origin cell, target cell), in creation order (SOURCE).
pub fn light_targets(origin_cell: [i32; 2]) -> Vec<(usize, usize, [i32; 2])> {
    let mut out = Vec::new();
    for (i, o) in LIGHT_TARGETS.iter().enumerate() {
        for j in 0..2 {
            out.push((i, j, [origin_cell[0] + o[0], origin_cell[1] + o[1]]));
        }
    }
    out
}

/// The loaded enchant plans.
#[derive(Clone, Debug)]
pub struct EnchantPlans {
    pub corpse: MissilePlan,
    pub cold: MissilePlan,
    /// The Charged Bolt chain of `lightunique` (approved sorclight path and motion).
    pub light: ChargedPlan,
    pub light_plan: MissilePlan,
}

static PLANS: Mutex<Option<Arc<EnchantPlans>>> = Mutex::new(None);
/// monfx part 5: the curse umod chain ([`super::curse`]).
static CURSE: Mutex<Option<Arc<super::curse::Curse>>> = Mutex::new(None);
/// monfx part 3: superuniques.txt / monumod.txt rows for the entries by unit class.
static TABLES: Mutex<Option<Arc<super::superunique::Tables>>> = Mutex::new(None);

fn row<'a>(missiles: &'a [BTreeMap<String, String>], name: &str) -> Result<&'a BTreeMap<String, String>, String> {
    missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some(name)).ok_or(format!("missiles.txt has no row {name}"))
}

/// The three plans from the installed tables (keys [`ENCHANT_KEY_BASE`] + *ID).
pub fn load_plans(read: Read) -> Result<(EnchantPlans, Vec<u32>), String> {
    let missiles = tsv_rows(&read(MISSILES_TXT)?);
    let map = json_of(read, MISSILES_JSON)?;
    let key = |name: &str| -> Result<u32, String> { Ok(ENCHANT_KEY_BASE + int(row(&missiles, name)?, "*ID").unwrap_or(0).max(0) as u32) };
    let (kc, kd, kl) = (key(CORPSE_MISSILE)?, key(COLD_MISSILE)?, key(LIGHT_MISSILE)?);
    let corpse = explosion_plan(read, &map, &missiles, CORPSE_MISSILE, kc, "enchant fire enchanted corpse explosion")?;
    let mut cold = missile_unit_plan(read, &map, row(&missiles, COLD_MISSILE)?, kd, "enchant cold enchanted ring", Creation::Ring, 0)?;
    // Flag 4: the velocity is the frostnova row's Vel (level 0: no VelLev term).
    let ring_vel = int(row(&missiles, RING_VEL_ROW)?, "Vel").filter(|v| *v > 0).ok_or("missiles.txt frostnova has no Vel")?;
    cold.vel = ring_vel;
    cold.subtiles_per_frame = classic_subtiles_per_frame(ring_vel);
    cold.speed_world_per_s = cold.subtiles_per_frame * 2.0 * CLASSIC_HZ;
    let lrow = row(&missiles, LIGHT_MISSILE)?;
    let light_plan = missile_unit_plan(read, &map, lrow, kl, "enchant lightning enchanted bolts", Creation::Single, 0)?;
    // lightunique has no VelLev: the missile level (max(level / 2, 1)) does not change the motion.
    let vel = int(lrow, "Vel").unwrap_or(0);
    let range_frames = int(lrow, "Range").unwrap_or(0);
    let light = ChargedPlan {
        skill_name: light_plan.skill_name.clone(),
        level: 1,
        count: 8,
        missile: LIGHT_MISSILE.into(),
        vel,
        stored_vel: charged_bolt_velocity(vel),
        range_frames,
        lifetime_ticks: (range_frames.max(0) as u32).min(LIFETIME_CAP),
        light: int(lrow, "Light"),
        entity: light_plan.entity.clone(),
        program: light_plan.program.clone(),
        offset: light_plan.offset,
    };
    Ok((EnchantPlans { corpse, cold, light, light_plan }, vec![kc, kd, kl]))
}

/// The enchant plans (packed and bound with the casts); `print`: console line
/// and the plans kept for [`enchant_frame`] (start only).
pub fn enchant_plans(read: Read, print: bool) -> Vec<(u32, std::result::Result<MissilePlan, String>)> {
    if !enchant_on() {
        if print {
            println!("906 monfx enchant effects off ({OFF_ENV_ENCHANT}=0)");
        }
        return Vec::new();
    }
    match load_plans(read) {
        Ok((p, keys)) => {
            if print {
                println!(
                    "906 monfx enchant plans: {} -> {} (Range {}), {} -> {} x64 ring vel {} (frostnova Vel, Range {}), {} -> {} x8 Charged Bolt paths (lifetime {}); {}",
                    p.corpse.missile, p.corpse.program, p.corpse.range_frames, p.cold.missile, p.cold.program, p.cold.vel, p.cold.range_frames, p.light.missile, p.light.program, p.light.lifetime_ticks, ENCHANT_POLICY
                );
                if let Ok(mut g) = PLANS.lock() {
                    *g = Some(Arc::new(p.clone()));
                }
                // monfx part 3: superunique / boss rows (a unit's class names its umods).
                match super::superunique::Tables::load(read) {
                    Ok(t) => {
                        println!("906 monfx enchant: {} superunique rows, umods by unit class (superunique Mod1..3 + questmod, Blood Raven 12 + 22; SOURCE D2MOO D2GAME_SpawnSuperUnique / BOSSES_AssignUMod)", t.rows.len());
                        if let Ok(mut g) = TABLES.lock() {
                            *g = Some(Arc::new(t));
                        }
                    }
                    Err(e) => println!("906 monfx enchant: superunique rows WITHHELD ({e}); only set_enchant / the test switch enchant units"),
                }
            }
            let mut out = vec![(keys[0], Ok(p.corpse)), (keys[1], Ok(p.cold)), (keys[2], Ok(p.light_plan))];
            // monfx part 5: the curse umod overlays (packed and bound with the enchant plans).
            if super::curse::curse_on() {
                match super::curse::load_curse(read) {
                    Ok(c) => {
                        out.extend(super::curse::curse_plans(&c).into_iter().map(|(k, p)| (k, Ok(p))));
                        if print {
                            println!(
                                "906 monfx curse: umod {} -> {} ({}) -> state {} -> overlay1 {} -> {}, castoverlay {}; auralencalc {} (lvl 1 = {} frames) (SOURCE)",
                                super::curse::UMOD_CURSE, super::curse::CURSE_SKILL, c.skill_id, c.state, c.overlay.overlay, c.overlay.program,
                                c.hit.as_ref().map_or("none".to_string(), |h| format!("{} -> {}", h.overlay, h.program)), c.len_calc.formula, c.frames(1)
                            );
                            if let Ok(mut g) = CURSE.lock() {
                                *g = Some(Arc::new(c));
                            }
                        }
                    }
                    Err(e) => {
                        if print {
                            println!("906 monfx curse WITHHELD ({e})");
                        }
                    }
                }
            } else if print {
                println!("906 monfx curse off ({}=0)", super::curse::OFF_ENV_CURSE);
            }
            out
        }
        Err(e) => {
            if print {
                println!("906 monfx enchant effects WITHHELD ({e})");
            }
            vec![(ENCHANT_KEY_BASE, Err(format!("enchant: {e}")))]
        }
    }
}

pub const ENCHANT_POLICY: &str = "monfx enchant: D2MOO MonsterUnique umod callbacks (fire 9 death +4 -> monstercorpseexplode; lightning 17 gethit +2 / damaged -> 8 lightunique Charged Bolt paths, 10-frame lockout; cold 18 death +4 -> 64 coldunique ring at frostnova Vel; every MONUMOD event runs all umods: SOURCE, D2R equivalence UNVERIFIED); clock floor(cast clock x 25), place = unit position at the event (HOST POLICY); visuals only, damage / hits / sounds NOT ported (UNRESOLVED); new work, human approval none; D2R_MONFX_ENCHANT=0 off";

static ENCHANTED: Mutex<BTreeMap<u64, Enchant>> = Mutex::new(BTreeMap::new());

/// monster seam: the umods of a spawned unique / champion / minion (`unique` = MONTYPEFLAG_UNIQUE).
pub fn set_enchant(unit: u64, e: Enchant) {
    if let Ok(mut g) = ENCHANTED.lock() {
        g.insert(unit, e);
    }
}

static DAMAGED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// monster damage seam: the unit took damage (column 4).
pub fn damaged(unit: u64) {
    if let Ok(mut g) = DAMAGED.lock() {
        if g.len() < 256 {
            g.push(unit);
        }
    }
}

fn test_enchant() -> Option<Enchant> {
    let v = std::env::var(TEST_ENV_ENCHANT).ok()?;
    let umods: Vec<u8> = v.split(',').filter_map(|s| s.trim().parse().ok()).collect();
    (!umods.is_empty()).then_some(Enchant { umods, unique: true })
}

#[derive(Default)]
struct State {
    modes: BTreeMap<u64, Mode>,
    locks: BTreeMap<u64, LightLock>,
    /// (unit, due game frame).
    pending: Vec<(u64, u64)>,
    counts: BTreeMap<Cast, u64>,
    printed: Vec<Cast>,
    failures: u64,
    /// monster event cursor (`Hit` events = the damaged column, monfx part 3).
    cursor: u64,
    /// Entries taken from the unit class (superunique / boss rows), counted by monstats.
    by_class: BTreeMap<String, u64>,
    /// monfx part 5: `PlayerAttacked` count per unit (the roll input), the clock end of the drawn curse overlay,
    /// curses applied and refreshes (hit overlay only).
    attacks: BTreeMap<u64, u64>,
    curse_until: f64,
    curses: u64,
    refreshes: u64,
}
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn mode_of(m: crate::map_units::UnitMode) -> Mode {
    use crate::map_units::UnitMode as M;
    match m {
        M::Death => Mode::Death,
        M::GetHit | M::Knockback => Mode::GetHit,
        _ => Mode::Other,
    }
}

/// The program units of one cast at `at` (ground), facing `dir`.
pub fn cast_units(p: &EnchantPlans, cast: Cast, at: [f32; 3], dir: [f32; 3], label: &str) -> Vec<EffectUnit> {
    let base = |plan: &MissilePlan, motion: Arc<dyn EffectMotion>, life: f32, running: bool, seed: Option<u32>, name: String| EffectUnit {
        missile: None,
        program: plan.program.clone(),
        anchor: at,
        delay_s: 0.0,
        life_s: life,
        offset: plan.offset,
        track: None,
        missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
        motion,
        running_for_life: running,
        hide_at_end: false,
        light: plan.light.is_some(),
        label: name,
        host_ints: Vec::new(),
        seed,
        policies: Vec::new(),
        model_missile: false,
    };
    match cast {
        Cast::CorpseExplode => vec![base(&p.corpse, Arc::new(Fixed { dir }), p.corpse.range_s(), true, None, format!("{label} corpse explosion"))],
        Cast::ColdRing => (0..RING_X.len())
            .map(|i| base(&p.cold, Arc::new(Straight { dir: ring_dir(i), speed: p.cold.speed_world_per_s, range_s: p.cold.range_s() }), p.cold.range_s(), false, None, format!("{label} cold ring {i}")))
            .collect(),
        Cast::LightBolts => {
            let o = world_cell(at);
            let anchor = cell_centre_world(o, at[1]);
            light_targets(o)
                .into_iter()
                .map(|(i, j, t)| {
                    let lane = ChargedLane::new(&p.light, j, o, t);
                    let target = cell_centre_world(t, at[1]);
                    let mut u = base(&p.light_plan, Arc::new(ChargedMotion::new(lane.clone(), anchor, target)), lane.life_s(), false, Some((i * 2 + j) as u32 + 1), format!("{label} lightning bolt {i}.{j}"));
                    u.anchor = anchor;
                    u.missile_frames = Some(p.light.missile_frames());
                    u
                })
                .collect()
        }
    }
}

/// What the enchant rules read of a unit, for a registry unit
/// and for an external unit (a game server's monster, `map_external_units`). An external unit is enchanted only
/// by [`set_enchant`] (its server's `0xAC` umods); its class reads Normal, so no superunique row adds umods.
struct View {
    monstats: String,
    class: crate::map_units::UnitClass,
    mode: crate::map_units::UnitMode,
    facing: f32,
    pos: [f32; 3],
}

fn view(id: u64) -> Option<View> {
    if let Some(u) = crate::map_units::unit(id) {
        return Some(View { monstats: u.monstats, class: u.class, mode: u.mode, facing: u.facing, pos: u.pos });
    }
    let key = crate::map_external_units::external_key(id)?;
    crate::map_external_units::with_external_units(|s| {
        let u = s.get(key)?;
        Some(View { monstats: u.monstats.clone(), class: crate::map_units::UnitClass::Normal, mode: u.mode, facing: u.facing?, pos: u.pos })
    })
}

/// Scene HOOK, every frame after the casts of the tick: mode changes of enchanted units schedule the MONUMOD events;
/// due events and damaged notes start the casts (castapi units via `CastFx::equipment_fx`).
pub fn enchant_frame(s: &mut super::super::ParticleStreamer, root_path: &std::path::Path, clock_s: f64) {
    if !enchant_on() {
        return;
    }
    let Some(plans) = PLANS.lock().ok().and_then(|g| g.clone()) else { return };
    let test = test_enchant();
    let registered = ENCHANTED.lock().map(|g| g.clone()).unwrap_or_default();
    let tables = TABLES.lock().ok().and_then(|g| g.clone());
    // Entry order: set_enchant, then the unit class (superunique / boss rows), then the HOST TEST switch.
    let enchant_of = |id: u64, unit: &View| {
        registered.get(&id).cloned().or_else(|| tables.as_ref().and_then(|t| t.enchant_of_class(unit.class, &unit.monstats))).or_else(|| test.clone())
    };
    let frame = (clock_s.max(0.0) * CLASSIC_HZ as f64).floor() as u64;
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = guard.get_or_insert_with(State::default);
    // Damaged column: the `Hit` events since the last frame (own cursor), judged by the mode of the last frame.
    let events = crate::map_units::take_unit_events(&mut st.cursor);
    let hits: Vec<u64> = events.iter().filter(|e| matches!(e.kind, crate::map_units::UnitEventKind::Hit { .. })).map(|e| e.id).collect();
    // monfx part 5: successful hits on the character (column 3, HOST POLICY: PlayerAttacked).
    let attacked: Vec<u64> = events.iter().filter(|e| matches!(e.kind, crate::map_units::UnitEventKind::PlayerAttacked { .. })).map(|e| e.id).collect();
    if let Some(curse) = CURSE.lock().ok().and_then(|g| g.clone()) {
        for id in attacked {
            let Some(u) = view(id) else { continue };
            let Some(e) = enchant_of(id, &u) else { continue };
            let n = st.attacks.entry(id).or_default();
            *n += 1;
            if !super::curse::curses_on_hit(&e.umods, e.unique, super::curse::roll(id, *n)) {
                continue;
            }
            let Some(root) = super::super::buff::avatar_root() else { continue };
            let mlvl = curse.levels.get(&u.monstats.to_ascii_lowercase()).copied().unwrap_or(1);
            let lvl = super::curse::Curse::skill_level(mlvl);
            let life_s = curse.frames(lvl).max(0) as f32 / CLASSIC_HZ;
            let running = clock_s < st.curse_until;
            let label = format!("{} unit {id}", u.monstats);
            let first = st.curses == 0;
            for (i, mut unit) in super::curse::curse_units(&curse, root, (!running).then_some(life_s), &label).into_iter().enumerate() {
                if first && i == 0 {
                    unit.policies = vec![super::curse::CURSE_POLICY.into()];
                }
                match super::super::cast::CastFx::equipment_fx(root_path, &s.catalogue, unit) {
                    Ok(fx) => s.casts.push(fx),
                    Err(err) => {
                        if st.failures == 0 {
                            println!("906 monfx curse not started ({err})");
                        }
                        st.failures += 1;
                    }
                }
            }
            if running {
                st.refreshes += 1;
            } else {
                st.curse_until = clock_s + life_s as f64;
            }
            if first {
                println!("906 monfx curse {} on the character at {:?} by {label} (mlvl {mlvl} -> skill level {lvl}, {} frames = {life_s:.2} s); {}", curse.state, root.at, curse.frames(lvl), super::curse::CURSE_POLICY);
            }
            st.curses += 1;
        }
    }
    // The external units (drawn ones: with a facing) beside the registry's.
    let ids: Vec<u64> = crate::map_units::unit_clips().iter().map(|u| u.id).chain(crate::map_external_units::render_units(|_, id, _| id)).collect();
    let present: std::collections::BTreeSet<u64> = ids.iter().copied().collect();
    st.modes.retain(|u, _| present.contains(u));
    st.locks.retain(|u, _| present.contains(u));
    let mut fire: Vec<(u64, Vec<Cast>)> = Vec::new();
    let mut damaged: Vec<u64> = DAMAGED.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default();
    damaged.extend(hits);
    for id in damaged {
        let Some(u) = view(id) else { continue };
        let Some(e) = enchant_of(id, &u) else { continue };
        let before = st.modes.get(&id).copied().unwrap_or_else(|| mode_of(u.mode));
        let c = damaged_casts(&e, before);
        if !c.is_empty() {
            fire.push((id, c));
        }
    }
    for &id in &ids {
        let Some(unit) = view(id) else { continue };
        let Some(e) = enchant_of(id, &unit) else { continue };
        if !registered.contains_key(&id) && unit.class != crate::map_units::UnitClass::Normal && !st.modes.contains_key(&id) {
            *st.by_class.entry(unit.monstats.clone()).or_default() += 1;
        }
        let mode = mode_of(unit.mode);
        let prev = st.modes.insert(id, mode);
        if prev.is_some_and(|p| p != mode) {
            for d in mode_events(&e, mode) {
                st.pending.push((id, frame + d as u64));
            }
        }
    }
    let mut keep = Vec::new();
    for (id, due) in std::mem::take(&mut st.pending) {
        if due > frame {
            keep.push((id, due));
        } else if let Some(e) = view(id).and_then(|u| enchant_of(id, &u)) {
            fire.push((id, event_casts(&e)));
        }
    }
    st.pending = keep;
    for (id, casts) in fire {
        let Some(u) = view(id) else { continue };
        let dir = [u.facing.cos(), 0.0, u.facing.sin()];
        for c in casts {
            if c == Cast::LightBolts && !st.locks.entry(id).or_default().try_fire(frame) {
                continue;
            }
            let label = format!("{} unit {id}", u.monstats);
            let first = !st.printed.contains(&c);
            for mut unit in cast_units(&plans, c, u.pos, dir, &label) {
                if first {
                    unit.policies = vec![ENCHANT_POLICY.into()];
                }
                match super::super::cast::CastFx::equipment_fx(root_path, &s.catalogue, unit) {
                    Ok(fx) => s.casts.push(fx),
                    Err(err) => {
                        if st.failures == 0 {
                            println!("906 monfx enchant {c:?} not started ({err})");
                        }
                        st.failures += 1;
                    }
                }
            }
            if first {
                st.printed.push(c);
                println!("906 monfx enchant {c:?} at {:?} frame {frame} ({label}); {ENCHANT_POLICY}", u.pos);
            }
            *st.counts.entry(c).or_default() += 1;
        }
    }
}

/// Play report receipt.
pub fn enchant_report() -> serde_json::Value {
    let g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let counts: BTreeMap<String, u64> = g.as_ref().map(|s| s.counts.iter().map(|(k, v)| (format!("{k:?}"), *v)).collect()).unwrap_or_default();
    serde_json::json!({"on": enchant_on(), "offSwitch": OFF_ENV_ENCHANT, "testSwitch": TEST_ENV_ENCHANT, "casts": counts, "startFailures": g.as_ref().map_or(0, |s| s.failures), "enchantedByClass": g.as_ref().map(|s| s.by_class.clone()).unwrap_or_default(), "curses": g.as_ref().map_or(0, |s| s.curses), "curseRefreshes": g.as_ref().map_or(0, |s| s.refreshes), "curseOffSwitch": super::curse::OFF_ENV_CURSE})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boss(umods: &[u8]) -> Enchant {
        Enchant { umods: umods.to_vec(), unique: true }
    }

    #[test]
    fn mode_change_schedules_by_umod() {
        assert_eq!(mode_events(&boss(&[UMOD_FIRE]), Mode::Death), vec![4]);
        assert_eq!(mode_events(&boss(&[UMOD_FIRE]), Mode::GetHit), Vec::<u32>::new());
        assert_eq!(mode_events(&boss(&[UMOD_LIGHT]), Mode::GetHit), vec![2]);
        assert_eq!(mode_events(&boss(&[UMOD_LIGHT]), Mode::Death), Vec::<u32>::new());
        assert_eq!(mode_events(&boss(&[UMOD_COLD]), Mode::Death), vec![4]);
        // Fire + cold: two timers (EVENT_ScheduleTimer never replaces).
        assert_eq!(mode_events(&boss(&[UMOD_FIRE, UMOD_COLD]), Mode::Death), vec![4, 4]);
        // A minion (no MONTYPEFLAG_UNIQUE) schedules nothing.
        let minion = Enchant { umods: vec![UMOD_FIRE, UMOD_LIGHT, UMOD_COLD], unique: false };
        assert!(mode_events(&minion, Mode::Death).is_empty());
        assert!(mode_events(&minion, Mode::GetHit).is_empty());
    }

    #[test]
    fn event_runs_every_umod() {
        assert_eq!(event_casts(&boss(&[UMOD_FIRE, UMOD_LIGHT, UMOD_COLD])), vec![Cast::CorpseExplode, Cast::LightBolts, Cast::ColdRing]);
        // Lightning + fire: the gethit event also explodes (CastCorpseExplode has no mode or unique check).
        assert_eq!(event_casts(&boss(&[UMOD_LIGHT, UMOD_FIRE])), vec![Cast::LightBolts, Cast::CorpseExplode]);
        assert_eq!(event_casts(&Enchant { umods: vec![UMOD_FIRE, UMOD_COLD], unique: false }), vec![Cast::CorpseExplode]);
        assert_eq!(damaged_casts(&boss(&[UMOD_LIGHT]), Mode::Other), vec![Cast::LightBolts]);
        assert!(damaged_casts(&boss(&[UMOD_LIGHT]), Mode::GetHit).is_empty());
        assert!(damaged_casts(&boss(&[UMOD_FIRE]), Mode::Other).is_empty());
    }

    #[test]
    fn lightning_lockout_ten_frames() {
        let mut l = LightLock::default();
        assert!(l.try_fire(100));
        assert!(!l.try_fire(105));
        assert!(!l.try_fire(109));
        assert!(l.try_fire(110));
        assert_eq!(l.last, Some(110));
    }

    #[test]
    fn lightning_targets_and_seeds() {
        let t = light_targets([148, 96]);
        assert_eq!(t.len(), 8);
        assert_eq!(t[0], (0, 0, [148, 95]));
        assert_eq!(t[1], (0, 1, [148, 95]));
        assert_eq!(t[2], (1, 0, [149, 96]));
        assert_eq!(t[7], (3, 1, [147, 96]));
    }

    fn read_game(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    /// Installed tables: the three programs and the ring / bolt motion inputs.
    #[test]
    #[ignore]
    fn installed_enchant_plans() {
        let (p, keys) = load_plans(&read_game).expect("plans");
        assert_eq!(keys, vec![ENCHANT_KEY_BASE + 117, ENCHANT_KEY_BASE + 194, ENCHANT_KEY_BASE + 195]);
        assert_eq!(p.corpse.program, "data/hd/vfx/particles/missiles/corpse_explode_guts/vfx_corpse_explosion.particles");
        assert_eq!(p.corpse.range_frames, 13.0);
        assert_eq!(p.cold.program, "data/hd/vfx/particles/missiles/frost_nova/fx_ice_frost_nova.particles");
        assert_eq!(p.cold.vel, 24);
        assert_eq!(p.cold.range_frames, 14.0);
        assert_eq!(p.cold.offset, [0.0, 1.0, 0.0]);
        assert_eq!(p.light.program, "data/hd/vfx/particles/missiles/charged_bolt/ChragedBolt.particles");
        assert_eq!(p.light.lifetime_ticks, 77);
        assert_eq!(p.light.vel, 12);
        let units = cast_units(&p, Cast::LightBolts, [297.0, 0.0, 193.0], [1.0, 0.0, 0.0], "test");
        assert_eq!(units.len(), 8);
        assert_eq!(cast_units(&p, Cast::ColdRing, [0.0; 3], [1.0, 0.0, 0.0], "test").len(), 64);
        assert_eq!(cast_units(&p, Cast::CorpseExplode, [0.0; 3], [1.0, 0.0, 0.0], "test").len(), 1);
    }
}
