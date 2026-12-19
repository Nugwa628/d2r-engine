//! footprint (clientgrass, user report 2026-11-28 "mud releases dust when walking over it, grass doesn't"):
//! the footstep surface VFX of a walking / running hero, one engine implementation for every host (d2r-client's
//! connected hero and the map viewer avatars: scene `set_player`).
//!
//! # Source chain (labels: SOURCE = installed data or the game)
//! - Event: `SpawnFootprint` in the hero's `combined.timelines` (`data/hd/character/player/<class>/animation/`),
//!   params `Category` ("Biped" for all eight classes), `boneName` (L_Foot / R_Foot, ankle or leg_03 joints per
//!   class), `attachToEntity` false, `hardKillOnTimeout` false, event duration 0. Walk, town walk, run, start run
//!   and the 180 turns carry two events per cycle; walk and run differ only in the event times (SOURCE).
//! - Surface: the `FootstepMaterialVFX` of the terrain layer under the unit (the same per-unit layer query as the
//!   footstep sound, [`layers`]) in the biome json `terrainLayers` (SOURCE).
//! - Program: key `Category + "_" + FootstepMaterialVFX`, looked up case-sensitively in
//!   `data/hd/global/footprintdecals.json` `parameters[]` (`footprintId` -> `vfxFile`) (SOURCE). Act I outdoors:
//!   path `HardPathDirt` -> `FX_HardPathDirt_Footprint.particles`; mud `Wet` -> `FX_Wet_Footprint.particles`;
//!   grass / thatch `grass`, puddle / layer 1 `wet` (lower case) and riverbank `ostone` have no entry, so no effect.
//!   An empty `FootstepMaterialVFX` (dirt, moss) gives no key either.
//! - Place: attachToEntity false: the unit world x a translation by the bone's model-space (x, 0, z), no bone
//!   rotation (SOURCE): the foot projected onto the unit's ground plane, oriented with the unit.
//!
//! # Port choices
//! - The events fire when the drawn clip clock passes them (the sound `clip_windows` rule, AUTHORED for clip
//!   changes); the run layer under a run + cast (runcast) fires as its own track.
//! - Duplicate events of a clip (e.g. `hth_townwalk` lists its pair twice) all fire, as listed (SOURCE list,
//!   HYPOTHESIS that the game does not merge them).
//! - The spawn request carries no duration; the instance runs as an overlay with effect.isRunning to the clip end
//!   (the monfx duration-0 rule, HYPOTHESIS), then ticks until it draws nothing.
//! - UNRESOLVED: the game reads the layer query back some frames later (latency not decoded); the classic surface
//!   fallback for an empty `FootstepMaterialVFX`.
//! - Confirmed Chronicle Footsteps add a second program at the same event bone, independent of surface material.
//! - Units: the viewer avatar (`frame`), and in d2r-client every others actor (other players and the local
//!   hero of every class drawn there) plus every drawn monster unit with footprint events ([`units`], one hook
//!   in client's frame). The handler has no unit type gate; installed monster events:
//!   the druid wolf (Biped) and bear (Tentacle) kinds. Monster spawn points use the drawn bone world (x, z) at the
//!   unit's ground height; on player actors this equals the SOURCE form within `groundFormMaxErrHd` (receipt).
//! - Off: `D2R_FOOTPRINT=0` (no layer maps, no plans, no effects).
pub mod layers;
#[cfg(test)]
mod dump;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::map_particles::cast::{MissilePlan, Read};

/// Off switch.
pub const OFF_ENV: &str = "D2R_FOOTPRINT";
/// The footprint table (footprintId -> vfxFile).
pub const DECALS: &str = "data/hd/global/footprintdecals.json";
const CHRONICLE: &str = "data/hd/vfx/particles/character/common/fx_chronicle_footprint.particles";
const FOOTSTEPS: u8 = 1;
/// Plan keys of the footprint programs (outside skill ids and the other clip plan ranges).
pub const KEY_BASE: u32 = 0x1306_f000;
/// A clip that was not drawn at the last frame and is further in than this past the elapsed clip time was entered
/// mid-phase (s; the sound slack).
const ENTRY_SLACK_S: f32 = 0.04;

/// ON unless `D2R_FOOTPRINT=0|off`.
pub fn on() -> bool {
    !matches!(std::env::var(OFF_ENV).map(|v| v.trim().to_ascii_lowercase()).as_deref(), Ok("0" | "off"))
}

/// Off switch of the authored record lighting of the footprint programs (`D2R_FOOTPRINT_LIT=0`: unlit as before).
pub const LIT_ENV: &str = "D2R_FOOTPRINT_LIT";

/// The authored lighting of the footprint records is packed (SOURCE: `FX_HardPathDirt_Footprint` layer 2 renderer 0
/// is `FastLit` with NormalBend / NormalWrap; the cast pack spec is unlit by default, which drew the lit smoke as
/// emissive). On unless [`LIT_ENV`] is 0.
pub fn lit_on() -> bool {
    on() && !matches!(std::env::var(LIT_ENV).map(|v| v.trim().to_ascii_lowercase()).as_deref(), Ok("0" | "off"))
}

/// Plan `skill` is a footprint program whose FastLit / FullLit records pack
/// lit (packaging `EffectSpec::lit`; records without those flags are unchanged). Only programs whose every lit renderer
/// is a class-0 atlas quad (the packaging lighting_enabled path) are lit; the others keep the former unlit pack (packaging refuses
/// a lit plain billboard: `FX_LooseDirt_Footprint` 3/0, mode 5; their lit draw is UNRESOLVED).
pub fn lit(skill: u32, program: &str) -> bool {
    lit_on() && (KEY_BASE..KEY_BASE + 0x100).contains(&skill)
        && with_state(|st| st.lit_programs.contains(&program.to_ascii_lowercase()))
}

/// True when `p` has lit renderers and each of them is a class-0 atlas quad (see [`lit`]).
pub fn lit_supported(p: &d2r_particles::pvm::EffectProgram) -> bool {
    let mut any = false;
    for (li, lp) in p.layers.iter().enumerate() {
        for (ri, r) in lp.renderers.iter().enumerate() {
            let Ok(props) = crate::map_particles::native_particles::renderer_properties(p, li, ri as u64) else { return false };
            let on = |k: &str| props.get(k).copied().unwrap_or(0) != 0;
            if on("FastLit") || on("FullLit") {
                any = true;
                if r.class != 0 || !on("Atlas") {
                    return false;
                }
            }
        }
    }
    any
}

/// Off switch of the screen-aligned footprint atlas quads (`D2R_FOOTPRINT_SA=0`: the former baked orientation).
pub const SA_ENV: &str = "D2R_FOOTPRINT_SA";

/// SOURCE: the footprint dust quads (`FX_HardPathDirt_Footprint` layer 2 renderer 0) are `GeometryBillboard` with
/// `General.BillboardingMode` 0 (ScreenAligned) and an atlas. HOST POLICY (the icesa / IB1 one, package):
/// `screen-aligned.d12` for atlas mode-0 quads, the basis built from the current eye at draw time. Without it the cast
/// pack bakes the quaternion toward the fixed inspection camera, and from the game camera the puffs are thin upright
/// streaks (GPU r4 / r5 feet crops). No source value changes. On unless [`SA_ENV`] is 0.
pub fn sa_on() -> bool {
    on() && !matches!(std::env::var(SA_ENV).map(|v| v.trim().to_ascii_lowercase()).as_deref(), Ok("0" | "off"))
}

/// Plan `skill` is a footprint program.
/// packaging applies the flag to atlas mode-0 quads only; other records are unchanged.
pub fn screen_aligned(skill: u32) -> bool {
    sa_on() && (KEY_BASE..KEY_BASE + 0x100).contains(&skill)
}

/// Set by the mini batch before any catalogue is built: the cast catalogue keeps only the footprint plans
/// (cast `build_cast_state` HOOK, [`only`]).
pub const ONLY_ENV: &str = "D2R_FOOTPRINT_ONLY";

/// The cast HOOK reads this: only the footprint plans join the cast catalogue (mini scene; unset in every other
/// process).
pub fn only() -> bool {
    std::env::var(ONLY_ENV).is_ok_and(|v| v.trim() == "1")
}

/// A footprint plan key ([`KEY_BASE`] range).
pub fn is_key(key: u32) -> bool {
    (KEY_BASE..KEY_BASE + 0x100).contains(&key)
}

/// The prepared-entry params part (the footprint programs are packed with the casts).
pub fn params() -> String {
    if !on() {
        return String::new();
    }
    format!(" footprint chronicle1 {}{}", if lit_on() { "v3-lit-atlas" } else { "v1" }, if sa_on() { " sa4" } else { "" })
}

/// `footprintId` -> `vfxFile` of `footprintdecals.json` (SOURCE).
pub fn footprint_table(v: &Value) -> BTreeMap<String, String> {
    v["parameters"].as_array().into_iter().flatten()
        .filter_map(|p| Some((p["footprintId"].as_str()?.to_string(), p["vfxFile"].as_str()?.to_string())))
        .collect()
}

/// The footprint key of an event category and a layer's `FootstepMaterialVFX` (case kept: the lookup hash is
/// case-sensitive). None for an empty material.
pub fn footprint_key(category: &str, vfx: &str) -> Option<String> {
    (!vfx.is_empty()).then(|| format!("{category}_{vfx}"))
}

/// `FootstepMaterialVFX` per `terrainLayers` index of a biome json (`terrainDataUltra`, the sound quality
/// choice; the Act I tiers are identical).
pub fn biome_vfx(v: &Value) -> Option<Vec<String>> {
    ["terrainDataUltra", "terrainDataHigh", "terrainDataMed", "terrainDataLow"].iter().find_map(|q| {
        v[*q]["terrainLayers"].as_array().map(|a| a.iter().map(|l| l["FootstepMaterialVFX"].as_str().unwrap_or("").to_string()).collect())
    })
}

/// One `SpawnFootprint` event.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub time: f32,
    pub category: String,
    pub bone: String,
    pub attach: bool,
    pub hard_kill: bool,
}

/// clip -> (its `SpawnFootprint` events in listed order, clip duration).
pub type ClipSteps = BTreeMap<String, (Vec<Step>, f32)>;

/// The `SpawnFootprint` events of every clip of a timelines document (SOURCE).
pub fn clip_steps(tl: &Value) -> ClipSteps {
    let mut out = ClipSteps::new();
    let Some(clips) = tl["timelines"].as_object() else { return out };
    for (clip, t) in clips {
        let mut steps = Vec::new();
        for e in t["animationEvents"].as_array().into_iter().flatten() {
            if e["type"].as_str() != Some("SpawnFootprint") {
                continue;
            }
            let p: BTreeMap<&str, &Value> = e["eventParams"].as_array().into_iter().flatten().filter_map(|x| Some((x["parameterName"].as_str()?, &x["value"]))).collect();
            let s = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            steps.push(Step {
                time: e["eventTimestamp"].as_f64().unwrap_or(0.0) as f32,
                category: s("Category"),
                bone: s("boneName"),
                attach: p.get("attachToEntity").and_then(|v| v.as_bool()).unwrap_or(false),
                hard_kill: p.get("hardKillOnTimeout").and_then(|v| v.as_bool()).unwrap_or(false),
            });
        }
        if !steps.is_empty() {
            out.insert(clip.clone(), (steps, t["duration"].as_f64().unwrap_or(0.0) as f32));
        }
    }
    out
}

/// The timelines of a hero entity (`data/hd/character/player/<class>.json` -> `.../<class>/animation/combined.timelines`).
pub fn timelines_of(entity: &str) -> String {
    format!("{}/animation/combined.timelines", entity.trim_end_matches(".json"))
}

/// Clip-time windows `(from, to, from inclusive)` passed since the last frame (the sound rule):
/// - the same clip: the time passed, across the loop end for a looped clip;
/// - a new clip that began within the elapsed clip time: from 0, inclusive;
/// - a new clip entered mid-phase (a run clock resuming under a cast): only the elapsed part.
pub fn clip_windows(prev: Option<f32>, now: f32, dur: f32, looped: bool, elapsed: Option<f32>) -> Vec<(f32, f32, bool)> {
    match prev {
        Some(p) if now >= p => {
            if now > p { vec![(p, now, false)] } else { Vec::new() }
        }
        Some(p) if looped => vec![(p, dur, false), (0.0, now, true)],
        _ => match elapsed {
            Some(e) if now > e + ENTRY_SLACK_S => vec![((now - e).max(0.0), now, false)],
            _ => vec![(0.0, now, true)],
        },
    }
}

/// True when event time `ts` lies in one of `windows`.
pub fn in_windows(windows: &[(f32, f32, bool)], ts: f32) -> bool {
    windows.iter().any(|&(a, b, incl)| (ts > a || (incl && ts >= a)) && ts <= b)
}

/// The spawn point of an attachToEntity-false footprint: unit world (row vectors) x translate(bone x, 0, bone z).
pub fn spawn_point(bone_model: &[f32; 16], unit_world: &[f32; 16]) -> [f32; 3] {
    let (x, z) = (bone_model[12], bone_model[14]);
    let w = unit_world;
    [x * w[0] + z * w[8] + w[12], x * w[1] + z * w[9] + w[13], x * w[2] + z * w[10] + w[14]]
}

/// Lazily loaded document (loaded on a worker thread; None until ready, Err once failed).
type Lazy<T> = Arc<Mutex<Option<Result<T, String>>>>;

#[derive(Default)]
pub struct Movement {
    pub jobs: crate::world_host::population::PopulationJobs,
    /// Timelines document path -> its footprint events.
    timelines: BTreeMap<String, Lazy<Arc<ClipSteps>>>,
    biomes: BTreeMap<String, Lazy<Vec<String>>>,
    /// Track ([`AVATAR`] / [`OTHER`] / [`MONSTER`], unit id) -> (timelines of its last frame, its
    /// tracks' (clip, time)).
    prev: BTreeMap<(u8, u64), (String, Vec<(String, f32)>)>,
    /// `data/hd/character/monsters.json`: monstats Id (lower case) -> HD entity dir, for the client's external units
    /// (they carry no dir; the Cows install resolves the same document).
    hd_dirs: Option<Lazy<Arc<BTreeMap<String, String>>>>,
}

#[derive(Default)]
struct State {
    table: BTreeMap<String, String>,
    printed: Vec<String>,
    /// Footprint programs (lower case) packed with their authored lighting ([`lit`]).
    lit_programs: std::collections::BTreeSet<String>,
    spawned: u64,
    by_program: BTreeMap<String, u64>,
    /// Spawns per source ("avatar <entity>", "other <entity>", "monster <monstats>").
    by_source: BTreeMap<String, u64>,
    /// Due events per clip (every surface, before the layer lookup).
    by_clip: BTreeMap<String, u64>,
    no_entry: BTreeMap<String, u64>,
    no_layer: u64,
    no_bone: u64,
    failures: u64,
    /// Player actors: largest distance (HD) between the SOURCE spawn point (unit world x translate(bone x, 0, bone z))
    /// and the monster form (drawn bone world x / z at the unit's ground height), as the check of the monster form.
    ground_form_err: f32,
    ground_form_n: u64,

}

/// monsters.json: monstats Id (lower case) -> HD entity dir (SOURCE).
fn hd_dirs(v: &Value) -> Option<Arc<BTreeMap<String, String>>> {
    Some(Arc::new(v.as_object()?.iter().filter_map(|(k, d)| Some((k.to_ascii_lowercase(), d.as_str()?.to_owned()))).collect()))
}

/// The drawn clip time of an external unit: the Cows stage rule (`cow_clip_t`: the corpse holds 0, looped
/// clips wrap, one-shots clamp inside the clip) over clip duration `d` (0 until the document is loaded).
fn drawn_t(mode: crate::map_units::UnitMode, clip_t: f32, d: f32) -> f32 {
    if d <= 0.0 || mode == crate::map_units::UnitMode::Dead {
        0.0
    } else if mode.looped() {
        clip_t.rem_euclid(d)
    } else {
        clip_t.clamp(0.0, (d - 1e-4).max(0.0))
    }
}

/// Clip duration of a loaded timelines document (None until it is loaded or when the clip is absent).
fn clip_dur(movement: &Movement, timelines: &str, clip: &str) -> Option<f32> {
    ready(movement.timelines.get(timelines)?)?.ok()?.get(clip).map(|(_, d)| *d)
}

/// Track kinds of [`State::prev`].
pub const AVATAR: u8 = 0;
pub const OTHER: u8 = 1;
pub const MONSTER: u8 = 2;

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

/// One program-only plan per distinct footprint program of the table (packed
/// and bound with the casts). Keeps the table. `print`: console notes (start only).
pub fn plans(read: Read, print: bool) -> Vec<(u32, std::result::Result<MissilePlan, String>)> {
    if !on() {
        if print {
            println!("906 footprint off ({OFF_ENV}=0)");
        }
        return Vec::new();
    }
    let table = match crate::map_particles::cast::json_of(read, DECALS) {
        Ok(v) => footprint_table(&v),
        Err(e) => return vec![(KEY_BASE, Err(format!("footprint: {e}")))],
    };
    let mut programs: Vec<&str> = table.values().map(String::as_str).collect();
    programs.sort();
    programs.dedup();
    // Append after sorting so the surface plan keys stay stable in both preparation and playback.
    programs.push(CHRONICLE);
    let plans = programs.iter().enumerate()
        .map(|(i, p)| (KEY_BASE + i as u32, Ok(crate::map_particles::castapi::diabclip::clip_plan(KEY_BASE + i as u32, "footprint", p, 1.0))))
        .collect();
    if print {
        println!("906 footprint: {} footprint ids, {} programs including Chronicle, table {DECALS} (SOURCE); {OFF_ENV}=0 off", table.len(), programs.len());
    }
    let lit: std::collections::BTreeSet<String> = if lit_on() {
        programs.iter().filter(|p| read(p).ok().and_then(|b| d2r_particles::pvm::EffectProgram::bind(&b).ok()).is_some_and(|b| lit_supported(&b)))
            .map(|p| p.to_ascii_lowercase()).collect()
    } else {
        Default::default()
    };
    if print {
        println!("906 footprint authored lighting packed for {lit:?} ({LIT_ENV}=0 off; other programs unlit as before)");
    }
    with_state(|s| {
        s.table = table;
        s.lit_programs = lit;
    });
    plans
}

fn lazy_load<T: Send + 'static>(jobs: &mut crate::world_host::population::PopulationJobs, root: &std::path::Path, rel: String, parse: fn(&Value) -> Option<T>) -> Lazy<T> {
    let slot: Lazy<T> = Arc::new(Mutex::new(None));
    let out = slot.clone();
    let legacy = root.join(".local/extracted");
    let launch = jobs.spawn("movement footprint document", move |permit| {
        if !permit.active() { return; }
        let r = d2r_assets::gamefiles::read_under(&legacy, &rel).map_err(|e| format!("{rel}: {e}")).and_then(|b| {
            let b = b.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(&b);
            serde_json::from_slice::<Value>(b).map_err(|e| format!("{rel}: {e}"))
        }).and_then(|v| parse(&v).ok_or_else(|| format!("{rel}: no footprint data")));
        permit.publish(|| *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(r));
    });
    if let Err(e) = launch { *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Err(e.to_string())); }
    slot
}

fn ready<T: Clone>(l: &Lazy<T>) -> Option<Result<T, String>> {
    l.lock().ok()?.clone()
}

/// Policy line printed with the first instance of every footprint program.
pub const POLICY: &str = "footprint: SpawnFootprint of the unit's combined.timelines (SOURCE event, time, bone, Category; the handler has no unit type gate) -> Category_FootstepMaterialVFX of the terrain layer under the unit (cs_terrain_query_c CPU port; SOURCE biome json) -> footprintdecals.json vfxFile (case-sensitive key, SOURCE); confirmed Chronicle Footsteps add a separate program; place = unit world x (bone x, 0, bone z), unit orientation (SOURCE; monsters: the drawn bone world x / z at the unit's ground, checked against the SOURCE form on player actors); fired when the drawn clip passes the event (sound rule); isRunning to the clip end (HYPOTHESIS, no duration in the request); query latency UNRESOLVED; new work, human approval none; D2R_FOOTPRINT=0 off";

/// A due event: (clip, clip time now, clip duration, event).
type Due = (String, f32, f32, Step);

/// Loads the biome document of the window under `at` before the unit's first step (GPU r3: the first two events of a
/// session found it still loading and were skipped).
fn preload(movement: &mut Movement, root: &std::path::Path, at: [f32; 3]) {
    if let Some((_, m)) = layers::window_at(at[0], at[2]) {
        movement.biomes.entry(m.biome.clone()).or_insert_with(|| lazy_load(&mut movement.jobs, root, format!("data/hd/env/biome/{}.json", m.biome), biome_vfx));
    }
}

/// The footprint events of `timelines` the drawn `tracks` (clip, time, duration, looped) of unit `key` passed since
/// its last frame (`elapsed`: this frame's clip time, the bound for a clip entered mid-phase). Loads the document on
/// first use (no events until it is loaded).
fn due(movement: &mut Movement, root: &std::path::Path, key: (u8, u64), timelines: &str, tracks: &[(String, f32, f32, bool)], elapsed: f32) -> Vec<Due> {
    with_state(|st| {
        if st.table.is_empty() {
            return Vec::new();
        }
        let tl = movement.timelines.entry(timelines.to_string()).or_insert_with(|| lazy_load(&mut movement.jobs, root, timelines.to_string(), |v| Some(Arc::new(clip_steps(v))))).clone();
        let prev = match movement.prev.remove(&key) {
            Some((t, p)) if t == timelines => p,
            _ => Vec::new(),
        };
        movement.prev.insert(key, (timelines.to_string(), tracks.iter().map(|(c, t, _, _)| (c.clone(), *t)).collect()));
        let steps = match ready(&tl) {
            None => return Vec::new(),
            Some(Ok(s)) => s,
            Some(Err(e)) => {
                if !st.printed.contains(&e) {
                    println!("906 footprint {e} (no footprints for this unit)");
                    st.printed.push(e);
                }
                return Vec::new();
            }
        };
        let mut due = Vec::new();
        for (c, t, d, l) in tracks {
            let Some((evs, _)) = steps.get(c) else { continue };
            let p = prev.iter().find(|(pc, _)| pc == c).map(|(_, pt)| *pt);
            let w = clip_windows(p, *t, *d, *l, if prev.is_empty() { None } else { Some(elapsed) });
            for e in evs.iter().filter(|e| in_windows(&w, e.time)) {
                due.push((c.clone(), *t, *d, e.clone()));
            }
        }
        for (c, ..) in &due {
            *st.by_clip.entry(c.clone()).or_default() += 1;
        }
        due
    })
}

/// The foot bones of the footprint events of a loaded timelines document (None until it is loaded).
fn bones(movement: &Movement, timelines: &str) -> Option<Vec<String>> {
    let steps = ready(movement.timelines.get(timelines)?)?.ok()?;
    let mut bones: Vec<String> = steps.values().flat_map(|(evs, _)| evs.iter().map(|e| e.bone.clone())).collect();
    bones.sort();
    bones.dedup();
    Some(bones)
}

fn step_programs(surface: Option<String>, mask: u8) -> impl Iterator<Item = String> {
    surface.into_iter().chain((mask & FOOTSTEPS != 0).then(|| CHRONICLE.to_owned()))
}

/// Starts the programs of `due` events of a unit at `at` (`dir`: its facing; `point`: a bone's spawn point).
fn spawn(s: &mut crate::map_particles::ParticleStreamer, root: &std::path::Path, source: &str, at: [f32; 3], dir: [f32; 3], due: Vec<Due>, mask: u8, point: &dyn Fn(&str) -> Option<[f32; 3]>) {
    let layer_info = layers::layer_at(at);
    let material = layer_info.as_ref().and_then(|(_, biome, layer, _)| {
        let movement = &mut s.footprints;
        let document = movement.biomes.entry(biome.clone()).or_insert_with(|| lazy_load(&mut movement.jobs, root, format!("data/hd/env/biome/{biome}.json"), biome_vfx));
        let vfx = ready(document)?.ok()?;
        Some(vfx.get(*layer as usize).cloned().unwrap_or_default())
    });
    if layer_info.is_none() {
        with_state(|st| st.no_layer += due.len() as u64);
    }
    for (clip, t, d, e) in due {
        let surface = material.as_ref().and_then(|material| {
            let fkey = footprint_key(&e.category, material);
            with_state(|st| {
                let program = fkey.as_ref().and_then(|key| st.table.get(key)).cloned();
                if program.is_none() {
                    let missing = fkey.unwrap_or_else(|| format!("{}_<empty>", e.category));
                    *st.no_entry.entry(missing).or_default() += 1;
                }
                program
            })
        });
        let mut programs = step_programs(surface, mask).peekable();
        if programs.peek().is_none() {
            continue;
        }
        let Some(p) = point(&e.bone) else {
            with_state(|st| st.no_bone += 1);
            continue;
        };
        for program in programs {
            let first = with_state(|st| if st.printed.contains(&program) { false } else { st.printed.push(program.clone()); true });
            let u = crate::map_particles::castapi::EffectUnit {
                missile: None,
                program: program.clone(),
                anchor: p,
                delay_s: 0.0,
                life_s: (d - e.time).max(0.0),
                offset: [0.0; 3],
                track: None,
                missile_frames: None,
                motion: Arc::new(crate::map_particles::castapi::Fixed { dir }),
                running_for_life: true,
                hide_at_end: e.hard_kill,
                light: false,
                label: format!("footprint {source} {clip} {} (footprint)", e.bone),
                host_ints: Vec::new(),
                seed: None,
                policies: if first { vec![POLICY.into()] } else { Vec::new() },
                model_missile: false,
            };
            match crate::map_particles::cast::CastFx::equipment_fx(root, &s.catalogue, u) {
                Ok(fx) => {
                    if first {
                        if program == CHRONICLE {
                            println!("906 footprint {source} {clip} t {t:.3} event {:.3} {} at {p:?}: Chronicle Footsteps -> {program}; {POLICY}", e.time, e.bone);
                        } else if let (Some((key, biome, layer, texel)), Some(material)) = (&layer_info, &material) {
                            let fkey = footprint_key(&e.category, material);
                            println!("906 footprint {source} {clip} t {t:.3} event {:.3} {} at {p:?}: window {key} texel {texel:?} layer {layer} of {biome} FootstepMaterialVFX {material:?} -> {} -> {program}; {POLICY}", e.time, e.bone, fkey.as_deref().unwrap_or(""));
                        }
                    }
                    with_state(|st| {
                        st.spawned += 1;
                        *st.by_program.entry(program.rsplit('/').next().unwrap_or(&program).to_string()).or_default() += 1;
                        *st.by_source.entry(source.to_string()).or_default() += 1;
                    });
                    s.casts.push(fx);
                }
                Err(err) => with_state(|st| {
                    if st.failures == 0 {
                        println!("906 footprint {program} not started ({err})");
                    }
                    st.failures += 1;
                }),
            }
        }
    }
}

/// The short name of an entity path (`data/hd/character/player/necromancer.json` -> `necromancer`).
fn entity_name(entity: &str) -> &str {
    entity.rsplit('/').next().unwrap_or(entity).trim_end_matches(".json")
}

/// The footprints of one drawn player actor (the viewer avatar or an others unit).
#[cfg(feature = "map-shadow")]
fn player(s: &mut crate::map_particles::ParticleStreamer, root: &std::path::Path, key: (u8, u64), source: &str, actor: &crate::map_actor::PlayerActor, dt: f32, mask: u8) {
    let at = actor.at();
    preload(&mut s.footprints, root, at);
    let Some((clip, now, dur, looped)) = actor.clip_now() else { return };
    let mut tracks = vec![(clip.to_owned(), now, dur, looped)];
    if let Some((c, t, d)) = actor.run_layer().filter(|l| l.0 != clip) {
        tracks.push((c, t, d, true));
    }
    let entity = actor.set().entity.clone();
    let rate = actor.locomotion().2;
    let elapsed = (dt.max(0.0) * if rate.is_finite() && rate > 0.0 { rate } else { 1.0 }).max(0.0);
    let due = due(&mut s.footprints, root, key, &timelines_of(&entity), &tracks, elapsed);
    if due.is_empty() {
        return;
    }
    let Ok(world) = crate::map_actor::actor_world(actor.set().root_rotation, actor.yaw(), at) else { return };
    let pose = actor.pose_key_now().ok().and_then(|k| actor.set().pose_matrices_key(&k).ok());
    let yaw = actor.yaw();
    let point = |bone: &str| -> Option<[f32; 3]> {
        let b = pose.as_ref().and_then(|p| actor.set().bone_index(bone).and_then(|i| p.world.get(i).copied()))?;
        let p = spawn_point(&b, &world);
        let bw = d2r_animation::multiply(&b, &world);
        let err = ((p[0] - bw[12]).powi(2) + (p[1] - at[1]).powi(2) + (p[2] - bw[14]).powi(2)).sqrt();
        with_state(|st| {
            st.ground_form_err = st.ground_form_err.max(err);
            st.ground_form_n += 1;
        });
        Some(p)
    };
    spawn(s, root, &format!("{source} {}", entity_name(&entity)), at, [yaw.sin(), 0.0, yaw.cos()], due, mask, &point);
}

/// The footprints of the active
/// avatar whose events its drawn clips passed this frame.
#[cfg(feature = "map-shadow")]
pub fn frame(s: &mut crate::map_particles::ParticleStreamer, root: &std::path::Path, avatars: &crate::map_avatar::Avatars, dt: f32) {
    frame_with_chronicle(s, root, avatars, dt, 0);
}

/// As [`frame`], with the active avatar's confirmed Chronicle reward mask (zero when absent).
#[cfg(feature = "map-shadow")]
pub fn frame_with_chronicle(s: &mut crate::map_particles::ParticleStreamer, root: &std::path::Path, avatars: &crate::map_avatar::Avatars, dt: f32, mask: u8) {
    if !on() {
        return;
    }
    player(s, root, (AVATAR, 0), "avatar", avatars.active_actor(), dt, mask);
}

/// The
/// footprints of every drawn others actor (other players, and the local hero of every class the others path
/// draws) and of every drawn monster unit whose timelines carry `SpawnFootprint` (SOURCE: the druid wolf "Biped",
/// the bear "Tentacle"). Monster foot bones come from the monfx bone store (registered here per kind).
#[cfg(feature = "map-shadow")]
pub fn units(s: &mut crate::map_particles::ParticleStreamer, root: &std::path::Path, others: Option<&crate::world_host::others::Others>, dt: f32) {
    units_with_chronicle(s, root, others, dt, |_| 0);
}

#[cfg(feature = "map-shadow")]
fn shaped_player(id: u64) -> Option<u32> {
    let key = crate::map_external_units::external_key(id)?;
    let (player, spawn) = crate::world_frame::server_unit(key)?;
    (spawn == crate::shapeshift::SHAPE_SPAWN).then_some(player)
}

/// As [`units`], looking up each player's confirmed Chronicle reward mask by player ID.
/// Return zero for absent state. Transformed players retain their own player ID.
#[cfg(feature = "map-shadow")]
pub fn units_with_chronicle(
    s: &mut crate::map_particles::ParticleStreamer,
    root: &std::path::Path,
    others: Option<&crate::world_host::others::Others>,
    dt: f32,
    mask: impl Fn(u32) -> u8,
) {
    if !on() {
        return;
    }
    let mut keep: std::collections::BTreeSet<(u8, u64)> = Default::default();
    if let Some(o) = others {
        for (id, a) in o.actors() {
            keep.insert((OTHER, u64::from(id)));
            player(s, root, (OTHER, u64::from(id)), "other", a, dt, mask(id));
        }
    }
    let mut registered: std::collections::BTreeSet<String> = Default::default();
    for uc in crate::map_units::unit_clips() {
        keep.insert((MONSTER, uc.id));
        let tl = format!("data/hd/character/enemy/{}/animation/combined.timelines", uc.hd_dir);
        let due = due(&mut s.footprints, root, (MONSTER, uc.id), &tl, &[(uc.clip.clone(), uc.t, uc.dur, uc.looped)], dt);
        // The kind's foot bones join the monfx bone store (added to its own clip effect bones; idempotent, so a
        // later monfx registration that replaced them is repaired on the next frame).
        if registered.insert(uc.monstats.clone()) {
            if let Some(bones) = bones(&s.footprints, &tl).filter(|b| !b.is_empty()) {
                crate::map_monfx_bones::add_wanted_bones(&uc.monstats, &bones);
            }
        }
        if due.is_empty() {
            continue;
        }
        preload(&mut s.footprints, root, uc.world);
        let at = uc.world;
        let facing = crate::map_units::unit(uc.id).map(|u| u.facing);
        let dir = facing.map_or([1.0, 0.0, 0.0], |f| [f.cos(), 0.0, f.sin()]);
        let id = uc.id;
        let point = |bone: &str| crate::map_monfx_bones::bone_world(id, bone).map(|bw| [bw[12], at[1], bw[14]]);
        spawn(s, root, &format!("monster {}", uc.monstats), at, dir, due, 0, &point);
    }
    // The client's server monsters (map_external_units, the store its Cows stage draws; render id = key |
    // EXTERNAL_BIT, the id the stage posts the monfx bones under). Drawn clip time: the stage's rule (looped wrap,
    // one-shot clamp, corpse 0) on the timelines clip duration.
    let movement = &mut s.footprints;
    let dirs = movement.hd_dirs.get_or_insert_with(|| lazy_load(&mut movement.jobs, root, "data/hd/character/monsters.json".into(), hd_dirs));
    let dirs = ready(dirs).and_then(|r| r.ok());
    let ext: Vec<(u64, String, [f32; 3], f32, crate::map_units::UnitMode, f32)> = crate::map_external_units::render_units(|u, id, f| (id, u.monstats.clone(), u.pos, f, u.mode, u.clip_t));
    for (id, monstats, at, facing, mode, clip_t) in ext {
        let Some(dir) = dirs.as_ref().and_then(|d| d.get(&monstats.to_ascii_lowercase()).cloned()) else { continue };
        keep.insert((MONSTER, id));
        let tl = format!("data/hd/character/enemy/{dir}/animation/combined.timelines");
        let clip = mode.clip().to_owned();
        // First frame loads the document (due then answers nothing); the duration follows once loaded.
        let d = clip_dur(&s.footprints, &tl, &clip).unwrap_or(0.0);
        let t = drawn_t(mode, clip_t, d);
        let due = due(&mut s.footprints, root, (MONSTER, id), &tl, &[(clip, t, d, mode.looped())], dt);
        if registered.insert(monstats.clone()) {
            if let Some(bones) = bones(&s.footprints, &tl).filter(|b| !b.is_empty()) {
                crate::map_monfx_bones::add_wanted_bones(&monstats, &bones);
            }
        }
        if due.is_empty() || d <= 0.0 {
            continue;
        }
        preload(&mut s.footprints, root, at);
        let point = |bone: &str| crate::map_monfx_bones::bone_world(id, bone).map(|bw| [bw[12], at[1], bw[14]]);
        spawn(s, root, &format!("monster {monstats}"), at, [facing.cos(), 0.0, facing.sin()], due, shaped_player(id).map_or(0, &mask), &point);
    }
    s.footprints.prev.retain(|k, _| k.0 == AVATAR || keep.contains(k));
}

/// The first footprint plan is bound in the installed cast effect state (test drivers wait for it).
pub fn footprint_plan_ready() -> bool {
    crate::map_particles::cast::plan_ready(KEY_BASE)
}

/// Play report receipt.
pub fn footprint_report() -> Value {
    let (live, pending, bytes, failures) = layers::stats();
    with_state(|st| serde_json::json!({
        "on": on(), "offSwitch": OFF_ENV, "spawned": st.spawned, "byProgram": st.by_program, "eventsByClip": st.by_clip,
        "bySource": st.by_source, "groundFormMaxErrHd": st.ground_form_err, "groundFormChecks": st.ground_form_n, "noFootprintEntry": st.no_entry, "noLayerMap": st.no_layer, "noBonePose": st.no_bone, "startFailures": st.failures,
        "layerMaps": {"live": live, "pending": pending, "bytes": bytes, "decodeFailures": failures}, "policy": POLICY,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_game(rel: &str) -> std::result::Result<Vec<u8>, String> {
        let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    fn json(rel: &str) -> Value {
        let b = read_game(rel).unwrap();
        serde_json::from_slice(b.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(&b)).unwrap()
    }

    #[test]
    fn chronicle_footsteps_are_additive_and_only_use_bit_zero() {
        for mask in 0..=u8::MAX {
            let extra = if mask & 1 != 0 { vec![CHRONICLE] } else { vec![] };
            assert_eq!(step_programs(None, mask).collect::<Vec<_>>(), extra);
            let mut expected = vec!["surface.particles"];
            expected.extend(extra);
            assert_eq!(step_programs(Some("surface.particles".into()), mask).collect::<Vec<_>>(), expected);
        }
    }

    #[cfg(feature = "map-shadow")]
    #[test]
    fn chronicle_matches_only_player_forms_in_external_units() {
        use crate::map_external_units::external_id;
        let shape = crate::shapeshift::shape_key(7);
        let monster = crate::world_frame::server_key(1, 7).unwrap();
        assert_eq!(shaped_player(external_id(shape).unwrap()), Some(7));
        assert_eq!(shaped_player(external_id(monster).unwrap()), None);
        assert_eq!(shaped_player(shape), None);
    }

    /// Key building: Category + "_" + material, case kept; empty material has no key.
    #[test]
    fn keys_are_case_sensitive() {
        let t: BTreeMap<String, String> = [("Biped_Wet".to_string(), "wet.particles".to_string()), ("Biped_HardPathDirt".into(), "dirt.particles".into())].into();
        let look = |vfx: &str| footprint_key("Biped", vfx).and_then(|k| t.get(&k).cloned());
        assert_eq!(look("Wet").as_deref(), Some("wet.particles"));
        assert_eq!(look("wet"), None, "lower-case wet has no entry");
        assert_eq!(look("grass"), None);
        assert_eq!(look(""), None);
        assert_eq!(look("HardPathDirt").as_deref(), Some("dirt.particles"));
    }

    /// Event passing: within a clip, across the loop end, a fresh clip from 0, a mid-phase entry only the elapsed part.
    #[test]
    fn event_windows() {
        let w = clip_windows(Some(0.10), 0.20, 0.5333, true, Some(0.1));
        assert!(in_windows(&w, 0.15) && !in_windows(&w, 0.40));
        let w = clip_windows(Some(0.50), 0.05, 0.5333, true, Some(0.1));
        assert!(!in_windows(&w, 0.40) && in_windows(&w, 0.52) && in_windows(&w, 0.0));
        let w = clip_windows(None, 0.20, 0.5333, true, Some(0.02));
        assert!(!in_windows(&w, 0.15) && in_windows(&w, 0.19), "mid-phase entry: only the elapsed part");
        let w = clip_windows(None, 0.03, 0.5333, true, Some(0.03));
        assert!(in_windows(&w, 0.0));
        assert!(clip_windows(Some(0.2), 0.2, 0.5, true, Some(0.0)).is_empty(), "paused clock fires nothing");
    }

    /// The spawn point: the bone's model x / z through the unit world, y on the unit's plane.
    #[test]
    fn spawn_point_projects_the_foot() {
        let (s, c) = (std::f32::consts::FRAC_PI_2.sin(), std::f32::consts::FRAC_PI_2.cos());
        // row-vector yaw 90 deg about y, then translate (100, 5, 200)
        let w = [c, 0.0, -s, 0.0, 0.0, 1.0, 0.0, 0.0, s, 0.0, c, 0.0, 100.0, 5.0, 200.0, 1.0];
        let mut b = [0f32; 16];
        (b[0], b[5], b[10], b[15]) = (1.0, 1.0, 1.0, 1.0);
        (b[12], b[13], b[14]) = (0.3, 0.9, 0.0);
        let p = spawn_point(&b, &w);
        assert!((p[0] - 100.0).abs() < 1e-5 && (p[1] - 5.0).abs() < 1e-5 && (p[2] - 199.7).abs() < 1e-5, "{p:?}");
    }

    /// Installed data: the footprint table, the Act I outdoors layer materials and the Sorceress walk / run events.
    #[test]
    #[ignore = "needs the installed game files (D2R_GAME_FILES)"]
    fn installed_footprint_chain() {
        let _ = d2r_assets::gamefiles::init_from_env();
        let table = footprint_table(&json(DECALS));
        assert_eq!(table.get("Biped_HardPathDirt").map(String::as_str), Some("data/hd/vfx/particles/character/common/FX_HardPathDirt_Footprint.particles"));
        assert_eq!(table.get("Biped_Wet").map(String::as_str), Some("data/hd/vfx/particles/character/common/FX_Wet_Footprint.particles"));
        assert_eq!(table.len(), 18);
        let vfx = biome_vfx(&json("data/hd/env/biome/act1_outdoors.json")).unwrap();
        let program = |layer: usize| footprint_key("Biped", &vfx[layer]).and_then(|k| table.get(&k).cloned());
        let mapped: Vec<(usize, Option<String>)> = (0..vfx.len()).map(|l| (l, program(l).map(|p| p.rsplit('/').next().unwrap().to_string()))).collect();
        println!("act1_outdoors layer -> footprint program: {mapped:?}");
        assert_eq!(program(0).as_deref(), Some("data/hd/vfx/particles/character/common/FX_HardPathDirt_Footprint.particles"), "path layer");
        assert_eq!(program(3).as_deref(), Some("data/hd/vfx/particles/character/common/FX_Wet_Footprint.particles"), "mud layer");
        for grass in [5, 6, 7] {
            assert_eq!(program(grass), None, "grass layer {grass} has no footprint");
        }
        let steps = clip_steps(&json(&timelines_of("data/hd/character/player/sorceress.json")));
        let times = |c: &str| steps[c].0.iter().map(|e| ((e.time * 1000.0).round() / 1000.0, e.bone.clone())).collect::<Vec<_>>();
        assert_eq!(times("hth_walk"), vec![(0.15, "L_Foot".into()), (0.4, "R_Foot".into())]);
        assert_eq!(times("hth_run"), vec![(0.275, "L_Foot".into()), (0.55, "R_Foot".into())]);
        assert!(steps.values().flat_map(|s| &s.0).all(|e| e.category == "Biped" && !e.attach), "every Sorceress footprint is Biped, not attached");
        let plans = plans(&read_game, false);
        assert_eq!(plans.len(), 10);
        let (key, extra) = plans.last().unwrap();
        assert_eq!(*key, KEY_BASE + 9);
        assert_eq!(extra.as_ref().unwrap().program, CHRONICLE);
        let bytes = read_game(CHRONICLE).unwrap();
        assert!(d2r_particles::pvm::EffectProgram::bind(&bytes).is_ok());
        assert!(plans.iter().all(|(_, p)| p.is_ok()));
    }

    /// Installed data: the external-unit branch of `units` on the only kinds with footprint events
    /// (wolf / bear, the Druid shape form models; d2r-client's Cows load withholds them, so no GPU run exists):
    /// monsters.json dir, the drawn walk / run clock over two loops at 60 fps fires every event of the clip once per
    /// loop, the foot bones the monfx store is asked for, and a table key for the camp dirt path.
    #[test]
    #[ignore = "needs the installed game files (D2R_GAME_FILES)"]
    fn installed_external_monster_tracks() {
        use crate::map_units::UnitMode as U;
        let _ = d2r_assets::gamefiles::init_from_env();
        let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let table = footprint_table(&json(DECALS));
        with_state(|st| st.table = table.clone());
        let mut movement = Movement::default();
        let dirs = hd_dirs(&json("data/hd/character/monsters.json")).unwrap();
        for (i, (m, category, bones)) in [("wolf", "Biped", ["L_Foot", "R_Foot"]), ("bear", "Tentacle", ["L_Leg_Foot", "R_Leg_Foot"])].into_iter().enumerate() {
            let dir = dirs.get(m).unwrap_or_else(|| panic!("{m} not in monsters.json"));
            let tl = format!("data/hd/character/enemy/{dir}/animation/combined.timelines");
            // First call loads the document (no events until it is ready).
            let id = crate::map_external_units::external_id(1306 + i as u64).unwrap();
            let t0 = std::time::Instant::now();
            while clip_dur(&movement, &tl, "walk").is_none() {
                assert!(due(&mut movement, &root, (MONSTER, id), &tl, &[("walk".into(), 0.0, 0.0, true)], 0.0).is_empty());
                assert!(t0.elapsed().as_secs() < 30, "{tl} did not load");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert_eq!(super::bones(&movement, &tl).unwrap(), bones.map(String::from).to_vec(), "{m} foot bones");
            for mode in [U::Walk, U::Run] {
                let clip = mode.clip();
                let d = clip_dur(&movement, &tl, clip).unwrap_or_else(|| panic!("{m} {clip}: no footprint events"));
                let per_loop = ready(&movement.timelines[&tl]).unwrap().unwrap()[clip].0.len();
                movement.prev.remove(&(MONSTER, id));
                let (dt, mut clip_t, mut fired) = (1.0 / 60.0, 0.0f32, Vec::new());
                // The unit enters the mode at clip time 0, then the supplier clock runs two loops.
                while clip_t < 2.0 * d - 1e-3 {
                    let t = drawn_t(mode, clip_t, d);
                    fired.extend(due(&mut movement, &root, (MONSTER, id), &tl, &[(clip.into(), t, d, mode.looped())], dt));
                    clip_t += dt;
                }
                println!("FOOT external {m} ({dir}) {clip}: duration {d:.3} s, {per_loop} events per loop, fired {:?}", fired.iter().map(|f| (f.3.time, f.3.bone.clone())).collect::<Vec<_>>());
                assert_eq!(fired.len(), 2 * per_loop, "{m} {clip}: every event once per loop");
                assert!(fired.iter().all(|f| f.3.category == category && bones.contains(&f.3.bone.as_str())), "{m} {clip}");
                assert!(footprint_key(category, "HardPathDirt").is_some_and(|k| table.contains_key(&k)), "{category}_HardPathDirt has a program");
            }
        }
        // Drawn clock rule (Cows stage): corpse 0, looped wrap, one-shot clamp.
        assert_eq!(drawn_t(U::Dead, 3.0, 1.0), 0.0);
        assert!((drawn_t(U::Walk, 2.25, 1.0) - 0.25).abs() < 1e-5);
        assert!(drawn_t(U::Attack1, 2.25, 1.0) < 1.0);
    }

    /// Installed data (root 2026-11-29): every player class and every monster / npc entity of `monsters.json` with
    /// `SpawnFootprint` events (category, bones, count), and that each category has table keys. Prints the list.
    #[test]
    #[ignore = "needs the installed game files (D2R_GAME_FILES)"]
    fn installed_unit_footprint_events() {
        let _ = d2r_assets::gamefiles::init_from_env();
        let table = footprint_table(&json(DECALS));
        let monsters = json("data/hd/character/monsters.json");
        let mut dirs: Vec<String> = monsters.as_object().unwrap().values().filter_map(|v| v.as_str().map(str::to_string)).collect();
        dirs.sort();
        dirs.dedup();
        let mut found: BTreeMap<String, (BTreeMap<(String, String), usize>, usize)> = BTreeMap::new();
        let mut unreadable = 0;
        let mut feetish: std::collections::BTreeSet<String> = Default::default();
        let mut census: BTreeMap<String, (usize, std::collections::BTreeSet<String>, std::collections::BTreeSet<String>)> = BTreeMap::new();
        let paths = ["amazon", "sorceress", "necromancer", "paladin", "barbarian", "druid", "assassin", "warlock"].iter()
            .map(|c| format!("data/hd/character/player/{c}/animation/combined.timelines"))
            .chain(dirs.iter().flat_map(|d| ["enemy", "npc"].map(|k| format!("data/hd/character/{k}/{d}/animation/combined.timelines"))));
        for path in paths {
            let Ok(b) = read_game(&path) else {
                unreadable += 1;
                continue;
            };
            let b = b.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(&b);
            let Ok(v) = serde_json::from_slice::<Value>(b) else { continue };
            // Census of every event type (root 2026-11-29: does any unit carry footprints under another event name?).
            for t in v["timelines"].as_object().into_iter().flat_map(|o| o.values()) {
                for e in t["animationEvents"].as_array().into_iter().flatten() {
                    let ty = e["type"].as_str().unwrap_or("?").to_string();
                    let c = census.entry(ty).or_default();
                    c.0 += 1;
                    c.1.insert(path.clone());
                    for x in e["eventParams"].as_array().into_iter().flatten() {
                        if let Some(n) = x["parameterName"].as_str() {
                            c.2.insert(n.to_string());
                        }
                        // Any other event that names a foot bone or a step / dust / print file (footprints under
                        // another event name).
                        if let Some(val) = x["value"].as_str() {
                            let l = val.to_ascii_lowercase();
                            if e["type"].as_str() != Some("SpawnFootprint") && ["foot", "step", "dust", "print", "ankle"].iter().any(|k| l.contains(k)) {
                                feetish.insert(format!("{} {}={val} ({})", e["type"].as_str().unwrap_or("?"), x["parameterName"].as_str().unwrap_or("?"), path.rsplit('/').nth(2).unwrap_or("?")));
                            }
                        }
                    }
                }
            }
            let steps = clip_steps(&v);
            let mut per: BTreeMap<(String, String), usize> = BTreeMap::new();
            for (evs, _) in steps.values() {
                for e in evs {
                    *per.entry((e.category.clone(), e.bone.clone())).or_default() += 1;
                    assert!(!e.attach, "{path}: attachToEntity true");
                }
            }
            if !per.is_empty() {
                found.insert(path.clone(), (per, steps.len()));
            }
        }
        for (path, (per, clips)) in &found {
            println!("FOOT units {path}: {clips} clips, {per:?}");
        }
        println!("FOOT units: {} of {} monster/npc dirs (+8 classes) carry SpawnFootprint; {unreadable} paths absent", found.len(), dirs.len());
        for (ty, (n, files, params)) in &census {
            let sample: Vec<&String> = files.iter().take(4).collect();
            println!("FOOT census event {ty}: {n} events in {} timelines, params {params:?}, e.g. {sample:?}", files.len());
        }
        for f in &feetish {
            println!("FOOT census feet-like {f}");
        }
        let cats: std::collections::BTreeSet<&String> = found.values().flat_map(|(p, _)| p.keys().map(|k| &k.0)).collect();
        for c in cats {
            assert!(table.keys().any(|k| k.starts_with(&format!("{c}_"))), "category {c} has no footprint key");
        }
        assert!(found.contains_key("data/hd/character/enemy/wolf/animation/combined.timelines"));
        assert!(found.contains_key("data/hd/character/enemy/bear/animation/combined.timelines"));
    }
}
