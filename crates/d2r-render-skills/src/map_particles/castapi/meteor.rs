//! Meteor (skills.txt 56) as a castapi skill: a partial port from classic logic and native observations.
//!
//! Classic placement and observed client behaviour:
//! - Placement: `SKILLS_SrvDo028` creates `srvmissilea` meteorcenter (101) at the target cell (D2MOO
//!   SkillSor.cpp:921, SOURCE); its HD entity `meteor_target_indicator` / `entity_vfx1` (default filter; the
//!   VampireMeteor branch does not pass) = `vfx_meteor_target_indicator.particles`, Range 60 frames (2.4 s).
//! - In 30 reported client controls the impact requests used fixed offsets without RNG.
//!   The client requests 5 meteorexplode (103), 1 whitelightmissile (154) at the centre,
//!   3 firemedium (105) and 15 firesmall (104). The host uses the same offsets at every level.
//!   See [`EXPLODE_XY`] and [`FIRE_XY`] for the evidence behind each sequence.
//! - Child programs (source-filter predicate, firewall): meteorexplode -> `exp_arrow_explode` / `entity_vfx1`
//!   (vfx_exp_arrow_explode, offset (0, 4, 0)); firemedium and firesmall -> `entity_vfx_meteor` =
//!   `vfx_meteor_fire.particles`; whitelightmissile maps to `null` (no program).
//! - Child lives: their own rows' Range (meteorexplode 16, firemedium / firesmall `90 + (lvl * 25)` = 115 at
//!   level 1) using the observed flags (no range override; HYPOTHESIS that flags C001 / 4001 take the
//!   compiled Range path as Blaze's 0x21 does).
//!
//! Open differences (first-cast console line):
//! - the target indicator is WITHHELD: packaging refuses vfx_meteor_target_indicator ([`INDICATOR_WITHHELD`]);
//!   the meteorcenter row still gives the impact time (its Range);
//! - meteortail (102) is created by the handler but its HD entity has no VFX component: nothing to draw (SOURCE);
//! - the falling meteor's world mapping is the conditional legacy-3D entity endpoint (see below; HYPOTHESIS that
//!   it applies to the actual Meteor caller route);
//! - impact time = the end of meteorcenter's Range (60 frames after the release; HYPOTHESIS, the native trigger is
//!   UNRESOLVED; CltParam1 59 / the opaque marker at 57 are not interpreted);
//! - the indicator's legacy animation (CltParam1/2/3 59/25/15) is not applied; whitelight light not drawn;
//! - target gate (squared distance <= 10000 source units) not applied; flames on the target floor height;
//! - the impact sound sorceress_meteor_impact: sound; skill level 1 (AUTHORED).
//!
//! Falling meteor (previously missing from the cast):
//! - the meteorcenter client handler creates meteor (100) and meteortail (102) at elapsed 0 with a legacy-3D payload
//!   (raw position (-1812480, 0, 3020800), velocity
//!   (30720, 0, -51200) per 25 Hz frame). These are the table numbers: position = (-CltParam3 x CltParam1,
//!   0, CltParam2 x CltParam1) x 2048 and velocity = (CltParam3, 0, -CltParam2) x 2048 (missiles.txt meteorcenter
//!   "Missile Frames" 59, "Fall Rate" 25, "Slide Rate" 15), so the meteor reaches the target at frame CltParam1;
//!   [`fall_payload`] reads them from the tables;
//! - conditional legacy-3D mapping: horizontal = 2 x raw / 65536
//!   on world X (entity XZ = 2 x (path XY + raw XY / 65536)), height = raw / 2048 x sqrt(6) / 24: start 55.3 world
//!   units toward -X and 150.5 above the target cell centre, straight to it in 59 game frames ([`MeteorFall`]);
//!   HYPOTHESIS: the entity matrix unit is the viewer world unit and the conditional param6 = 0 route holds for the
//!   Meteor caller; facing = the flight heading (HYPOTHESIS);
//! - program: missiles.json meteor -> vfx_meteor (source-filter predicate), life = meteor Range 60 frames.
//!
//! Impact damage (PORT of D2MOO `MISSMODE_SrvHit14_MeteorCenter_CatapultMeteor_RoyalStrikeMeteor`, SOURCE):
//! meteorcenter's pSrvHitFunc 14 runs `SKILLS_ApplyAreaDamage` at the missile position with nRange = missiles.txt
//! HitPar1 when > 0, else max(`SKILLS_EvaluateSkillFormula`(skills.txt `aurarangecalc`), 1) (ln12 = 6 at level 1);
//! collide's `srv_hit_area_radius` / `area_damage_targets` (the Fire Ball area path) give the radius and the
//! units. Here it runs once, at the impact game frame (the ticker [`MeteorTicker`]); 1 damage point per unit
//! (AUTHORED, as hitend); no per-unit hit effect (SrvHit14 has none; the impact children are drawn).
use super::super::cast::{caster_plan, int, json_of, tsv_rows, Creation, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT, SKILL_LEVEL};
use super::firewall::{cell_of, range_expr, source_program, WORLD_PER_SUBTILE};
use super::super::hitend::{Units, CASTER};
use super::{unit_sub, CastInput, CastSkill, CastTicker, Fixed, EffectMotion, TickCtx, TickOut, EffectUnit};
use std::collections::BTreeMap;
use std::sync::Arc;

pub const METEOR: u32 = 56;
pub const OFF_ENV_METEOR: &str = "D2R_METEOR";

/// Observed client explosion offsets in subtiles from the target. Independent confirmation of
/// the radius and request order is still missing.
pub const EXPLODE_XY: [[i32; 2]; 5] = [[0, 0], [4, 0], [0, 4], [-4, 0], [0, -4]];
/// Fire offsets in subtiles from the target. All 18 ordered pairs match the X/Y arrays in D2MOO
/// (MIT, 2eef3a65, MissMode.cpp:2873-2913, `MISSMODE_CreateMeteor_MoltenBoulderSubmissiles`).
/// The client uses consecutive entries here. The classic server stride does not establish client placement.
pub const FIRE_XY: [[i32; 2]; 18] = [
    [2, -2], [-2, -2], [0, 2],
    [0, 5], [-3, 3], [0, 3], [3, 3], [-1, 2], [1, 1], [-1, -1], [2, -1], [-4, -2], [-3, -2], [-1, -3], [0, -4], [1, -3], [3, -3], [4, -2],
];
/// The observed client split (first 3 medium, remaining 15 small) lacks independent confirmation.
pub const FIRE_MEDIUM_COUNT: usize = 3;
/// Why the target indicator is not drawn (the pack refuses its program; a refused top plan would withhold the skill).
pub const INDICATOR_WITHHELD: &str = "pack refuses vfx_meteor_target_indicator: without shape the Shape sampler decode (samplePosition shape type 1053609165 = 0.4f read as an int); with shape (Shape in the native field order) the prepared 862 draw record limit (more than 512 geometry parts); BillboardingMode 4 capsule quads 28/30/32 WITHHELD in either case";

pub const METEOR_SOURCES: &[&str] = &[
    "Meteor target placement and impact radius (D2MOO SkillSor.cpp and MissMode.cpp)",
    "18 ordered fire offsets only (D2MOO 2eef3a65, MissMode.cpp:2873-2913)",
    "Fire Ball source-skill filter selection and predicate",
    "observed client impact requests (30 controls, fixed explosion offsets and 3 medium / 15 small fires)",
    "installed HD entity bindings for impact children",
    "native meteorcenter emulation of the initial meteor and meteortail payloads",
];

fn row<'a>(rows: &'a [BTreeMap<String, String>], name: &str) -> std::result::Result<&'a BTreeMap<String, String>, String> {
    rows.iter().find(|r| r.get("Missile").map(String::as_str) == Some(name)).ok_or(format!("missiles.txt has no row {name}"))
}

fn ground_plan(read: Read, map: &serde_json::Value, rows: &[BTreeMap<String, String>], missile: &str, name: &str) -> std::result::Result<MissilePlan, String> {
    let m = row(rows, missile)?;
    let range = range_expr(m.get("Range").map(String::as_str).unwrap_or(""), SKILL_LEVEL)?;
    let (entity, program, offset) = source_program(read, map, missile, name)?;
    Ok(MissilePlan {
        skill: METEOR,
        skill_name: name.into(),
        creation: Creation::Single,
        missile: missile.into(),
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames: range as f32,
        accel: 0,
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
        model_missile: false,
    })
}

/// The Meteor plan: firemedium (top), sub-plans meteorexplode and firesmall; plus meteorcenter's Range (frames),
/// the impact time. The indicator (meteorcenter's program) is not in the plan ([`INDICATOR_WITHHELD`]).
pub fn meteor_plan(read: Read, name: &str) -> std::result::Result<(MissilePlan, f32, BTreeMap<String, String>), String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(METEOR as i32)).ok_or("skills.txt has no row 56")?.clone();
    if int(&s, "srvdofunc") != Some(28) {
        return Err(format!("{name} srvdofunc {:?} (only 28 ported)", int(&s, "srvdofunc")));
    }
    let center = s.get("srvmissilea").filter(|v| !v.is_empty()).ok_or(format!("{name} srvmissilea"))?.clone();
    let rows = tsv_rows(&read(MISSILES_TXT)?);
    let c = row(&rows, &center)?;
    if int(c, "pCltHitFunc") != Some(18) {
        return Err(format!("{center} pCltHitFunc {:?} (18 ported)", int(c, "pCltHitFunc")));
    }
    let center_range = range_expr(c.get("Range").map(String::as_str).unwrap_or(""), SKILL_LEVEL)? as f32;
    let map = json_of(read, MISSILES_JSON)?;
    let mut top = ground_plan(read, &map, &rows, "firemedium", name)?;
    for child in ["meteorexplode", "firesmall"] {
        top.subs.push(unit_sub(ground_plan(read, &map, &rows, child, name)?));
    }
    // The falling meteor: meteorcenter CltSubMissile1 (meteor 100). meteortail (CltSubMissile2) has no VFX.
    let fall = c.get("CltSubMissile1").filter(|v| !v.is_empty()).ok_or(format!("{center} CltSubMissile1"))?.clone();
    top.subs.push(unit_sub(ground_plan(read, &map, &rows, &fall, name)?));
    Ok((top, center_range, s))
}

/// Legacy-3D payload of the falling meteor (raw position, raw velocity per 25 Hz frame, frames to the target) from
/// missiles.txt meteorcenter CltParam1 (frames), CltParam2 (fall rate), CltParam3 (slide rate): the arithmetic of
/// the original handler.
pub fn fall_payload(c: &BTreeMap<String, String>) -> std::result::Result<([i64; 3], [i64; 3], u32), String> {
    let p = |k: &str| int(c, k).filter(|v| *v >= 1).ok_or(format!("meteorcenter {k} missing or < 1"));
    let (frames, fall, slide) = (p("CltParam1")? as i64, p("CltParam2")? as i64, p("CltParam3")? as i64);
    Ok(([-slide * frames * 2048, 0, fall * frames * 2048], [slide * 2048, 0, -fall * 2048], frames as u32))
}

/// Legacy-3D payload to viewer world units:
/// horizontal raw / 65536 sub-tiles x 2 (entity XZ = 2 x (path XY + raw XY / 65536)) on world X / Z, height
/// raw / 2048 x sqrt(6) / 24 (projected height). Returns [x, height, z].
pub fn legacy3d_world(raw: [i64; 3]) -> [f32; 3] {
    let h = (raw[2] as f64 / 2048.0 * 6f64.sqrt() / 24.0) as f32;
    [(2.0 * raw[0] as f64 / 65536.0) as f32, h, (2.0 * raw[1] as f64 / 65536.0) as f32]
}

/// The falling meteor's owner motion: from `start` (relative to the target cell centre on its floor) by `step` per
/// 25 Hz game frame for `frames` frames (the target), then at rest. Facing = the flight heading (HYPOTHESIS).
#[derive(Clone, Copy, Debug)]
pub struct MeteorFall {
    pub start: [f32; 3],
    pub step: [f32; 3],
    pub frames: u32,
}
impl MeteorFall {
    pub fn from_payload(pos: [i64; 3], vel: [i64; 3], frames: u32) -> Self {
        Self { start: legacy3d_world(pos), step: legacy3d_world(vel), frames }
    }
    fn hz() -> f32 {
        super::super::diablo::CLASSIC_HZ
    }
    /// Offset from the anchor (the start point) at age `t` seconds.
    pub fn offset(&self, t: f32) -> [f32; 3] {
        let k = (t.max(0.0) * Self::hz()).min(self.frames as f32);
        self.step.map(|v| v * k)
    }
}
impl EffectMotion for MeteorFall {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let n = self.step.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        (self.offset(t), self.step.map(|v| v / n))
    }
    fn speed_at(&self, t: f32) -> f32 {
        if t.max(0.0) * Self::hz() < self.frames as f32 { self.step.iter().map(|v| v * v).sum::<f32>().sqrt() * Self::hz() } else { 0.0 }
    }
}

/// meteorcenter's falling-meteor payload of the plan read ([`fall_payload`]).
static FALL: std::sync::Mutex<Option<std::result::Result<([i64; 3], [i64; 3], u32), String>>> = std::sync::Mutex::new(None);

/// SrvHit14's area radius in subtiles (SOURCE): meteorcenter `sHitPar1` when > 0, else max(skills.txt Meteor
/// `aurarangecalc` at `level`, 1), through collide's `srv_hit_area_radius`. `Err` when meteorcenter's
/// pSrvHitFunc is not 14 or the formula is not ported (the damage is then not dealt; the reason is printed).
pub fn meteor_area_radius(read: Read, level: i32) -> std::result::Result<i32, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(METEOR as i32)).ok_or("skills.txt has no row 56")?;
    let center = s.get("srvmissilea").filter(|v| !v.is_empty()).ok_or("Meteor srvmissilea")?;
    let rows = tsv_rows(&read(MISSILES_TXT)?);
    let c = row(&rows, center)?;
    if int(c, "pSrvHitFunc") != Some(14) {
        return Err(format!("{center} pSrvHitFunc {:?} (14 ported)", int(c, "pSrvHitFunc")));
    }
    let params: [i32; 8] = std::array::from_fn(|k| int(s, &format!("Param{}", k + 1)).unwrap_or(0));
    d2r_game::missile_unit_hit::srv_hit_area_radius(int(c, "sHitPar1").unwrap_or(0), s.get("aurarangecalc").map(String::as_str).unwrap_or(""), &params, level)
}

/// The units SrvHit14 damages: `SKILLS_ApplyAreaDamage` at the target cell (collide's `area_damage_targets`:
/// squared subtile distance, alive, attackable, hostile to the caster); one damage point each. Returns
/// (unit, dealt) in the find order.
pub fn meteor_impact_damage(centre: [i32; 2], radius: i32, units: &mut dyn Units) -> Vec<(u32, bool)> {
    let list = units.targets();
    d2r_game::missile_unit_hit::area_damage_targets([centre[0] as i64, centre[1] as i64], radius, &list, Some(CASTER))
        .into_iter()
        .map(|u| (u.id, units.damage(u.id, "Meteor", "meteorcenter")))
        .collect()
}

/// One cast's impact: runs SrvHit14 once at `impact_frame` (25 Hz game frame from the cast frame = the release
/// frame + meteorcenter's Range, the frame the impact children start).
pub struct MeteorTicker {
    pub impact_frame: u32,
    pub centre: [i32; 2],
    pub radius: std::result::Result<i32, String>,
}

impl CastTicker for MeteorTicker {
    fn frame(&mut self, frame: u32, _ctx: &TickCtx) -> TickOut {
        if frame < self.impact_frame {
            return TickOut { units: Vec::new(), done: false };
        }
        match &self.radius {
            Ok(r) => {
                let hit = crate::map_units::with_units(|u| meteor_impact_damage(self.centre, *r, u));
                let dealt = hit.iter().filter(|h| h.1).count();
                println!("906 skill Meteor impact: SrvHit14 area damage at cell {:?} radius {r} subtiles (game frame {frame}): {} unit(s) in the area, {dealt} damaged ({:?})", self.centre, hit.len(), hit.iter().map(|h| h.0).collect::<Vec<_>>());
            }
            Err(e) => println!("906 skill Meteor impact: area damage WITHHELD ({e})"),
        }
        TickOut { units: Vec::new(), done: true }
    }
}

/// The impact children: (kind 0 explode / 1 medium / 2 small, cell).
pub fn impact(target: [i32; 2]) -> Vec<(usize, [i32; 2])> {
    let at = |d: [i32; 2]| [target[0] + d[0], target[1] + d[1]];
    let mut v: Vec<(usize, [i32; 2])> = EXPLODE_XY.iter().map(|&d| (0, at(d))).collect();
    v.extend(FIRE_XY.iter().enumerate().map(|(i, &d)| (if i < FIRE_MEDIUM_COUNT { 1 } else { 2 }, at(d))));
    v
}

/// The indicator policy text of the plan read (program, or why it is off / withheld).
static INDICATOR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
/// meteorcenter Range (frames) of the plan read (one table read per run; 60 if no plan was read).
static CENTER_RANGE: std::sync::Mutex<Option<f32>> = std::sync::Mutex::new(None);
/// SrvHit14 radius of the plan read ([`meteor_area_radius`] at [`SKILL_LEVEL`]).
static AREA_RADIUS: std::sync::Mutex<Option<std::result::Result<i32, String>>> = std::sync::Mutex::new(None);

pub struct Meteor;
pub static METEOR_SKILL: Meteor = Meteor;

impl CastSkill for Meteor {
    fn id(&self) -> u32 {
        METEOR
    }
    fn sources(&self) -> &'static [&'static str] {
        METEOR_SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV_METEOR, "turned off by D2R_METEOR=0"))
    }
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        let (mut plan, center, s) = meteor_plan(read, "Meteor")?;
        let indicator = super::meteor_indicator::plan_hook(read, &mut plan); // The target indicator sub-plan (4th)
        if let Ok(mut g) = INDICATOR.lock() {
            *g = Some(indicator);
        }
        if let Ok(mut g) = CENTER_RANGE.lock() {
            *g = Some(center);
        }
        let fall = tsv_rows(&read(MISSILES_TXT)?).iter().find(|r| r.get("Missile").map(String::as_str) == Some("meteorcenter")).ok_or("missiles.txt has no row meteorcenter".to_string()).and_then(fall_payload);
        if let Ok(mut g) = FALL.lock() {
            *g = Some(fall);
        }
        let radius = meteor_area_radius(read, SKILL_LEVEL);
        if let Ok(mut g) = AREA_RADIUS.lock() {
            *g = Some(radius);
        }
        match caster_plan(read, &s) {
            Ok(c) => plan.caster = c,
            Err(e) => plan.caster_withheld = Some(e),
        }
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        Some(spawn_meteor(plan, cast))
    }
    fn ticker(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        let hz = super::super::diablo::CLASSIC_HZ;
        let center_frames = CENTER_RANGE.lock().ok().and_then(|g| *g).unwrap_or(60.0);
        let radius = AREA_RADIUS.lock().ok().and_then(|g| g.clone()).unwrap_or_else(|| Err("no Meteor plan read".into()));
        let impact_frame = ((cast.release.time.max(0.0) + center_frames / hz) * hz - 1e-3).ceil() as u32;
        Some(Box::new(MeteorTicker { impact_frame, centre: cell_of(cast.target), radius }))
    }
}

pub fn spawn_meteor(plan: &MissilePlan, cast: &CastInput) -> std::result::Result<Vec<EffectUnit>, String> {
    if plan.subs.len() < 3 {
        return Err("Meteor plan: 2 impact sub-plans and the falling meteor expected".into());
    }
    let center_frames = CENTER_RANGE.lock().ok().and_then(|g| *g).unwrap_or(60.0);
    let impact_s = center_frames / super::super::diablo::CLASSIC_HZ;
    let w = WORLD_PER_SUBTILE;
    let target = cell_of(cast.target);
    let y = cast.target[1];
    let world = |c: [i32; 2]| [(c[0] as f32 + 0.5) * w, y, (c[1] as f32 + 0.5) * w];
    let kinds = [&plan.subs[0].plan, plan, &plan.subs[1].plan];
    let mut units = Vec::new();
    for (i, (k, cell)) in impact(target).into_iter().enumerate() {
        let sub = kinds[k];
        let mut u = EffectUnit::ground(sub, cast, world(cell), impact_s, sub.range_s());
        u.motion = Arc::new(Fixed { dir: [0.0, 0.0, 1.0] });
        u.running_for_life = k != 0;
        u.light = i == 0 || k != 0;
        u.label = ["Meteor explosion", "Meteor fire (medium)", "Meteor fire (small)"][k].into();
        if i == 0 {
            u.policies = vec![
                format!("placement: meteorcenter at the target cell {target:?} (SKILLS_SrvDo028, SOURCE); its Range {center_frames} frames = {impact_s} s gives the impact time"),
                INDICATOR.lock().ok().and_then(|g| g.clone()).unwrap_or_else(|| format!("target indicator WITHHELD ({INDICATOR_WITHHELD})")),
                "impact children: 5 meteorexplode, 3 firemedium, 15 firesmall at cell centres (observed client order and offsets, no RNG); whitelightmissile maps to null (not drawn)".into(),
                format!("impact time: the end of meteorcenter's Range, {impact_s} s after the release (HYPOTHESIS; native trigger UNRESOLVED)"),
                format!("impact damage: SrvHit14 (D2MOO MISSMODE_SrvHit14_MeteorCenter_CatapultMeteor_RoyalStrikeMeteor, SOURCE) = SKILLS_ApplyAreaDamage at the target cell, radius {} (meteorcenter HitPar1 if > 0, else max(skills.txt aurarangecalc, 1)), once at the impact frame; 1 damage point per unit (AUTHORED); no town filter (HOST)", match AREA_RADIUS.lock().ok().and_then(|g| g.clone()) { Some(Ok(r)) => format!("{r} subtiles"), Some(Err(e)) => format!("WITHHELD ({e})"), None => "not read".into() }),
                "falling meteor: see its own policy line (meteortail: no VFX component, nothing drawn)".into(),
                format!("child lives: own rows' Range (meteorexplode {} frames, fires {} frames; HYPOTHESIS: no override); explosion light on the first one only (AUTHORED); target gate not applied; flames on the target floor height; level {SKILL_LEVEL} (AUTHORED); impact sound: sound; {OFF_ENV_METEOR}=0 turns the skill off", plan.subs[0].plan.range_frames, plan.range_frames),
            ];
        }
        units.push(u);
    }
    // The target indicator (meteorcenter's program) at the target cell centre from the release.
    let fall_frames = FALL.lock().ok().and_then(|g| g.clone()).and_then(|r| r.ok()).map(|f| f.2);
    units.extend(super::meteor_indicator::spawn_hook(plan, cast, world(target), fall_frames));
    // The falling meteor (meteorcenter CltSubMissile1), created with meteorcenter at the release (elapsed 0).
    let fall_plan = &plan.subs[2].plan;
    match FALL.lock().ok().and_then(|g| g.clone()).unwrap_or_else(|| Err("no Meteor plan read".into())) {
        Ok((pos, vel, frames)) => {
            let fall = MeteorFall::from_payload(pos, vel, frames);
            let c = world(target);
            let mut u = EffectUnit::missile(fall_plan, cast, [c[0] + fall.start[0], c[1] + fall.start[1], c[2] + fall.start[2]], fall.path(0.0).1, 0.0);
            u.motion = Arc::new(fall);
            u.label = "Meteor (falling)".into();
            u.policies = vec![format!(
                "falling meteor: {} ({}) created with meteorcenter at the release; legacy-3D payload {pos:?} / {vel:?} per game frame from missiles.txt meteorcenter CltParam1/2/3 (matches observed initial payloads); world start {:?} from the target cell centre, step {:?} per game frame, at the target after {frames} frames (legacy-3D endpoint: XZ 2 x raw / 65536, height raw / 2048 x sqrt(6) / 24; HYPOTHESIS: viewer world unit and the param6 = 0 route); facing the heading (HYPOTHESIS); life Range {} frames; meteortail has no VFX (SOURCE)",
                fall_plan.missile, fall_plan.program, fall.start, fall.step, fall_plan.range_frames
            )];
            units.push(u);
        }
        Err(e) => println!("906 skill Meteor falling meteor WITHHELD ({e})"),
    }
    Ok(units)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    /// Is cast's `withhold_capsule_quads` still needed for vfx_meteor_fire (the firemedium
    /// ground fire of the impact)? Packs the program with the cast pack settings (missile clock = firemedium
    /// Range, stationary host, the cast PackOptions) twice: withheld (as cast now) and not withheld
    /// (capsule's 6-vertex template under `axial_quads`). Prints both record counts (PROBE lines).
    struct CapsuleProbe;
    impl d2r_assets::prepared::Preparer for CapsuleProbe {
        fn kind(&self) -> String {
            "meteor-capsule-probe".into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn label(&self) -> String {
            "meteor capsule probe".into()
        }
        fn params(&self) -> Vec<u8> {
            format!("vfx_meteor_fire{}", crate::prepared::packaging::pack_rev_tag()).into_bytes() // Native vector field / soft ribbon pair (empty when both are off)
        }
        fn prepare(&self, input: &d2r_assets::prepared::Inputs, out: &mut d2r_assets::prepared::Outputs) -> d2r_assets::Result<()> {
            use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
            use std::sync::Arc;
            let hz = super::super::super::diablo::CLASSIC_HZ;
            let rd = |rel: &str| input.game(rel).map(|b| b.to_vec()).map_err(|e| e.0);
            let rows = tsv_rows(&rd(MISSILES_TXT).map_err(d2r_assets::Error)?);
            let frames = int(row(&rows, "firemedium").map_err(d2r_assets::Error)?, "Range").unwrap_or(0) as f32;
            let s = crate::prepared::packaging::Session::new(input, "meteor_probe")?;
            let opt = crate::prepared::packaging::PackOptions { soft_all_records: true, painted_meshes: true, axial_quads: true, default_mesh_adapter: true, ..Default::default() };
            let mut report = Vec::new();
            for withhold in [true, false] {
                let sim = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, missile_frames: Some((frames, hz)), ..Default::default() };
                let spec = crate::prepared::packaging::EffectSpec {
                    key: format!("1151fire{}", if withhold { "w" } else { "c" }),
                    source: "data/hd/vfx/particles/missiles/meteor/vfx_meteor_fire.particles".into(),
                    frames: 600,
                    sim: sim.clone(),
                    soft_ps: true,
                    atlas_screen_aligned: false,
                    lit: false,
                    withhold_capsule_quads: withhold,
                };
                let flight = crate::prepared::packaging::EffectFlight { sim, velocity: [0.0; 3], q: [0.0, 0.0, 0.0, 1.0], range_s: Some(frames / hz) };
                let opt = crate::prepared::packaging::PackOptions { host: Some(crate::prepared::packaging::SimulationHost(Arc::new(flight))), ..opt.clone() };
                let r = crate::prepared::packaging::pack_with(&s, &spec, &opt, out);
                report.push(match r {
                    Ok(n) => format!("withhold_capsule_quads {withhold}: {n} records"),
                    Err(e) => format!("withhold_capsule_quads {withhold}: refused ({})", e.0),
                });
            }
            out.put("probe.txt", report.join("\n").into_bytes())
        }
    }
    #[test]
    #[ignore = "packs the installed vfx_meteor_fire (D2R_GAME_FILES)"]
    fn meteor_fire_capsule_layer_packs_without_the_withhold() {
        d2r_assets::gamefiles::require();
        let dir = std::env::temp_dir().join(format!("meteor-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::InstalledGame;
        let e = cache.ensure(&CapsuleProbe, &src).unwrap();
        let txt = String::from_utf8(e.read("probe.txt").unwrap().to_vec()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        for l in txt.lines() {
            eprintln!("PROBE {l}");
        }
        let n: Vec<usize> = txt.lines().map(|l| l.rsplit_once(": ").and_then(|(_, r)| r.strip_suffix(" records")).and_then(|v| v.parse().ok()).expect(l)).collect();
        assert_eq!(n[1], n[0] + 1, "the not-withheld pack adds the layer 14 capsule record");
    }

    /// Compare installed-source impact requests in order at each recorded origin.
    #[test]
    #[ignore = "requires D2R_METEOR_IMPACT_CASES pointing to the recorded comparison JSON"]
    fn impact_matches_recorded_client_requests() {
        let path = std::env::var_os("D2R_METEOR_IMPACT_CASES").expect("set D2R_METEOR_IMPACT_CASES");
        let p: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let ids = [103, 105, 104];
        let mut n = 0;
        for c in p["cases"].as_array().unwrap().iter().filter(|c| c["inputs"]["group"] == "installed-source") {
            let o = &c["inputs"]["origin"];
            let origin = [o[0].as_i64().unwrap() as i32, o[1].as_i64().unwrap() as i32];
            let calls: Vec<(i64, [i32; 2])> = c["creatorCalls"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|k| k["missile"] != 154)
                .map(|k| (k["missile"].as_i64().unwrap(), [k["xy"][0].as_i64().unwrap() as i32, k["xy"][1].as_i64().unwrap() as i32]))
                .collect();
            let ours: Vec<(i64, [i32; 2])> = impact(origin).into_iter().map(|(k, c)| (ids[k], c)).collect();
            assert_eq!(ours, calls, "origin {origin:?}");
            assert_eq!(c["creatorCalls"].as_array().unwrap().iter().filter(|k| k["missile"] == 154).count(), 1);
            n += 1;
        }
        assert!(n >= 3, "{n}");
    }

    #[test]
    #[ignore = "reads the installed tables (D2R_GAME_FILES)"]
    fn meteor_plan_from_the_tables() {
        let (plan, center, _) = meteor_plan(&read, "Meteor").unwrap();
        assert_eq!(center, 60.0);
        assert_eq!((plan.missile.as_str(), plan.program.as_str(), plan.range_frames), ("firemedium", "data/hd/vfx/particles/missiles/meteor/vfx_meteor_fire.particles", 115.0));
        let subs: Vec<(&str, &str, f32)> = plan.subs.iter().map(|s| (s.plan.missile.as_str(), s.plan.program.as_str(), s.plan.range_frames)).collect();
        assert_eq!(subs[0], ("meteorexplode", "data/hd/vfx/particles/missiles/exp_arrow_explode/vfx_exp_arrow_explode.particles", 16.0));
        assert_eq!(subs[1], ("firesmall", "data/hd/vfx/particles/missiles/meteor/vfx_meteor_fire.particles", 115.0));
        assert_eq!(plan.subs[0].plan.offset, [0.0, 4.0, 0.0]);
        assert!(METEOR_SKILL.plan(&read).is_ok());
    }

    /// The fall schedule: the payload from the tables equals the native handler's, the meteor
    /// starts at the release 55.3 world units toward -X and 150.5 above the target, and reaches the target cell
    /// centre at game frame 59, one frame before the impact (meteorcenter Range 60) the user sees.
    #[test]
    #[ignore = "requires installed tables and D2R_METEOR_FALL_CASES pointing to the recorded comparison JSON"]
    fn fall_payload_matches_the_native_handler() {
        let rows = tsv_rows(&read(MISSILES_TXT).unwrap());
        let c = rows.iter().find(|r| r.get("Missile").map(String::as_str) == Some("meteorcenter")).unwrap();
        let (pos, vel, frames) = fall_payload(c).unwrap();
        let path = std::env::var_os("D2R_METEOR_FALL_CASES").expect("set D2R_METEOR_FALL_CASES");
        let proof: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        for child in proof["children"].as_array().unwrap() {
            let v3 = |k: &str| -> [i64; 3] { std::array::from_fn(|i| child[k][i].as_i64().unwrap()) };
            assert_eq!(child["tick"], 0);
            assert_eq!((v3("raw3DPosition"), v3("raw3DVelocity")), (pos, vel));
        }
        assert_eq!(frames, 59);
        let (plan, center, _) = meteor_plan(&read, "Meteor").unwrap();
        assert_eq!((plan.subs[2].plan.missile.as_str(), plan.subs[2].plan.program.as_str(), plan.subs[2].plan.range_frames), ("meteor", "data/hd/vfx/particles/missiles/meteor/vfx_meteor.particles", 60.0));
        assert_eq!(center, 60.0);
    }

    /// Compare recorded legacy-3D matrix translations with 2 x base + [`legacy3d_world`] of the raw
    /// position. Whether Meteor uses this route remains unresolved.
    #[test]
    #[ignore = "requires D2R_METEOR_TRANSLATION_CASES pointing to the recorded comparison JSON"]
    fn world_mapping_matches_recorded_entity_translations() {
        let path = std::env::var_os("D2R_METEOR_TRANSLATION_CASES").expect("set D2R_METEOR_TRANSLATION_CASES");
        let proof: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let mut n = 0;
        for c in proof["cases"].as_array().unwrap() {
            let Some(pt) = c["configuration"]["point"].as_object() else { continue };
            let raw: [i64; 3] = std::array::from_fn(|i| pt["rawPosition"][i].as_i64().unwrap());
            let base: [f64; 2] = std::array::from_fn(|i| c["configuration"]["base"][i].as_f64().unwrap());
            let m: Vec<f64> = c["matrix"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
            let w = legacy3d_world(raw);
            let got = [2.0 * base[0] + w[0] as f64, w[1] as f64, 2.0 * base[1] + w[2] as f64];
            for (g, e) in got.iter().zip(&m[12..15]) {
                assert!((g - e).abs() < 1e-3, "{}: {got:?} vs {:?}", c["configuration"]["name"], &m[12..15]);
            }
            n += 1;
        }
        assert!(n >= 5, "{n}");
    }

    #[test]
    fn fall_reaches_the_target_at_frame_59() {
        let pos = [-15 * 59 * 2048, 0, 25 * 59 * 2048];
        let vel = [15 * 2048, 0, -25 * 2048];
        let f = MeteorFall::from_payload(pos, vel, 59);
        let h = (1475.0f64 * 6f64.sqrt() / 24.0) as f32;
        assert!((f.start[0] + 55.3125).abs() < 1e-4 && (f.start[1] - h).abs() < 1e-3 && f.start[2] == 0.0, "{:?}", f.start);
        assert!((h - 150.5416).abs() < 1e-3);
        let at = |k: f32| -> [f32; 3] {
            let o = super::super::EffectMotion::path(&f, k / 25.0).0;
            [f.start[0] + o[0], f.start[1] + o[1], f.start[2] + o[2]]
        };
        // frame 0 = the release (spawn) at the start; frame 30 half way; frame 59 at the target; then at rest.
        assert_eq!(at(0.0), f.start);
        let mid = at(30.0);
        assert!((mid[0] - (-55.3125 + 30.0 * 0.9375)).abs() < 1e-3 && (mid[1] - h * 29.0 / 59.0).abs() < 1e-3);
        for k in [59.0, 60.0, 80.0] {
            let p = at(k);
            assert!(p.iter().all(|v| v.abs() < 1e-3), "frame {k}: {p:?}");
        }
        assert!(super::super::EffectMotion::speed_at(&f, 58.9 / 25.0) > 0.0);
        assert_eq!(super::super::EffectMotion::speed_at(&f, 59.01 / 25.0), 0.0);
        // The heading points down toward +X.
        let d = super::super::EffectMotion::path(&f, 0.0).1;
        assert!(d[0] > 0.0 && d[1] < 0.0 && d[2] == 0.0);
    }

    /// SrvHit14 radius from the tables: meteorcenter HitPar1 is empty, so skills.txt aurarangecalc ln12 at level 1.
    #[test]
    #[ignore = "reads the installed tables (D2R_GAME_FILES)"]
    fn area_radius_from_the_tables() {
        assert_eq!(meteor_area_radius(&read, 1), Ok(6));
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let s = skills.iter().find(|r| int(r, "*Id") == Some(56)).unwrap();
        let (p1, p2) = (int(s, "Param1").unwrap_or(0), int(s, "Param2").unwrap_or(0));
        assert_eq!(s.get("aurarangecalc").map(String::as_str), Some("ln12"));
        assert_eq!(meteor_area_radius(&read, 5), Ok((p1 + 4 * p2).max(1)));
    }

    struct List(Vec<d2r_game::missile_unit_hit::TargetUnit>, Vec<u32>);
    impl Units for List {
        fn targets(&self) -> Vec<d2r_game::missile_unit_hit::TargetUnit> {
            self.0.iter().filter(|u| u.alive).cloned().collect()
        }
        fn damage(&mut self, id: u32, _skill: &str, _missile: &str) -> bool {
            self.1.push(id);
            true
        }
    }

    #[test]
    fn impact_damages_the_units_inside_the_radius_only() {
        use d2r_game::missile_unit_hit::TargetUnit;
        let mut dead = TargetUnit::monster(4, [100, 101], 2);
        dead.alive = false;
        // radius 6 around (100, 100): squared distance 36 is inside, 37 and 49 outside; the dead one is skipped.
        let mut units = List(vec![TargetUnit::monster(1, [100, 100], 2), TargetUnit::monster(2, [106, 100], 2), TargetUnit::monster(3, [106, 101], 2), dead, TargetUnit::monster(5, [93, 100], 2)], Vec::new());
        let hit = meteor_impact_damage([100, 100], 6, &mut units);
        assert_eq!(hit, vec![(1, true), (2, true)]);
        assert_eq!(units.1, vec![1, 2]);
        assert!(meteor_impact_damage([100, 100], 0, &mut units).is_empty());
    }
}
