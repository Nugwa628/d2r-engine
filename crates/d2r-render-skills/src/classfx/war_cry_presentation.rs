//! War Cry's installed travel program for the standalone ring and connected local cast marker.

use super::basic_shout::{MISSILE, SKILL, WAR_CRY};
use super::{cast, int, json_of, sweep_on, tsv_rows, BTreeMap, Mutex, Read};
use crate::map_particles::cast::{Creation, MissilePlan, MISSILES_JSON, MISSILES_TXT};
use crate::map_particles::castapi::{push_life, LifeEvent, LifeOwner, EffectMotion, Straight, EffectUnit};
use crate::map_particles::diablo::{heading_quat, ring_dir, CLASSIC_HZ, RING_X};
use d2r_game::missile_collision::q16_to_world;
use d2r_game::skills::Tsv;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub(super) const PACK_KEY: u32 = 0x1262_0000 + WAR_CRY;
const SOUNDS_TXT: &str = "data/global/excel/sounds.txt";
const START_SOUND: &str = "barbarian_warcry_1";
const CIRCLE_SOUND: &str = "barbarian_warcry_circle";

type Row = BTreeMap<String, String>;

#[derive(Default)]
struct Presentation {
    visual: Option<Arc<Visual>>,
    vocal: bool,
    travel_sound: bool,
    local_markers: BTreeMap<String, f32>,
}

struct Visual {
    plan: MissilePlan,
    root: [f32; 4],
    local_distances: Option<Arc<[f32]>>,
    /// The VFX entity's `hardKillOnDestroy` (War Cry true).
    hide_at_end: bool,
    /// Skills.txt `cltcalc1` (the do func 25 "Missile Velocity Adder") at levels 1..=LEVELS; empty when
    /// the skill has none (War Cry) or it does not evaluate.
    adders: Arc<[i32]>,
}

/// The levels with a precomputed velocity adder.
const LEVELS: i32 = 99;

/// The confirmed effective level (hard points + reported bonus) of the local hero's last sent cast per
/// skill, noted by the connected client at the send (`note_local_level`). Absent: level 1.
static LOCAL_LEVELS: Mutex<BTreeMap<u32, u8>> = Mutex::new(BTreeMap::new());

/// `D2R_WARCRY_LEVEL_SPEED=0` keeps every ring at the level-1 speed.
fn level_speed_on() -> bool {
    std::env::var("D2R_WARCRY_LEVEL_SPEED").map_or(true, |v| v.trim() != "0")
}

// Some synchronous effect builders only receive the skill id. Hide the ordinary
// rank cache while they construct an item effect, including when its rank is unknown.
thread_local! {
    static ITEM_RANK: std::cell::Cell<Option<(u32, Option<u8>)>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn with_item_rank<T>(skill: u32, rank: Option<u8>, build: impl FnOnce() -> T) -> T {
    struct Restore(Option<(u32, Option<u8>)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ITEM_RANK.set(self.0);
        }
    }
    let _restore = Restore(ITEM_RANK.replace(Some((skill, rank))));
    build()
}

/// During item attachment only the item's own skill has a reported rank.
pub(crate) fn local_level(skill: u32) -> Option<u8> {
    if let Some((id, rank)) = ITEM_RANK.get() {
        return rank.filter(|_| id == skill);
    }
    LOCAL_LEVELS.lock().ok().and_then(|levels| levels.get(&skill).copied())
}

/// Notes the confirmed level of a local cast of `skill` (None: unknown, the level-1 speed).
pub fn note_local_level(skill: u32, level: Option<u8>) {
    if let Ok(mut levels) = LOCAL_LEVELS.lock() {
        match level {
            Some(level) => levels.insert(skill, level),
            None => levels.remove(&skill),
        };
    }
}

/// The ring's per-tick distances at the noted level: do func 25 creates the ring with velocity
/// `Vel + cltcalc1(lvl)` (VelLev is 0 for the admitted rings). Falls back to the level-1 table.
fn level_distances(skill: u32, visual: &Visual, fallback: &Arc<[f32]>) -> (Arc<[f32]>, i32) {
    let level = local_level(skill).unwrap_or(1);
    let adder = usize::from(level).checked_sub(1).and_then(|k| visual.adders.get(k)).copied().unwrap_or(0);
    if !level_speed_on() || adder == 0 {
        return (fallback.clone(), i32::from(level));
    }
    (cast::tick_distances_at(&visual.plan, visual.plan.vel + adder).into(), i32::from(level))
}

/// The other Barbarian warcries with the same client ring (skills.txt `cltdofunc` 25 and `cltmissilea`,
/// missiles.txt `pCltDoFunc` 1): id, skills.txt name, client missile.
pub(crate) const RING_SKILLS: [(u32, &str, &str); 5] = [
    (130, "Howl", "howl"),
    (138, "Shout", "shout"),
    (146, "Battle Cry", "battlecry"),
    (149, "Battle Orders", "battleorders"),
    (155, "Battle Command", "battlecommand"),
];

/// Leap Attack lands with its own client ring (skills.txt `cltmissilea` `leapattack`, missiles.txt
/// pCltDoFunc 1; HD unit `b_a_yell_shock_wave_01`, unfiltered entity). A retail capture
/// shows the landing ring.
/// Leap has no client missile (its `srvmissilea` `leapknockback` has CelFile `null`): see [`LEAP`].
pub(crate) const LANDING_RINGS: [(u32, &str, &str); 1] = [(143, "Leap Attack", "leapattack")];

/// Leap (132) lands with the installed overlay `dust` (overlay.txt: classic Filename `BAJumpLandPuff01`,
/// the Barbarian jump-land puff; HD `data/hd/overlays/common/dust.json` -> `vfx_dust.particles`), for the classic
/// overlay clock. SOURCE: the landing branch of the client Leap do function (redivivus `SkillsBar.cpp`
/// `CLIENT_PlaySkillSound`, legacy code reconstruction, and the same branch in the D2R client) adds overlay `dust`, plays the unit's footstep and, for a player, sound 2517
/// (installed sounds.txt `barbarian_leap_land`). `D2R_LEAP_DUST=0` turns the dust off,
/// `D2R_LEAP_LAND_SOUND=0` the landing sound. The footstep is not played (the client has no hero footstep yet).
pub(crate) const LEAP: u32 = 132;
/// The landing sound of a player's leap (sounds.txt `*Index` 2517).
const LEAP_LAND_SOUND: &str = "barbarian_leap_land";

pub(crate) fn leap_land_sound_on() -> bool {
    std::env::var("D2R_LEAP_LAND_SOUND").map_or(true, |v| v.trim() != "0")
}
const LEAP_DUST: &str = "dust";

pub(crate) fn leap_dust_on() -> bool {
    std::env::var("D2R_LEAP_DUST").map_or(true, |v| v != "0")
}

/// The installed dust overlay and its classic clock (seconds).
static DUST: Mutex<Option<(super::cast::CasterPlan, f32)>> = Mutex::new(None);

/// Load the Leap landing dust overlay from overlay.txt and its HD definition.
pub(super) fn load_leap_dust(read: Read, overlays: &[Row], install: bool) -> Result<MissilePlan, String> {
    if !crate::skill_identity::retail(LEAP) {
        return Err("Leap skill id is not retail".into());
    }
    let layer = super::named_overlay(read, LEAP_DUST, overlays)?;
    let seconds = crate::map_particles::castapi::overlay_clock::overlay_clock(read, LEAP_DUST)?.owner_seconds();
    let mut plan = crate::map_particles::castapi::diabclip::clip_plan(0x1262_c000 + LEAP, "Leap", &layer.program, seconds);
    plan.missile = LEAP_DUST.into();
    plan.entity = layer.definition.clone();
    plan.offset = layer.offset;
    if install {
        *DUST.lock().map_err(|_| "leap dust lock poisoned")? = Some((layer, seconds));
    }
    Ok(plan)
}

/// A unit standing at its anchor.
struct Still;

impl EffectMotion for Still {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        ([0.; 3], [0., 0., 1.])
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.
    }
}

fn ring_row(skill: u32) -> Option<(&'static str, &'static str, bool)> {
    if !crate::skill_identity::retail(skill) {
        return None;
    }
    RING_SKILLS.iter().map(|&row| (row, false)).chain(LANDING_RINGS.iter().map(|&row| (row, true)))
        .find(|&((id, _, _), _)| id == skill).map(|((_, name, missile), landing)| (name, missile, landing))
}

/// A local Leap / Leap Attack releases its landing ring when the land step begins.
pub fn landing_ring_skill(skill: u32) -> bool {
    crate::skill_identity::retail(skill)
        && ((rings_on() && LANDING_RINGS.iter().any(|&(id, _, _)| id == skill))
            || (skill == LEAP && (leap_dust_on() || leap_land_sound_on())))
}

/// Per warcry, the installed ring visual and its admitted missile TravelSound.
static RINGS: Mutex<BTreeMap<u32, (Arc<Visual>, Option<&'static str>)>> = Mutex::new(BTreeMap::new());

/// `D2R_WARCRY_RINGS=0` keeps the ring to War Cry alone.
pub(crate) fn rings_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_WARCRY_RINGS").map_or(true, |v| v != "0"))
}

/// A local cast of `skill` arms the class cast marker and releases the client ring.
pub fn local_ring_skill(skill: u32) -> bool {
    crate::skill_identity::retail(skill)
        && (skill == WAR_CRY || (rings_on() && RING_SKILLS.iter().any(|&(id, _, _)| id == skill)))
}

/// Load one warcry ring from its installed rows; the plan joins the class particle catalogue.
pub(super) fn load_ring(read: Read, skill: &Row, id: u32, install: bool) -> Result<MissilePlan, String> {
    let (name, missile, landing) = ring_row(id).ok_or("not a warcry ring")?;
    let bytes = read(MISSILES_TXT)?;
    let rows = tsv_rows(&bytes);
    let row = rows.iter().find(|row| text(row, "Missile") == missile).ok_or_else(|| format!("{name} missile row missing"))?;
    let client = if landing {
        id == 132 || text(skill, "cltmissilea") == missile
    } else {
        // cltcalc1 is the "Missile Velocity Adder" (Howl: ln12-par1): admitted when it is 0 at the viewer level 1
        // (the ring then travels at the installed Vel); the rank growth is an open difference.
        int(skill, "cltdofunc") == Some(25) && text(skill, "cltmissilea") == missile
            && (matches!(text(skill, "cltcalc1"), "" | "0")
                || crate::map_particles::castapi::state::barb_state::eval(text(skill, "cltcalc1"), skill, 1) == Ok(0))
    };
    if !client || int(row, "pCltDoFunc") != Some(1) {
        return Err(format!("{name} client release differs from the installed ring"));
    }
    let identity = super::ring_presentation::Identity { id: 0x1262_c000 + id, skill: name, missile, event: "warcry ring" };
    let layer = super::ring_presentation::default_filtered_layer(read, row, identity)?;
    let plan = layer.plan;
    let rank_independent = matches!(text(row, "VelLev"), "" | "0");
    let local_distances = (rank_independent && plan.vel > 0 && int(row, "MaxVel") == Some(plan.vel) && plan.range_frames > 0.)
        .then(|| cast::tick_distances(&plan).into());
    if install {
        let travel = text(row, "TravelSound");
        let bank = Tsv::parse(&read(SOUNDS_TXT)?);
        let sound = (!travel.is_empty() && bank.rows.iter().any(|r| bank.get(r, "Sound") == travel))
            .then(|| &*Box::leak(travel.to_owned().into_boxed_str()));
        let calc = text(skill, "cltcalc1");
        let adders: Arc<[i32]> = if matches!(calc, "" | "0") {
            Arc::from([])
        } else {
            (1..=LEVELS).map(|lvl| crate::map_particles::castapi::state::barb_state::eval(calc, skill, lvl)).collect::<Result<Vec<_>, _>>().unwrap_or_default().into()
        };
        let visual = Arc::new(Visual { plan: plan.clone(), root: layer.root, local_distances, hide_at_end: layer.hard_kill, adders });
        RINGS.lock().map_err(|_| "warcry ring lock poisoned")?.insert(id, (visual, sound));
    }
    Ok(plan)
}

static SOURCE: Mutex<Presentation> = Mutex::new(Presentation { visual: None, vocal: false, travel_sound: false, local_markers: BTreeMap::new() });
pub(crate) struct Released {
    pub(crate) skill: u32,
    pub(crate) missile: &'static str,
    pub(crate) born: u64,
    pub(crate) trace_cast: u64,
    pub(crate) units: Vec<EffectUnit>,
    local: Option<LifeOwner>,
    cue: Option<LifeEvent>,
}

impl Released {
    /// Called after the renderer binds every unit of this release.
    pub(crate) fn publish_travel(self) {
        if let Some((owner, cue)) = self.local.zip(self.cue) {
            owner.push(cue);
        }
    }
}

static RELEASED: Mutex<Vec<Released>> = Mutex::new(Vec::new());
static PENDING: AtomicBool = AtomicBool::new(false);

fn text<'a>(row: &'a Row, name: &str) -> &'a str {
    row.get(name).map_or("", |value| value.trim())
}

fn visual(read: Read, skill: &Row, row: &Row) -> Result<Visual, String> {
    if int(skill, "cltdofunc") != Some(25) || text(skill, "cltmissilea") != MISSILE
        || !matches!(text(skill, "cltcalc1"), "" | "0") || int(row, "pCltDoFunc") != Some(1)
    {
        return Err("War Cry client release differs from the installed ring".into());
    }
    let map = json_of(read, MISSILES_JSON)?;
    let plan = cast::missile_unit_plan(read, &map, row, PACK_KEY, "War Cry travel", Creation::Ring, 0)?;
    let definition = json_of(read, &format!("data/hd/missiles/{}.json", plan.entity))?;
    let components = || definition["entities"].as_array().into_iter().flatten()
        .flat_map(|entity| entity["components"].as_array().into_iter().flatten());
    let unit = components().find(|entry| entry["type"] == "UnitRootComponent").ok_or("War Cry has no unit root")?;
    let q = &unit["rotationOverride"];
    let root = ["x", "y", "z", "w"].map(|axis| q[axis].as_f64().map_or(f32::NAN, |v| v as f32));
    if unit["doNotInheritRotation"] != false || root[0] != 0.0 || root[2] != 0.0
        || !((root[1] * root[1] + root[3] * root[3] - 1.0).abs() < 1e-5)
    {
        return Err("War Cry does not have a finite inherited yaw root".into());
    }
    let hard_stop = components().any(|entry| entry["type"] == "VfxDefinitionComponent"
        && entry["filename"] == plan.program && entry["hardKillOnDestroy"] == true);
    if !hard_stop || plan.track_transition.is_some() {
        return Err("War Cry missile requires a different visual lifetime or mount".into());
    }
    let rank_independent = matches!(text(row, "VelLev"), "" | "0");
    let local_distances = (int(row, "*ID") == Some(235) && rank_independent
        && plan.vel > 0 && int(row, "MaxVel") == Some(plan.vel) && plan.range_frames > 0.)
        .then(|| cast::tick_distances(&plan).into());
    Ok(Visual { plan, root, local_distances, hide_at_end: true, adders: Arc::from([]) })
}

fn sounds(read: Read, skill: &Row, missile: &Row) -> Result<(bool, bool), String> {
    let bank = Tsv::parse(&read(SOUNDS_TXT)?);
    let row = |name| bank.rows.iter().find(|row| bank.get(row, "Sound") == name);
    let authored = |name, hd, group, compound| {
        let Some(base) = row(name) else { return false };
        let Some(resolved) = row(hd) else { return false };
        bank.get(base, "Redirect") == hd
            && bank.get(resolved, "Group Size") == group
            && bank.get(resolved, "Compound") == compound
            && bank.get(resolved, "Loop") == "0"
            && bank.get(resolved, "Tracking") == "1"
            && bank.get(resolved, "Delay") == "0"
    };
    let vocal = text(skill, "charclass") == "bar" && text(skill, "stsound").is_empty()
        && text(skill, "stsoundclass") == START_SOUND
        && ["stsounddelay", "stsuccessonly"].into_iter().all(|field| matches!(text(skill, field), "" | "0"))
        && authored(START_SOUND, "barbarian_warcry_hd3", "3", "0");
    let travel = text(missile, "TravelSound") == CIRCLE_SOUND
        && ["HitSound", "ProgSound", "OnDiedSound"].into_iter().all(|field| text(missile, field).is_empty())
        && authored(CIRCLE_SOUND, "barbarian_warcry_circle_hd", "0", "4");
    Ok((vocal, travel))
}

pub(super) fn load(read: Read, skill: &Row, install: bool) -> Result<MissilePlan, String> {
    if !crate::skill_identity::retail(WAR_CRY) {
        return Err("War Cry skill id is not retail".into());
    }
    let bytes = read(MISSILES_TXT)?;
    let rows = tsv_rows(&bytes);
    let row = rows.iter().find(|row| text(row, "Missile") == MISSILE).ok_or("War Cry missile row missing")?;
    let visual = visual(read, skill, row).map(Arc::new);
    if install {
        let (vocal, travel_sound) = sounds(read, skill, row).unwrap_or_else(|error| {
            println!("906 classes War Cry audio WITHHELD ({error})");
            (false, false)
        });
        if !vocal || !travel_sound {
            println!("906 classes War Cry audio source: class vocal admitted {vocal}, travel one-shot admitted {travel_sound}");
        }
        let local_markers = installed_markers(read);
        *SOURCE.lock().map_err(|_| "War Cry presentation lock poisoned")? =
            Presentation { visual: visual.as_ref().ok().cloned(), vocal, travel_sound, local_markers };
    }
    visual.map(|source| source.plan.clone())
}

fn vocal_matches(class: &str, skill: u32, sound: &str, delay: i64) -> bool {
    crate::skill_identity::retail(skill) && class == "bar" && skill == WAR_CRY && sound == START_SOUND && delay == 0
}

pub(super) fn vocal_ready(class: &str, skill: u32, sound: &str, delay: i64) -> bool {
    vocal_matches(class, skill, sound, delay) && SOURCE.lock().is_ok_and(|source| source.vocal)
}

fn installed_markers(read: Read) -> BTreeMap<String, f32> {
    use crate::map_particles::castapi::diabskills::{read_animdata, event_tick, ANIMDATA};
    let Ok(bytes) = read(ANIMDATA) else { return BTreeMap::new() };
    ["hth", "1hs", "1ht", "1js", "1jt", "1ss", "1st", "2hs", "2ht", "stf", "bow", "xbw"]
        .into_iter().filter_map(|family| {
            let record = read_animdata(&bytes, &format!("BASC{}", family.to_ascii_uppercase())).ok()?;
            let [(frame, 1)] = record.events.as_slice() else { return None };
            if *frame >= record.frames { return None; }
            let tick = event_tick(*frame, record.speed)?;
            Some((family.to_owned(), tick as f32 / CLASSIC_HZ))
        }).collect()
}

pub(crate) fn local_marker(family: &str, clip: &str, duration: f32) -> Option<f32> {
    if clip.strip_suffix("_cast") != Some(family) || !duration.is_finite() {
        return None;
    }
    let source = SOURCE.lock().ok()?;
    source.local_markers.get(family).copied().filter(|&time| (0. ..=duration).contains(&time))
}

/// The retained cosmetic ring motion samples the installed missile's path lengths.
struct LocalTravel {
    straight: Straight,
    distances: Arc<[f32]>,
    rotation: [f32; 4],
}

impl EffectMotion for LocalTravel {
    fn path(&self, age: f32) -> ([f32; 3], [f32; 3]) {
        let age = age.clamp(0., self.straight.range_s);
        if self.distances.is_empty() {
            return self.straight.path(age);
        }
        let frame = age * CLASSIC_HZ;
        let index = (frame as usize).min(self.distances.len() - 1);
        let start = self.distances[index];
        let end = self.distances.get(index + 1).copied().unwrap_or(start);
        let distance = start + (end - start) * frame.fract();
        (self.straight.dir.map(|axis| axis * distance), self.straight.dir)
    }

    fn speed_at(&self, age: f32) -> f32 {
        if age >= self.straight.range_s { return 0.; }
        let frame = (age.max(0.) * CLASSIC_HZ) as usize;
        self.distances.get(frame..frame + 2).map_or(self.straight.speed, |samples| {
            (samples[1] - samples[0]) * CLASSIC_HZ
        })
    }

    fn rotation_at(&self, _age: f32) -> Option<[f32; 4]> {
        Some(self.rotation)
    }
}

pub(crate) fn release_local(skill: u32, born: u64, anchor: [f32; 3], trace_cast: u64) -> Option<LocalRelease> {
    let refused = |reason| super::war_cry_trace::event(trace_cast, format_args!("release_refused reason={reason}"));
    if !crate::skill_identity::retail(skill) {
        refused("non_retail");
        return None;
    }
    if skill == LEAP {
        return release_leap_dust(born, anchor, trace_cast);
    }
    let (visual, travel_sound, sound_name, missile_name, label) = if skill == WAR_CRY {
        match SOURCE.lock() {
            Ok(source) => (source.visual.clone(), source.travel_sound, CIRCLE_SOUND, MISSILE, SKILL),
            Err(_) => { refused("source_lock"); return None; }
        }
    } else {
        let Some((name, missile, _)) = ring_row(skill) else { refused("skill"); return None };
        match RINGS.lock() {
            Ok(rings) => match rings.get(&skill) {
                Some((visual, sound)) => (Some(visual.clone()), sound.is_some(), sound.unwrap_or(""), missile, name),
                None => (None, false, "", missile, name),
            },
            Err(_) => { refused("source_lock"); return None; }
        }
    };
    let visual = visual.or_else(|| { refused("missing_visual"); None })?;
    let distances = visual.local_distances.as_ref().or_else(|| { refused("missing_distances"); None })?;
    if !anchor.iter().all(|v| v.is_finite()) {
        refused("invalid_anchor");
        return None;
    }
    if !cast::effect_available(&visual.plan.program) {
        super::war_cry_trace::event(trace_cast, format_args!("release_refused reason=unbound_program program={}", visual.plan.program));
        return None;
    }
    let (distances, level) = level_distances(skill, &visual, distances);
    let distances = &distances;
    let plan = &visual.plan;
    let life_s = plan.range_s();
    if level > 1 {
        super::war_cry_trace::event(trace_cast, format_args!("ring_level skill={skill} level={level} travel={:.3} frames={}", distances.last().copied().unwrap_or(0.), distances.len().saturating_sub(1)));
    }
    let units = (0..RING_X.len()).map(|index| {
        let dir = ring_dir(index);
        let motion = LocalTravel {
            straight: Straight { dir, speed: plan.speed_world_per_s, range_s: life_s },
            distances: distances.clone(),
            rotation: heading_root(dir, visual.root),
        };
        EffectUnit {
            missile: None,
            program: plan.program.clone(), anchor, delay_s: 0., life_s,
            offset: plan.offset, track: None, missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            motion: Arc::new(motion), running_for_life: true, hide_at_end: visual.hide_at_end, light: false,
            label: format!("{label} travel {born}"), host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
        }
    }).collect::<Vec<_>>();
    let count = units.len();
    let cue = travel_sound.then(|| LifeEvent {
        skill, missile: missile_name.into(), program: plan.program.clone(),
        after_cast_s: 0., life_s, world: anchor, live_end: false,
    });
    let owner = LifeOwner::default();
    if !enqueue(Released { skill, missile: missile_name, born, trace_cast, units, local: Some(owner.clone()), cue }) {
        refused("release_queue");
        return None;
    }
    super::war_cry_trace::event(trace_cast, format_args!("queued units={count} program={} anchor={anchor:?}", plan.program));
    if sweep_on() {
        println!("906 classes local war cry release {}", serde_json::json!({
            "action_serial": born, "rays": count, "program": plan.program,
            "life_s": life_s, "travel_cue_queued": travel_sound,
        }));
    }
    Some(LocalRelease(owner, sound_name, Mutex::new(None)))
}

/// The Leap landing dust at the landing point; move: with the landing sound at the same point.
fn release_leap_dust(born: u64, anchor: [f32; 3], trace_cast: u64) -> Option<LocalRelease> {
    let refused = |reason| super::war_cry_trace::event(trace_cast, format_args!("release_refused reason={reason}"));
    if !anchor.iter().all(|v| v.is_finite()) {
        refused("invalid_anchor");
        return None;
    }
    let sound = leap_land_sound_on().then_some(LEAP_LAND_SOUND);
    // The landing sound does not wait for the dust to bind (the source plays both in the same branch).
    let release = LocalRelease(LifeOwner::default(), sound.unwrap_or(""), Mutex::new(sound.map(|_| anchor)));
    if !leap_dust_on() {
        return Some(release);
    }
    let Some((layer, life_s)) = DUST.lock().ok().and_then(|dust| dust.clone()) else { refused("missing_dust"); return Some(release) };
    if !cast::effect_available(&layer.program) {
        super::war_cry_trace::event(trace_cast, format_args!("release_refused reason=unbound_program program={}", layer.program));
        return Some(release);
    }
    let unit = EffectUnit {
        missile: None,
        program: layer.program.clone(), anchor, delay_s: 0., life_s, offset: layer.offset, track: None, missile_frames: None,
        motion: Arc::new(Still), running_for_life: true, hide_at_end: layer.hard_kill_on_destroy, light: false,
        label: format!("Leap dust {born}"), host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
    };
    if !enqueue(Released { skill: LEAP, missile: LEAP_DUST, born, trace_cast, units: vec![unit], local: Some(release.0.clone()), cue: None }) {
        refused("release_queue");
        return Some(release);
    }
    super::war_cry_trace::event(trace_cast, format_args!("queued units=1 program={} anchor={anchor:?} life_s={life_s} land_sound={}", layer.program, sound.is_some()));
    Some(release)
}

/// Enqueue a remote player's (`OtherPlayer`) warcry expanding shockwave ring (`Howl 130`, `Shout 138`,
/// `Battle Cry 146`, `Battle Orders 149`, `War Cry 154`, `Battle Command 155`) or `Leap 132` / `Leap Attack 143`
/// landing effect with `local: None` so it is not cancelled on drop before the renderer binds it.
pub fn release_other(skill: u32, born: u64, anchor: [f32; 3]) -> bool {
    if !crate::skill_identity::retail(skill) || !anchor.iter().all(|v| v.is_finite()) {
        return false;
    }
    if skill == LEAP {
        if !leap_dust_on() {
            return false;
        }
        let Some((layer, life_s)) = DUST.lock().ok().and_then(|dust| dust.clone()) else { return false };
        if !cast::effect_available(&layer.program) {
            return false;
        }
        let unit = EffectUnit {
            missile: None,
            program: layer.program.clone(), anchor, delay_s: 0., life_s, offset: layer.offset, track: None, missile_frames: None,
            motion: Arc::new(Still), running_for_life: true, hide_at_end: layer.hard_kill_on_destroy, light: false,
            label: format!("Other Leap dust {born}"), host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
        };
        return enqueue(Released { skill: LEAP, missile: LEAP_DUST, born, trace_cast: 0, units: vec![unit], local: None, cue: None });
    }
    let (visual, missile_name, label) = if skill == WAR_CRY {
        match SOURCE.lock() {
            Ok(source) => (source.visual.clone(), MISSILE, SKILL),
            Err(_) => return false,
        }
    } else {
        let Some((name, missile, _)) = ring_row(skill) else { return false };
        match RINGS.lock() {
            Ok(rings) => (rings.get(&skill).map(|(v, _)| v.clone()), missile, name),
            Err(_) => return false,
        }
    };
    let Some(visual) = visual else { return false };
    let Some(distances) = visual.local_distances.as_ref() else { return false };
    if !cast::effect_available(&visual.plan.program) {
        return false;
    }
    let plan = &visual.plan;
    let life_s = plan.range_s();
    let units = (0..RING_X.len()).map(|index| {
        let dir = ring_dir(index);
        let motion = LocalTravel {
            straight: Straight { dir, speed: plan.speed_world_per_s, range_s: life_s },
            distances: distances.clone(),
            rotation: heading_root(dir, visual.root),
        };
        EffectUnit {
            missile: None,
            program: plan.program.clone(), anchor, delay_s: 0., life_s,
            offset: plan.offset, track: None, missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            motion: Arc::new(motion), running_for_life: true, hide_at_end: visual.hide_at_end, light: false,
            label: format!("Other {label} travel {born}"), host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
        }
    }).collect::<Vec<_>>();
    enqueue(Released { skill, missile: missile_name, born, trace_cast: 0, units, local: None, cue: None })
}

/// A connected release is owned by the frame that sampled the marker.
/// The third field is a sound to play at a point at once (the Leap landing), without a bound travel cue.
pub struct LocalRelease(LifeOwner, &'static str, Mutex<Option<[f32; 3]>>);

impl LocalRelease {
    pub fn take_travel(&self) -> Option<(&'static str, [f32; 3])> {
        if let Some(world) = self.2.lock().ok().and_then(|mut at| at.take()) {
            return Some((self.1, world));
        }
        let cue = self.0.take()?;
        Some((self.1, cue.world))
    }
}

impl Drop for LocalRelease {
    fn drop(&mut self) {
        if let Ok(mut pending) = RELEASED.lock() {
            pending.retain(|entry| {
                let undrained = entry.local.as_ref().is_some_and(|owner| self.0.matches(owner));
                if undrained {
                    super::war_cry_trace::event(entry.trace_cast, format_args!("release_retired_before_bind"));
                }
                !undrained
            });
            PENDING.store(!pending.is_empty(), Ordering::Relaxed);
        }
        self.0.take();
    }
}

fn enqueue(release: Released) -> bool {
    let Ok(mut pending) = RELEASED.lock() else { return false };
    pending.push(release);
    PENDING.store(true, Ordering::Relaxed);
    true
}

pub(crate) fn pending() -> bool {
    PENDING.load(Ordering::Relaxed)
}

pub(crate) fn take() -> Vec<Released> {
    let Ok(mut events) = RELEASED.lock() else { return Vec::new() };
    PENDING.store(false, Ordering::Relaxed);
    std::mem::take(&mut *events)
}

pub(super) fn clear() {
    if let Ok(mut events) = RELEASED.lock() {
        events.clear();
        PENDING.store(false, Ordering::Relaxed);
    }
}

struct Sample {
    delta: [f32; 3],
    speed: f32,
    finished: bool,
    last_age: f32,
    history: Option<Vec<[f32; 3]>>,
}

impl Sample {
    fn position_at(&self, age: f32) -> [f32; 3] {
        let Some(history) = &self.history else { return self.delta };
        let last = history.len() - 1;
        // Render between confirmed 25 Hz positions, one source step behind the
        // tracer. Never predict across a wall or a unit contact. Keep past steps
        // so the 60 Hz particle host can sample their actual ages during catch-up.
        let frame = (age * CLASSIC_HZ - 1.).clamp(0., last as f32);
        let previous = frame as usize;
        let next = (previous + 1).min(last);
        std::array::from_fn(|i| history[previous][i] + (history[next][i] - history[previous][i]) * frame.fract())
    }
}

pub(super) struct Ray {
    dir: [f32; 3],
    root: [f32; 4],
    anchor: [f32; 3],
    hard_kill: bool,
    sample: Mutex<Sample>,
}

fn heading_root(dir: [f32; 3], root: [f32; 4]) -> [f32; 4] {
    let h = heading_quat(dir);
    [0.0, h[1] * root[3] + h[3] * root[1], 0.0, h[3] * root[3] - h[1] * root[1]]
}

impl Ray {
    pub(super) fn new(dir: [f32; 3], root: [f32; 4], anchor: [f32; 3], hard_kill: bool, interpolate: bool) -> Self {
        Self { dir, root: heading_root(dir, root), anchor, hard_kill,
            sample: Mutex::new(Sample { delta: [0.; 3], speed: 0., finished: false, last_age: 0.,
                history: interpolate.then(|| vec![[0.; 3]]), }) }
    }

    pub(super) fn update(&self, position: [i64; 2], finished: bool) {
        let [x, z] = q16_to_world(position);
        let mut sample = self.sample.lock().unwrap_or_else(|error| error.into_inner());
        let delta = [x - self.anchor[0], 0., z - self.anchor[2]];
        sample.speed = (delta[0] - sample.delta[0]).hypot(delta[2] - sample.delta[2]) * CLASSIC_HZ;
        sample.delta = delta;
        sample.finished = finished;
        if let Some(history) = &mut sample.history {
            history.push(delta);
        }
    }

    pub(super) fn stop(&self) {
        self.sample.lock().unwrap_or_else(|error| error.into_inner()).finished = true;
    }
}

impl EffectMotion for Ray {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let mut sample = self.sample.lock().unwrap_or_else(|error| error.into_inner());
        if !sample.finished && !self.hard_kill {
            sample.last_age = sample.last_age.max(t);
        }
        (sample.position_at(t), self.dir)
    }

    fn speed_at(&self, _t: f32) -> f32 {
        self.sample.lock().unwrap_or_else(|error| error.into_inner()).speed
    }

    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        Some(self.root)
    }

    fn live_range_s(&self) -> Option<f32> {
        let sample = self.sample.lock().unwrap_or_else(|error| error.into_inner());
        // The 25 Hz collision clock owns this lifetime, even when the renderer clocks differ.
        Some(if sample.finished { sample.last_age } else { f32::INFINITY })
    }
}

pub(super) fn release(born: u64, anchor: [f32; 3], dirs: &[[f32; 3]], range: i32) -> Vec<Arc<Ray>> {
    if !crate::skill_identity::retail(WAR_CRY) {
        return Vec::new();
    }
    let (visual, travel_sound) = match SOURCE.lock() {
        Ok(source) => (source.visual.clone(), source.travel_sound),
        Err(_) => return Vec::new(),
    };
    let life_s = range as f32 / CLASSIC_HZ;
    if travel_sound && !dirs.is_empty() {
        push_life(LifeEvent {
            skill: WAR_CRY, missile: MISSILE.into(),
            program: visual.as_ref().map_or_else(String::new, |visual| visual.plan.program.clone()),
            after_cast_s: 0., life_s, world: anchor, live_end: true,
        });
    }
    let Some(visual) = visual else { return Vec::new() };
    let mut rays = Vec::with_capacity(dirs.len());
    let mut units = Vec::with_capacity(dirs.len());
    for &dir in dirs {
        let ray = Arc::new(Ray::new(dir, visual.root, anchor, true, false));
        units.push(EffectUnit {
            missile: None,
            program: visual.plan.program.clone(), anchor, delay_s: 0., life_s,
            offset: visual.plan.offset, track: None, missile_frames: Some((range as f32, CLASSIC_HZ)),
            motion: ray.clone(), running_for_life: true, hide_at_end: true, light: false,
            label: format!("{SKILL} travel {born}"), host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
        });
        rays.push(ray);
    }
    if enqueue(Released { skill: WAR_CRY, missile: MISSILE, born, trace_cast: 0, units, local: None, cue: None }) && sweep_on() {
        println!("906 classes war cry presentation {}", serde_json::json!({
            "cast_tick": born, "rays": dirs.len(), "program": visual.plan.program,
            "source_root": visual.root, "first_heading": dirs.first(), "first_root": rays.first().map(|ray| ray.root),
            "offset": visual.plan.offset, "sound": travel_sound, "range": range,
        }));
    }
    rays
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_game::missile_collision::world_to_q16;

    #[test]
    fn poison_nova_samples_confirmed_ray_steps_without_extrapolating() {
        let dir = [0., 0., 1.];
        let root = [0., 0., 0., 1.];
        let nova = Ray::new(dir, root, [0.; 3], false, true);
        let other_cry = Ray::new(dir, root, [0.; 3], true, false);
        for ray in [&nova, &other_cry] {
            ray.update(world_to_q16(0., 1.125), false);
            ray.update(world_to_q16(0., 2.25), false);
        }
        assert_eq!(nova.path(0.).0, [0.; 3]);
        assert!((nova.path(0.05).0[2] - 0.28125).abs() < 1e-6);
        assert!((nova.path(0.10).0[2] - 1.6875).abs() < 1e-6);
        assert_eq!(nova.sample.lock().unwrap().position_at(1.)[2], 2.25, "a delayed host cannot advance beyond collision");
        assert_eq!(other_cry.path(0.05).0[2], 2.25);
        nova.update(world_to_q16(0., 2.5), true);
        assert!((nova.path(0.14).0[2] - 2.375).abs() < 1e-6);
        assert_eq!(nova.path(0.16).0[2], 2.5, "the tail settles at the confirmed contact");
        assert_eq!(nova.path(0.50).0[2], 2.5);
        assert_eq!(nova.rotation_at(0.05), Some(root));
        assert_eq!(nova.live_range_s(), Some(0.10), "the existing soft-stop clock is retained");
    }

    /// The Leap landing sound plays at the landing point once, even when the dust is not bound.
    #[test]
    fn leap_landing_plays_its_sound_once_without_the_dust() {
        if !leap_land_sound_on() {
            return;
        }
        let at = [1.5, 0., -2.];
        let release = release_leap_dust(7, at, 0).expect("a landing release");
        assert_eq!(release.take_travel(), Some((LEAP_LAND_SOUND, at)));
        assert_eq!(release.take_travel(), None, "the landing sound plays once");
        assert!(release_leap_dust(8, [f32::NAN, 0., 0.], 0).is_none());
        assert!(landing_ring_skill(LEAP));
    }

    #[test]
    fn load_leap_dust_builds_a_catalogue_plan_for_dust_overlay() {
        let overlay_tsv = b"overlay\tFilename\tCharacter\t*Frames\tAnimRate\ndust\tBAJumpLandPuff01\tcommon\t8\t8\n".to_vec();
        let dust_dcc = [0x74, 6, 1, 8, 0, 0, 0].to_vec();
        let dust_json = serde_json::to_vec(&serde_json::json!({
            "entities": [{
                "components": [{
                    "type": "VfxDefinitionComponent",
                    "filename": "data/hd/vfx/particles/overlays/common/dust/vfx_dust.particles",
                    "hardKillOnDestroy": false
                }]
            }]
        })).unwrap();
        let read = |path: &str| -> Result<Vec<u8>, String> {
            match path {
                "data/global/excel/overlay.txt" => Ok(overlay_tsv.clone()),
                "data/global/celheaders.dcx" => Ok(Vec::new()),
                "data/global/overlays/bajumplandpuff01.dcc" => Ok(dust_dcc.clone()),
                "data/hd/overlays/common/dust.json" => Ok(dust_json.clone()),
                other => Err(format!("unexpected path {other}")),
            }
        };
        let overlays = tsv_rows(&overlay_tsv);
        let plan = load_leap_dust(&read, &overlays, false).expect("leap dust plan");
        assert_eq!(plan.skill, 0x1262_c000 + LEAP);
        assert_eq!(plan.missile, LEAP_DUST);
        assert_eq!(plan.program, "data/hd/vfx/particles/overlays/common/dust/vfx_dust.particles");
        assert!((plan.range_s() - 39.0 / 60.0).abs() < 1e-4, "expected 39 / 60 = 0.65 s from Q8 60 Hz overlay clock, got {}", plan.range_s());
    }

    #[test]
    fn war_cry_class_start_checks_the_actual_player_class() {
        assert!(vocal_matches("bar", WAR_CRY, START_SOUND, 0));
        assert!(!vocal_matches("sor", WAR_CRY, START_SOUND, 0));
        assert!(!vocal_matches("", WAR_CRY, START_SOUND, 0));
        assert!(!vocal_matches("bar", 146, START_SOUND, 0));
        assert!(!vocal_matches("bar", WAR_CRY, START_SOUND, 1));
    }

    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn installed_war_cry_uses_the_original_root_and_distinct_sound_rows() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let skill = skills.iter().find(|row| int(row, "*Id") == Some(WAR_CRY as i32)).unwrap();
        let missiles = tsv_rows(&read(MISSILES_TXT).unwrap());
        let missile = missiles.iter().find(|row| text(row, "Missile") == MISSILE).unwrap();
        let data = visual(&read, skill, missile).unwrap();
        assert!(data.plan.program.to_ascii_lowercase().ends_with("/warcry/warcryshockwave.particles"));
        assert_eq!(data.root, [0., 0.3826834, 0., 0.9238795]);
        assert_eq!(heading_root([0., 0., 1.], data.root), data.root);
        assert_eq!(sounds(&read, skill, missile).unwrap(), (true, true));
    }
}
