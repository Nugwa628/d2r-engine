//! srvdofunc creation stage: the default missile (0), nova ring (22), charge launch (35) and periodic aura idol (124).
use super::{Create, Ctx, Launch, Registry, Tables};
use crate::map_particles::castapi::{modelmissile, CastInput};
use crate::map_particles::cast::{
    caster_programs, explosion_plan, hd_missile, int, missile_unit_plan_at, sorceress_hit_overlay_plan, wall_hit_missiles, Creation, MissilePlan, Read, SubPlan, SubRole, MISSILES_TXT, SKILLS_TXT,
};
use crate::map_particles::diablo::{classic_subtiles_per_frame, CLASSIC_HZ};
use crate::skill_identity::retail;

/// skills.txt client missile columns, in the order the generic creation falls back to them.
pub(super) const CLIENT_COLUMNS: [&str; 5] = ["cltmissile", "cltmissilea", "cltmissileb", "cltmissilec", "cltmissiled"];

pub(crate) struct TableCreate;
pub(crate) static TABLE_CREATE: TableCreate = TableCreate;

/// Which missile columns a creation reads: the server column only (the retail chain), or with the client columns as fallback and extra programs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Columns {
    Server,
    WithClient,
}

impl TableCreate {
    fn creation(cx: &Ctx, columns: Columns) -> Result<(Creation, &'static str, i32), String> {
        let s = cx.skill;
        let lvl = cx.lvl as i32;
        let func = int(s, "srvdofunc").unwrap_or(0);
        if columns == Columns::WithClient && func != 22 {
            let clt = int(s, "cltdofunc").unwrap_or(0);
            let has_srv = s.get("srvmissile").is_some_and(|v| !v.trim().is_empty());
            if (clt == 0 || clt == 83) && has_srv {
                if int(s, "lob") == Some(1) {
                    return Err("lob missile creation (SKILLS_CreateMissileFromOrigin) not ported".into());
                }
                return Ok((Creation::Single, "srvmissile", 0));
            }
        }
        match func {
            0 => {
                if int(s, "lob") == Some(1) {
                    return Err("lob missile creation (SKILLS_CreateMissileFromOrigin) not ported".into());
                }
                Ok((Creation::Single, "srvmissile", 0))
            }
            22 => {
                if int(s, "progressive") == Some(1) {
                    return Err("srvdofunc 22 on a progressive skill (charge-dependent missile) not ported".into());
                }
                let c = s.get("calc1").map(String::as_str).unwrap_or("");
                let params = std::array::from_fn(|index| int(s, &format!("Param{}", index + 1)).unwrap_or(0));
                let calc = super::skill_calc(c, &params, lvl).map_err(|error| format!("srvdofunc 22 calc1: {error}"))?;
                Ok((Creation::Ring, "srvmissilea", calc))
            }
            // Without a cltdofunc these rows keep their missiles in the lettered columns.
            f @ (35 | 124) if int(s, "cltdofunc").unwrap_or(0) == 0 => {
                if int(s, "lob") == Some(1) {
                    return Err(format!("srvdofunc {f} lob missile creation not ported"));
                }
                if f == 124 && int(s, "progressive") == Some(1) {
                    return Err("srvdofunc 124 on a progressive skill (charge-dependent missile) not ported".into());
                }
                let client = f == 35 && s.get("cltmissilea").is_some_and(|v| !v.trim().is_empty());
                Ok((Creation::Single, if client { "cltmissilea" } else { "srvmissilea" }, 0))
            }
            f => Err(format!("srvdofunc {f} not ported (only the classic default creation and the ring 22 are)")),
        }
    }

    fn resolve(cx: &Ctx, columns: Columns) -> Result<MissilePlan, String> {
        let (creation, column, extra_vel) = Self::creation(cx, columns)?;
        chain(cx, creation, column, extra_vel, columns)
    }
}

impl Create for TableCreate {
    fn ids(&self) -> &'static [u32] {
        &[0, 22, 35, 124]
    }
    fn plan(&self, cx: &Ctx) -> Result<MissilePlan, String> {
        Self::resolve(cx, Columns::WithClient)
    }
}

/// The default creation (srvdofunc 0) of a skill whose creation the caller has already classified: shared with the lob handler.
pub(crate) fn single_plan(cx: &Ctx) -> Result<MissilePlan, String> {
    chain(cx, Creation::Single, "srvmissile", 0, Columns::WithClient)
}

/// The client's own creation of a skill without a `cltdofunc` whose `srvdofunc` runs on the server alone: its `cltmissile`.
pub(crate) struct ClientDefault;
pub(crate) static CLIENT_DEFAULT: ClientDefault = ClientDefault;

impl Create for ClientDefault {
    fn ids(&self) -> &'static [u32] {
        &[]
    }
    fn plan(&self, cx: &Ctx) -> Result<MissilePlan, String> {
        chain(cx, Creation::Single, "cltmissile", 0, Columns::WithClient)
    }
}

/// cltprgfunc 92: each periodic server event of the skill drops its `cltmissileb` at the event's point.
pub(crate) struct EventDrop;
pub(crate) static EVENT_DROP: EventDrop = EventDrop;

impl Create for EventDrop {
    fn ids(&self) -> &'static [u32] {
        &[]
    }
    fn plan(&self, cx: &Ctx) -> Result<MissilePlan, String> {
        table_chain_with_options(cx, Creation::Single, "cltmissileb", 0, true)
    }
    fn launches(&self, _: &MissilePlan, cast: &CastInput) -> Result<Vec<Launch>, String> {
        Ok(vec![Launch { index: 0, anchor: cast.target, dir: cast.facing, delay_s: 0.0 }])
    }
}

static ENTRIES: Registry<dyn Create> = &[&TABLE_CREATE];

pub(crate) fn register() -> Registry<dyn Create> {
    ENTRIES
}

/// The chain of `column`, and with [`Columns::WithClient`] the client missiles of the row: an empty server column falls back to the first
/// client column, every other distinct client missile joins as a [`SubRole::Unit`] program the skill's client functions place.
fn chain(cx: &Ctx, creation: Creation, column: &'static str, extra_vel: i32, columns: Columns) -> Result<MissilePlan, String> {
    if columns == Columns::Server {
        return table_chain(cx, creation, column, extra_vel);
    }
    let s = cx.skill;
    let named = |c: &str| s.get(c).map(String::as_str).filter(|v| !v.is_empty());
    let primary = std::iter::once(column).chain(CLIENT_COLUMNS).find(|c| named(c).is_some()).unwrap_or(column);
    let mut plan = table_chain_with_options(cx, creation, primary, extra_vel, true)?;
    let mut seen = vec![named(primary).unwrap_or("").to_ascii_lowercase()];
    for c in CLIENT_COLUMNS {
        let Some(name) = named(c) else { continue };
        if seen.contains(&name.to_ascii_lowercase()) {
            continue;
        }
        seen.push(name.to_ascii_lowercase());
        let row = cx.tables.missile(name).map_err(|e| format!("{c} {name}: {e}"))?;
        let own = row.get("Missile").map_or(name, String::as_str);
        match cx.unit_plan(own) {
            Ok(unit) => plan.subs.push(SubPlan { role: SubRole::Unit, plan: unit }),
            Err(e) if is_zero_program_error(row, &e) => {
                if try_register_model_missile(cx, own, row) {
                    let unit = empty_row_plan_mode(cx, row, Creation::Single, 0, None, true).map_err(|err| format!("{c} {name}: {err}"))?;
                    plan.subs.push(SubPlan { role: SubRole::Unit, plan: unit });
                } else if has_carrier_hooks(row) {
                    let unit = empty_row_plan_mode(cx, row, Creation::Single, 0, None, false).map_err(|err| format!("{c} {name}: {err}"))?;
                    plan.subs.push(SubPlan { role: SubRole::Unit, plan: unit });
                }
            }
            Err(e) => return Err(format!("{c} {name}: {e}")),
        }
    }
    Ok(plan)
}

/// The launches of the table creation: one missile along the facing, or the 64-missile nova ring.
pub(crate) fn table_launches(plan: &MissilePlan, cast: &CastInput) -> Result<Vec<Launch>, String> {
    let dirs: Vec<[f32; 3]> = match plan.creation {
        Creation::Single => vec![cast.facing],
        Creation::Ring => (0..crate::map_particles::diablo::RING_X.len()).map(crate::map_particles::diablo::ring_dir).collect(),
    };
    Ok(dirs.into_iter().enumerate().map(|(index, dir)| Launch { index, anchor: cast.origin, dir, delay_s: 0.0 }).collect())
}

/// The chain of `skill` from the installed tables (the old `cast::plan`); `Err` names the first missing link.
pub(crate) fn table_plan(read: Read, skill: u32, lvl: i32) -> Result<MissilePlan, String> {
    let t = Tables::read(read)?;
    let s = t.skill(skill)?;
    let cx = Ctx { read, tables: &t, skill: s, id: skill, name: s.get("skill").map(String::as_str).unwrap_or(""), lvl: lvl as u32 };
    TableCreate::resolve(&cx, Columns::Server)
}

fn has_carrier_hooks(row: &super::Row) -> bool {
    int(row, "pCltDoFunc").is_some_and(|f| f > 1)
        || int(row, "pCltHitFunc").is_some_and(|f| f > 0)
        || (int(row, "AlwaysExplode") == Some(1) && row.get("ExplosionMissile").is_some_and(|s| !s.trim().is_empty()))
}

fn is_zero_program_error(row: &super::Row, error: &str) -> bool {
    error.ends_with(": no program")
        || (error.contains(" has no entry for ")
            && row.get("CelFile").is_some_and(|v| v.trim().eq_ignore_ascii_case("null")))
}

fn resolved_with_range(cx: &Ctx, m: &super::Row, range_override: Option<i32>) -> Result<super::Row, String> {
    if let Some(r) = range_override {
        let mut patched = m.clone();
        patched.insert("Range".to_string(), r.max(1).to_string());
        let mut row = super::missdo::resolved(cx, &patched)?;
        row.insert("Range".to_string(), r.max(1).to_string());
        return Ok(row);
    }
    super::missdo::resolved(cx, m)
}

fn empty_row_plan_mode(
    cx: &Ctx,
    m: &super::Row,
    creation: Creation,
    extra_vel: i32,
    range_override: Option<i32>,
    model_missile: bool,
) -> Result<MissilePlan, String> {
    let row = resolved_with_range(cx, m, range_override)?;
    let missile = row.get("Missile").cloned().unwrap_or_default();
    let vel = int(&row, "Vel").unwrap_or(0) + cx.lvl as i32 * int(&row, "VelLev").unwrap_or(0) / 8 + extra_vel;
    if creation == Creation::Ring && vel <= 0 {
        return Err(format!("missile {missile} has no velocity"));
    }
    let range_frames = match range_override {
        Some(r) => r.max(1) as f32,
        None if vel > 0 || creation == Creation::Ring => int(&row, "Range").filter(|r| *r > 0).ok_or_else(|| format!("missile {missile} has no Range"))? as f32,
        None => int(&row, "Range").unwrap_or(0).max(1) as f32,
    };
    let sub = if vel > 0 { classic_subtiles_per_frame(vel) } else { 0.0 };
    let entity = hd_missile(&cx.tables.map, &missile).unwrap_or_else(|| "null".to_string());
    Ok(MissilePlan {
        skill: cx.id,
        skill_name: cx.name.to_string(),
        creation,
        missile,
        vel,
        subtiles_per_frame: sub,
        speed_world_per_s: sub * 2.0 * CLASSIC_HZ,
        range_frames,
        accel: int(&row, "Accel").unwrap_or(0),
        light: int(&row, "Light"),
        explosion: row.get("ExplosionMissile").filter(|v| !v.is_empty()).cloned(),
        always_explode: int(&row, "AlwaysExplode") == Some(1),
        entity,
        program: String::new(),
        programs: Vec::new(),
        offset: [0.0; 3],
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile,
    })
}

pub(crate) fn empty_row_plan(cx: &Ctx, m: &super::Row, creation: Creation, extra_vel: i32, range_override: Option<i32>) -> Result<MissilePlan, String> {
    empty_row_plan_mode(cx, m, creation, extra_vel, range_override, false)
}

fn try_register_model_missile(cx: &Ctx, missile: &str, row: &super::Row) -> bool {
    let Some(entity) = hd_missile(&cx.tables.map, missile) else { return false };
    if entity.eq_ignore_ascii_case("null") {
        return false;
    }
    modelmissile::register_row(cx.read, missile, row, &cx.tables.map).is_ok()
}

pub(crate) fn row_plan_for_generic_at(
    cx: &Ctx,
    m: &super::Row,
    creation: Creation,
    extra_vel: i32,
    range_override: Option<i32>,
) -> Result<MissilePlan, String> {
    match row_plan_at(cx, m, creation, extra_vel, range_override) {
        Ok(plan) => Ok(plan),
        Err(e) if is_zero_program_error(m, &e) => {
            let missile = m.get("Missile").map(String::as_str).unwrap_or("");
            if try_register_model_missile(cx, missile, m) {
                return empty_row_plan_mode(cx, m, creation, extra_vel, range_override, true);
            }
            if has_carrier_hooks(m) {
                return empty_row_plan_mode(cx, m, creation, extra_vel, range_override, false);
            }
            Err(e)
        }
        Err(e) => Err(e),
    }
}

pub(crate) fn row_plan_for_generic(cx: &Ctx, m: &super::Row, creation: Creation, extra_vel: i32) -> Result<MissilePlan, String> {
    row_plan_for_generic_at(cx, m, creation, extra_vel, None)
}

/// The plan of a sub-missile row; `None` when its installed definition holds no program, so the rest of the chain still plays.
pub(crate) fn child_row_plan(cx: &Ctx, m: &super::Row, range_override: Option<i32>) -> Result<Option<MissilePlan>, String> {
    match row_plan_for_generic_at(cx, m, Creation::Single, 0, range_override) {
        Ok(plan) => Ok(Some(plan)),
        Err(e) if e.ends_with(": no program") => Ok(None),
        Err(e) if is_zero_program_error(m, &e) && m.get("CelFile").is_some_and(|c| c.trim().eq_ignore_ascii_case("null")) => Ok(None),
        Err(e) => Err(e),
    }
}

/// The plan of one missile row at the skill level: a flight with a velocity (or any ring), else a standing unit; `Range` / `Vel` formulas are evaluated first.
fn row_plan_at(cx: &Ctx, m: &super::Row, creation: Creation, extra_vel: i32, range_override: Option<i32>) -> Result<MissilePlan, String> {
    let row = resolved_with_range(cx, m, range_override)?;
    let vel = int(&row, "Vel").unwrap_or(0) + cx.lvl as i32 * int(&row, "VelLev").unwrap_or(0) / 8 + extra_vel;
    if vel > 0 || creation == Creation::Ring {
        return missile_unit_plan_at(cx.read, &cx.tables.map, &row, cx.id, cx.name, creation, extra_vel, cx.lvl as i32);
    }
    let own = row.get("Missile").cloned().unwrap_or_default();
    explosion_plan(cx.read, &cx.tables.map, std::slice::from_ref(&row), &own, cx.id, cx.name)
}

fn row_plan(cx: &Ctx, m: &super::Row, creation: Creation, extra_vel: i32) -> Result<MissilePlan, String> {
    row_plan_at(cx, m, creation, extra_vel, None)
}

/// Missile chain of the creation row `column`: hit radii, sub-missiles, wall hits, caster overlay.
pub(crate) fn table_chain(cx: &Ctx, creation: Creation, column: &str, extra_vel: i32) -> Result<MissilePlan, String> {
    table_chain_with_options(cx, creation, column, extra_vel, false)
}

fn table_chain_with_options(cx: &Ctx, creation: Creation, column: &str, extra_vel: i32, allow_empty: bool) -> Result<MissilePlan, String> {
    let (read, s, skill, lvl) = (cx.read, cx.skill, cx.id, cx.lvl as i32);
    let name = cx.name.to_string();
    let missiles = &cx.tables.missiles;
    let map = &cx.tables.map;
    let unit_plan = |m: &super::Row, creation, extra| {
        if allow_empty {
            row_plan_for_generic(cx, m, creation, extra)
        } else {
            row_plan(cx, m, creation, extra)
        }
    };
    let missile = s.get(column).filter(|v| !v.is_empty()).cloned().ok_or(format!("no {column}"))?;
    let row = |name: &str| missiles.iter().find(|r| r.get("Missile").is_some_and(|m| m.eq_ignore_ascii_case(name))).ok_or(format!("missiles.txt has no row {name}"));
    let m = row(&missile)?;
    // The area-damage radius of hit functions 1 (Fire Ball: sHitPar1, else skills.txt calc1) and
    // 13 (Glacial Spike: sHitPar1, else aurarangecalc) for the unit flights.
    if let Some(column) = match int(m, "pSrvHitFunc") {
        Some(1) => Some("calc1"),
        Some(13) => Some("aurarangecalc"),
        _ => None,
    } {
        let params: [i32; 8] = std::array::from_fn(|k| int(s, &format!("Param{}", k + 1)).unwrap_or(0));
        let formula = s.get(column).map(String::as_str).unwrap_or("");
        super::super::hitend::note_area_radius(skill, d2r_game::missile_unit_hit::srv_hit_area_radius(int(m, "sHitPar1").unwrap_or(0), formula, &params, lvl));
        // SrvHit13 also puts a freeze (EType frze) or cold length into the damage: sHitPar2, else auralencalc.
        // HYPOTHESIS: a `skill('X'.blvl)` term reads the viewer's level of every skill (lvl, AUTHORED).
        let etype = m.get("EType").map(String::as_str).unwrap_or("");
        if int(m, "pSrvHitFunc") == Some(13) && (etype == "frze" || etype == "cold") {
            let lencalc = s.get("auralencalc").map(String::as_str).unwrap_or("");
            let length = d2r_game::missile_unit_hit::srv_hit13_length(
                int(m, "sHitPar2").unwrap_or(0),
                super::skill_calc(lencalc, &params, lvl),
            );
            super::super::hitend::note_area_length(skill, super::super::hitend::AreaLength { freeze: etype == "frze", length });
            let tables = read("data/global/excel/monstats.txt").and_then(|ms| Ok((ms, read("data/global/excel/difficultylevels.txt")?)));
            super::super::hitend::note_cold_tables(tables.and_then(|(ms, dl)| super::super::hitend::ColdTables::parse(&ms, &dl)));
        }
    }
    // The cold / freeze length of every missile hit (skills.txt ELen / ELevLen / ELenSymPerCalc at
    // the viewer's skill level; HYPOTHESIS: a `skill('X'.blvl)` synergy term reads lvl) and the monster
    // cold columns, noted once per load.
    if !super::super::hitend::cold_noted() {
        let table = d2r_game::missile_unit_hit::skill_cold_table(&d2r_game::skills::Tsv::parse(&read(SKILLS_TXT)?), lvl, &|_| Some(lvl));
        super::super::hitend::note_skill_cold(Ok(table), read(MISSILES_TXT).ok().map(|b| d2r_game::skills::Tsv::parse(&b)));
        let tables = read("data/global/excel/monstats.txt").and_then(|ms| Ok((ms, read("data/global/excel/difficultylevels.txt")?)));
        super::super::hitend::note_cold_tables(tables.and_then(|(ms, dl)| super::super::hitend::ColdTables::parse(&ms, &dl)));
    }
    let mut plan = unit_plan(m, creation, extra_vel)?;
    let frozen_orb = !allow_empty && int(m, "pSrvDoFunc") == Some(15);
    // Every other server function: the client flight (pCltDoFunc / pCltHitFunc / Vel / Range) drives the presentation, so the plan is the basic one.
    if frozen_orb {
        // MISSMODE_SrvDo15_FrozenOrb: SubMissile1 every max(Param1, 1) frames, table index step Param2.
        let sub = m.get("SubMissile1").filter(|v| !v.is_empty()).ok_or(format!("missile {missile} pSrvDoFunc 15 without SubMissile1"))?;
        let sm = row(sub)?;
        if int(sm, "pSrvDoFunc") != Some(1) {
            return Err(format!("sub-missile {sub} pSrvDoFunc {:?} not ported (only 1)", int(sm, "pSrvDoFunc")));
        }
        let role = SubRole::Spiral { every: int(m, "Param1").unwrap_or(0).max(1), step: int(m, "Param2").unwrap_or(0) };
        plan.subs.push(SubPlan { role, plan: unit_plan(sm, Creation::Single, 0)? });
        // The end: pSrvHitFunc 29 with AlwaysExplode (MissMode.cpp:5227 calls the hit function at the Range).
        if let Some(hit) = m.get("HitSubMissile1").filter(|v| !v.is_empty()) {
            if int(m, "pSrvHitFunc") != Some(29) || !plan.always_explode {
                return Err(format!("missile {missile} HitSubMissile1 with pSrvHitFunc {:?} / AlwaysExplode {} not ported (only 29 + 1)", int(m, "pSrvHitFunc"), plan.always_explode));
            }
            let hm = row(hit)?;
            let turn = match int(hm, "pSrvDoFunc") {
                Some(1) => None,
                Some(16) => Some((int(hm, "Param1").unwrap_or(0), int(hm, "Param2").unwrap_or(0).max(1))),
                f => return Err(format!("hit sub-missile {hit} pSrvDoFunc {f:?} not ported (only 1 and 16)")),
            };
            // The installed column is sHitPar1 (cHitPar1 for the client); 4 -> 16 terminal shards (Frozen Orb fixture).
            let role = SubRole::EndRing { every: int(m, "sHitPar1").unwrap_or(0).max(1), turn };
            plan.subs.push(SubPlan { role, plan: unit_plan(hm, Creation::Single, 0)? });
        }
    }
    // collide wall hit: the programs of a basic missile's ExplosionMissile and CltHitSubMissile1 (client hit
    // functions 1, 9, 14 and 25 = Lightning Fury), plus Immolation Arrow's ground fire (`immolationfire`,
    // pSrvHitFunc 9 -> ground_fire_big.json via firewall source predicate), packed and bound at start.
    if !frozen_orb {
        for x in wall_hit_missiles(m) {
            if plan.subs.iter().any(|sp| sp.plan.missile == x) {
                continue;
            }
            let sub_plan = if x == "furylightning" {
                missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some(x.as_str()))
                    .ok_or_else(|| format!("missiles.txt has no row {x}"))
                    .and_then(|hm| unit_plan(hm, Creation::Single, 0))
            } else {
                explosion_plan(read, &map, &missiles, &x, skill, &name)
            };
            if let Ok(xp) = sub_plan {
                plan.subs.push(SubPlan { role: SubRole::WallHit, plan: xp });
            }
        }
        if retail(skill) && matches!(skill, 20 | 35) && !plan.subs.iter().any(|sp| sp.plan.missile == "lightning") {
            if let Ok((hp, _, _)) = crate::classfx::amazon::lightning_hit_plan(read, skill, &name) {
                plan.subs.push(SubPlan { role: SubRole::WallHit, plan: hp });
            }
        }
        if retail(skill) && matches!(skill, 44 | 48 | 49) {
            if let Some(hp) = sorceress_hit_overlay_plan(read, &missiles, m, skill, &name) {
                if !plan.subs.iter().any(|sp| sp.plan.missile == hp.missile) {
                    plan.subs.push(SubPlan { role: SubRole::WallHit, plan: hp });
                }
            }
        }
        if retail(skill) && skill == 27 && !plan.subs.iter().any(|sp| sp.plan.missile == "immolationfire") {
            if let Ok((entity, program, offset)) = super::super::castapi::firewall::source_program(read, &map, "immolationfire", &name) {
                let range_frames = missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some("immolationfire"))
                    .and_then(|r| int(r, "Range")).unwrap_or(100).max(1) as f32;
                plan.subs.push(SubPlan {
                    role: SubRole::WallHit,
                    plan: MissilePlan {
                        skill,
                        skill_name: name.clone(),
                        creation: Creation::Single,
                        missile: "immolationfire".into(),
                        vel: 0,
                        subtiles_per_frame: 0.0,
                        speed_world_per_s: 0.0,
                        range_frames,
                        accel: 0,
                        light: Some(6),
                        explosion: None,
                        always_explode: false,
                        entity,
                        programs: Vec::new(),
                        program,
                        offset,
                        track_transition: None,
                        subs: Vec::new(),
                        caster: None,
                        caster_withheld: None,
                        model_missile: false,
                    },
                });
            }
        }
    }
    match caster_programs(read, s) {
        Ok(Some((caster, programs))) => {
            plan.caster = Some(caster);
            plan.add_caster_layers(programs);
        }
        Ok(None) => {}
        Err(e) => plan.caster_withheld = Some(e),
    }
    Ok(plan)
}

#[cfg(test)]
pub(super) mod fixture {
    use crate::map_particles::cast::{Release, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
    use crate::map_particles::castapi::CastInput;
    use serde_json::json;
    use std::collections::BTreeMap;

    const SKILLS: &str = "skill\t*Id\tsrvdofunc\tlob\tprogressive\tcalc1\tsrvmissile\tsrvmissilea\tcltmissile\tcltmissilea\tcltmissileb\n\
        gen_single\t901\t\t\t\t\tgenbolt\t\tgenbolt\t\t\n\
        gen_lob\t902\t\t1\t\t\tgenbolt\t\t\t\t\n\
        gen_client\t903\t\t\t\t\t\t\tgenbolt\tgenspark\tGENGLOW\n\
        gen_ring\t904\t22\t\t\t5\t\tgenbolt\t\t\t\n\
        gen_bare\t905\t\t\t\t\t\t\t\t\t\n\
        gen_other\t906\t17\t\t\t\tgenbolt\t\t\t\t\n\
        gen_charge\t907\t22\t\t1\t5\t\tgenbolt\t\t\t\n\
        gen_missing\t908\t\t\t\t\tgenbolt\t\t\tnomissile\t\n\
        gen_other_bare\t909\t17\t\t\t\t\t\t\t\t\n\
        gen_other_lob\t910\t17\t1\t\t\tgenbolt\t\t\t\t\n\
        gen_model\t911\t\t\t\t\tGenArrow\t\t\t\t\n\
        gen_empty_stub\t912\t\t\t\t\tdeathstub\t\t\t\t\n";
    const MISSILES: &str = "Missile\tVel\tVelLev\tRange\tpSrvDoFunc\n\
        genbolt\t16\t8\t30\t1\n\
        genspark\t0\t0\t20\t1\n\
        genglow\t0\t0\t10\t1\n\
        GenArrow\t24\t0\t30\t1\n\
        deathstub\t0\t0\t20\t1\n";

    pub(in crate::map_particles::generic) fn files() -> BTreeMap<String, Vec<u8>> {
        let entity = |program: &str| json!({"entities": [{"name": "root", "components": [{"type": "VfxDefinitionComponent", "filename": program}]}]}).to_string().into_bytes();
        let arrow = json!({"entities": [{"name": "entity_vfx", "components": [{"type": "ModelDefinitionComponent", "filename": "data/hd/missiles/arrow/arrow.model"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        BTreeMap::from([
            (SKILLS_TXT.to_string(), SKILLS.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), MISSILES.as_bytes().to_vec()),
            (MISSILES_JSON.to_string(), json!({"genbolt": "gen_bolt", "genspark": "gen_spark", "genglow": "gen_glow", "genarrow": "arrow", "deathstub": "death_sentry"}).to_string().into_bytes()),
            ("data/hd/missiles/gen_bolt.json".to_string(), entity("fx/bolt.particles")),
            ("data/hd/missiles/gen_spark.json".to_string(), entity("fx/spark.particles")),
            ("data/hd/missiles/gen_glow.json".to_string(), entity("fx/glow.particles")),
            ("data/hd/missiles/arrow.json".to_string(), arrow),
            ("data/hd/missiles/arrow/arrow.model".to_string(), b"mdl".to_vec()),
            ("data/hd/missiles/death_sentry.json".to_string(), empty),
        ])
    }

    /// A cast from `origin` at the world point `target` facing along +Z.
    pub(in crate::map_particles::generic) fn cast(origin: [f32; 3], target: [f32; 3]) -> CastInput {
        let release = Release { time: 0.2, bone: String::new(), offset: [0.0; 3] };
        CastInput { origin, target, facing: [0.0, 0.0, 1.0], release, release_rel: None, clip: "cast".into(), clip_s: 0.5, caster: None, grid: None }
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::{cast, files};
    use super::*;

    fn plan_of(skill: u32) -> Result<MissilePlan, String> {
        let files = files();
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let tables = Tables::read(&read)?;
        let row = tables.skill(skill)?;
        TABLE_CREATE.plan(&Ctx { read: &read, tables: &tables, skill: row, id: skill, name: "gen", lvl: 8 })
    }

    fn retail_plan(skill: u32) -> Result<MissilePlan, String> {
        let files = files();
        table_plan(&|rel| files.get(rel).cloned().ok_or(format!("{rel}: missing")), skill, 8)
    }

    #[test]
    fn single_creation_is_the_server_missile_with_one_program() {
        let plan = plan_of(901).unwrap();
        assert_eq!((plan.creation, plan.missile.as_str(), plan.vel, plan.range_frames), (Creation::Single, "genbolt", 16 + 8 * 8 / 8, 30.0));
        assert!(plan.subs.is_empty(), "cltmissile naming the same missile adds nothing");
        assert_eq!(plan.program, "fx/bolt.particles");
    }

    #[test]
    fn ring_creation_adds_calc1_to_the_velocity() {
        let plan = plan_of(904).unwrap();
        assert_eq!((plan.creation, plan.missile.as_str(), plan.vel), (Creation::Ring, "genbolt", 16 + 8 + 5));
    }

    #[test]
    fn client_columns_are_the_fallback_and_the_extra_programs() {
        let plan = plan_of(903).unwrap();
        assert_eq!(plan.missile, "genbolt");
        let subs: Vec<_> = plan.subs.iter().map(|s| (s.role, s.plan.missile.as_str())).collect();
        assert_eq!(subs, [(SubRole::Unit, "genspark"), (SubRole::Unit, "genglow")]);
    }

    #[test]
    fn retail_chain_stays_server_only_with_its_error_strings() {
        assert_eq!(retail_plan(903).unwrap_err(), "no srvmissile");
        assert_eq!(retail_plan(905).unwrap_err(), "no srvmissile");
        assert_eq!(retail_plan(906).unwrap_err(), "srvdofunc 17 not ported (only the classic default creation and the ring 22 are)");
        assert_eq!(retail_plan(902).unwrap_err(), "lob missile creation (SKILLS_CreateMissileFromOrigin) not ported");
        assert!(retail_plan(907).unwrap_err().starts_with("srvdofunc 22 on a progressive skill"));
        let ring = retail_plan(904).unwrap();
        assert_eq!((ring.creation, ring.vel, ring.subs.len()), (Creation::Ring, 29, 0));
    }

    #[test]
    fn generic_chain_refuses_what_the_table_refuses() {
        assert_eq!(plan_of(905).unwrap_err(), "no srvmissile");
        assert!(plan_of(902).unwrap_err().contains("lob"));
        assert!(plan_of(909).unwrap_err().starts_with("srvdofunc 17 not ported"));
        assert!(plan_of(908).unwrap_err().starts_with("cltmissilea nomissile: "));
    }

    #[test]
    fn arbitrary_srvdofunc_with_srvmissile_and_zero_cltdofunc_launches_srvmissile() {
        let plan = plan_of(906).unwrap();
        assert_eq!((plan.creation, plan.missile.as_str(), plan.program.as_str()), (Creation::Single, "genbolt", "fx/bolt.particles"));
        let files = files();
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let tables = Tables::read(&read).unwrap();
        assert!(!super::super::creator_of(tables.skill(906).unwrap()).unwrap().lob());
        assert!(super::super::creator_of(tables.skill(910).unwrap()).unwrap().lob());
        let gp = super::super::plan(&read, 910, 8).unwrap();
        assert!(gp.create.lob());
        let units = gp.spawn(&cast([0.0; 3], [0.0, 0.0, 120.0])).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].missile_frames, Some((53.0, 25.0)));
    }

    #[test]
    fn model_only_missile_registers_and_resolves_while_missing_model_and_empty_stub_fail() {
        let _mm_lock = modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let model = plan_of(911).unwrap();
        assert_eq!((model.missile.as_str(), model.entity.as_str(), model.vel, model.range_frames), ("GenArrow", "arrow", 24, 30.0));
        assert!(model.program.is_empty());
        assert!(model.model_missile && model.is_visible());
        assert!(modelmissile::is_registered("GenArrow"));
        assert!(modelmissile::model_paths().iter().any(|p| p == "data/hd/missiles/arrow/arrow.model"));
        let files = files();
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let gp = super::super::plan(&read, 911, 1).unwrap();
        assert!(gp.base.model_missile && gp.base.is_visible());
        let units = gp.spawn(&cast([0.0; 3], [0.0, 0.0, 40.0])).unwrap();
        assert_eq!(units.len(), 1);
        assert!(units[0].model_missile && units[0].is_visible());

        let mut without_model = files.clone();
        without_model.remove("data/hd/missiles/arrow/arrow.model");
        let read_missing = |rel: &str| without_model.get(rel).cloned().ok_or(format!("{rel}: missing"));
        assert_eq!(super::super::plan(&read_missing, 911, 1).unwrap_err(), "data/hd/missiles/arrow.json: no program");
        assert_eq!(plan_of(912).unwrap_err(), "data/hd/missiles/death_sentry.json: no program");
        assert_eq!(super::super::plan(&read, 912, 1).unwrap_err(), "data/hd/missiles/death_sentry.json: no program");
    }

    #[test]
    fn child_row_plan_skips_rows_without_a_program() {
        let mut files = files();
        let orig = String::from_utf8(files[MISSILES_TXT].clone()).unwrap();
        let mut lines: Vec<String> = orig.lines().enumerate().map(|(i, l)| if i == 0 { format!("CelFile\t{l}") } else { format!("\t{l}") }).collect();
        lines.push("null\tnullchild\t0\t0\t10\t1".to_string());
        files.insert(MISSILES_TXT.to_string(), format!("{}\n", lines.join("\n")).into_bytes());
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let tables = Tables::read(&read).unwrap();
        let cx = Ctx { read: &read, tables: &tables, skill: tables.skill(901).unwrap(), id: 901, name: "gen", lvl: 1 };
        assert!(child_row_plan(&cx, tables.missile("nullchild").unwrap(), Some(12)).unwrap().is_none());
        assert!(child_row_plan(&cx, tables.missile("deathstub").unwrap(), None).unwrap().is_none());
        let arrow = child_row_plan(&cx, tables.missile("GenArrow").unwrap(), Some(15)).unwrap().unwrap();
        assert!(arrow.model_missile && arrow.range_frames == 15.0);
    }

    #[test]
    fn launches_are_one_missile_or_the_64_ring() {
        let c = cast([4.0, 0.0, 6.0], [4.0, 0.0, 30.0]);
        let one = table_launches(&plan_of(901).unwrap(), &c).unwrap();
        assert_eq!(one, [Launch { index: 0, anchor: [4.0, 0.0, 6.0], dir: [0.0, 0.0, 1.0], delay_s: 0.0 }]);
        let ring = table_launches(&plan_of(904).unwrap(), &c).unwrap();
        assert_eq!(ring.len(), 64);
        assert_eq!(ring[0].dir, crate::map_particles::diablo::ring_dir(0));
        assert_eq!(ring[16].dir, crate::map_particles::diablo::ring_dir(16));
        assert!(ring.iter().all(|l| l.anchor == c.origin));
    }

    #[test]
    fn null_carrier_does_not_reparse_missile_tables_for_model_registration() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let skills = "skill\t*Id\tsrvmissile\nnull_carrier\t913\tnullhit\n";
        let missiles = "Missile\t*ID\tCelFile\tVel\tRange\tpSrvDoFunc\tpCltDoFunc\tpCltHitFunc\tCltHitSubMissile1\n\
            nullhit\t1\tnull\t10\t6\t1\t1\t3\tspark\n\
            spark\t2\t\t0\t10\t1\t\t\t\n";
        let vfx = serde_json::json!({"entities": [{"name": "root", "components": [{"type": "VfxDefinitionComponent", "filename": "fx/spark.particles"}]}]}).to_string().into_bytes();
        let empty = serde_json::json!({"entities": []}).to_string().into_bytes();
        let files = std::collections::BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (crate::map_particles::cast::MISSILES_JSON.to_string(), serde_json::json!({"nullhit": "null", "spark": "ent_spark"}).to_string().into_bytes()),
            ("data/hd/missiles/ent_spark.json".to_string(), vfx),
            ("data/hd/missiles/null.json".to_string(), empty),
        ]);
        let txt_reads = AtomicUsize::new(0);
        let json_reads = AtomicUsize::new(0);
        let read = |rel: &str| {
            if rel == MISSILES_TXT {
                txt_reads.fetch_add(1, Ordering::Relaxed);
            } else if rel == crate::map_particles::cast::MISSILES_JSON {
                json_reads.fetch_add(1, Ordering::Relaxed);
            }
            files.get(rel).cloned().ok_or(format!("{rel}: missing"))
        };
        let tables = Tables::read(&read).unwrap();
        let before_txt = txt_reads.load(Ordering::Relaxed);
        let before_json = json_reads.load(Ordering::Relaxed);
        let cx = Ctx { read: &read, tables: &tables, skill: tables.skill(913).unwrap(), id: 913, name: "null_carrier", lvl: 1 };
        let plan = row_plan_for_generic(&cx, tables.missile("nullhit").unwrap(), Creation::Single, 0).unwrap();
        assert!(!plan.is_visible());
        assert_eq!(txt_reads.load(Ordering::Relaxed), before_txt);
        assert_eq!(json_reads.load(Ordering::Relaxed), before_json);
    }
}
