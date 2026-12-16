//! Druid elemental skills as castapi skills (druid, CL1.skill-225 / 234 / 235 / 240 / 245 / 249 / 250).
//!
//! Presentation only: what the classic client draws for each cast, from the installed skills.txt / missiles.txt /
//! missiles.json rows and the original HD particle programs. Damage, mana and durations of effects on monsters belong
//! to the ES overhaul and are not run here. Sources (legacy code reconstruction, redivivus D2Client; D2MOO D2Game):
//! - Firestorm 225 (cltdofunc 67, srvdofunc 117), Twister 240 (68 / 118), Tornado 245 (69 / 118):
//!   `SKILLSDRU_CltCreateElementalMissiles(count = calc1, lead, ...)` = D2MOO `SKILLS_CreateMissileSpread`: with a lead
//!   (Firestorm) the first missile flies straight at the target; the others run the Charged Bolt path (path type 10,
//!   seed (target x + index, 666), life min(Range, 77)) = the approved [`super::chargedbolt`] port.
//! - firestormmaker (missiles.txt pCltDoFunc 6 = `MISSILE_CltDoFn06_FireWallMaker`): one child the update after each
//!   cell change at the pre-move position (the approved [`super::firewall`] maker port); child pick by the
//!   missile seed: roll % 3 -> 0 CltSubMissile2 (firesmall), 1 CltSubMissile3 (firemedium), 2 CltSubMissile1
//!   (firestorm, no VFX); light only when CltParam1 is 0 or a second roll % 4 == 0; child Range = CltSubMissile1's Range.
//! - Eruption 234 (cltdofunc 28 -> "erruption center", pCltDoFunc 48 `MISSILE_CltDoFn48_EruptionCenter`): every frame
//!   with remaining % calc2 == 0 the seed (x + remaining, 666), dx = roll % (2 (calc1 - 1)) - (calc1 - 1), dy alike;
//!   when the cell passes the collision test (0x45) "erruption crack 1" and "erruption smoke 1" (no VFX).
//! - Armageddon 249 (srvdofunc 124, state armageddon srvactivefunc 146): every Param4 frames for the state duration a
//!   point within aurarange of the caster (up to 5 tries, seed chain on the skill param), then the client do function 92
//!   `Skills_CltDoFunc_DualMissileWithZ`: armageddontail + armageddonrock from (cltcalc3 * cltcalc1, 0, cltcalc2 *
//!   cltcalc1) by (-cltcalc3, 0, -cltcalc2) per frame (the Meteor fall [`super::meteor::MeteorFall`]); the
//!   rock's pCltHitFunc 55 creates armageddonexplosion.
//! - Hurricane 250 (srvdofunc 124, state hurricane cltactivefunc 90 `Skills_CltDoFunc_MultiMissileDirected`): every
//!   client frame cltcalc1 rounds of three `SKILLSCLT_CreateMultiMissileDirected`: ring offset [low & 7] of
//!   (7,5,0,-5,-7,-5,0,5) / (0,5,7,5,0,-5,-7,-5), pick roll % 3 (0 cltmissileb rock, 1 cltmissilec tree, 2
//!   cltmissilea swoosh), height roll % cltcalc2 (SetPosVectorShifted), target = the owner; pCltDoFunc 60 re-aims
//!   every even remaining frame at cur + (dy, -dx), d = cur - target (an orbit around the owner).
//! - Cyclone Armor 235 (srvdofunc 18 `SKILLS_SrvDo018_DefensiveBuff`): the [`super::state`] state port; an empty
//!   auralencalc = no expiry (until the absorb pool is used up: ES overhaul).
//!
//! Off switches: `D2R_FIRESTORM=0`, `D2R_TWISTER=0`, `D2R_TORNADO=0`, `D2R_ERUPTION=0`,
//! `D2R_ARMAGEDDON=0`, `D2R_HURRICANE=0` (Cyclone Armor: `D2R_BUFF=0` with the other state skills).
use super::super::cast::{caster_plan, int, json_of, tsv_rows, Creation, MissilePlan, Read, SubPlan, SubRole, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT, SKILL_LEVEL};
use super::super::diablo::{classic_subtiles_per_frame, CLASSIC_HZ};
use super::chargedbolt::{cell_centre_world, charged_bolt_velocity, world_cell, ChargedLane, ChargedPlan, Seed, LIFETIME_CAP, PATH_HIGH_SEED};
use super::firewall::{maker, source_program, firewall_velocity};
use super::meteor::MeteorFall;
use super::{collision, CastInput, CastSkill, CastTicker, Fixed, EffectMotion, TickCtx, TickOut, EffectUnit};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const FIRESTORM: u32 = 225;
pub const ERUPTION: u32 = 234;
pub const CYCLONE_ARMOR: u32 = 235;
pub const TWISTER: u32 = 240;
pub const TORNADO: u32 = 245;
pub const ARMAGEDDON: u32 = 249;
pub const HURRICANE: u32 = 250;

/// The collision test of the Eruption crack and the Armageddon point: COLLIDE_BLOCK_PLAYER | COLLIDE_WALL |
/// COLLIDE_MISSILE (D2MOO `MISSMODE_CreateMissileWithCollisionCheck(..., 0x45)`).
pub const CELL_TEST: u16 = 0x45;
/// Armageddon point tries (D2MOO SrvActive146 loop).
pub const ARMAGEDDON_TRIES: usize = 5;
/// Hurricane ring offsets (redivivus `SKILLSCLT_CreateMultiMissileDirected` tables).
pub const RING_X: [i32; 8] = [7, 5, 0, -5, -7, -5, 0, 5];
pub const RING_Y: [i32; 8] = [0, 5, 7, 5, 0, -5, -7, -5];

pub const DRUID_SOURCES: &[&str] = &[
    "wiki/Skills/Druid/225-Firestorm, 234-Eruption, 235-Cyclone Armor, 240-Twister, 245-Tornado, 249-Armageddon, 250-Hurricane",
    "installed skills.txt / missiles.txt / missiles.json / states.txt rows",
    "redivivus D2Client SkillsDru.cpp SKILLSDRU_CltCreateElementalMissiles, SKILLS.cpp MultiMissileDirected / DualMissileWithZ, Unit/Missile.cpp CltDoFn06 / 48 / 55 / 60 (legacy code reconstruction)",
    "D2MOO SkillDruid.cpp SrvDo117 / 118 / 124 + SrvActive146, MissMode.cpp SrvDo25 (legacy code reconstruction)",
    "approved ports: Charged Bolt path (chargedbolt), Fire Wall maker (firewall), Meteor fall (meteor)",
];

/// D2 seed step `low * 0x6AC690C5 + high` (64-bit, split) as [`Seed::roll`].
fn roll(s: &mut Seed) -> u32 {
    s.roll()
}

/// The installed rows of one read.
struct Tables {
    skills: crate::map_particles::shared_tsv::Rows,
    missiles: crate::map_particles::shared_tsv::Rows,
    map: Value,
}
impl Tables {
    fn read(read: Read) -> std::result::Result<Self, String> {
        Ok(Self { skills: tsv_rows(&read(SKILLS_TXT)?), missiles: tsv_rows(&read(MISSILES_TXT)?), map: json_of(read, MISSILES_JSON)? })
    }
    fn skill(&self, id: u32) -> std::result::Result<&BTreeMap<String, String>, String> {
        self.skills.iter().find(|r| int(r, "*Id") == Some(id as i32)).ok_or(format!("skills.txt has no row {id}"))
    }
    fn missile(&self, name: &str) -> std::result::Result<&BTreeMap<String, String>, String> {
        self.missiles.iter().find(|r| r.get("Missile").is_some_and(|m| m.eq_ignore_ascii_case(name))).ok_or(format!("missiles.txt has no row {name}"))
    }
}

fn col<'a>(r: &'a BTreeMap<String, String>, k: &str) -> Option<&'a str> {
    r.get(k).map(|v| v.trim_matches('"').trim()).filter(|v| !v.is_empty())
}

/// A plain integer skill calc (`3`, `par1`..`par8`); other formulas are refused (not ported).
fn calc_int(s: &BTreeMap<String, String>, k: &str) -> std::result::Result<i32, String> {
    let v = col(s, k).ok_or(format!("skills.txt {k} empty"))?.replace(' ', "").to_ascii_lowercase();
    if let Ok(n) = v.parse::<i32>() {
        return Ok(n);
    }
    if let Some(p) = v.strip_prefix("par").and_then(|d| d.parse::<u32>().ok()) {
        return int(s, &format!("Param{p}")).ok_or(format!("skills.txt {k} = par{p}: Param{p} empty"));
    }
    if v == "ln12" {
        return Ok(int(s, "Param1").unwrap_or(0) + (SKILL_LEVEL - 1) * int(s, "Param2").unwrap_or(0));
    }
    Err(format!("skills.txt {k} {v:?}: only n, parN and ln12 are ported"))
}

/// The plan of a missiles.txt row for `skill_name` (program by the source-skill filter predicate), Vel 0 allowed.
fn row_plan(read: Read, t: &Tables, missile: &str, skill: u32, skill_name: &str) -> std::result::Result<MissilePlan, String> {
    let m = t.missile(missile)?;
    let (entity, program, offset) = source_program(read, &t.map, missile, skill_name)?;
    let vel = int(m, "Vel").unwrap_or(0) + SKILL_LEVEL * int(m, "VelLev").unwrap_or(0) / 8;
    let sub = if vel > 0 { classic_subtiles_per_frame(vel) } else { 0.0 };
    Ok(MissilePlan {
        skill,
        skill_name: skill_name.to_string(),
        creation: Creation::Single,
        missile: m.get("Missile").cloned().unwrap_or_default(),
        vel,
        subtiles_per_frame: sub,
        speed_world_per_s: sub * 2.0 * CLASSIC_HZ,
        range_frames: int(m, "Range").unwrap_or(0).max(1) as f32,
        accel: int(m, "Accel").unwrap_or(0),
        light: int(m, "Light"),
        explosion: None,
        always_explode: false,
        entity,
        program,
        offset,
        programs: Vec::new(),
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
    })
}

fn sub_unit(plan: MissilePlan) -> SubPlan {
    SubPlan { role: SubRole::Unit, plan }
}

fn with_caster(read: Read, s: &BTreeMap<String, String>, plan: &mut MissilePlan) {
    match caster_plan(read, s) {
        Ok(c) => plan.caster = c,
        Err(e) => plan.caster_withheld = Some(e),
    }
}

/// Numbers of a plan read kept for spawn / ticker (the plan carries only programs).
#[derive(Clone, Debug)]
enum Extra {
    Spread { count: usize, lead: bool, size: u8, lifetime: u32, fire: Option<Fire> },
    Eruption { center_frames: i32, spread: i32, every: i32 },
    /// `hits`: plan.subs[..hits] are the rock's CltHitSubMissile1..3 (MISSILE_CltHitFn55_FallingRock).
    Armageddon { frames: i32, every: i32, range: i32, fall: ([i64; 3], [i64; 3], u32), hits: usize },
    Hurricane { frames: i32, rounds: i32, height: i32 },
}

/// firestormmaker children: sub-plan indices of firesmall / firemedium (CltSubMissile2 / 3), CltParam1, life.
#[derive(Clone, Debug)]
struct Fire {
    small: Option<usize>,
    medium: Option<usize>,
    no_light_param: i32,
    child_frames: i32,
    maker_vel: i32,
    maker_range: i32,
    /// The row names CltSubMissile2 and CltSubMissile3 (the roll % 3 pick).
    pick3: bool,
}

static EXTRA: Mutex<BTreeMap<u32, Extra>> = Mutex::new(BTreeMap::new());

fn extra(id: u32) -> Option<Extra> {
    EXTRA.lock().ok().and_then(|g| g.get(&id).cloned())
}
fn keep(id: u32, e: Extra) {
    if let Ok(mut g) = EXTRA.lock() {
        g.insert(id, e);
    }
}

// ---------------------------------------------------------------- spread: Firestorm, Twister, Tornado

pub struct Spread {
    pub id: u32,
    pub env: &'static str,
    pub off_text: &'static str,
    /// The client do function's lead flag (Firestorm 1, Twister / Tornado 0).
    pub lead: bool,
    pub cltdo: i32,
}
pub static FIRESTORM_SKILL: Spread = Spread { id: FIRESTORM, env: "D2R_FIRESTORM", off_text: "turned off by D2R_FIRESTORM=0", lead: true, cltdo: 67 };
pub static TWISTER_SKILL: Spread = Spread { id: TWISTER, env: "D2R_TWISTER", off_text: "turned off by D2R_TWISTER=0", lead: false, cltdo: 68 };
pub static TORNADO_SKILL: Spread = Spread { id: TORNADO, env: "D2R_TORNADO", off_text: "turned off by D2R_TORNADO=0", lead: false, cltdo: 69 };

/// The spread plan: srvmissilea row (moving unit), Firestorm: the maker children as unit sub-plans.
pub fn spread_plan(read: Read, id: u32, lead: bool, cltdo: i32) -> std::result::Result<MissilePlan, String> {
    let t = Tables::read(read)?;
    let s = t.skill(id)?;
    let name = s.get("skill").cloned().unwrap_or_default();
    if int(s, "cltdofunc") != Some(cltdo) {
        return Err(format!("{name}: cltdofunc {:?}, the port covers {cltdo}", int(s, "cltdofunc")));
    }
    let count = calc_int(s, "calc1")?.clamp(1, 24) as usize;
    let missile = col(s, "srvmissilea").ok_or(format!("{name}: no srvmissilea"))?.to_string();
    let mut plan = row_plan(read, &t, &missile, id, &name)?;
    if plan.vel <= 0 {
        return Err(format!("{name}: {missile} has no velocity"));
    }
    let m = t.missile(&missile)?;
    let lifetime = (int(m, "Range").unwrap_or(0).max(1) as u32).min(LIFETIME_CAP);
    let mut fire = None;
    if int(m, "pCltDoFunc") == Some(6) {
        // MISSILE_CltDoFn06_FireWallMaker: children from CltSubMissile1..3, range override = CltSubMissile1's Range.
        let sub1 = col(m, "CltSubMissile1").ok_or(format!("{missile}: no CltSubMissile1"))?.to_string();
        let child_frames = int(t.missile(&sub1)?, "Range").unwrap_or(1).max(1);
        let mut f = Fire { small: None, medium: None, no_light_param: int(m, "CltParam1").unwrap_or(0), child_frames, maker_vel: plan.vel, maker_range: int(m, "Range").unwrap_or(0), pick3: col(m, "CltSubMissile2").is_some() && col(m, "CltSubMissile3").is_some() };
        for (k, slot) in [("CltSubMissile2", 0), ("CltSubMissile3", 1)] {
            let Some(sub) = col(m, k) else { continue };
            match row_plan(read, &t, sub, id, &name) {
                Ok(mut p) => {
                    p.range_frames = child_frames as f32;
                    plan.subs.push(sub_unit(p));
                    let i = Some(plan.subs.len() - 1);
                    if slot == 0 { f.small = i } else { f.medium = i }
                }
                Err(e) => println!("906 druid {name}: {k} {sub} not drawn ({e})"),
            }
        }
        fire = Some(f);
    }
    with_caster(read, s, &mut plan);
    plan.range_frames = lifetime as f32;
    keep(id, Extra::Spread { count, lead, size: int(m, "Size").unwrap_or(1).clamp(0, 255) as u8, lifetime, fire });
    Ok(plan)
}

/// Q16 positions -> maker children (update after a cell change, the pre-move position): (update, Q16 position).
fn cell_children(positions: &[[i64; 2]], updates: usize) -> Vec<(i32, [i64; 2])> {
    let cell = |p: [i64; 2]| p.map(|c| c.div_euclid(65536));
    let mut out = Vec::new();
    let mut changed = false;
    for k in 0..updates.min(positions.len().saturating_sub(1)) {
        if changed {
            out.push((k as i32, positions[k]));
        }
        changed = cell(positions[k + 1]) != cell(positions[k]);
    }
    out
}

/// One firestorm child unit: pick and light by the maker's seed (CltDoFn06).
fn fire_child(plan: &MissilePlan, cast: &CastInput, f: &Fire, seed: &mut Seed, q16: [i64; 2], delay: f32, y: f32) -> Option<EffectUnit> {
    // With CltSubMissile2 and 3 in the row: roll % 3; else CltSubMissile1 (firestorm: no VFX).
    let pick = if f.pick3 {
        match roll(seed) % 3 {
            0 => f.small,
            1 => f.medium,
            _ => None,
        }
    } else {
        None
    };
    let lit = f.no_light_param == 0 || roll(seed) % 4 == 0;
    let p = &plan.subs[pick?].plan;
    let w = [q16[0] as f32 / 65536.0 * 2.0, y, q16[1] as f32 / 65536.0 * 2.0];
    let mut u = EffectUnit::ground(p, cast, w, delay, f.child_frames as f32 / CLASSIC_HZ);
    u.motion = Arc::new(Fixed { dir: [0.0, 0.0, 1.0] });
    u.light = lit;
    u.label = format!("{} {}", plan.skill_name, p.missile);
    Some(u)
}

impl CastSkill for Spread {
    fn id(&self) -> u32 {
        self.id
    }
    fn sources(&self) -> &'static [&'static str] {
        DRUID_SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((self.env, self.off_text))
    }
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        spread_plan(read, self.id, self.lead, self.cltdo)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        Some(spawn_spread(plan, cast))
    }
}

pub fn spawn_spread(plan: &MissilePlan, cast: &CastInput) -> std::result::Result<Vec<EffectUnit>, String> {
    let Some(Extra::Spread { count, lead, size, lifetime, fire }) = extra(plan.skill) else { return Err(format!("{} plan not read", plan.skill_name)) };
    let (o, t) = (world_cell(cast.origin), world_cell(cast.target));
    let anchor = cell_centre_world(o, cast.origin[1]);
    let y = cast.origin[1];
    let release = cast.release.time.max(0.0);
    let stored = charged_bolt_velocity(plan.vel);
    let cplan = ChargedPlan {
        skill_name: plan.skill_name.clone(),
        level: SKILL_LEVEL,
        count,
        missile: plan.missile.clone(),
        vel: plan.vel,
        stored_vel: stored,
        range_frames: lifetime as i32,
        lifetime_ticks: lifetime,
        light: plan.light,
        entity: plan.entity.clone(),
        program: plan.program.clone(),
        offset: plan.offset,
    };
    let lanes_n = if lead { count.saturating_sub(1) } else { count };
    let mut lanes: Vec<ChargedLane> = (0..lanes_n).map(|i| ChargedLane::new(&cplan, i, o, t)).collect();
    let stops = crate::classfx::charged_bolt_path::wall_stops(&mut lanes, size);
    let mut units = Vec::new();
    let policies = vec![
        format!(
            "{}: {count} missile(s) {} (calc1, SKILLSDRU_CltCreateElementalMissiles / SKILLS_CreateMissileSpread, SOURCE){}; the others on the Charged Bolt path (path type 10, seed (target x + index, 666), life min(Range, 77) = {lifetime} frames: approved chargedbolt port); per-segment heading as Charged Bolt; {} wall stop(s) by the Charged Bolt move test (HYPOTHESIS: same mask)",
            plan.skill_name,
            plan.missile,
            if lead { "; the first straight at the target (lead)" } else { "" },
            stops.len()
        ),
        format!("program {} by the source-skill filter (PORT); missile clock = life; skill level {SKILL_LEVEL} (AUTHORED); no damage (ES overhaul)", plan.program),
    ];
    let mut fire_seed_note = None;
    if lead {
        let dx = [cast.target[0] - anchor[0], 0.0, cast.target[2] - anchor[2]];
        let l = (dx[0] * dx[0] + dx[2] * dx[2]).sqrt();
        let dir = if l > 1e-4 { [dx[0] / l, 0.0, dx[2] / l] } else { cast.facing };
        let mut u = EffectUnit::missile(plan, cast, anchor, dir, 0.0);
        u.missile_frames = Some((lifetime as f32, CLASSIC_HZ));
        u.life_s = lifetime as f32 / CLASSIC_HZ;
        u.label = format!("{} lead", plan.skill_name);
        u.seed = Some(1);
        if let Some(f) = &fire {
            // HOST POLICY: the lead maker's own client seed (target x, 666); the missile unit seed is UNRESOLVED.
            let mut seed = Seed { low: t[0] as u32, high: PATH_HIGH_SEED };
            let range = f.maker_range.min(lifetime as i32);
            for c in maker(o, t, range, firewall_velocity(f.maker_vel)) {
                units.extend(fire_child(plan, cast, f, &mut seed, c.precise_q16, (c.step + 1) as f32 / CLASSIC_HZ, y));
            }
            fire_seed_note = Some("lead maker child seed (target x, 666) HOST POLICY (the client missile seed is UNRESOLVED)");
        }
        units.push(u);
    }
    for lane in lanes {
        let n = lane.lane + usize::from(lead);
        if let Some(f) = &fire {
            let mut seed = lane.path.final_seed;
            for (k, q) in cell_children(&lane.positions, lane.lifetime_ticks as usize) {
                units.extend(fire_child(plan, cast, f, &mut seed, q, (k + 1) as f32 / CLASSIC_HZ, y));
            }
        }
        units.push(EffectUnit {
            program: plan.program.clone(),
            anchor,
            delay_s: release,
            life_s: lane.life_s(),
            offset: plan.offset,
            track: None,
            missile_frames: Some((lane.lifetime_ticks as f32, CLASSIC_HZ)),
            motion: crate::classfx::charged_bolt_path::motion(lane, anchor, cast.target, stored),
            running_for_life: false,
            hide_at_end: false,
            light: true,
            label: format!("{} {n}", plan.skill_name),
            policies: Vec::new(),
            host_ints: Vec::new(),
            seed: Some(n as u32 + 1),
        });
    }
    if let Some(u) = units.iter_mut().find(|u| u.label.ends_with(" lead") || u.label.ends_with(" 0")) {
        u.policies = policies;
        if let Some(f) = &fire {
            u.policies.push(format!(
                "firestormmaker children (CltDoFn06 FireWallMaker, SOURCE; maker port firewall): one per cell change, pick roll % 3 -> firesmall / firemedium / firestorm (no VFX), light only when CltParam1 {} is 0 or roll % 4 == 0, child life CltSubMissile1 Range {} frames; lane child seed = the path's final seed (HYPOTHESIS: the missile seed continues from the path build){}",
                f.no_light_param,
                f.child_frames,
                fire_seed_note.map_or(String::new(), |s| format!("; {s}"))
            ));
        }
    }
    Ok(units)
}

// ---------------------------------------------------------------- Eruption

pub struct Eruption;
pub static ERUPTION_SKILL: Eruption = Eruption;

pub fn eruption_plan(read: Read) -> std::result::Result<MissilePlan, String> {
    let t = Tables::read(read)?;
    let s = t.skill(ERUPTION)?;
    let name = s.get("skill").cloned().unwrap_or_default();
    let center = col(s, "cltmissilea").or(col(s, "srvmissilea")).ok_or(format!("{name}: no cltmissilea"))?.to_string();
    let c = t.missile(&center)?;
    if int(c, "pCltDoFunc") != Some(48) {
        return Err(format!("{center}: pCltDoFunc {:?}, the port covers 48", int(c, "pCltDoFunc")));
    }
    let crack = col(c, "CltSubMissile1").ok_or(format!("{center}: no CltSubMissile1"))?.to_string();
    let mut plan = row_plan(read, &t, &crack, ERUPTION, &name)?;
    if let Some(smoke) = col(c, "CltSubMissile2") {
        match row_plan(read, &t, smoke, ERUPTION, &name) {
            Ok(p) => plan.subs.push(sub_unit(p)),
            Err(e) => println!("906 druid {name}: {smoke} not drawn ({e})"),
        }
    }
    with_caster(read, s, &mut plan);
    keep(ERUPTION, Extra::Eruption { center_frames: int(c, "Range").unwrap_or(0), spread: calc_int(s, "calc1")?.max(2), every: calc_int(s, "calc2")?.max(1) });
    Ok(plan)
}

/// Free for a created missile: the static grid has none of `mask` at the cell (unknown = blocked); no grid = free.
fn cell_free(c: [i32; 2], mask: u16) -> bool {
    match collision() {
        Some(g) => g.bits(c[0] as i64, c[1] as i64).is_some_and(|b| b & mask == 0),
        None => true,
    }
}

/// The crack cells of one Eruption: (frame after the release, cell), CltDoFn48 order.
pub fn eruption_cracks(target: [i32; 2], center_frames: i32, spread: i32, every: i32, free: &dyn Fn([i32; 2]) -> bool) -> Vec<(i32, [i32; 2])> {
    let r = spread - 1;
    let mut out = Vec::new();
    for k in 1..=center_frames {
        let remaining = center_frames - k;
        if remaining % every != 0 {
            continue;
        }
        let mut seed = Seed { low: (target[0] + remaining) as u32, high: PATH_HIGH_SEED };
        let dx = (roll(&mut seed) % (2 * r) as u32) as i32 - r;
        let dy = (roll(&mut seed) % (2 * r) as u32) as i32 - r;
        let c = [target[0] + dx, target[1] + dy];
        if free(c) {
            out.push((k, c));
        }
    }
    out
}

impl CastSkill for Eruption {
    fn id(&self) -> u32 {
        ERUPTION
    }
    fn sources(&self) -> &'static [&'static str] {
        DRUID_SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some(("D2R_ERUPTION", "turned off by D2R_ERUPTION=0"))
    }
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        eruption_plan(read)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        let Some(Extra::Eruption { center_frames, spread, every }) = extra(ERUPTION) else { return Some(Err("Eruption plan not read".into())) };
        let target = world_cell(cast.target);
        let y = cast.target[1];
        let cracks = eruption_cracks(target, center_frames, spread, every, &|c| cell_free(c, CELL_TEST));
        let mut units = Vec::new();
        for (i, (k, c)) in cracks.iter().enumerate() {
            let w = cell_centre_world(*c, y);
            let delay = *k as f32 / CLASSIC_HZ;
            let mut u = EffectUnit::ground(plan, cast, w, delay, plan.range_s());
            u.motion = Arc::new(Fixed { dir: [0.0, 0.0, 1.0] });
            u.label = format!("{} crack", plan.skill_name);
            if i == 0 {
                u.policies = vec![
                    format!("erruption center at the target cell {target:?} for its Range {center_frames} frames (SrvDo28 / CltDo48, SOURCE; the center has no VFX); every frame with remaining % calc2 {every} == 0 the seed (x + remaining, 666) rolls dx, dy in -{0}..{1} (calc1 {spread}), crack where the cell passes the 0x45 test on the plan grid (unknown cells blocked); {2} crack(s)", spread - 1, spread - 2, cracks.len()),
                    "remaining counted from Range - 1 at the first update after the release (HYPOTHESIS); crack and smoke on the cell centre; smoke has no VFX (SOURCE); crack life its own Range (PORT); no damage (ES overhaul)".into(),
                ];
            }
            units.push(u);
            for s in &plan.subs {
                let mut v = EffectUnit::ground(&s.plan, cast, w, delay, s.plan.range_s());
                v.motion = Arc::new(Fixed { dir: [0.0, 0.0, 1.0] });
                v.label = format!("{} smoke", plan.skill_name);
                units.push(v);
            }
        }
        Some(Ok(units))
    }
}

// ---------------------------------------------------------------- Armageddon

pub struct Armageddon;
pub static ARMAGEDDON_SKILL: Armageddon = Armageddon;

/// The state duration of a 124 skill: auralencalc `ln12 + skill('X'.blvl) * par7` at level 1, other skill levels 0.
fn aura_frames(s: &BTreeMap<String, String>) -> std::result::Result<i32, String> {
    super::state::duration_frames(s).map(|(f, _)| f)
}

pub fn armageddon_plan(read: Read) -> std::result::Result<MissilePlan, String> {
    let t = Tables::read(read)?;
    let s = t.skill(ARMAGEDDON)?;
    let name = s.get("skill").cloned().unwrap_or_default();
    if int(s, "cltdofunc") != Some(92) && int(s, "srvdofunc") != Some(124) {
        return Err(format!("{name}: handlers not ported"));
    }
    let rock = col(s, "cltmissileb").ok_or(format!("{name}: no cltmissileb"))?.to_string();
    let mut plan = row_plan(read, &t, &rock, ARMAGEDDON, &name)?;
    let r = t.missile(&rock)?;
    // druid: redivivus 44edd320 `MISSILE_CltHitFn55_FallingRock` (legacy code
    // reconstruction) creates CltHitSubMissile1, 2 and 3 in turn at the rock (armageddonexplosion, armageddonfire).
    // D2R_ARMAGEDDON_FIRE=0 keeps only CltHitSubMissile1 (the former port).
    let hit_columns: &[&str] = if armageddon_fire_on() { &["CltHitSubMissile1", "CltHitSubMissile2", "CltHitSubMissile3"] } else { &["CltHitSubMissile1"] };
    for column in hit_columns {
        let Some(hit) = col(r, column) else { continue };
        match row_plan(read, &t, hit, ARMAGEDDON, &name) {
            Ok(p) => plan.subs.push(sub_unit(p)),
            Err(e) => println!("906 druid {name}: {column} {hit} not drawn ({e})"),
        }
    }
    let hits = plan.subs.len();
    if let Some(tail) = col(s, "cltmissilea") {
        if let Ok(p) = row_plan(read, &t, tail, ARMAGEDDON, &name) {
            plan.subs.push(sub_unit(p));
        }
    }
    with_caster(read, s, &mut plan);
    let (c1, c2, c3) = (calc_int(s, "cltcalc1")?, calc_int(s, "cltcalc2")?, calc_int(s, "cltcalc3")?);
    let fall = ([c3 as i64 * c1 as i64 * 2048, 0, c2 as i64 * c1 as i64 * 2048], [-(c3 as i64) * 2048, 0, -(c2 as i64) * 2048], c1.max(1) as u32);
    let range = calc_int(s, "aurarangecalc").or_else(|_| int(s, "Param3").ok_or("aurarangecalc".to_string()))?;
    keep(ARMAGEDDON, Extra::Armageddon { frames: aura_frames(s)?, every: int(s, "Param4").unwrap_or(0).max(1), range, fall, hits });
    if let Ok(mut g) = ROCK_PROGRAM.lock() {
        *g = plan.program.clone();
    }
    Ok(plan)
}

/// druid: `D2R_ARMAGEDDON_FALL=0` packs the rock on the static flight host only (the
/// former slot counts: trail layers 2 / 7 and ribbon layer 3 below their live counts in the fall).
pub const ARMAGEDDON_FALL_ENV: &str = "D2R_ARMAGEDDON_FALL";

/// druid: `D2R_ARMAGEDDON_FIRE=0` draws only the rock's CltHitSubMissile1.
pub fn armageddon_fire_on() -> bool {
    std::env::var("D2R_ARMAGEDDON_FIRE").map_or(true, |v| v.trim() != "0")
}

pub fn armageddon_fall_on() -> bool {
    std::env::var(ARMAGEDDON_FALL_ENV).map_or(true, |v| v.trim() != "0")
}

/// druid: `D2R_ARMAGEDDON_FRESNEL=0` packs the rock's Diablo_Uber_Mesh Fresnel Boolean
/// words raw (the former pack). On: 0/1, as the original material writer emits them (`PackOptions::uber_fresnel_bools`).
/// The installed rock cap PS (uber mesh
/// permutation 1356) takes |N.V| only when `Fresnel.DoubleSided` equals 1; the raw all-ones word gave the signed N.V.
pub const ARMAGEDDON_FRESNEL_ENV: &str = "D2R_ARMAGEDDON_FRESNEL";

/// druid (rock-ribbon): `D2R_ARMAGEDDON_RIBBON=0` keeps the rock ribbon's static-pack slot count. On: the
/// ribbon also takes the fall capacity host's most live points minus one as slots (`PackOptions::capacity_ribbons`).
pub const ARMAGEDDON_RIBBON_ENV: &str = "D2R_ARMAGEDDON_RIBBON";

fn env_on(name: &str) -> bool {
    std::env::var(name).map_or(true, |v| v.trim() != "0")
}

pub fn armageddon_fresnel_on() -> bool {
    env_on(ARMAGEDDON_FRESNEL_ENV)
}

/// Ribbon capacity rides on the fall capacity host, so it is off with the fall.
pub fn armageddon_ribbon_on() -> bool {
    armageddon_fall_on() && env_on(ARMAGEDDON_RIBBON_ENV)
}

/// druid softbb (Armageddon layer 16 & Fire Blast explosion hard cut): every cast pack selects the
/// billboard-source pair of an unlit SoftParticles plain billboard with SOFT_PARTICLES=1
/// (`PackOptions::soft_billboards`). Before, the unlit branch packed the hard pair, which has no t38 read, for
/// every such record. `D2R_SOFT_BILLBOARD=0`: the former hard pair.
pub const SOFT_BILLBOARD_ENV: &str = "D2R_SOFT_BILLBOARD";

pub fn soft_billboard_on() -> bool {
    env_on(SOFT_BILLBOARD_ENV)
}

/// Cast entry key token of [`SOFT_BILLBOARD_ENV`]: " soft-billboard" while on, nothing off.
pub fn soft_billboard_params() -> &'static str {
    if soft_billboard_on() { " soft-billboard" } else { "" }
}

/// Cast entry key token of [`ARMAGEDDON_FALL_ENV`], `D2R_ARMAGEDDON_FIRE`, [`ARMAGEDDON_FRESNEL_ENV`] and
/// [`ARMAGEDDON_RIBBON_ENV`]: " rock1300-v2" plus the switches that are off.
pub fn armageddon_fall_params() -> String {
    let mut s = String::from(" rock1300-v2");
    for (on, off) in [
        (armageddon_fall_on(), " armageddon-fall-off"),
        (armageddon_fire_on(), " armageddon-fire-off"),
        (armageddon_fresnel_on(), " armageddon-fresnel-off"),
        (env_on(ARMAGEDDON_RIBBON_ENV), " armageddon-ribbon-off"),
    ] {
        if !on {
            s.push_str(off);
        }
    }
    s
}

/// The Armageddon rock's pack options: the fall capacity host
/// ([`armageddon_capacity_hosts`]), the source Fresnel Booleans and the ribbon capacity. Other programs: unchanged.
pub fn armageddon_pack_options(plan: &MissilePlan, spec: &crate::prepared::packaging::EffectSpec, mut opt: crate::prepared::packaging::PackOptions) -> crate::prepared::packaging::PackOptions {
    if !is_rock(plan) {
        return opt;
    }
    opt.capacity_hosts.extend(armageddon_capacity_hosts(plan, spec));
    opt.uber_fresnel_bools |= armageddon_fresnel_on();
    opt.capacity_ribbons |= armageddon_ribbon_on();
    opt
}

fn is_rock(plan: &MissilePlan) -> bool {
    if plan.skill != ARMAGEDDON {
        return false;
    }
    let rock = ROCK_PROGRAM.lock().map(|g| g.clone()).unwrap_or_default();
    !rock.is_empty() && plan.program.eq_ignore_ascii_case(&rock)
}

/// druid round-5 DIAGNOSTIC, not a fix (off by default; draw time, so no cache key or pack changes):
/// `D2R_DRAW_OMIT=<program substring>:<layer>[/<renderer>],..;..` withholds the records of the named source
/// layers of matching programs, to find which layer draws a defect (Armageddon impact:
/// `exp_arrow_explode_armageddon:3`).
pub fn draw_omit(key: &str, layer_of: &dyn Fn(usize) -> Option<(usize, u64)>, recs: &mut Vec<(usize, crate::map_particles::ParticleFrame)>) {
    static PLAN: std::sync::OnceLock<Vec<(String, Vec<(usize, Option<u64>)>)>> = std::sync::OnceLock::new();
    let plan = PLAN.get_or_init(|| {
        let v = std::env::var("D2R_DRAW_OMIT").unwrap_or_default();
        let plan: Vec<_> = v
            .split(';')
            .filter_map(|g| g.split_once(':'))
            .map(|(p, list)| {
                let items = list
                    .split(',')
                    .filter_map(|i| match i.trim().split_once('/') {
                        Some((l, r)) => Some((l.trim().parse().ok()?, Some(r.trim().parse().ok()?))),
                        None => Some((i.trim().parse().ok()?, None)),
                    })
                    .collect();
                (p.trim().to_ascii_lowercase(), items)
            })
            .collect();
        if !plan.is_empty() {
            println!("906 druid D2R_DRAW_OMIT diagnostic: {plan:?} (records withheld at draw time)");
        }
        plan
    });
    if plan.is_empty() {
        return;
    }
    let key = key.to_ascii_lowercase();
    for (program, items) in plan {
        if key.contains(program.as_str()) {
            recs.retain(|(r, _)| !layer_of(*r).is_some_and(|(l, rr)| items.iter().any(|(il, ir)| *il == l && ir.map_or(true, |x| x == rr))));
        }
    }
}

/// The rock program of the last Armageddon plan read (the capacity host applies to it only).
static ROCK_PROGRAM: Mutex<String> = Mutex::new(String::new());

/// A moving-owner capacity host for the Armageddon rock. The
/// live rock flies the DualMissileWithZ fall (cltdofunc 92: [`MeteorFall`] from the cltcalc payload, `step` per
/// 25 Hz frame for cltcalc1 frames, SOURCE), while the pack's flight host stands still (missiles.txt Vel 0), so the
/// distance-driven trail layers got fewer slots than live particles (b3 record guards). This host only reserves slots
/// (wristcap path: zero capture samples); heading identity (the live heading = the fall direction, HYPOTHESIS).
pub fn armageddon_capacity_hosts(plan: &MissilePlan, spec: &crate::prepared::packaging::EffectSpec) -> Vec<crate::prepared::packaging::SimulationHost> {
    if !armageddon_fall_on() || !is_rock(plan) {
        return Vec::new();
    }
    let Some(Extra::Armageddon { fall, .. }) = extra(ARMAGEDDON) else { return Vec::new() };
    let f = MeteorFall::from_payload(fall.0, fall.1, fall.2);
    let flight = crate::prepared::packaging::EffectFlight {
        sim: spec.sim.clone(),
        velocity: f.step.map(|v| v * CLASSIC_HZ),
        q: [0.0, 0.0, 0.0, 1.0],
        range_s: Some(f.frames as f32 / CLASSIC_HZ),
    };
    vec![crate::prepared::packaging::SimulationHost(Arc::new(flight))]
}

/// The points of one Armageddon: server seed chain (param1 -> roll % 1000000 per tick), up to 5 tries in range.
pub fn armageddon_point(param1: &mut u32, caster: [i32; 2], range: i32, free: &dyn Fn([i32; 2]) -> bool) -> Option<[i32; 2]> {
    let mut seed = Seed { low: *param1, high: PATH_HIGH_SEED };
    *param1 = roll(&mut seed) % 1_000_000;
    for _ in 0..ARMAGEDDON_TRIES {
        let x = (roll(&mut seed) % (2 * range + 1) as u32) as i32 - range + caster[0];
        let y = (roll(&mut seed) % (2 * range + 1) as u32) as i32 - range + caster[1];
        if free([x, y]) {
            return Some([x, y]);
        }
    }
    None
}

pub struct ArmageddonTicker {
    release: u32,
    param1: u32,
    rocks: usize,
}

impl ArmageddonTicker {
    /// The rock falling onto cell `p` and its landing units (explosion, fire).
    #[allow(clippy::too_many_arguments)]
    fn meteor_units(&mut self, ctx: &TickCtx, p: [i32; 2], frames: i32, every: i32, range: i32, fall: ([i64; 3], [i64; 3], u32), hits: usize, server: bool) -> Vec<EffectUnit> {
        let plan = ctx.plan;
        let y = ctx.caster_pos[1];
        let c = cell_centre_world(p, y);
        let f = MeteorFall::from_payload(fall.0, fall.1, fall.2);
        let mut units = Vec::new();
        let mut u = EffectUnit::missile(plan, ctx.cast, [c[0] + f.start[0], c[1] + f.start[1], c[2] + f.start[2]], f.path(0.0).1, 0.0);
        u.delay_s = 0.0;
        u.motion = Arc::new(f);
        u.label = "Armageddon rock".into();
        if self.rocks == 0 {
            u.policies = vec![
                if server {
                    "state armageddon: one rock per server 0xA3 of this caster at the server's point while state 145 is held".to_string()
                } else {
                    format!("state armageddon {frames} frames; every Param4 {every} frames a point within aurarange {range} of the caster cell (SrvActive146 seed chain param1 -> roll % 1000000, up to {ARMAGEDDON_TRIES} tries, SOURCE); initial param1 = caster cell x (HOST POLICY); cell test 0x5 on the plan grid, LOS not tested (UNRESOLVED); one ticker per caster: a recast refreshes it (druid_state)")
                },
                format!("rock: DualMissileWithZ (cltdofunc 92, SOURCE) legacy-3D start {:?} / step {:?} for {} frames (the Meteor fall port; HYPOTHESIS: x2048 payload as meteorcenter); armageddontail has no VFX; armageddonexplosion + armageddonfire at the landing (CltHitFn55_FallingRock: CltHitSubMissile1..3, SOURCE redivivus)", fall.0, fall.1, fall.2),
            ];
        }
        self.rocks += 1;
        // druid-recast 1212: the drawn rock count of this ticker (A/B evidence of the meteor density).
        if self.rocks % 25 == 1 {
            println!("906 druid Armageddon ticker rock {} ({})", self.rocks, if server { "server 0xA3" } else { "local pick" });
        }
        units.push(u);
        for (k, hit) in plan.subs.iter().take(hits).enumerate() {
            let mut e = EffectUnit::ground(&hit.plan, ctx.cast, c, 0.0, hit.plan.range_s());
            e.delay_s = fall.2 as f32 / CLASSIC_HZ;
            e.motion = Arc::new(Fixed { dir: [0.0, 0.0, 1.0] });
            if k == 0 {
                e.running_for_life = false;
                e.label = "Armageddon explosion".into();
            } else {
                // armageddonfire (Range 37, ground_fire_small): runs for its Range as a ground fire.
                e.label = format!("Armageddon {}", hit.plan.missile);
            }
            units.push(e);
        }
        units
    }
}

impl CastTicker for ArmageddonTicker {
    fn frame(&mut self, frame: u32, ctx: &TickCtx) -> TickOut {
        use super::druid_state as ds;
        let Some(Extra::Armageddon { frames, every, range, fall, hits }) = extra(ARMAGEDDON) else { return TickOut { units: Vec::new(), done: true } };
        let caster = ds::tick_caster();
        // druid-recast 1212 HOOK: in server mode this caster's ticker runs while the server holds the state.
        let mut out = TickOut { units: Vec::new(), done: ds::ticker_done(ARMAGEDDON, caster, frame, self.release + frames as u32) };
        if frame < self.release || out.done {
            return out;
        }
        if let Some(id) = caster.filter(|_| ds::server_driven(caster)) {
            // druid-recast 1212 HOOK (server mode): the server's meteors (0xA3), no local point pick.
            for [x, z] in ds::take_meteors(id) {
                let p = world_cell([x, 0.0, z]);
                out.units.extend(self.meteor_units(ctx, p, frames, every, range, fall, hits, true));
                ds::trace_active(id, ARMAGEDDON, "rock", format_args!("cell={p:?} ordinal={}", self.rocks));
            }
            return out;
        }
        if (frame - self.release) % every as u32 != 0 {
            return out;
        }
        let caster = world_cell(ctx.caster_pos);
        let Some(p) = armageddon_point(&mut self.param1, caster, range, &|c| cell_free(c, 0x5)) else { return out };
        out.units.extend(self.meteor_units(ctx, p, frames, every, range, fall, hits, false));
        out
    }
}

impl CastSkill for Armageddon {
    fn id(&self) -> u32 {
        ARMAGEDDON
    }
    fn sources(&self) -> &'static [&'static str] {
        DRUID_SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some(("D2R_ARMAGEDDON", "turned off by D2R_ARMAGEDDON=0"))
    }
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        armageddon_plan(read)
    }
    fn spawn(&self, _plan: &MissilePlan, _cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        Some(Ok(Vec::new()))
    }
    fn units_later(&self) -> bool {
        true
    }
    fn ticker(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        let release = (cast.release.time.max(0.0) * CLASSIC_HZ).ceil() as u32;
        Some(Box::new(ArmageddonTicker { release, param1: world_cell(cast.origin)[0] as u32, rocks: 0 }))
    }
}

// ---------------------------------------------------------------- Hurricane

pub struct Hurricane;
pub static HURRICANE_SKILL: Hurricane = Hurricane;

pub fn hurricane_plan(read: Read) -> std::result::Result<MissilePlan, String> {
    let t = Tables::read(read)?;
    let s = t.skill(HURRICANE)?;
    let name = s.get("skill").cloned().unwrap_or_default();
    let a = col(s, "cltmissilea").ok_or(format!("{name}: no cltmissilea"))?.to_string();
    let mut plan = row_plan(read, &t, &a, HURRICANE, &name)?;
    for k in ["cltmissileb", "cltmissilec"] {
        let m = col(s, k).ok_or(format!("{name}: no {k}"))?;
        plan.subs.push(sub_unit(row_plan(read, &t, m, HURRICANE, &name)?));
    }
    for p in std::iter::once(&plan).chain(plan.subs.iter().map(|s| &s.plan)) {
        if int(t.missile(&p.missile)?, "pCltDoFunc") != Some(60) {
            return Err(format!("{}: pCltDoFunc not 60", p.missile));
        }
    }
    with_caster(read, s, &mut plan);
    keep(HURRICANE, Extra::Hurricane { frames: aura_frames(s)?, rounds: calc_int(s, "cltcalc1")?.max(0), height: calc_int(s, "cltcalc2")?.max(1) });
    Ok(plan)
}

/// The orbit of one hurricane missile: Q16 subtile positions after 0 ..= range updates from `spawn` (cell), the
/// owner cell `pivot`, the initial aim `aim` (relative), stored velocity Q16 x 256.
pub fn orbit(spawn: [i32; 2], pivot: [i32; 2], aim: [i32; 2], stored: i32, range: i32) -> Vec<[i64; 2]> {
    let mut pos = spawn.map(|c| c as i64 * 65536 + 32768);
    let mut dir = super::firewall::dir_q12([0, 0], aim);
    let mut out = vec![pos];
    for k in 0..range.max(0) {
        let remaining = range - k;
        if remaining % 2 == 0 {
            let cur = pos.map(|p| p.div_euclid(65536) as i32);
            let d = [cur[0] - pivot[0], cur[1] - pivot[1]];
            dir = super::firewall::dir_q12([0, 0], [d[1], -d[0]]);
        }
        pos = [pos[0] + dir[0] as i64 * stored as i64 / 256, pos[1] + dir[1] as i64 * stored as i64 / 256];
        out.push(pos);
    }
    out
}

/// Sampled 25 Hz motion (zero order, as the approved Charged Bolt display): offsets from the anchor per update.
pub struct Sampled {
    pub points: Vec<[f32; 3]>,
}
impl Sampled {
    fn at(&self, t: f32) -> (usize, [f32; 3]) {
        let k = ((t.max(0.0) * CLASSIC_HZ + 1e-5).floor() as usize).min(self.points.len() - 1);
        (k, self.points[k])
    }
}
impl EffectMotion for Sampled {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let (k, p) = self.at(t);
        let q = self.points[(k + 1).min(self.points.len() - 1)];
        let d = [q[0] - p[0], 0.0, q[2] - p[2]];
        let l = (d[0] * d[0] + d[2] * d[2]).sqrt();
        (p, if l > 1e-6 { [d[0] / l, 0.0, d[2] / l] } else { [0.0, 0.0, 1.0] })
    }
    fn speed_at(&self, t: f32) -> f32 {
        let (k, p) = self.at(t);
        if k + 1 >= self.points.len() {
            return 0.0;
        }
        let q = self.points[k + 1];
        ((q[0] - p[0]).powi(2) + (q[2] - p[2]).powi(2)).sqrt() * CLASSIC_HZ
    }
}

pub struct HurricaneTicker {
    release: u32,
    seed: Seed,
    made: usize,
}

impl CastTicker for HurricaneTicker {
    fn frame(&mut self, frame: u32, ctx: &TickCtx) -> TickOut {
        let Some(Extra::Hurricane { frames, rounds, height }) = extra(HURRICANE) else { return TickOut { units: Vec::new(), done: true } };
        // druid-recast 1212 HOOK: in server mode this caster's wind runs while the server holds state 144.
        let caster = super::druid_state::tick_caster();
        let mut out = TickOut { units: Vec::new(), done: super::druid_state::ticker_done(HURRICANE, caster, frame, self.release + frames as u32) };
        if frame < self.release || out.done {
            return out;
        }
        let plan = ctx.plan;
        if frame % 25 == 1 && let Some(id) = caster {
            super::druid_state::trace_active(id, HURRICANE, "wind", format_args!("frame={frame} root={:?}", ctx.caster_pos));
        }
        let owner = world_cell(ctx.caster_pos);
        let anchor = cell_centre_world(owner, ctx.caster_pos[1]);
        for _ in 0..rounds * 3 {
            let r = (roll(&mut self.seed) & 7) as usize;
            let (ox, oy) = (RING_X[r], RING_Y[r]);
            // 0 -> cltmissileb (rock), 1 -> cltmissilec (tree), 2 -> cltmissilea (swoosh).
            let p = match roll(&mut self.seed) % 3 {
                0 => &plan.subs[0].plan,
                1 => &plan.subs[1].plan,
                _ => plan,
            };
            let z = roll(&mut self.seed) % height as u32;
            let h = super::meteor::legacy3d_world([0, 0, z as i64 * 2048])[1];
            let range = p.range_frames as i32;
            let q = orbit([owner[0] + ox, owner[1] + oy], owner, [oy, -ox], firewall_velocity(p.vel), range);
            let base = q[0];
            let points = q.iter().map(|c| [((c[0] - base[0]) as f32 / 65536.0 + ox as f32) * 2.0, h, ((c[1] - base[1]) as f32 / 65536.0 + oy as f32) * 2.0]).collect();
            let motion = Sampled { points };
            let mut u = EffectUnit::missile(p, ctx.cast, anchor, motion.path(0.0).1, 0.0);
            u.delay_s = 0.0;
            u.motion = Arc::new(motion);
            u.label = format!("Hurricane {}", p.missile);
            u.light = false;
            if self.made == 0 {
                u.policies = vec![
                    format!("state hurricane {frames} frames; every client frame cltcalc1 {rounds} x 3 MultiMissileDirected (SKILL_ProcessActiveStateEffects each client frame, SOURCE): ring [low & 7], pick roll % 3 -> {} / {} / {}, height roll % cltcalc2 {height} (SetPosVectorShifted: HYPOTHESIS x2048 legacy-3D height)", plan.subs[0].plan.missile, plan.subs[1].plan.missile, plan.missile),
                    "orbit: CltDoFn60 re-aims every even remaining frame at cur + (dy, -dx) around the owner cell at creation (SOURCE), Q12 direction of the integer delta (HYPOTHESIS for PATH_CalculatePath), stored velocity (Vel << 8) * 75 / 100 per update; 25 Hz zero-order display; caster seed = cast origin bits (HOST POLICY); unit lights off (HOST POLICY: up to ~190 at once); no damage (ES)".into(),
                ];
            }
            self.made += 1;
            out.units.push(u);
        }
        out
    }
}

impl CastSkill for Hurricane {
    fn id(&self) -> u32 {
        HURRICANE
    }
    fn sources(&self) -> &'static [&'static str] {
        DRUID_SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some(("D2R_HURRICANE", "turned off by D2R_HURRICANE=0"))
    }
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        hurricane_plan(read)
    }
    fn spawn(&self, _plan: &MissilePlan, _cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        Some(Ok(Vec::new()))
    }
    fn units_later(&self) -> bool {
        true
    }
    fn ticker(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        let release = (cast.release.time.max(0.0) * CLASSIC_HZ).ceil() as u32;
        let seed = Seed { low: cast.origin[0].to_bits() | 1, high: cast.origin[2].to_bits() };
        Some(Box::new(HurricaneTicker { release, seed, made: 0 }))
    }
}

// ---------------------------------------------------------------- Cyclone Armor

/// The state port of Cyclone Armor (overlay1, duration, caster overlay).
static CYCLONE_STATE: super::state::State = super::state::State {
    id: CYCLONE_ARMOR,
    sources: &["wiki/Skills/Druid/235-Cyclone Armor", "skills.txt 235 srvdofunc 18 (SKILLS_SrvDo018_DefensiveBuff), aurastate cyclonearmor", "states.txt cyclonearmor overlay1..3, setfunc 8 / remfunc 5 (PLRSKILLS_StateSetFn08_CycloneArmor)", "overlay.txt cyclonearmorNfront / back (Character druid)"],
};

/// Cyclone Armor: the state port plus the tier overlays of `PLRSKILLS_StateSetFn08_CycloneArmor` (redivivus,
/// legacy code reconstruction): tier 3 while the absorb pool is above two thirds (a fresh state) -> overlay3, 2 and 1
/// each with the next overlay.txt row (front + back). The absorb pool belongs to the ES overhaul: the viewer shows the
/// fresh-state tier for the whole state.
pub struct CycloneArmor;
pub static CYCLONE_ARMOR_SKILL: CycloneArmor = CycloneArmor;

/// The tier overlays besides overlay1: (overlay.txt name, program, offset), kept from the plan read.
static CYCLONE_TIERS: Mutex<Vec<(String, String, [f32; 3])>> = Mutex::new(Vec::new());

/// overlay.txt names of states.txt overlay1..3 and their next rows (tier 3 = all three pairs).
pub fn cyclone_overlays(states: &[BTreeMap<String, String>], overlays: &[BTreeMap<String, String>], state: &str) -> std::result::Result<Vec<String>, String> {
    let st = states.iter().find(|r| r.get("state").is_some_and(|v| v.eq_ignore_ascii_case(state))).ok_or(format!("states.txt has no row {state}"))?;
    if int(st, "setfunc") != Some(8) {
        return Err(format!("states.txt {state}: setfunc {:?}, the port covers 8", int(st, "setfunc")));
    }
    let id_of = |n: &str| overlays.iter().find(|r| r.get("overlay").is_some_and(|v| v.eq_ignore_ascii_case(n))).and_then(|r| int(r, "*ID"));
    let name_of = |id: i32| overlays.iter().find(|r| int(r, "*ID") == Some(id)).and_then(|r| r.get("overlay").cloned());
    let mut out = Vec::new();
    for k in ["overlay1", "overlay2", "overlay3"] {
        let Some(n) = col(st, k) else { continue };
        let id = id_of(n).ok_or(format!("overlay.txt has no row {n}"))?;
        out.push(n.to_string());
        out.push(name_of(id + 1).ok_or(format!("overlay.txt has no row {}", id + 1))?);
    }
    Ok(out)
}

impl CastSkill for CycloneArmor {
    fn id(&self) -> u32 {
        CYCLONE_ARMOR
    }
    fn sources(&self) -> &'static [&'static str] {
        CYCLONE_STATE.sources
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        CYCLONE_STATE.off_switch()
    }
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        let mut top = CYCLONE_STATE.plan(read)?;
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skills.iter().find(|r| int(r, "*Id") == Some(CYCLONE_ARMOR as i32)).ok_or("skills.txt has no row 235")?;
        let state = col(s, "aurastate").ok_or("Cyclone Armor: no aurastate")?.to_string();
        let states = tsv_rows(&read(super::state::STATES_TXT)?);
        let overlays = tsv_rows(&read("data/global/excel/overlay.txt")?);
        let names = cyclone_overlays(&states, &overlays, &state)?;
        let class = s.get("charclass").cloned().unwrap_or_default();
        let mut tiers = Vec::new();
        let caster_of = |n: &String| {
            let row: BTreeMap<String, String> = [("castoverlay".to_string(), n.clone()), ("charclass".to_string(), class.clone())].into_iter().collect();
            caster_plan(read, &row)
        };
        // The base state overlay is overlay1, or the next row when overlay1's HD definition is empty (state hook).
        let base = match names.first().map(&caster_of) {
            Some(Err(e)) if e.ends_with(": no program") => 1,
            _ => 0,
        };
        for (i, n) in names.iter().enumerate() {
            if i == base {
                continue;
            }
            match caster_of(n) {
                Err(e) if e.ends_with(": no program") => {
                    println!("906 druid Cyclone Armor tier overlay {n}: empty HD definition (nothing drawn, SOURCE)");
                    continue;
                }
                Ok(Some(c)) => {
                    let mut p = super::diabclip::clip_plan(CYCLONE_ARMOR, "Cyclone Armor", &c.program, top.range_s());
                    p.entity = c.definition.clone();
                    p.offset = c.offset;
                    top.subs.push(sub_unit(p));
                    tiers.push((n.clone(), c.program, c.offset));
                }
                Ok(None) => {}
                Err(e) => println!("906 druid Cyclone Armor tier overlay {n} not drawn ({e})"),
            }
        }
        if let Ok(mut g) = CYCLONE_TIERS.lock() {
            *g = tiers;
        }
        Ok(top)
    }
    fn pack_host(&self, plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
        CYCLONE_STATE.pack_host(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        let units = match CYCLONE_STATE.spawn(plan, cast)? {
            Ok(u) => u,
            Err(e) => return Some(Err(e)),
        };
        let mut out = units.clone();
        let tiers = CYCLONE_TIERS.lock().map(|g| g.clone()).unwrap_or_default();
        if let Some(base) = units.iter().find(|u| u.program == plan.program) {
            for (n, program, offset) in &tiers {
                let mut u = base.clone();
                u.program = program.clone();
                u.offset = *offset;
                u.policies = Vec::new();
                u.label = format!("Cyclone Armor {n}");
                out.push(u);
            }
        }
        if let Some(first) = out.first_mut() {
            first.policies.push(format!(
                "tier overlays: PLRSKILLS_StateSetFn08_CycloneArmor (SOURCE) adds overlay1..3 with the next overlay.txt row (front + back) at tier 3 = absorb pool above two thirds; the fresh-state tier is held for the whole state (the pool is ES overhaul); {} more overlay(s): {}",
                tiers.len(),
                tiers.iter().map(|t| t.0.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        Some(Ok(out))
    }
}

// ---------------------------------------------------------------- Werewolf / Werebear

pub const WEREWOLF: u32 = 223;
pub const WEREBEAR: u32 = 228;

/// The avatar's current form state ("human", "wolf", "bear"), fed every frame by the class tick.
static FORM: Mutex<String> = Mutex::new(String::new());

/// The registry entry of a druid Druid port (`class_plans` keeps it instead of its class path), None when
/// the id is not one of them or its off switch is 0.
/// The overlay.txt row after `name` (by `*ID`): StateSetFn08 adds it together with each overlay1..3.
pub fn next_overlay(read: Read, name: &str) -> std::result::Result<String, String> {
    let overlays = tsv_rows(&read("data/global/excel/overlay.txt")?);
    let id = overlays.iter().find(|r| r.get("overlay").is_some_and(|v| v.eq_ignore_ascii_case(name))).and_then(|r| int(r, "*ID")).ok_or(format!("overlay.txt has no row {name}"))?;
    overlays.iter().find(|r| int(r, "*ID") == Some(id + 1)).and_then(|r| r.get("overlay").cloned()).ok_or(format!("overlay.txt has no row {}", id + 1))
}

pub fn registry_skill(id: u32) -> Option<&'static dyn CastSkill> {
    const IDS: [u32; 10] = [super::arctic_blast::ARCTIC_BLAST, FIRESTORM, ERUPTION, CYCLONE_ARMOR, TWISTER, TORNADO, ARMAGEDDON, HURRICANE, WEREWOLF, WEREBEAR];
    if !IDS.contains(&id) {
        return None;
    }
    super::REGISTRY.iter().copied().find(|k| k.id() == id && !k.turned_off())
}

pub fn set_form(form: &str) {
    if let Ok(mut g) = FORM.lock() {
        if g.as_str() != form {
            *g = form.to_string();
        }
    }
}
fn form() -> String {
    FORM.lock().map(|g| g.clone()).unwrap_or_default()
}

/// Werewolf 223 / Werebear 228: cltstfunc 45 `Skills_CltStFunc_AddAuraToggleOverlay` (redivivus SkillsDru.cpp,
/// legacy code reconstruction): cltoverlaya (wolf_into / bear_into) on the caster, cltoverlayb (wolf_undo /
/// bear_undo) when the unit already has the aurastate. The body change itself is the viewer's form session.
pub struct Morph {
    pub id: u32,
}
pub static WEREWOLF_SKILL: Morph = Morph { id: WEREWOLF };
pub static WEREBEAR_SKILL: Morph = Morph { id: WEREBEAR };

/// (aurastate, into program/offset, undo program/offset) kept from the plan read.
/// druid-skills3: each overlay with its HD owner lifetime (`overlay_clock`, overlay.txt AnimRate + the celheaders / DCC
/// frame count).
/// druid-skills3: the morph overlay program of `wolf_into` / `wolf_undo` / `bear_into` / `bear_undo` (overlay.txt
/// `expansion\druidmorph`, overlays/common/*.json).
pub const MORPH_PROGRAM: &str = "data/hd/vfx/particles/overlays/common/wolf_into/vfx_druidmorph.particles";

/// druid-skills3 (user verdict 2026-12-11 "fire effect is missing"): `vfx_druidmorph` reads `view.direction` (layers 2
/// and 4, census `druid_morph_gate`) and gets the optical (right-handed, view x reflectZ) camera, as the shrine,
/// gleam and object/ambient effects do. SOURCE: `ViewInput::camera` takes forward from -row 2 (PopcornFX
/// `updateCameras`), and the original renders with view x reflectZ (wiki Technical/Connected client portals and objects,
/// "Stock against mirrored (optical) view"). Under the stock map view the orb and the fire column sat behind the body
/// (the orb peeked over the head; the column was hidden by the form). The cast path keeps the stock view for other
/// programs (approved Paladin visuals). Off: `D2R_MORPH_OPTICAL=0`.
pub fn optical_view(program: &str) -> bool {
    program.replace('\\', "/").eq_ignore_ascii_case(MORPH_PROGRAM) && std::env::var("D2R_MORPH_OPTICAL").map_or(true, |v| v.trim() != "0")
}

static MORPH: Mutex<BTreeMap<u32, (String, (String, [f32; 3], f32), Option<(String, [f32; 3], f32)>)>> = Mutex::new(BTreeMap::new());

impl CastSkill for Morph {
    fn id(&self) -> u32 {
        self.id
    }
    fn sources(&self) -> &'static [&'static str] {
        &["wiki/Skills/Druid/223-Werewolf, 228-Werebear", "skills.txt cltstfunc 45, cltoverlaya / cltoverlayb, aurastate wolf / bear", "redivivus D2Client SkillsDru.cpp Skills_CltStFunc_AddAuraToggleOverlay (legacy code reconstruction)", "overlay.txt wolf_into / wolf_undo / bear_into / bear_undo (Character common)"]
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some(("D2R_MORPH", "turned off by D2R_MORPH=0"))
    }
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skills.iter().find(|r| int(r, "*Id") == Some(self.id as i32)).ok_or(format!("skills.txt has no row {}", self.id))?;
        let name = s.get("skill").cloned().unwrap_or_default();
        if int(s, "cltstfunc") != Some(45) {
            return Err(format!("{name}: cltstfunc {:?}, the port covers 45", int(s, "cltstfunc")));
        }
        let state = col(s, "aurastate").ok_or(format!("{name}: no aurastate"))?.to_string();
        let class = s.get("charclass").cloned().unwrap_or_default();
        // druid-skills3 (user verdict 2026-12-11 "fire effect is missing"): the overlay's HD owner runs for the overlay
        // clock (`overlay_clock::owner_seconds`: Frames x 16 / AnimRate ticks at 25 Hz, the 1.14d overlay tick in the
        // redivivus Gfx.cpp reconstruction; wolf_into 13 frames at 20, wolf_undo at 10), not for the 0.2 s cast clip.
        let overlay = |k: &str| -> std::result::Result<Option<(String, [f32; 3], f32)>, String> {
            let Some(n) = col(s, k) else { return Ok(None) };
            let row: BTreeMap<String, String> = [("castoverlay".to_string(), n.to_string()), ("charclass".to_string(), class.clone())].into_iter().collect();
            let life = super::overlay_clock::overlay_clock(read, n).map(|c| c.owner_seconds()).map_err(|e| format!("{name}: overlay {n} clock: {e}"))?;
            Ok(caster_plan(read, &row)?.map(|c| (c.program, c.offset, life)))
        };
        let into = overlay("cltoverlaya")?.ok_or(format!("{name}: no cltoverlaya"))?;
        let undo = overlay("cltoverlayb").unwrap_or_else(|e| {
            println!("906 druid {name}: cltoverlayb not drawn ({e})");
            None
        });
        let mut plan = super::diabclip::clip_plan(self.id, &name, &into.0, into.2);
        plan.offset = into.1;
        if let Some(u) = &undo {
            let mut p = super::diabclip::clip_plan(self.id, &name, &u.0, u.2);
            p.offset = u.1;
            plan.subs.push(sub_unit(p));
        }
        if let Ok(mut g) = MORPH.lock() {
            g.insert(self.id, (state, into, undo));
        }
        Ok(plan)
    }
    fn pack_host(&self, plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
        CYCLONE_STATE.pack_host(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        let Some((state, into, undo)) = MORPH.lock().ok().and_then(|g| g.get(&self.id).cloned()) else { return Some(Err(format!("{} plan not read", plan.skill_name))) };
        let form = form();
        let reverting = form.eq_ignore_ascii_case(&state);
        let (program, offset, life, which) = match (&undo, reverting) {
            (Some(u), true) => (u.0.clone(), u.1, u.2, "cltoverlayb"),
            _ => (into.0.clone(), into.1, into.2, "cltoverlaya"),
        };
        let yaw = cast.facing[0].atan2(cast.facing[2]);
        let u = EffectUnit {
            program,
            anchor: cast.origin,
            delay_s: 0.0,
            life_s: life.max(0.04),
            offset,
            track: None,
            missile_frames: None,
            motion: Arc::new(super::state::Follow::new(cast.origin, yaw, crate::map_particles::buff::avatar_root())),
            running_for_life: true,
            hide_at_end: false,
            light: false,
            label: format!("{} {which}", plan.skill_name),
            host_ints: Vec::new(),
            seed: None,
            policies: vec![format!(
                "{which} at the cast start (cltstfunc 45 AddAuraToggleOverlay, SOURCE): form {form:?} vs aurastate {state} ({}); follows the avatar root (state Follow, HYPOTHESIS); isRunning for the overlay clock {life:.3} s (overlay_clock, SOURCE rule), then to its own end",
                if reverting { "in the state: undo" } else { "not in the state: into" },
            )],
        };
        Some(Ok(vec![u]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> std::path::PathBuf {
        std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    #[test]
    fn eruption_rolls_stay_in_the_square() {
        let c = eruption_cracks([100, 50], 80, 7, 6, &|_| true);
        assert_eq!(c.len(), 14); // remaining 78, 72, ..., 0 -> 14 frames
        assert!(c.iter().all(|(_, p)| (-6..=5).contains(&(p[0] - 100)) && (-6..=5).contains(&(p[1] - 50))));
        assert_eq!(c[0].0, 2);
    }

    #[test]
    fn hurricane_orbit_stays_near_the_owner() {
        let q = orbit([107, 50], [100, 50], [0, -7], firewall_velocity(18), 20);
        assert_eq!(q.len(), 21);
        for p in &q {
            let d = (((p[0] as f64 / 65536.0 - 100.5).powi(2) + (p[1] as f64 / 65536.0 - 50.5).powi(2)).sqrt()) as f32;
            assert!((5.0..12.0).contains(&d), "{d}");
        }
    }

    /// druid-skills3: the wereform overlays run for their overlay clock (installed overlay.txt + celheaders / DCC):
    /// longer than the 0.2 s cast clip; the undo overlay (AnimRate 10) twice the into overlay (AnimRate 20).
    #[test]
    fn morph_overlays_run_for_the_overlay_clock() {
        let r: Read = &read;
        let mut out = Vec::new();
        for n in ["wolf_into", "wolf_undo", "bear_into", "bear_undo"] {
            let c = super::super::overlay_clock::overlay_clock(r, n).unwrap();
            out.push((n, c.owner_seconds(), c.updates(25)));
        }
        println!("MORPH overlay clocks {out:?}");
        assert!(out.iter().all(|(_, s, _)| *s > 0.2), "{out:?}");
        assert!((out[1].1 / out[0].1 - 2.0).abs() < 0.1 && (out[3].1 / out[2].1 - 2.0).abs() < 0.1, "{out:?}");
        assert!(WEREWOLF_SKILL.plan(r).is_ok() && WEREBEAR_SKILL.plan(r).is_ok());
    }

    #[test]
    fn druid_confirmed_tickers_draw_only_received_cells_and_follow_the_moving_root() {
        use super::super::druid_state as ds;
        use crate::world_frame::DruidState;
        let _guard = ds::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let plan = ARMAGEDDON_SKILL.plan(&read).unwrap();
        let wind = HURRICANE_SKILL.plan(&read).unwrap();
        let cast = crate::map_particles::cast::druid_context([40., 2., 80.]);
        let mut rocks = ARMAGEDDON_SKILL.ticker(&plan, &cast).unwrap();
        let mut hurricane = HURRICANE_SKILL.ticker(&wind, &cast).unwrap();
        let mut ctx = TickCtx { plan: &plan, cast: &cast, t_s: 0., caster_pos: cast.origin,
            caster_active: true, held: false, held_s: 0., input_present: false };
        ds::reset();
        ds::set_server(true);
        ds::set_tick_caster(Some(7));
        let state = |skill: u32| DruidState { player: 7, remote_generation: Some(2), activation: u64::from(skill), skill, meteors_xz: vec![] };
        ds::replace(vec![state(249), state(250)]);
        // No events for many local pick intervals, past table expiry.
        for f in 1..=270 {
            let frame = rocks.frame(f, &ctx);
            assert!(!frame.done && frame.units.is_empty());
        }
        let mut a = state(249);
        a.meteors_xz = vec![[12., 20.], [14., 22.], [12., 20.]];
        ds::replace(vec![a, state(250)]);
        let frame = rocks.frame(271, &ctx);
        let cells = frame.units.iter().filter(|u| u.label == "Armageddon explosion").map(|u| world_cell(u.anchor)).collect::<Vec<_>>();
        assert_eq!(cells, [[6, 10], [7, 11], [6, 10]]);
        assert!(rocks.frame(272, &ctx).units.is_empty());
        ctx.plan = &wind;
        for (f, at) in [(1, cast.origin), (271, [60., 4., 90.])] {
            ctx.caster_pos = at;
            let out = hurricane.frame(f, &ctx);
            assert!(!out.done && !out.units.is_empty());
            assert!(out.units.iter().all(|u| u.anchor == cell_centre_world(world_cell(at), at[1])));
        }
        ds::replace(vec![]);
        assert!(hurricane.frame(272, &ctx).done);
        ds::set_tick_caster(None);
        ds::reset();
        ds::set_server(false);
    }

    /// One CPU batch over the installed tables: every Druid plan of this module (druid).
    #[test]
    fn druid_plans_from_the_installed_tables() {
        let r: Read = &read;
        let mut fails = Vec::new();
        for (id, p) in [
            (FIRESTORM, FIRESTORM_SKILL.plan(r)),
            (TWISTER, TWISTER_SKILL.plan(r)),
            (TORNADO, TORNADO_SKILL.plan(r)),
            (ERUPTION, ERUPTION_SKILL.plan(r)),
            (ARMAGEDDON, ARMAGEDDON_SKILL.plan(r)),
            (HURRICANE, HURRICANE_SKILL.plan(r)),
            (CYCLONE_ARMOR, CYCLONE_ARMOR_SKILL.plan(r)),
            (230, super::super::arctic_blast::ARCTIC_BLAST_SKILL.plan(r)),
            (WEREWOLF, WEREWOLF_SKILL.plan(r)),
            (WEREBEAR, WEREBEAR_SKILL.plan(r)),
        ] {
            match p {
                Ok(p) => println!(
                    "PLAN {id} {} {} program {} subs [{}] caster {:?} withheld {:?}",
                    p.skill_name,
                    p.missile,
                    p.program,
                    p.subs.iter().map(|s| format!("{} {}", s.plan.missile, s.plan.program)).collect::<Vec<_>>().join(", "),
                    p.caster.as_ref().map(|c| c.program.clone()),
                    p.caster_withheld
                ),
                Err(e) => fails.push(format!("{id}: {e}")),
            }
        }
        assert!(fails.is_empty(), "{fails:#?}");
        // Arctic Blast's cltstfunc 15 caster overlay is the row's prgoverlay arctic_blast_cast.
        let arctic = super::super::arctic_blast::ARCTIC_BLAST_SKILL.plan(r).unwrap();
        let caster = arctic.caster.as_ref().map(|c| (c.overlay.clone(), c.program.clone()));
        assert!(caster.as_ref().is_some_and(|(o, p)| o == "arctic_blast_cast" && p.ends_with("vfx_druid_ArticBlastCast.particles")), "{caster:?} withheld {:?}", arctic.caster_withheld);
        let tiers = CYCLONE_TIERS.lock().unwrap().clone();
        println!("CYCLONE tiers {tiers:?}");
        // Installed HD: only cyclonearmor_1back has a particle entity; the other five definitions are empty.
        assert!(tiers.len() <= 5);
        match extra(FIRESTORM) {
            Some(Extra::Spread { count, lead, lifetime, fire: Some(f), .. }) => {
                assert_eq!((count, lead, lifetime, f.child_frames, f.no_light_param), (3, true, 40, 15, 4));
                assert!(f.small.is_some() && f.medium.is_some());
            }
            e => panic!("firestorm extra {e:?}"),
        }
        assert!(matches!(extra(TWISTER), Some(Extra::Spread { count: 3, lead: false, lifetime: 50, .. })));
        assert!(matches!(extra(TORNADO), Some(Extra::Spread { count: 1, lead: false, lifetime: 75, .. })));
        assert!(matches!(extra(ERUPTION), Some(Extra::Eruption { center_frames: 80, spread: 7, every: 6 })));
        match extra(ARMAGEDDON) {
            Some(Extra::Armageddon { frames, every, range, fall, hits }) => {
                assert_eq!((frames, every, range, hits), (250, 6, 8, 2), "CltHitSubMissile1 armageddonexplosion + 2 armageddonfire");
                assert_eq!(fall, ([375 * 2048, 0, 625 * 2048], [-15 * 2048, 0, -25 * 2048], 25));
            }
            e => panic!("armageddon extra {e:?}"),
        }
        assert!(matches!(extra(HURRICANE), Some(Extra::Hurricane { frames: 250, rounds: 3, height: 75 })));
        let mut p1 = 0;
        let pts: Vec<_> = (0..20).filter_map(|_| armageddon_point(&mut p1, [100, 100], 8, &|_| true)).collect();
        assert_eq!(pts.len(), 20);
        assert!(pts.iter().all(|p| (p[0] - 100).abs() <= 8 && (p[1] - 100).abs() <= 8));
    }
}
