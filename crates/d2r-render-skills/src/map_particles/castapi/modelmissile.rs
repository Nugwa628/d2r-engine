//! modelmissile (diablo lane, monfx part 4; root row 2026-11-22 07:55 "plain arrows are a model
//! missile"): monster missiles whose HD entity is a **static model** (arrow.json: no particle program), drawn on
//! path's missile route as one shared model with one instance per flight.
//!
//! # SOURCE
//! - missiles.txt row -> `data/hd/missiles/missiles.json` key (cast `hd_missile`) -> the HD UnitDefinition. A row
//!   is a model missile when its definition lists no particle program and one entity has a
//!   `ModelDefinitionComponent` (installed: arrow.json for the rows raven1 / arrow / cr_arrow1..6 and the keys rogue_1 / skbowarrow_1..3 /
//!   multipleshotarrow / strafearrow; x_bow_bolt.json and javelin.json are the same kind).
//! - arrow.json: `entity_vfx` ModelDefinition `data/hd/missiles/arrow/arrow.model` (installed as `arrow_lod0.model`;
//!   the `_lod0` fallback is the camp object rule), TransformDefinition position (0, 5, 0), identity orientation,
//!   scale 1.25, `inheritOnlyPosition` false; UnitRoot `rotationOverride` 45 degrees about Y with
//!   `doNotInheritRotation` false.
//!
//! # PORT / HOST POLICY / open
//! - Rotation (PORT of wiki Technical/Unit root rotation and missile heading, as diablight / blizzard): the
//!   override is used only with `doNotInheritRotation` set; otherwise the unit heading, local +Z along the flight
//!   direction (non-override local +Z aligns with the normalized travel).
//! - Place: launch origin (the monster's ground position) + the flight direction x speed x age, stopped at the flight
//!   end (path `FlightShared::end_s`); child world = entity transform x unit world (the entity is not
//!   `inheritOnlyPosition`). Height = ground + entity offset (the cast missile rule; HD missile height
//!   UNRESOLVED).
//! - The model is hidden at the flight end (HOST POLICY: the missile unit leaves at its end). `stuckarrow`
//!   (arrow_in_ground) is not created: no row names it as the end of these missiles here (UNRESOLVED).
//! - NOT ported (UNRESOLVED): `TrackReleasePointDefinitionComponent` transitionTime 0.5 (the monster release point is
//!   not known), `ModelFadeInDefinitionComponent` (blendInTimeSec 0.15, `isMirroredBladesOnly` true: by its flag only
//!   mirrored blades), lightMask / shadowMask (no missile shadow).
//! - HOST TEST `D2R_MONFX_MODELMISSILE_TEST=<missiles.txt row>`: every unit entering attack1 / attack2 flies that
//!   row from its ground position along its facing at the row's Vel / Range (level 1, no collision, no end), for
//!   proofs while no shooting unit of the row spawns. Default off.
//! - Off: `D2R_MONFX_MODELMISSILE=0`.
//!
//! New work: no approval fixture covers a model missile. Human approval: none.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::super::defenders::HostileFlight;
use super::super::hitend::{push_unit_hit, UnitFlight, UnitHitEvent};
use super::super::cast::{advance_contact, watch_targets, hd_missile, int, json_of, tsv_rows, Read, MISSILES_JSON, MISSILES_TXT};

/// Off switch of the model missiles.
pub const OFF_ENV_MODELMISSILE: &str = "D2R_MONFX_MODELMISSILE";
/// HOST TEST switch (missiles.txt row name).
pub const TEST_ENV_MODELMISSILE: &str = "D2R_MONFX_MODELMISSILE_TEST";
/// Most flights kept (HOST bound).
const FLIGHT_CAP: usize = 256;
/// Classic missile clock (Range frames / s).
const MISSILE_HZ: f32 = 25.0;

pub const MODELMISSILE_POLICY: &str = "monfx model missile: missiles.json UnitDefinition without a particle program -> its ModelDefinitionComponent model (SOURCE), one shared model, one instance per path flight; unit heading (rotationOverride only with doNotInheritRotation, PORT); place = launch ground + dir x speed x age + entity offset, entity scale (SOURCE transform), hidden at the flight end (HOST POLICY); TrackReleasePoint / ModelFadeIn / missile shadow NOT ported (UNRESOLVED); new work, human approval none";

pub fn modelmissile_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(OFF_ENV_MODELMISSILE).map_or(true, |v| v != "0"))
}

fn test_row() -> Option<&'static str> {
    static ROW: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    ROW.get_or_init(|| {
        std::env::var(TEST_ENV_MODELMISSILE)
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty())
    })
    .as_deref()
}

/// One model missile row (SOURCE values of its HD entity).
#[derive(Clone, Debug, PartialEq)]
pub struct ModelRow {
    pub missile: String,
    pub entity: String,
    /// The model path as read (authored, else `_lod0`).
    pub model: String,
    pub position: [f32; 3],
    pub orientation: [f32; 4],
    pub scale: [f32; 3],
    pub root_override: [f32; 4],
    pub do_not_inherit_rotation: bool,
    /// missiles.txt Vel / Range (level 1), for the HOST TEST only.
    pub vel: i32,
    pub range: i32,
}

fn f3(v: &Value) -> Option<[f32; 3]> {
    Some([v["x"].as_f64()? as f32, v["y"].as_f64()? as f32, v["z"].as_f64()? as f32])
}
fn f4(v: &Value) -> Option<[f32; 4]> {
    Some([v["x"].as_f64()? as f32, v["y"].as_f64()? as f32, v["z"].as_f64()? as f32, v["w"].as_f64()? as f32])
}

/// The model part of an HD missile UnitDefinition; `Err` when it is not a model missile.
pub fn model_entity(def: &Value) -> Result<(String, [f32; 3], [f32; 4], [f32; 3], [f32; 4], bool), String> {
    let particles = def["dependencies"]["particles"].as_array().map_or(0, Vec::len);
    if particles > 0 {
        return Err(format!("{particles} particle programs (not a model missile)"));
    }
    let entities = def["entities"].as_array().ok_or("no entities")?;
    let comps = |e: &Value| e["components"].as_array().cloned().unwrap_or_default();
    let mut root = ([0.0, 0.0, 0.0, 1.0], false);
    for e in entities {
        for c in comps(e) {
            if c["type"] == "UnitRootComponent" {
                if let Some(q) = f4(&c["rotationOverride"]) {
                    root.0 = q;
                }
                root.1 = c["doNotInheritRotation"].as_bool().unwrap_or(false);
            }
        }
    }
    let mut found = None;
    for e in entities {
        let cs = comps(e);
        let Some(m) = cs.iter().find(|c| c["type"] == "ModelDefinitionComponent") else { continue };
        let file = m["filename"].as_str().filter(|s| !s.is_empty()).ok_or("ModelDefinitionComponent without filename")?;
        if found.is_some() {
            return Err("more than one model entity (UNRESOLVED)".into());
        }
        let t = cs.iter().find(|c| c["type"] == "TransformDefinitionComponent");
        let pos = t.and_then(|t| f3(&t["position"])).unwrap_or([0.0; 3]);
        let rot = t.and_then(|t| f4(&t["orientation"])).unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let scale = t.and_then(|t| f3(&t["scale"])).unwrap_or([1.0; 3]);
        if t.is_some_and(|t| t["inheritOnlyPosition"].as_bool() == Some(true)) {
            return Err("inheritOnlyPosition model entity (UNRESOLVED)".into());
        }
        found = Some((file.to_string(), pos, rot, scale));
    }
    let (file, pos, rot, scale) = found.ok_or("no ModelDefinitionComponent")?;
    Ok((file, pos, rot, scale, root.0, root.1))
}

/// Rows of `names` that are model missiles (Ok) or why not (Err).
pub fn model_rows(read: Read, names: &[String]) -> Vec<(String, Result<ModelRow, String>)> {
    let txt = match read(MISSILES_TXT) {
        Ok(b) => tsv_rows(&b),
        Err(e) => return names.iter().map(|n| (n.clone(), Err(e.clone()))).collect(),
    };
    let map = match json_of(read, MISSILES_JSON) {
        Ok(m) => m,
        Err(e) => return names.iter().map(|n| (n.clone(), Err(e.clone()))).collect(),
    };
    names
        .iter()
        .map(|name| {
            let row = txt.iter().find(|r| r.get("Missile").is_some_and(|m| m.eq_ignore_ascii_case(name)));
            (name.clone(), row.ok_or_else(|| "no missiles.txt row".to_string()).and_then(|row| model_row(read, name, row, &map)))
        })
        .collect()
}

/// The model row of missile `name` from its missiles.txt `row` and the missiles.json `map`.
fn model_row(read: Read, name: &str, row: &BTreeMap<String, String>, map: &Value) -> Result<ModelRow, String> {
    let entity = hd_missile(map, name).ok_or("no missiles.json key")?;
    let def = json_of(read, &format!("data/hd/missiles/{entity}.json"))?;
    let (file, position, orientation, scale, root_override, dnir) = model_entity(&def)?;
    let lod0 = format!("{}_lod0.model", file.trim_end_matches(".model"));
    let model = if read(&file).is_ok() {
        file
    } else if read(&lod0).is_ok() {
        lod0
    } else {
        return Err(format!("{file}: model not readable (nor _lod0)"));
    };
    Ok(ModelRow { missile: name.to_ascii_lowercase(), entity, model, position, orientation, scale, root_override, do_not_inherit_rotation: dnir, vel: int(row, "Vel").unwrap_or(0), range: int(row, "Range").unwrap_or(0) })
}

static ROWS: Mutex<Option<BTreeMap<String, ModelRow>>> = Mutex::new(None);
/// The thrown weapon rows that are model missiles
/// (throwknife, javelin, ...; Double Throw's plan registers them), merged into the drawn rows by [`start_rows`].
static THROWN: Mutex<Option<BTreeMap<String, ModelRow>>> = Mutex::new(None);
static ROWS_GENERATION: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

pub fn rows_generation() -> u64 {
    ROWS_GENERATION.load(Ordering::Acquire)
}

fn lookup_row(missile: &str, arrow_fallback: bool) -> Option<ModelRow> {
    let lower = missile.to_ascii_lowercase();
    let find_in = |m: &BTreeMap<String, ModelRow>| {
        m.get(&lower).or_else(|| {
            if arrow_fallback && (lower == "arrow" || lower.starts_with("cr_arrow") || lower.starts_with("skbowarrow") || lower.starts_with("raven")) {
                m.get("cr_arrow1")
            } else {
                None
            }
        }).cloned()
    };
    if let Some(row) = ROWS.lock().ok().and_then(|g| g.as_ref().and_then(find_in)) {
        return Some(row);
    }
    THROWN.lock().ok().and_then(|t| t.as_ref().and_then(find_in))
}

pub fn is_registered(missile: &str) -> bool {
    lookup_row(missile, false).is_some()
}

/// Registers the model missile of an already parsed missiles.txt `row`: shots resolve on the frame thread.
pub fn register_row(read: Read, missile: &str, row: &BTreeMap<String, String>, map: &Value) -> Result<ModelRow, String> {
    let row = model_row(read, missile, row, map)?;
    add_thrown_rows(vec![row.clone()]);
    Ok(row)
}

/// Thrown weapon missiles drawn as model missiles.
pub fn add_thrown_rows(rows: Vec<ModelRow>) {
    let mut t = THROWN.lock().unwrap_or_else(|e| e.into_inner());
    let t = t.get_or_insert_with(BTreeMap::new);
    let mut g = ROWS.lock().unwrap_or_else(|e| e.into_inner());
    let mut changed = false;
    for mut row in rows {
        let key = row.missile.to_ascii_lowercase();
        row.missile = key.clone();
        if let Some(g) = g.as_mut()
            && g.get(&key) != Some(&row)
        {
            g.insert(key.clone(), row.clone());
            changed = true;
        }
        if t.get(&key) != Some(&row) {
            t.insert(key, row);
            changed = true;
        }
    }
    if changed {
        ROWS_GENERATION.fetch_add(1, Ordering::Release);
    }
}

/// One thrown weapon flight of a model missile row, born at `born` (the
/// cast clock; a later birth waits undrawn). False when the row is not a drawn model row (off, or not registered).
#[allow(clippy::too_many_arguments)]
pub(crate) fn launch_weapon(
    missile: &str,
    origin: [f32; 3],
    dir: [f32; 3],
    speed: f32,
    life_s: f32,
    born: f64,
    mut contact: Option<Box<UnitFlight>>,
    caster: Option<u32>,
) -> bool {
    if let Some(flight) = contact.as_mut()
        && !flight.has_outcome()
        && super::super::outcomes::is_active()
        && let Some(owner) = super::super::cast::player_owner(caster)
    {
        flight.bind_outcome(super::super::outcomes::FlightMeta {
            owner,
            skill_id: u16::try_from(flight.skill_id).unwrap_or(0),
            missile_id: u16::try_from(flight.row.id).unwrap_or(0),
            origin_hd: [origin[0], origin[2]],
            dir_hd: [dir[0], dir[2]],
            speed_hd_per_s: speed,
            born_s: born,
            life_s: life_s.max(0.0),
        });
    }
    launch_flight(missile, origin, dir, speed, life_s, born, contact, None)
}

/// A server unit's shot, which ends at whom it hits.
pub(crate) fn launch_monster_shot(l: &super::trap::MonsterModelLaunch, now: f64) -> bool {
    use super::trap::Prey;
    let born = now + f64::from(l.delay_s);
    let row = crate::map_particles::cast::missile_row(&l.missile);
    let mut contact = row.as_ref().filter(|_| l.prey == Prey::Monsters).and_then(|row| UnitFlight::weapon(row, l.life_s, "Attack", crate::classfx::amazon::ATTACK, 0));
    if let Some(flight) = contact.as_mut()
        && super::super::outcomes::is_active()
    {
        flight.bind_outcome(super::super::outcomes::FlightMeta {
            owner: super::super::outcomes::OwnerRef { kind: super::super::outcomes::OWNER_MONSTER, id: l.owner_id },
            skill_id: u16::try_from(flight.skill_id).unwrap_or(0),
            missile_id: u16::try_from(flight.row.id).unwrap_or(0),
            origin_hd: [l.origin[0], l.origin[2]],
            dir_hd: [l.dir[0], l.dir[2]],
            speed_hd_per_s: l.speed,
            born_s: born,
            life_s: l.life_s.max(0.0),
        });
    }
    let hostile = row.as_ref().filter(|_| l.prey == Prey::Defenders).and_then(|row| HostileFlight::new(row, l.origin, l.dir, l.speed, l.life_s));
    launch_flight(&l.missile, l.origin, l.dir, l.speed, l.life_s, born, contact, hostile)
}

#[allow(clippy::too_many_arguments)]
fn launch_flight(missile: &str, origin: [f32; 3], dir: [f32; 3], speed: f32, life_s: f32, born: f64, contact: Option<Box<UnitFlight>>, hostile: Option<Box<HostileFlight>>) -> bool {
    if !modelmissile_on() {
        return false;
    }
    let Some(row) = lookup_row(missile, true) else {
        return false;
    };
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = guard.get_or_insert_with(State::default);
    push(st, Flight { row, origin, motion: FlightMotion::Straight { dir, speed }, life_s, born, shared: None, contact, hostile });
    true
}

/// The model rows of path's missiles (and the HOST TEST row).
pub fn start_rows(read: Read) {
    if !modelmissile_on() {
        println!("906 monfx model missiles off ({OFF_ENV_MODELMISSILE}=0)");
        return;
    }
    let mut names: Vec<String> = crate::map_monster_missile::MISSILES.iter().map(|s| s.to_string()).collect();
    for extra in ["blowgun"] {
        if !names.iter().any(|n| n.eq_ignore_ascii_case(extra)) {
            names.push(extra.to_string());
        }
    }
    if let Some(t) = test_row() {
        if !names.iter().any(|n| n == t) {
            names.push(t.to_string());
        }
    }
    let mut good = BTreeMap::new();
    for (name, r) in model_rows(read, &names) {
        match r {
            Ok(row) => {
                println!("906 monfx model missile {name} -> data/hd/missiles/{}.json -> {} offset {:?} scale {:?} rotationOverride {:?} doNotInheritRotation {} (SOURCE)", row.entity, row.model, row.position, row.scale, row.root_override, row.do_not_inherit_rotation);
                good.insert(row.missile.clone(), row);
            }
            Err(e) if e.contains("not a model missile") => {}
            Err(e) => println!("906 monfx model missile {name} WITHHELD ({e})"),
        }
    }
    // Double Throw's thrown weapon model rows (registered by its plan, before this start)
    if let Some(thrown) = THROWN.lock().ok().and_then(|t| t.clone()) {
        for (name, row) in thrown {
            good.entry(name.to_ascii_lowercase()).or_insert(row);
        }
    }
    if let Ok(mut g) = ROWS.lock()
        && g.as_ref() != Some(&good)
    {
        *g = Some(good);
        ROWS_GENERATION.fetch_add(1, Ordering::Release);
    }
}

/// The distinct model paths (the scene loads them once, shared by every flight).
pub fn model_paths() -> Vec<String> {
    let mut v = Vec::new();
    if let Ok(g) = ROWS.lock()
        && let Some(m) = g.as_ref()
    {
        v.extend(m.values().map(|r| r.model.clone()));
    }
    if let Ok(t) = THROWN.lock()
        && let Some(m) = t.as_ref()
    {
        v.extend(m.values().map(|r| r.model.clone()));
    }
    v.sort();
    v.dedup();
    v
}

enum FlightMotion {
    Straight { dir: [f32; 3], speed: f32 },
    Effect(Arc<dyn super::EffectMotion>),
}

struct Flight {
    row: ModelRow,
    origin: [f32; 3],
    motion: FlightMotion,
    life_s: f32,
    born: f64,
    shared: Option<Arc<crate::map_monster_missile::FlightShared>>,
    contact: Option<Box<UnitFlight>>,
    hostile: Option<Box<HostileFlight>>,
}

struct PendingMotionLaunch {
    row: ModelRow,
    origin: [f32; 3],
    motion: Arc<dyn super::EffectMotion>,
    life_s: f32,
    delay_s: f32,
    contact: Option<Box<UnitFlight>>,
}

static PENDING_MOTION: Mutex<Vec<PendingMotionLaunch>> = Mutex::new(Vec::new());
static HAS_PENDING_MOTION: AtomicBool = AtomicBool::new(false);
static HAS_ACTIVE_FLIGHTS: AtomicBool = AtomicBool::new(false);

pub fn has_pending_or_active() -> bool {
    modelmissile_on()
        && (HAS_PENDING_MOTION.load(Ordering::Acquire) || HAS_ACTIVE_FLIGHTS.load(Ordering::Acquire))
}

#[cfg(test)]
pub(crate) fn clear_for_test() {
    let mut q = PENDING_MOTION.lock().unwrap_or_else(|e| e.into_inner());
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    q.clear();
    HAS_PENDING_MOTION.store(false, Ordering::Release);
    *g = None;
    HAS_ACTIVE_FLIGHTS.store(false, Ordering::Release);
}

pub fn queue_motion_launch(
    missile: &str,
    origin: [f32; 3],
    motion: Arc<dyn super::EffectMotion>,
    life_s: f32,
    delay_s: f32,
) -> bool {
    queue_contact_launch(missile, origin, motion, life_s, delay_s, None)
}

/// [`queue_motion_launch`] of a missile that ends at the monster it hits.
pub fn queue_contact_launch(
    missile: &str,
    origin: [f32; 3],
    motion: Arc<dyn super::EffectMotion>,
    life_s: f32,
    delay_s: f32,
    mut contact: Option<Box<UnitFlight>>,
) -> bool {
    if !modelmissile_on() {
        return false;
    }
    let Some(row) = lookup_row(missile, false) else {
        return false;
    };
    let delay_s = delay_s.max(0.0);
    if let Some(flight) = contact.as_mut()
        && !flight.has_outcome()
        && super::super::outcomes::is_active()
        && let Some(owner) = super::super::cast::player_owner(crate::classfx::double_throw::context_caster())
    {
        let (dir_hd, speed_hd_per_s) = match super::trap::straight_course(&*motion, life_s) {
            Some((dir, speed)) => ([dir[0], dir[2]], speed),
            None => {
                let d = motion.path(0.0).1;
                ([d[0], d[2]], 0.0)
            }
        };
        let born_s = super::super::outcomes::current_clock().unwrap_or_else(|| super::super::cast::clock(0.0)) + f64::from(delay_s);
        flight.bind_outcome(super::super::outcomes::FlightMeta {
            owner,
            skill_id: u16::try_from(flight.skill_id).unwrap_or(0),
            missile_id: u16::try_from(flight.row.id).unwrap_or(0),
            origin_hd: [origin[0], origin[2]],
            dir_hd,
            speed_hd_per_s,
            born_s,
            life_s: life_s.max(0.0),
        });
    }
    let mut q = PENDING_MOTION.lock().unwrap_or_else(|e| e.into_inner());
    if q.len() >= FLIGHT_CAP {
        q.remove(0);
    }
    q.push(PendingMotionLaunch { row, origin, motion, life_s, delay_s, contact });
    HAS_PENDING_MOTION.store(true, Ordering::Release);
    true
}

pub fn drain_queued() -> usize {
    let mut q = PENDING_MOTION.lock().unwrap_or_else(|e| e.into_inner());
    let n = q.len();
    q.clear();
    HAS_PENDING_MOTION.store(false, Ordering::Release);
    n
}

#[derive(Default)]
struct State {
    flights: Vec<Flight>,
    clips: BTreeMap<u64, String>,
    counts: BTreeMap<String, u64>,
    printed: Vec<String>,
    dropped: u64,
    worlds: Vec<(String, [f32; 16])>,
}
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn push(st: &mut State, f: Flight) {
    if st.flights.len() >= FLIGHT_CAP {
        st.flights.remove(0);
        st.dropped += 1;
    }
    *st.counts.entry(f.row.missile.clone()).or_default() += 1;
    if !st.printed.contains(&f.row.missile) {
        st.printed.push(f.row.missile.clone());
        let (dir, speed) = match &f.motion {
            FlightMotion::Straight { dir, speed } => (*dir, *speed),
            FlightMotion::Effect(m) => (m.path(0.0).1, m.speed_at(0.0)),
        };
        println!("906 monfx model missile {} flight at {:?} dir {:?} {:.1} world/s life {:.2} s; {MODELMISSILE_POLICY}", f.row.missile, f.origin, dir, speed, f.life_s);
    }
    st.flights.push(f);
    HAS_ACTIVE_FLIGHTS.store(true, Ordering::Release);
}

/// True when the launch is a model missile (taken here, not by the particle route).
pub fn launch(l: &crate::map_monster_missile::Launch, now: f64) -> bool {
    if !modelmissile_on() {
        return false;
    }
    let Some(row) = lookup_row(&l.missile, false) else { return false };
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = guard.get_or_insert_with(State::default);
    push(st, Flight { row, origin: l.origin, motion: FlightMotion::Straight { dir: l.dir, speed: l.speed_world_per_s }, life_s: l.life_s, born: now, shared: Some(l.shared.clone()), contact: None, hostile: None });
    true
}

fn heading_dir(dir: [f32; 3], fallback: impl FnOnce() -> [f32; 3]) -> [f32; 3] {
    let valid = |d: [f32; 3]| d[0].hypot(d[2]) > 1e-6;
    if valid(dir) {
        return dir;
    }
    let alt = fallback();
    if valid(alt) {
        return alt;
    }
    [0.0, 0.0, 1.0]
}

fn flight_world_motion(row: &ModelRow, origin: [f32; 3], motion: &FlightMotion, stop_s: f32, t: f32) -> Option<[f32; 16]> {
    if t < 0.0 || t > stop_s {
        return None;
    }
    let (pos, dir, scale_k) = match motion {
        FlightMotion::Straight { dir, speed } => (
            std::array::from_fn(|j| origin[j] + dir[j] * speed * t),
            heading_dir(*dir, || [0.0, 0.0, 1.0]),
            1.0,
        ),
        FlightMotion::Effect(m) => {
            let (shift, raw_dir) = m.path(t);
            let dir = heading_dir(raw_dir, || m.path(0.0).1);
            let pos = std::array::from_fn(|j| origin[j] + shift[j]);
            (pos, dir, m.scale_at(t))
        }
    };
    let unit = if row.do_not_inherit_rotation {
        crate::map_actor::actor_world(row.root_override, 0.0, pos).ok()?
    } else {
        crate::map_actor::actor_world([0.0, 0.0, 0.0, 1.0], dir[0].atan2(dir[2]), pos).ok()?
    };
    let s = row.scale.map(|c| c * scale_k);
    let child = d2r_animation::compose(&d2r_animation::Transform { flags: 7, translation: row.position, rotation: row.orientation, scale: [s[0], 0., 0., 0., s[1], 0., 0., 0., s[2]] }).ok()?;
    Some(d2r_animation::multiply(&child, &unit))
}

/// The world matrix of one flight at age `t` (None once it has ended).
pub fn flight_world(row: &ModelRow, origin: [f32; 3], dir: [f32; 3], speed: f32, stop_s: f32, t: f32) -> Option<[f32; 16]> {
    flight_world_motion(row, origin, &FlightMotion::Straight { dir, speed }, stop_s, t)
}

fn entered_attack(prev: Option<&String>, clip: &str) -> bool {
    (clip == "attack1" || clip == "attack2") && prev.map_or(false, |p| p != clip)
}

/// cast select HOOK, every frame: HOST TEST launches, ended flights out, this frame's instance worlds.
pub fn tick(now: f64) {
    if !modelmissile_on() {
        return;
    }
    let test = test_row();
    if !HAS_PENDING_MOTION.load(Ordering::Acquire)
        && !HAS_ACTIVE_FLIGHTS.load(Ordering::Acquire)
        && test.is_none()
    {
        return;
    }
    let mut q = PENDING_MOTION.lock().unwrap_or_else(|e| e.into_inner());
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let queued = std::mem::take(&mut *q);
    if !queued.is_empty() {
        HAS_ACTIVE_FLIGHTS.store(true, Ordering::Release);
    }
    HAS_PENDING_MOTION.store(false, Ordering::Release);
    drop(q);
    if guard.is_none() && queued.is_empty() && test.is_none() {
        return;
    }
    let st = guard.get_or_insert_with(State::default);
    for q in queued {
        let born = now + f64::from(q.delay_s.max(0.0));
        if let Some(contact) = q.contact.as_ref() {
            contact.update_outcome_born(born);
        }
        push(
            st,
            Flight {
                row: q.row,
                origin: q.origin,
                motion: FlightMotion::Effect(q.motion),
                life_s: q.life_s,
                born,
                shared: None,
                contact: q.contact,
                hostile: None,
            },
        );
    }
    if let Some(test) = test {
        let row = lookup_row(test, false);
        if let Some(row) = row {
            let units = crate::map_units::unit_clips();
            let present: std::collections::BTreeSet<u64> = units.iter().map(|u| u.id).collect();
            st.clips.retain(|u, _| present.contains(u));
            for uc in &units {
                let prev = st.clips.insert(uc.id, uc.clip.clone());
                if !entered_attack(prev.as_ref(), &uc.clip) {
                    continue;
                }
                let Some(u) = crate::map_units::unit(uc.id) else { continue };
                let speed = crate::map_monster_missile::speed_world_per_s(row.vel);
                let life_s = row.range as f32 / MISSILE_HZ;
                let dir = [u.facing.cos(), 0.0, u.facing.sin()];
                push(st, Flight { row: row.clone(), origin: u.pos, motion: FlightMotion::Straight { dir, speed }, life_s, born: now, shared: None, contact: None, hostile: None });
            }
        }
    }
    if st.flights.is_empty() && st.worlds.is_empty() {
        return;
    }
    let mut worlds = Vec::with_capacity(st.flights.len());
    st.flights.retain_mut(|f| {
        if matches!(&f.motion, FlightMotion::Effect(m) if m.gone()) {
            return false;
        }
        if now < f.born {
            if let Some(contact) = f.contact.as_mut() {
                watch_targets(contact, (f.born - now) as f32);
            }
            if let Some(hostile) = f.hostile.as_mut() {
                hostile.wait((f.born - now) as f32);
            }
            return true;
        }
        let t = (now - f.born) as f32;
        if let (Some(contact), FlightMotion::Straight { dir, speed }) = (f.contact.as_mut(), &f.motion) {
            let at = |age: f32| std::array::from_fn(|j| f.origin[j] + dir[j] * speed * age.min(f.life_s));
            for strike in advance_contact(contact, t.min(f.life_s), f.born, &at) {
                if strike.removed {
                    f.life_s = f.life_s.min(strike.age_s);
                }
                if strike.hit.client_dispatch {
                    push_unit_hit(UnitHitEvent { skill_id: contact.skill_id, skill: contact.skill.clone(), missile: contact.row.name.clone(), strike, dir: *dir, cast: None });
                }
            }
        }
        if let Some(end) = f.hostile.as_mut().and_then(|h| h.advance(t.min(f.life_s), f.born, now)) {
            f.life_s = f.life_s.min(end);
        }
        if let FlightMotion::Effect(m) = &f.motion {
            m.advance_to(t);
            if let Some(end) = f.contact.as_mut().and_then(|contact| crate::map_particles::generic::flight::fly(contact, f.origin, &**m, t.min(f.life_s), f.born)) {
                f.life_s = f.life_s.min(end);
            }
        }
        let stop = f.shared.as_ref().and_then(|s| s.end_s())
            .or_else(|| match &f.motion {
                FlightMotion::Effect(m) => m.end_s().or_else(|| m.range_end()),
                FlightMotion::Straight { .. } => None,
            })
            .unwrap_or(f.life_s)
            .min(f.life_s);
        if t >= stop || now >= f.born + f64::from(stop) {
            return false;
        }
        match flight_world_motion(&f.row, f.origin, &f.motion, stop, t) {
            Some(w) => {
                worlds.push((f.row.model.clone(), w));
                true
            }
            None => false,
        }
    });
    st.worlds = worlds;
    HAS_ACTIVE_FLIGHTS.store(!st.flights.is_empty() || !st.worlds.is_empty(), Ordering::Release);
}

/// This frame's (model path, world) instances.
pub fn worlds() -> Vec<(String, [f32; 16])> {
    STATE.lock().ok().and_then(|g| g.as_ref().map(|s| s.worlds.clone())).unwrap_or_default()
}

/// Play report receipt.
pub fn modelmissile_report() -> serde_json::Value {
    let g = STATE.lock().ok();
    let s = g.as_ref().and_then(|g| g.as_ref());
    serde_json::json!({
        "on": modelmissile_on(),
        "offSwitch": OFF_ENV_MODELMISSILE,
        "testSwitch": TEST_ENV_MODELMISSILE,
        "rows": model_paths(),
        "flights": s.map(|s| s.counts.clone()).unwrap_or_default(),
        "dropped": s.map_or(0, |s| s.dropped),
        "policy": MODELMISSILE_POLICY,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrow_def() -> Value {
        serde_json::json!({"dependencies":{"particles":[],"models":[{"path":"data/hd/missiles/arrow/arrow.model"}]},"type":"UnitDefinition","name":"arrow","entities":[
            {"type":"Entity","name":"entity_root","components":[{"type":"UnitRootComponent","doNotInheritRotation":false,"rotationOverride":{"x":0.0,"y":0.3826834,"z":0.0,"w":0.9238795}},{"type":"ModelFadeInDefinitionComponent","blendInTimeSec":0.15,"isMirroredBladesOnly":true}]},
            {"type":"Entity","name":"entity_vfx","components":[{"type":"ModelDefinitionComponent","filename":"data/hd/missiles/arrow/arrow.model"},{"type":"TransformDefinitionComponent","position":{"x":0.0,"y":5.0,"z":0.0},"orientation":{"x":0.0,"y":0.0,"z":0.0,"w":1.0},"scale":{"x":1.25,"y":1.25,"z":1.25},"inheritOnlyPosition":false}]}]})
    }

    fn row() -> ModelRow {
        let (model, position, orientation, scale, root_override, dnir) = model_entity(&arrow_def()).unwrap();
        ModelRow { missile: "raven1".into(), entity: "arrow".into(), model, position, orientation, scale, root_override, do_not_inherit_rotation: dnir, vel: 0, range: 0 }
    }

    /// A normal bow shot spawns no cast effect, so its arrow wakes an idle streamer by itself, moves on every frame
    /// and leaves the streamer idle again.
    #[test]
    fn a_lone_arrow_flies_without_any_other_effect() {
        use crate::classfx::double_throw::{model_launches_pending, push_model_launch};
        use crate::map_particles::{Catalogue, ParticleFrameStats, ParticleStreamer};
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _clock = super::super::druid_state::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let name = "loneflighttest";
        let test_row = ModelRow { missile: name.into(), model: name.into(), ..row() };
        ROWS.lock().unwrap().get_or_insert_with(BTreeMap::new).insert(name.into(), test_row);
        let mut s = ParticleStreamer::new(Arc::new(Catalogue { effects: BTreeMap::new() }), BTreeMap::new()).unwrap();
        let id = glam::Mat4::IDENTITY.to_cols_array();
        let mut frame = || {
            s.select(0.0, &id, &id, &mut ParticleFrameStats::default());
            assert!(s.casts.is_empty(), "no cast effect is alive");
            worlds().iter().find(|(model, _)| model == name).map(|(_, w)| w[12])
        };
        // The cast clock is shared, so the flight is aged instead.
        let age = |by: f64| {
            for f in STATE.lock().unwrap().as_mut().unwrap().flights.iter_mut().filter(|f| f.row.missile == name) {
                f.born -= by;
            }
        };
        assert_eq!(frame(), None);
        for _ in 0..3 {
            assert!(push_model_launch(name, [0.0; 3], [1.0, 0.0, 0.0], 10.0, 60.0, 0.0));
            let start = frame().expect("drawn on the frame of its launch");
            assert!(!model_launches_pending(), "the queue is drained");
            age(5.0);
            let later = frame().expect("still flying");
            assert!(later - start > 45.0, "10 world/s for 5 s: {start} -> {later}");
            age(100.0);
            assert_eq!(frame(), None, "ended, not frozen in the air");
            assert!(!has_pending_or_active(), "the streamer may idle again");
        }
    }

    #[test]
    fn arrow_entity_is_a_model_missile() {
        let r = row();
        assert_eq!(r.model, "data/hd/missiles/arrow/arrow.model");
        assert_eq!((r.position, r.scale), ([0.0, 5.0, 0.0], [1.25; 3]));
        assert!(!r.do_not_inherit_rotation);
        let mut p = arrow_def();
        p["dependencies"]["particles"] = serde_json::json!([{"path":"x.particles"}]);
        assert!(model_entity(&p).is_err());
    }

    /// Unit heading: local +Z along the flight, offset (0, 5, 0) above the path point, scale 1.25; the 45 degree
    /// override is not applied (doNotInheritRotation false); no world after the stop.
    #[test]
    fn flight_world_heading_offset_and_end() {
        let r = row();
        let dir = [0.6, 0.0, 0.8];
        let w = flight_world(&r, [10.0, 0.0, 20.0], dir, 5.0, 1.0, 0.5).unwrap();
        // translation: origin + dir * 2.5 + (0, 5, 0)
        let t = [w[12], w[13], w[14]];
        for (a, b) in t.iter().zip([11.5, 5.0, 22.0]) {
            assert!((a - b).abs() < 1e-4, "{t:?}");
        }
        // local +Z row (row-vector convention) = 1.25 * dir
        for (a, b) in [w[8], w[9], w[10]].iter().zip(dir.map(|c| c * 1.25)) {
            assert!((a - b).abs() < 1e-4, "{:?}", &w[8..11]);
        }
        assert!(flight_world(&r, [0.0; 3], dir, 5.0, 1.0, 1.01).is_none());
        let mut o = r.clone();
        o.do_not_inherit_rotation = true;
        let w2 = flight_world(&o, [0.0; 3], dir, 5.0, 1.0, 0.0).unwrap();
        assert!((w2[0] - 1.25 * std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4, "override branch: {:?}", &w2[0..3]);
    }

    #[test]
    fn case_insensitive_thrown_rows_generation_and_model_paths() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut r = row();
        r.missile = "TestMixedArrow".into();
        r.model = "data/hd/missiles/test_mixed/test_mixed_lod0.model".into();
        let gen0 = rows_generation();
        assert!(!is_registered("testmixedarrow"));
        add_thrown_rows(vec![r.clone()]);
        let gen1 = rows_generation();
        assert!(gen1 > gen0, "generation must advance on new entry");
        assert!(is_registered("testmixedarrow"));
        assert!(is_registered("TestMixedArrow"));
        assert!(is_registered("TESTMIXEDARROW"));
        assert!(model_paths().contains(&r.model));
        add_thrown_rows(vec![r.clone()]);
        assert_eq!(rows_generation(), gen1, "identical re-registration does not bump generation");
        let mut updated = r.clone();
        updated.scale = [2.0; 3];
        add_thrown_rows(vec![updated]);
        assert!(rows_generation() > gen1, "updated entry advances generation");
    }

    #[test]
    fn register_row_resolves_lod0_and_rejects_unreadable_model() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let missiles_txt = "Missile\tVel\tRange\nRegArrow\t16\t25\nMissingModel\t16\t25\n";
        let files = BTreeMap::from([
            (MISSILES_TXT.to_string(), missiles_txt.as_bytes().to_vec()),
            (MISSILES_JSON.to_string(), serde_json::json!({"regarrow": "ent_reg", "missingmodel": "ent_missing"}).to_string().into_bytes()),
            ("data/hd/missiles/ent_reg.json".to_string(), arrow_def().to_string().into_bytes()),
            ("data/hd/missiles/ent_missing.json".to_string(), arrow_def().to_string().into_bytes()),
            ("data/hd/missiles/arrow/arrow_lod0.model".to_string(), b"model".to_vec()),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel}: missing"));
        let (rows, map) = (tsv_rows(missiles_txt.as_bytes()), json_of(&read, MISSILES_JSON).unwrap());
        let registered = register_row(&read, "RegArrow", &rows[0], &map).unwrap();
        assert_eq!(registered.missile, "regarrow");
        assert_eq!(registered.model, "data/hd/missiles/arrow/arrow_lod0.model");
        assert!(is_registered("regarrow"));
        assert!(is_registered("REGARROW"));
        assert!(model_paths().contains(&registered.model));
        let files_no_model: BTreeMap<String, Vec<u8>> = files.into_iter().filter(|(k, _)| !k.ends_with(".model")).collect();
        let read_missing = |rel: &str| files_no_model.get(rel).cloned().ok_or_else(|| format!("{rel}: missing"));
        assert!(register_row(&read_missing, "MissingModel", &rows[1], &map).is_err());
        assert!(!is_registered("missingmodel"));
    }

    #[test]
    fn queue_motion_launch_respects_delay_acceleration_scale_zero_dir_and_expiry() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_for_test();
        let mut r = row();
        r.missile = "MotionTestBolt".into();
        r.model = "data/hd/missiles/motion_test/bolt.model".into();
        add_thrown_rows(vec![r.clone()]);
        struct AccelScaledMotion;
        impl super::super::EffectMotion for AccelScaledMotion {
            fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
                let d = 4.0 * t + 2.0 * t * t;
                let dir = if t >= 0.75 { [0.0, 0.0, 0.0] } else { [0.6, 0.0, 0.8] };
                ([0.6 * d, 0.0, 0.8 * d], dir)
            }
            fn speed_at(&self, t: f32) -> f32 {
                4.0 + 4.0 * t
            }
            fn scale_at(&self, t: f32) -> f32 {
                1.0 + t
            }
        }
        assert!(!queue_motion_launch("unregistered_test_missile", [0.0; 3], Arc::new(AccelScaledMotion), 1.0, 0.5));
        assert!(queue_motion_launch("motiontestbolt", [10.0, 0.0, 20.0], Arc::new(AccelScaledMotion), 1.0, 0.5));
        tick(100.0);
        assert!(worlds().iter().all(|(p, _)| p != &r.model), "must not draw while now < born");
        tick(100.49);
        assert!(worlds().iter().all(|(p, _)| p != &r.model), "must not drop or draw before born");
        tick(101.0);
        let found: Vec<[f32; 16]> = worlds().into_iter().filter(|(p, _)| p == &r.model).map(|(_, w)| w).collect();
        assert_eq!(found.len(), 1, "drawn at t=0.5 after born=100.5");
        let w = found[0];
        let d = 4.0 * 0.5 + 2.0 * 0.25;
        let expected_pos = [10.0 + 0.6 * d, 5.0, 20.0 + 0.8 * d];
        for (a, b) in [w[12], w[13], w[14]].iter().zip(expected_pos) {
            assert!((a - b).abs() < 1e-4, "pos {:?} != {:?}", &w[12..15], expected_pos);
        }
        let expected_z = [0.6, 0.0, 0.8].map(|c| c * 1.25 * 1.5);
        for (a, b) in [w[8], w[9], w[10]].iter().zip(expected_z) {
            assert!((a - b).abs() < 1e-4, "scaled +Z {:?} != {:?}", &w[8..11], expected_z);
        }
        tick(101.3);
        let zero_dir_w = worlds().into_iter().find(|(p, _)| p == &r.model).map(|(_, w)| w).expect("still alive at t=0.8");
        let expected_z_fallback = [0.6, 0.0, 0.8].map(|c| c * 1.25 * 1.8);
        for (a, b) in [zero_dir_w[8], zero_dir_w[9], zero_dir_w[10]].iter().zip(expected_z_fallback) {
            assert!((a - b).abs() < 1e-4, "zero-dir fallback {:?} != {:?}", &zero_dir_w[8..11], expected_z_fallback);
        }
        tick(101.5);
        assert!(worlds().iter().all(|(p, _)| p != &r.model), "pruned at now == born + life_s");
        tick(101.6);
        assert!(worlds().iter().all(|(p, _)| p != &r.model), "stays pruned after expiry");
    }

    #[test]
    fn drain_queued_clears_pending_motion_launches() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = drain_queued();
        let mut r = row();
        r.missile = "DrainTestBolt".into();
        r.model = "data/hd/missiles/drain_test/bolt.model".into();
        add_thrown_rows(vec![r.clone()]);
        let motion = Arc::new(super::super::Fixed { dir: [0.0, 0.0, 1.0] });
        assert!(queue_motion_launch("draintestbolt", [0.0; 3], motion.clone(), 1.0, 0.0));
        assert!(queue_motion_launch("DRAINTESTBOLT", [1.0, 0.0, 0.0], motion, 1.0, 0.25));
        assert_eq!(drain_queued(), 2);
        assert_eq!(drain_queued(), 0);
        tick(200.0);
        assert!(worlds().iter().all(|(p, _)| p != &r.model));
    }

    #[test]
    fn effect_motion_early_stop_prunes_on_exact_frame_with_zero_lag() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_for_test();
        let mut r = row();
        r.missile = "EarlyStopBolt".into();
        r.model = "data/hd/missiles/early_stop/bolt.model".into();
        add_thrown_rows(vec![r.clone()]);
        struct EarlyStopMotion {
            stop: Mutex<Option<f32>>,
            advances: AtomicU64,
        }
        impl super::super::EffectMotion for EarlyStopMotion {
            fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
                ([0.0, 0.0, 4.0 * t], [0.0, 0.0, 1.0])
            }
            fn speed_at(&self, _t: f32) -> f32 {
                4.0
            }
            fn advance_to(&self, age: f32) {
                self.advances.fetch_add(1, Ordering::Relaxed);
                if age >= 0.35 {
                    *self.stop.lock().unwrap() = Some(0.35);
                }
            }
            fn end_s(&self) -> Option<f32> {
                *self.stop.lock().unwrap()
            }
        }
        let motion = Arc::new(EarlyStopMotion { stop: Mutex::new(None), advances: AtomicU64::new(0) });
        assert!(queue_motion_launch("earlystopbolt", [0.0; 3], motion.clone(), 1.0, 0.25));
        tick(100.0);
        assert_eq!(motion.advances.load(Ordering::Relaxed), 0, "must not advance while now < born");
        assert!(worlds().iter().all(|(p, _)| p != &r.model));
        tick(100.45);
        assert_eq!(motion.advances.load(Ordering::Relaxed), 1, "advances once per active frame");
        assert_eq!(worlds().iter().filter(|(p, _)| p == &r.model).count(), 1);
        tick(100.65);
        assert_eq!(motion.advances.load(Ordering::Relaxed), 2);
        assert!(worlds().iter().all(|(p, _)| p != &r.model), "pruned on exact frame advance_to sets end_s");
        tick(100.70);
        assert_eq!(motion.advances.load(Ordering::Relaxed), 2, "removed flight is not advanced again");
    }

    #[test]
    fn has_pending_or_active_tracks_queued_and_active_flights() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_for_test();
        assert!(!has_pending_or_active());
        let mut r = row();
        r.missile = "PendingFlagBolt".into();
        r.model = "data/hd/missiles/pending_flag/bolt.model".into();
        add_thrown_rows(vec![r.clone()]);
        let motion = Arc::new(super::super::Fixed { dir: [0.0, 0.0, 1.0] });
        assert!(queue_motion_launch("pendingflagbolt", [0.0; 3], motion.clone(), 0.5, 0.25));
        assert!(has_pending_or_active());
        assert_eq!(drain_queued(), 1);
        assert!(!has_pending_or_active());
        assert!(queue_motion_launch("pendingflagbolt", [0.0; 3], motion, 0.5, 0.25));
        assert!(has_pending_or_active());
        tick(10.0);
        assert!(has_pending_or_active(), "stays active while waiting for delayed birth");
        tick(10.4);
        assert!(has_pending_or_active(), "stays active while flying");
        assert_eq!(worlds().iter().filter(|(p, _)| p == &r.model).count(), 1);
        tick(10.8);
        assert!(!has_pending_or_active(), "clears once last flight expires");
        assert!(worlds().is_empty());
    }

    #[test]
    fn modelmissile_bound_to_outcomes_truncates_on_stop_and_continues_on_pierce() {
        use crate::map_particles::hitend::take_unit_hits;
        use crate::map_particles::outcomes::{
            self, ClientOutcomeEvent, FLAG_LANDED, FLAG_PIERCED, FLAG_STOPPED, OWNER_MONSTER, OWNER_PLAYER, OwnerRef,
        };

        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                outcomes::set_active(false);
                clear_for_test();
            }
        }
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _outcomes = outcomes::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _reset = Reset;
        clear_for_test();
        outcomes::set_active(true);
        outcomes::set_local_player(Some(88));
        let owner = OwnerRef { kind: OWNER_PLAYER, id: 88 };
        let target = OwnerRef { kind: OWNER_MONSTER, id: 601 };

        let mut r = row();
        r.missile = "outcome_model_arrow".into();
        r.model = "data/hd/missiles/outcome_test/arrow.model".into();
        add_thrown_rows(vec![r.clone()]);
        let mrow = d2r_game::missile_collision::MissileRow {
            name: "outcome_model_arrow".into(),
            id: 6,
            vel: 20,
            max_vel: 20,
            range: 50,
            collide_type: 3,
            collide_kill: true,
            pierce: true,
            hit_sound: "arrow_hit".into(),
            ..Default::default()
        };

        // Arrow 1: pierces first monster at x=20 (0.25 s), then silently misses at x=30 (0.5 s).
        let _ = take_unit_hits();
        let contact1 = UnitFlight::weapon(&mrow, 2.0, "Attack", 0, 0);
        assert!(launch_weapon("outcome_model_arrow", [10.0, 0.0, 10.0], [1.0, 0.0, 0.0], 40.0, 2.0, 200.0, contact1, None));
        outcomes::push_events_at(
            200.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 9201,
                    owner,
                    skill_id: 0,
                    missile_id: 6,
                    origin_hd: [10.0, 10.0],
                    dir_hd: [1.0, 0.0],
                    pierce_budget: 1,
                },
                ClientOutcomeEvent::Contact {
                    guid: 9201,
                    target,
                    cell_hd: [20.0, 10.0],
                    flags: FLAG_PIERCED | FLAG_LANDED,
                },
            ],
        );
        tick(200.3);
        assert_eq!(worlds().iter().filter(|(p, _)| p == &r.model).count(), 1, "pierced arrow must keep flying");
        let pierce_hits: Vec<_> = take_unit_hits().into_iter().filter(|e| e.missile == "outcome_model_arrow").collect();
        assert_eq!(pierce_hits.len(), 1);
        assert!(!pierce_hits[0].strike.removed && pierce_hits[0].strike.hit.client_dispatch);

        outcomes::push_events_at(
            200.45,
            &[ClientOutcomeEvent::Contact {
                guid: 9201,
                target: OwnerRef { kind: OWNER_MONSTER, id: 602 },
                cell_hd: [30.0, 10.0],
                flags: FLAG_STOPPED,
            }],
        );
        tick(200.55);
        assert!(worlds().iter().all(|(p, _)| p != &r.model), "silent STOPPED must truncate life_s");
        let miss_hits: Vec<_> = take_unit_hits().into_iter().filter(|e| e.missile == "outcome_model_arrow").collect();
        assert!(miss_hits.is_empty(), "silent STOPPED must not emit UnitHitEvent: {miss_hits:?}");

        // Arrow 2: STOPPED | LANDED truncates life_s and emits UnitHitEvent.
        let contact2 = UnitFlight::weapon(&mrow, 2.0, "Attack", 0, 0);
        assert!(launch_weapon("outcome_model_arrow", [10.0, 0.0, 10.0], [1.0, 0.0, 0.0], 40.0, 2.0, 201.0, contact2, None));
        outcomes::push_events_at(
            201.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 9202,
                    owner,
                    skill_id: 0,
                    missile_id: 6,
                    origin_hd: [10.0, 10.0],
                    dir_hd: [1.0, 0.0],
                    pierce_budget: 0,
                },
                ClientOutcomeEvent::Contact {
                    guid: 9202,
                    target,
                    cell_hd: [20.0, 10.0],
                    flags: FLAG_STOPPED | FLAG_LANDED,
                },
            ],
        );
        tick(201.3);
        assert!(worlds().iter().all(|(p, _)| p != &r.model), "landed stop must prune arrow");
        let stop_hits: Vec<_> = take_unit_hits().into_iter().filter(|e| e.missile == "outcome_model_arrow").collect();
        assert_eq!(stop_hits.len(), 1);
        assert!(stop_hits[0].strike.removed && stop_hits[0].strike.hit.client_dispatch);
    }

    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    /// Installed tables: raven1 / arrow / cr_arrow1 are arrow.json model missiles (arrow_lod0.model); raven2 /
    /// spike1 / shafire1 are particle missiles (not taken).
    #[test]
    #[ignore = "reads the installed tables (D2R_GAME_FILES, D2R_ROOT)"]
    fn installed_model_rows() {
        let _ = d2r_assets::gamefiles::init_from_env();
        let names: Vec<String> = ["raven1", "arrow", "cr_arrow1", "raven2", "spike1", "shafire1"].iter().map(|s| s.to_string()).collect();
        let rows = model_rows(&read, &names);
        for (n, r) in &rows {
            println!("{n}: {r:?}");
        }
        for n in ["raven1", "arrow", "cr_arrow1"] {
            let r = rows.iter().find(|(k, _)| k == n).unwrap().1.as_ref().unwrap_or_else(|e| panic!("{n}: {e}"));
            assert_eq!(r.entity, "arrow");
            assert_eq!(r.model, "data/hd/missiles/arrow/arrow_lod0.model");
            assert_eq!((r.position, r.scale, r.do_not_inherit_rotation), ([0.0, 5.0, 0.0], [1.25; 3], false));
            assert!(r.vel > 0 && r.range > 0, "{n}: Vel {} Range {}", r.vel, r.range);
        }
        for n in ["raven2", "spike1", "shafire1"] {
            let e = rows.iter().find(|(k, _)| k == n).unwrap().1.as_ref().unwrap_err();
            assert!(e.contains("not a model missile"), "{n}: {e}");
        }
    }
}
