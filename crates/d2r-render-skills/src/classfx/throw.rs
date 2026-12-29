//! melee (ZIP 47d user report: a thrown Fulminating Potion played its throw sound, but no potion flew and no
//! explosion sounded): the items thrown by Throw (skill 2), potions and weapons.
//!
//! SOURCE (installed skills.txt row 2 Throw: anim TH, srvdofunc 3, cltdofunc 2, no missile of its own). The missile
//! is the held item's weapons.txt `missiletype` (missiles.txt `*ID`).
//!
//! SOURCE (D2MOO, legacy code reconstruction of 1.14d; D2R parity HYPOTHESIS):
//! - `SKILLS_SrvDo003_Throw` (Skills.cpp:2266): a held item of type missile potion (`tpot`) is thrown with
//!   `SKILLS_CreateMissileFromOrigin` (Skills.cpp:1596, flags 0x420), aimed at the target unit or the path point.
//! - `MISSILES_CreateMissileFromParams` (Missiles.cpp:124-150, 284-298): the velocity is
//!   `((Vel + lvl * VelLev / 8) << 8) * 75 / 100`; with flag 0x400 the missile's remaining frames are
//!   `(distance << 16) / (16 * velocity)`, the distance `UNITS_GetDistanceToCoordinates` (Units.cpp:4005: the
//!   octagonal subtile distance `(min + 2 * max) / 2`, at least 1). The flight ends AT the aimed point
//!   ([`flight_frames`]).
//! - The potion rows set `AlwaysExplode` 1 (installed missiles.txt), so the end of the frames runs the client hit
//!   dispatcher (d2r-game `missile_collision::hit_result`, RangeEnd): the `pCltHitFunc` sub-missiles
//!   (`CltHitSubMissile1-4`), the `ExplosionMissile`, and the `HitSound` (sound via `castapi::push_hit`).
//!
//! The 1.14d server does not echo the caster's own missiles, so the local client draws them itself (as Double Throw,
//! `double_throw`). The hand item comes from the connected client's confirmed equipment
//! (`double_throw::arms`).
//!
//! Both local hero routes queue one throw ([`ThrowLaunch`]) that cast draws on its frame
//! ([`take_throws`] -> `CastFx::throw`):
//! - the Sorceress avatar (`client/cast.rs`, the TH clip of melee): [`avatar_throw`] at the TH clip's
//!   classic action time;
//! - every other class (`other_casts::local` -> cast): the [`CastSkill`] of skill 2 at the clip's
//!   release point ([`release`]).
//!
//! UNRESOLVED (listed in the policies): the lob arc (the classic missile flies flat; the HD arc height is client-side
//! and not known: the potion flies straight at its launch height); the placement pattern of client hit functions 2
//! (gas) and 3 (exploding potion) (every CltHitSubMissile is placed at the end point); a unit or wall contact of a
//! potion before the aimed point (not traced: the flight always reaches the point). Off switch: `D2R_THROW_POTION=0`.
//! A thrown weapon flies straight for its missiles.txt Range and ends at the first wall or monster.
use super::{int, json_of, tsv_rows, Read};
use crate::map_particles::cast::{self, MissilePlan, Release, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
use crate::map_particles::hitend::UnitFlight;
use crate::map_particles::castapi::{self, unit_sub, CastInput, CastSkill, Fixed, Straight, EffectUnit};
use d2r_game::missile_collision::{hit_result, EndKind, MissileRow};
use d2r_game::skills::Tsv;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub(crate) const ID: u32 = 2;
const OFF_ENV: &str = "D2R_THROW_POTION";
const WEAPONS_TXT: &str = "data/global/excel/weapons.txt";
/// The weapons.txt `type` of the throwing potions (itemtypes.txt `tpot`, D2MOO `ITEMTYPE_MISSILE_POTION`).
const TPOT: &str = "tpot";
/// Classic missile clock (frames per second).
const CLASSIC_HZ: f32 = 25.0;
pub(super) static SKILL: Throw = Throw;

const SOURCES: &[&str] = &[
    "D2MOO Skills.cpp SKILLS_SrvDo003_Throw / SKILLS_CreateMissileFromOrigin (legacy code reconstruction)",
    "D2MOO Missiles.cpp MISSILES_CreateMissileFromParams flag 0x400 (legacy code reconstruction)",
    "installed skills.txt row 2, weapons.txt type tpot missiletype, missiles.txt potion rows, missiles.json",
];

pub struct Throw;

/// Whether the throws are drawn (`D2R_THROW_POTION=0` off).
pub fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

fn text<'a>(row: &'a BTreeMap<String, String>, column: &str) -> &'a str {
    row.get(column).map(|s| s.trim()).unwrap_or("")
}

/// weapons.txt code -> thrown missile name (missiletype -> missiles.txt `*ID`) of the throwing potions (`tpot`).
pub(crate) fn potion_missiles(weapons: &[BTreeMap<String, String>], missiles: &[BTreeMap<String, String>]) -> BTreeMap<String, String> {
    let by_id: BTreeMap<i32, &str> = missiles.iter().filter_map(|r| Some((int(r, "*ID")?, text(r, "Missile")))).collect();
    weapons
        .iter()
        .filter(|w| text(w, "type") == TPOT)
        .filter_map(|w| {
            let id = int(w, "missiletype").filter(|&id| id > 0)?;
            let name = by_id.get(&id).filter(|n| !n.is_empty())?;
            Some((text(w, "code").to_string(), name.to_string()))
        })
        .filter(|(code, _)| !code.is_empty())
        .collect()
}

/// SOURCE `UNITS_GetDistanceToCoordinates` (D2MOO Units.cpp:4005): the octagonal subtile distance.
pub(crate) fn subtile_distance(dx: i32, dy: i32) -> i32 {
    let (x, y) = (dx.abs(), dy.abs());
    if x <= y { (x + 2 * y) / 2 } else { (y + 2 * x) / 2 }
}

/// SOURCE `MISSILES_CreateMissileFromParams` with flag 0x400 (D2MOO Missiles.cpp:127-150 and 284-298): the frames of
/// a missile of velocity `vel` (missiles.txt Vel + lvl * VelLev / 8) aimed `dx`, `dy` subtiles away.
pub(crate) fn flight_frames(dx: i32, dy: i32, vel: i32) -> i32 {
    let v = (i64::from(vel) << 8) * 75 / 100;
    if v <= 0 {
        return 0;
    }
    let d = i64::from(subtile_distance(dx, dy).max(1));
    ((d << 16) / (16 * v)) as i32
}

/// World (HD, 2 per subtile) floor offset `origin -> target` as whole subtiles (the server's unit coordinates).
fn subtile_delta(origin: [f32; 3], target: [f32; 3]) -> (i32, i32) {
    (((target[0] - origin[0]) / 2.0).round() as i32, ((target[2] - origin[2]) / 2.0).round() as i32)
}

/// What the plan read: the thrown missile of each potion and weapon code, the collision rows, the model flights.
#[derive(Default)]
struct Source {
    missile_of: BTreeMap<String, String>,
    weapon_of: BTreeMap<String, String>,
    rows: BTreeMap<String, MissileRow>,
    /// Classic velocity of each thrown missile: missiles.txt Vel + lvl * VelLev / 8 (level 1, as every cast plan).
    vel: BTreeMap<String, i32>,
    /// Thrown missiles whose HD definition is a model without a particle program (modelmissile).
    model: BTreeMap<String, ()>,
}
static SOURCE: Mutex<Option<Arc<Source>>> = Mutex::new(None);

/// One thrown item, drawn by cast on its frame (`CastFx::throw`).
#[derive(Clone, Debug)]
pub(crate) struct ThrowLaunch {
    pub missile: String,
    /// A weapon flies its Range; a potion ends at the aimed point.
    pub weapon: bool,
    /// The caster's floor position at the throw, and the aimed point (world).
    pub origin: [f32; 3],
    pub target: [f32; 3],
    /// Seconds from the frame that draws it to the missile creation (the release).
    pub delay_s: f32,
    /// Release bone offset from `origin` (TrackReleasePoint), when the route sampled it.
    pub release_rel: Option<[f32; 3]>,
    /// The thrower's pierce chance (percent).
    pub pierce: i32,
    pub caster: Option<u32>,
    /// The route ("avatar TH", "local hero ...").
    pub route: String,
}
static THROWS: Mutex<Vec<ThrowLaunch>> = Mutex::new(Vec::new());

pub(super) fn queue(t: ThrowLaunch) -> bool {
    THROWS.lock().is_ok_and(|mut q| {
        let room = q.len() < 64;
        if room {
            q.push(t);
        }
        room
    })
}

/// A queued throw waits for the drain, also before any cast runs.
pub(crate) fn pending() -> bool {
    THROWS.lock().is_ok_and(|q| !q.is_empty())
}

/// The thrown items queued since the last call.
pub(crate) fn take_throws() -> Vec<ThrowLaunch> {
    THROWS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// The missile a hand item throws, and whether the item is a weapon.
fn thrown_by(source: &Source, code: &str) -> Option<(String, bool)> {
    let weapon = source.weapon_of.get(code).map(|m| (m.clone(), true));
    weapon.or_else(|| source.missile_of.get(code).map(|m| (m.clone(), false)))
}

/// The throwable item of the caster's hands (right arm first): (code, missile, weapon).
fn held_item(source: &Source, arms: &[Option<String>; 2]) -> Result<(String, String, bool), String> {
    if arms.iter().all(Option::is_none) {
        return Err("no confirmed hand item".into());
    }
    arms.iter()
        .flatten()
        .find_map(|code| thrown_by(source, code).map(|(m, weapon)| (code.clone(), m, weapon)))
        .ok_or_else(|| format!("hand items {arms:?} throw no missile (weapons.txt missiletype)"))
}

/// The missile of a throwing potion, for Double Throw.
pub(super) fn potion_of(code: &str) -> Option<String> {
    source().ok()?.missile_of.get(code).cloned()
}

fn source() -> Result<Arc<Source>, String> {
    SOURCE.lock().ok().and_then(|s| s.clone()).ok_or_else(|| "Throw plan not loaded".into())
}

/// Queue the held item's flight from `origin` to
/// `target`, created `delay_s` after now (the TH clip's classic action time). One console line.
pub fn avatar_throw(origin: [f32; 3], target: [f32; 3], delay_s: f32, timing: &str) -> String {
    if !on() {
        return format!("906 throw: avatar throw off ({OFF_ENV}=0)");
    }
    let r = source().and_then(|s| held_item(&s, &super::double_throw::arms())).and_then(|(code, missile, weapon)| {
        let route = format!("avatar TH ({timing})");
        if queue(ThrowLaunch { missile: missile.clone(), weapon, origin, target, delay_s: delay_s.max(0.), release_rel: None, pierce: super::double_throw::pierce_of(None, true), caster: None, route }) {
            Ok(format!("906 throw: avatar throws {code} -> {missile} from {origin:?} to {target:?} in {delay_s:.3} s ({timing})"))
        } else {
            Err("throw queue full".into())
        }
    });
    r.unwrap_or_else(|e| format!("906 throw: avatar throw not drawn ({e})"))
}

/// The caster of the last Throw cast context (`Caster::other`), read by its spawn.
static CONTEXT_CASTER: Mutex<Option<Option<u32>>> = Mutex::new(None);

/// The caster of the Throw context about to spawn.
pub(crate) fn set_context_caster(other: Option<u32>) {
    if let Ok(mut c) = CONTEXT_CASTER.lock() {
        *c = Some(other);
    }
}

/// The `AnimationReleasePoint`s of `clip` in one timelines file.
fn releases_of(timelines: &Value, clip: &str) -> Vec<Release> {
    cast::clip_release(timelines, clip).into_iter().collect()
}

/// The release of a throw clip. Throw has no class (empty skills.txt
/// charclass), so its clip's release is looked up in every class's combined.timelines (and the Sorceress's). The
/// caster's class is not handed to cast: when the classes disagree, the first is taken and the line says
/// UNRESOLVED. None when no file names a release point of the clip.
pub(crate) fn release(sorceress: Option<&Value>, clip: &str) -> Option<(Release, String)> {
    if !on() {
        return None;
    }
    let mut files: Vec<Arc<Value>> = Vec::new();
    if let Ok(g) = super::TIMELINES.lock() {
        for t in g.values() {
            if !files.iter().any(|f| Arc::ptr_eq(f, t)) {
                files.push(t.clone());
            }
        }
    }
    let mut found: Vec<Release> = files.iter().flat_map(|t| releases_of(t, clip)).collect();
    found.extend(sorceress.map(|t| releases_of(t, clip)).unwrap_or_default());
    let first = found.first()?.clone();
    let agree = found.iter().all(|r| (r.time - first.time).abs() < 1e-4 && r.bone == first.bone);
    let note = if agree {
        format!("Throw release: {clip} AnimationReleasePoint {:.3} s, bone {:?} (combined.timelines SOURCE, {} class files agree)", first.time, first.bone, found.len())
    } else {
        format!("Throw release: {clip} AnimationReleasePoint {:.3} s, bone {:?}; the class files disagree ({:?}), the caster's class is not handed over: UNRESOLVED", first.time, first.bone, found.iter().map(|r| r.time).collect::<Vec<_>>())
    };
    Some((first, note))
}

/// The units of one thrown item (flight + range-end hit effects) and its hit event. A model flight is launched here
/// (modelmissile, born at `now + delay`). `plan` is the packed Throw plan (key [`ID`]).
pub(crate) fn units(plan: &MissilePlan, t: &ThrowLaunch, now: f64) -> Result<Vec<EffectUnit>, String> {
    let source = source()?;
    let row = source.rows.get(&t.missile).ok_or_else(|| format!("missile {} has no missiles.txt row", t.missile))?;
    let plans: Vec<&MissilePlan> = plan.all();
    let flight_plan = plans.iter().copied().find(|p| p.missile == t.missile);
    let (dx, dy) = subtile_delta(t.origin, t.target);
    let (dwx, dwz) = (t.target[0] - t.origin[0], t.target[2] - t.origin[2]);
    let l = dwx.hypot(dwz);
    let dir = if l > 1e-4 { [dwx / l, 0.0, dwz / l] } else { [0.0, 0.0, 1.0] };
    let vel = source.vel.get(&t.missile).copied().unwrap_or(row.vel);
    let frames = if t.weapon { row.range } else { flight_frames(dx, dy, vel) };
    let mut life_s = frames as f32 / CLASSIC_HZ;
    if let Some(grid) = castapi::collision().filter(|_| t.weapon) {
        let contact = cast::trace_dirs(&grid, row, t.origin, &[dir]).into_iter().next();
        life_s = cast::wall_range_s(contact.as_ref(), life_s);
    }
    let speed = crate::map_monster_missile::speed_world_per_s(vel);
    let end = [t.origin[0] + dir[0] * speed * life_s, t.origin[1], t.origin[2] + dir[2] * speed * life_s];
    let mut units = Vec::new();
    let flight_policy = if t.weapon {
        format!("Throw (SOURCE D2MOO SKILLS_SrvDo003_Throw, default missile creation): {} ({}) at Vel {vel} for Range {frames} frames, {life_s:.3} s to the wall or range end, {speed:.2} world/s; {OFF_ENV}=0 off", t.missile, t.route)
    } else { format!(
        "Throw (SOURCE D2MOO SKILLS_SrvDo003_Throw -> SKILLS_CreateMissileFromOrigin flag 0x400): {} ({}) aimed {dx}, {dy} subtiles (distance {}) at Vel {vel} -> {frames} frames = {life_s:.3} s, {speed:.2} world/s, ends at {end:?}; flight height: launch height, straight (lob arc UNRESOLVED); unit / wall contact before the aimed point not traced; {OFF_ENV}=0 off",
        t.missile, t.route, subtile_distance(dx, dy).max(1)
    ) };
    if source.model.contains_key(&t.missile) {
        let launched = {
            let contact = t.weapon.then(|| UnitFlight::weapon(row, life_s, "Throw", ID, t.pierce)).flatten();
            castapi::modelmissile::launch_weapon(&t.missile, t.origin, dir, speed, life_s, now + f64::from(t.delay_s), contact, t.caster)
        };
        println!("906 throw: flight {} model missile {} ({frames} frames, {life_s:.3} s); {flight_policy}", t.missile, if launched { "launched" } else { "NOT drawn (model missiles off or row not registered)" });
    } else if let Some(p) = flight_plan {
        let mut u = EffectUnit {
            missile: None,
            program: p.program.clone(),
            anchor: t.origin,
            delay_s: t.delay_s,
            life_s,
            offset: p.offset,
            track: None,
            missile_frames: Some((frames.max(1) as f32, CLASSIC_HZ)),
            motion: Arc::new(Straight { dir, speed, range_s: life_s }),
            running_for_life: life_s < frames as f32 / CLASSIC_HZ,
            // the classic missile is removed at its range end (as the thrown weapons, double_throw)
            hide_at_end: true,
            light: true,
            label: format!("Throw {}", t.missile),
            host_ints: Vec::new(),
            seed: None,
            policies: vec![flight_policy.clone()],
            model_missile: false,
        };
        if std::env::var("D2R_CAST_TRACK").as_deref() != Ok("0") {
            u.track = p.track_transition.filter(|&x| x > 0.).zip(t.release_rel);
        }
        units.push(u);
        println!("906 throw: flight {} -> {} ({frames} frames, {life_s:.3} s) via {}", t.missile, p.program, t.route);
    } else {
        println!("906 throw: flight {} has no HD program or model (not drawn); its hit still runs", t.missile);
    }
    // the range end: the client hit dispatcher (AlwaysExplode)
    let h = hit_result(row, EndKind::RangeEnd);
    let at_s = t.delay_s + life_s;
    if !h.client_dispatch {
        println!("906 throw: {} ends without the client hit dispatcher (AlwaysExplode {})", t.missile, row.always_explode);
        return Ok(units);
    }
    castapi::push_hit(castapi::HitEvent { skill: "Throw".into(), missile: t.missile.clone(), after_cast_s: at_s, world: end, hit_sound: h.hit_sound.clone(), wall: false });
    let mut names: Vec<String> = h.client_hit_sub_missiles.iter().map(|s| s.name.clone()).collect();
    names.extend(h.explosion.as_ref().map(|x| x.name.clone()));
    let mut placed = Vec::new();
    let mut missing = Vec::new();
    for (k, name) in names.iter().enumerate() {
        let Some(xp) = plans.iter().copied().find(|p| &p.missile == name && !p.program.is_empty()) else {
            missing.push(name.clone());
            continue;
        };
        placed.push(name.clone());
        units.push(EffectUnit {
            missile: None,
            program: xp.program.clone(),
            anchor: end,
            delay_s: at_s,
            life_s: xp.range_s(),
            offset: xp.offset,
            track: None,
            missile_frames: Some((xp.range_frames, CLASSIC_HZ)),
            motion: Arc::new(Fixed { dir }),
            running_for_life: false,
            hide_at_end: false,
            light: k == 0,
            label: format!("Throw {} hit {name}", t.missile),
            host_ints: Vec::new(),
            seed: None,
            policies: if k == 0 { vec![format!("Throw range end (client hit dispatcher at the Range, AlwaysExplode EMULATED): pCltHitFunc {:?} sub-missiles {:?} then ExplosionMissile {:?}, each at the end point {:.3} s after the creation (placement pattern of client hit function {:?} UNRESOLVED); HitSound {:?} -> sound", h.client_hit_func, h.client_hit_sub_missiles.iter().map(|s| &s.name).collect::<Vec<_>>(), h.explosion.as_ref().map(|x| &x.name), life_s, h.client_hit_func, h.hit_sound)] } else { Vec::new() },
            model_missile: false,
        });
    }
    println!(
        "906 throw: hit {} at {end:?} in {at_s:.3} s: HitSound {:?}, client hit {:?} placed {placed:?}{}",
        t.missile, h.hit_sound, h.client_hit_func, if missing.is_empty() { String::new() } else { format!(", not drawn (no HD program) {missing:?}") }
    );
    Ok(units)
}

impl CastSkill for Throw {
    fn id(&self) -> u32 {
        ID
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_THROW_POTION=0"))
    }
    /// The thrown item's units come from the cast frame drain ([`take_throws`]).
    fn units_later(&self) -> bool {
        true
    }
    /// Plan: the first thrown flight with an HD particle program (else the first hit program); subs (Unit): the other
    /// flights and every range-end hit missile (CltHitSubMissile1-4, ExplosionMissile) whose program resolves.
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skills.iter().find(|r| int(r, "*Id") == Some(ID as i32)).ok_or("skills.txt has no row 2")?;
        if int(s, "srvdofunc") != Some(3) || text(s, "anim") != "TH" {
            return Err(format!("Throw srvdofunc {:?} / anim {:?}, the port is 3 / TH", int(s, "srvdofunc"), text(s, "anim")));
        }
        let name = text(s, "skill").to_string();
        let missile_bytes = read(MISSILES_TXT)?;
        let missiles = tsv_rows(&missile_bytes);
        let weapons = tsv_rows(&read(WEAPONS_TXT)?);
        let missile_of = potion_missiles(&weapons, &missiles);
        let weapon_of = super::double_throw::missile_of(&weapons, &missiles);
        if missile_of.is_empty() && weapon_of.is_empty() {
            return Err("weapons.txt names no throwable item with a missiletype".into());
        }
        let map = json_of(read, MISSILES_JSON)?;
        let table = Tsv::parse(&missile_bytes);
        let mut flights: Vec<String> = missile_of.values().chain(weapon_of.values()).cloned().collect();
        flights.sort_unstable();
        flights.dedup();
        let mut rows = BTreeMap::new();
        let mut vels = BTreeMap::new();
        let mut model = BTreeMap::new();
        let mut model_rows = Vec::new();
        let mut flight_plans = Vec::new();
        let mut hit_names: Vec<String> = Vec::new();
        let mut notes = Vec::new();
        for missile in &flights {
            let Some(r) = MissileRow::find(&table, missile) else {
                notes.push(format!("{missile}: no missiles.txt row"));
                continue;
            };
            let h = hit_result(&r, EndKind::RangeEnd);
            hit_names.extend(h.client_hit_sub_missiles.iter().map(|x| x.name.clone()));
            hit_names.extend(h.explosion.as_ref().map(|x| x.name.clone()));
            rows.insert(missile.clone(), r);
            let Some(m) = missiles.iter().find(|r| text(r, "Missile") == missile) else { continue };
            vels.insert(missile.clone(), int(m, "Vel").unwrap_or(0) + cast::SKILL_LEVEL * int(m, "VelLev").unwrap_or(0) / 8);
            match cast::missile_unit_plan(read, &map, m, ID, &name, cast::Creation::Single, 0) {
                Ok(p) => flight_plans.push(p),
                Err(e) => match castapi::modelmissile::model_rows(read, std::slice::from_ref(missile)).pop().map(|r| r.1) {
                    Some(Ok(mr)) => {
                        notes.push(format!("{missile}: model missile {} ({}); particle plan: {e}", mr.entity, mr.model));
                        model.insert(missile.clone(), ());
                        model_rows.push(mr);
                    }
                    Some(Err(me)) => notes.push(format!("{missile}: {e}; model: {me}")),
                    None => notes.push(format!("{missile}: {e}")),
                },
            }
        }
        hit_names.sort_unstable();
        hit_names.dedup();
        let mut hit_plans = Vec::new();
        for x in &hit_names {
            match cast::explosion_plan(read, &map, &missiles, x, ID, &name) {
                Ok(p) => hit_plans.push(p),
                Err(e) => notes.push(format!("hit {x}: {e}")),
            }
        }
        castapi::modelmissile::add_thrown_rows(model_rows);
        println!(
            "906 throw plan: potions {:?}; {} weapons; flights {} particle / {} model; hit programs {:?}; {}",
            missile_of, weapon_of.len(), flight_plans.len(), model.len(), hit_plans.iter().map(|p| format!("{} -> {}", p.missile, p.program)).collect::<Vec<_>>(),
            if notes.is_empty() { "all resolve".to_string() } else { notes.join("; ") }
        );
        let mut all = flight_plans.into_iter().chain(hit_plans);
        let mut plan = all.next().ok_or_else(|| format!("no thrown flight or hit program resolves ({})", notes.join("; ")))?;
        plan.subs.extend(all.map(unit_sub));
        *SOURCE.lock().map_err(|_| "Throw source lock poisoned")? = Some(Arc::new(Source { missile_of, weapon_of, rows, vel: vels, model }));
        Ok(plan)
    }
    /// The throw is queued for the frame drain (no units here).
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            if !on() {
                return Err(format!("turned off by {OFF_ENV}=0"));
            }
            let caster = CONTEXT_CASTER.lock().ok().and_then(|c| *c).unwrap_or(None);
            let source = source()?;
            let (code, missile, weapon) = held_item(&source, &super::double_throw::arms_of(caster)).map_err(|e| format!("Throw: {e}"))?;
            let delay_s = cast.release.time.max(0.);
            let route = format!("caster {:?} clip {} release {:.3} s", caster, cast.clip, delay_s);
            if !queue(ThrowLaunch { missile: missile.clone(), weapon, origin: cast.origin, target: cast.target, delay_s, release_rel: cast.release_rel, pierce: super::double_throw::pierce_of(caster, true), caster, route }) {
                return Err("Throw: queue full".into());
            }
            println!("906 throw: caster {caster:?} throws {code} -> {missile} from {:?} to {:?} in {delay_s:.3} s (clip {})", cast.origin, cast.target, cast.clip);
            Ok(Vec::new())
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[(&str, &str)]) -> BTreeMap<String, String> {
        cells.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn throw_potions_follow_weapons_missiletype() {
        let weapons = [
            row(&[("code", "opl"), ("type", "tpot"), ("missiletype", "46")]),
            row(&[("code", "gpl"), ("type", "tpot"), ("missiletype", "49")]),
            row(&[("code", "7b8"), ("type", "taxe"), ("missiletype", "35")]),
        ];
        let missiles = [row(&[("Missile", "fulminatingpotion"), ("*ID", "46")]), row(&[("Missile", "stranglinggaspotion"), ("*ID", "49")]), row(&[("Missile", "throwaxe"), ("*ID", "35")])];
        let m = potion_missiles(&weapons, &missiles);
        assert_eq!(m.get("opl").map(String::as_str), Some("fulminatingpotion"));
        assert_eq!(m.get("gpl").map(String::as_str), Some("stranglinggaspotion"));
        assert!(!m.contains_key("7b8"), "thrown weapons are not potions");
    }

    #[test]
    fn a_hand_item_throws_its_own_missile() {
        let map = |cells: &[(&str, &str)]| cells.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>();
        let source = Source { missile_of: map(&[("opl", "oilpotion")]), weapon_of: map(&[("jav", "javelin"), ("tax", "throwaxe")]), ..Default::default() };
        let held = |right: &str, left: &str| held_item(&source, &[right, left].map(|c| (!c.is_empty()).then(|| c.to_string())));
        assert_eq!(held("jav", "buc"), Ok(("jav".into(), "javelin".into(), true)));
        assert_eq!(held("ssd", "tax"), Ok(("tax".into(), "throwaxe".into(), true)));
        assert_eq!(held("opl", ""), Ok(("opl".into(), "oilpotion".into(), false)));
        assert!(held("ssd", "buc").is_err() && held("", "").is_err());
    }

    #[test]
    fn throw_flight_ends_at_the_aimed_point() {
        // SOURCE law: Vel 16 -> (16 << 8) * 75 / 100 = 3072; frames = (d << 16) / (16 * 3072) = d * 4 / 3.
        assert_eq!(subtile_distance(10, 0), 10);
        assert_eq!(subtile_distance(-4, 10), 12);
        assert_eq!(subtile_distance(10, 10), 15);
        assert_eq!(flight_frames(15, 0, 16), 20);
        assert_eq!(flight_frames(30, 0, 16), 40, "the 0x400 frames replace the Range (30) of the row");
        assert_eq!(flight_frames(0, 0, 16), 1, "distance at least 1");
        assert_eq!(flight_frames(5, 5, 0), 0);
        // the flown distance (frames x subtiles per frame) reaches the aimed distance within one frame's step
        let per_frame = crate::map_monster_missile::speed_world_per_s(16) / CLASSIC_HZ / 2.0;
        for d in [3, 7, 12, 20, 33] {
            let flown = flight_frames(d, 0, 16) as f32 * per_frame;
            assert!((d as f32 - flown).abs() <= per_frame + 1e-4, "d {d} flown {flown}");
        }
    }

    #[test]
    fn potion_range_end_runs_the_client_hit_dispatcher() {
        const HEADER: &str = "Missile\t*ID\tpCltDoFunc\tpCltHitFunc\tpSrvDoFunc\tpSrvHitFunc\tVel\tRange\tAlwaysExplode\tTravelSound\tHitSound\tExplosionMissile\tCltHitSubMissile1\tCltHitSubMissile2\tCltHitSubMissile3";
        let text = format!("{HEADER}\nfulminatingpotion\t46\t1\t3\t1\t3\t16\t30\t1\tweapon_throw_1\texplosion_large_1\t\texplosivepotionexp\texplosivepotiondebris1\texplosivepotiondebris3\n");
        let t = Tsv::parse(text.as_bytes());
        let r = MissileRow::find(&t, "fulminatingpotion").unwrap();
        let h = hit_result(&r, EndKind::RangeEnd);
        assert!(h.client_dispatch);
        assert_eq!(h.client_hit_func, Some(3));
        assert_eq!(h.hit_sound.as_deref(), Some("explosion_large_1"));
        assert_eq!(h.client_hit_sub_missiles.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["explosivepotionexp", "explosivepotiondebris1", "explosivepotiondebris3"]);
        assert!(h.explosion.is_none());
    }

    /// Installed tables (`D2R_GAME_FILES`): the potion codes, their rows, the
    /// HD programs of the flights and hits, and the Throw plan.
    #[test]
    fn installed_throw_potions() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let s = skills.iter().find(|r| int(r, "*Id") == Some(2)).unwrap();
        println!("throw installed skills.txt row 2: anim {:?} srvdofunc {:?} cltdofunc {:?} itypea1 {:?}", text(s, "anim"), int(s, "srvdofunc"), int(s, "cltdofunc"), text(s, "itypea1"));
        let missiles = tsv_rows(&read(MISSILES_TXT).unwrap());
        let weapons = tsv_rows(&read(WEAPONS_TXT).unwrap());
        let m = potion_missiles(&weapons, &missiles);
        println!("throw installed potions: {m:?}");
        // SOURCE (installed weapons.txt / missiles.txt): the missile rows are named the other way round from the
        // items. Fulminating Potion (opl, level 4, the weakest) throws row 44 `oilpotion` (explosion_small_1,
        // fireexplode); Oil Potion (ops, level 28, the strongest) throws row 46 `fulminatingpotion` (explosion_large_1,
        // explosivepotionexp + debris). `missiletype` is the row index (= the `*ID` comment column).
        assert_eq!(m.get("opl").map(String::as_str), Some("oilpotion"));
        assert_eq!(m.get("opm").map(String::as_str), Some("explosivepotion"));
        assert_eq!(m.get("ops").map(String::as_str), Some("fulminatingpotion"));
        let map = json_of(&read, MISSILES_JSON).unwrap();
        let table = Tsv::parse(&read(MISSILES_TXT).unwrap());
        let mut names: Vec<&String> = m.values().collect();
        names.sort();
        names.dedup();
        for name in names {
            let r = MissileRow::find(&table, name).unwrap();
            let h = hit_result(&r, EndKind::RangeEnd);
            let hd = cast::hd_missile(&map, name);
            let prog = cast::entity_program(&read, &map, name, "Throw").map(|p| p.1);
            println!("throw installed {name}: Vel {} Range {} AlwaysExplode {} cHit {:?} HitSound {:?} subs {:?} explosion {:?}; HD {hd:?} program {prog:?}", r.vel, r.range, r.always_explode, h.client_hit_func, h.hit_sound, h.client_hit_sub_missiles.iter().map(|s| &s.name).collect::<Vec<_>>(), h.explosion.as_ref().map(|x| &x.name));
            for x in h.client_hit_sub_missiles.iter().map(|s| &s.name).chain(h.explosion.as_ref().map(|x| &x.name)) {
                println!("throw installed   hit {x}: HD {:?} program {:?}", cast::hd_missile(&map, x), cast::entity_program(&read, &map, x, "Throw").map(|p| p.1));
            }
        }
        let fulminating = MissileRow::find(&table, "fulminatingpotion").unwrap();
        let h = hit_result(&fulminating, EndKind::RangeEnd);
        assert!(h.client_dispatch, "AlwaysExplode: the range end runs the client hit dispatcher");
        assert_eq!(h.hit_sound.as_deref(), Some("explosion_large_1"));
        let plan = SKILL.plan(&read);
        match &plan {
            Ok(p) => println!("throw installed plan: {} -> {} + {:?}", p.missile, p.program, p.subs.iter().map(|s| format!("{} -> {}", s.plan.missile, s.plan.program)).collect::<Vec<_>>()),
            Err(e) => println!("throw installed plan WITHHELD: {e}"),
        }
        let plan = plan.unwrap();
        let source = source().unwrap();
        let undrawn: Vec<_> = source.weapon_of.iter().filter(|(_, m)| !source.model.contains_key(*m) && !plan.all().iter().any(|p| &p.missile == *m)).collect();
        assert!(!source.weapon_of.is_empty() && undrawn.is_empty(), "weapons without an HD flight: {undrawn:?}");
        // one queued throw 15 subtiles ahead -> 20 frames, then its hit event with the row's HitSound
        let _ = castapi::take_hit_events();
        let t = ThrowLaunch { missile: "fulminatingpotion".into(), weapon: false, origin: [10.0, 0.0, 10.0], target: [40.0, 0.0, 10.0], delay_s: 0.5, release_rel: None, pierce: 0, caster: None, route: "test".into() };
        let units = units(&plan, &t, 0.0).unwrap();
        println!("throw installed units: {:?}", units.iter().map(|u| (&u.label, &u.program, u.delay_s, u.life_s, u.anchor)).collect::<Vec<_>>());
        let hits = castapi::take_hit_events();
        let hit = hits.iter().find(|e| e.missile == "fulminatingpotion").expect("hit event");
        assert_eq!(hit.hit_sound.as_deref(), Some("explosion_large_1"));
        assert!((hit.after_cast_s - (0.5 + 20.0 / 25.0)).abs() < 1e-4, "{}", hit.after_cast_s);
        assert!((hit.world[0] - 40.0).abs() < 0.01 && (hit.world[2] - 10.0).abs() < 0.01, "{:?}", hit.world);
    }
}
