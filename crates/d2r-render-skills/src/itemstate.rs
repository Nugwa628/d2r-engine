//! itemstate (clientgrass round 1317c: NET.client-fullset-glow, NET.client-shapeshift-draw.trangoul-vampire):
//! the states.txt overlays of the item-granted states on the players of the connected client. Two states qualify:
//! the full class-set glow `fullsetgeneric` and Trang-Oul's `monsterset`.
//!
//! SOURCES:
//! - Installed sets.txt: the full-set bonus `state` property (FCode / FParam). It names `fullsetgeneric` for
//!   Aldur's Watchtower, Immortal King, Tal Rasha's Wrappings, Griswold's Legacy, M'avina's Battle Hymn and Horazon's
//!   Splendor, and `monsterset` for Trang-Oul's Avatar. Natalya's Odium names no state.
//!   - setitems.txt, uniqueitems.txt and runes.txt name no `state` property.
//!   - No skills.txt state column names either state.
//! - Installed states.txt:
//!   - 175 `fullsetgeneric`: overlay1 `aura_fanatic`, noclear.
//!   - 176 `monsterset`: castoverlay `fire_cast_2`, disguise, gfxtype 1, gfxclass 135 = monstats `vampire5` (HD dir
//!     `vampire1`, the Durance of Hate vampire model; drawn by shapeshift).
//! - overlay.txt and the HD overlay definition (`data/hd/overlays/<Character>/<overlay>.json`, the castoverlay
//!   folder rule) give one program each:
//!   - `aura_fanatic`: `data/hd/vfx/particles/overlays/paladin/aura_fanatic/aura_fanatic.particles`
//!     (wiki Class set character glow: the source association and two native previews);
//!   - `fire_cast_2`: the Sorceress fire cast overlay.
//! - redivivus `44edd32` (legacy code reconstruction of the 1.14d client):
//!   - `Unit/PlrSkills.cpp` `STATES_SetStateOnUnit` sets the state and calls `STATES_AddStateOverlays`.
//!   - `STATES_AddStateOverlays`:
//!     - a state with `nooverlays` adds none;
//!     - a castoverlay is added as type 4, carrying overlay1 and overlay2;
//!     - without a castoverlay, overlay1 and overlay2 are added as type 3 (a loop).
//!     - overlay3 and overlay4 are not added here.
//!   - `Engine/Gfx.cpp` overlay tick: a type-4 overlay that reaches its last frame is removed and adds its two carried
//!     overlays as type 3; a type-3 overlay wraps.
//!     - The frame counter advances `AnimRate << 4` per game tick (`GFX_AddOverlayToUnit`).
//!     - HYPOTHESIS: the end is `Frames << 8` (`GFXUTIL_GetOverlayFrameDelay` is not in the reconstruction). One cast
//!       overlay then lasts `Frames * 16 / AnimRate` game ticks at 25 Hz ([`anim_s`]; fire_cast_2: 16 frames at
//!       rate 16 = 0.64 s).
//!   - `PLRSKILLS_RemoveStateFromUnit`: adds the `removerlay` and removes overlay1 / overlay2.
//!
//! PORT (connected client; the server owns the states, so this only presents the d2r-client state facts):
//! - **States.** The player state sets come from `shapeshift::player_states` (0xA7..0xAA facts).
//! - **Lifecycle per player and state.**
//!   - A state the player did not hold last frame starts: its castoverlay runs for [`anim_s`], then plays to its
//!     own end; its overlay1 / overlay2 start when that time has passed, or at once without a castoverlay.
//!   - A held state keeps its loops. They follow the owner every frame.
//!   - A state that ends stops its loops and plays its removerlay once. A loop whose program's `hardKillOnDestroy`
//!     is false stops softly (born particles run out, the sorccold rule); otherwise it is cut.
//!   - An owner that is no longer drawn cuts its overlays. When it is drawn again its states start anew. The classic
//!     client also adds a unit's states through `STATES_SetStateOnUnit` when the unit comes into view (0xAA).
//! - **Owner** ([`owners`]), first match:
//!   - a shape-shifted player's form unit (`shapeshift::shape_key` in the external store);
//!   - an others actor (other players and the local hero of every class that path draws);
//!   - the local Sorceress avatar, when the client draws her through `set_player`.
//! - **Placement (port choice).**
//!   - The overlay is placed at the owner's ground root with the overlay definition's entity offset.
//!   - It turns about +Y with the owner (the buff `Follow` convention).
//!   - It is drawn through the equipment effect path (`CastFx::equipment_fx`, as the Holy Shield part).
//!
//! NOT COVERED (UNRESOLVED):
//! - The linked-state rule of `STATES_AddStateOverlays` (a hide-aura state suppresses the castoverlay).
//! - The restart on a refresh. A state message for a held state re-adds its overlays (`GFX_AddOverlayToUnit` first
//!   removes the same overlay id); the client's state set does not show a refresh.
//! - Monster owners: monsters with monstats2 `noOvly` take none. Only player units are handled here.
//! - The Trang-Oul vampire glow the user saw (2026-11-29). The installed `monsterset` row names no loop overlay, only
//!   the castoverlay. The vampire monstats2 row has `Light` 3 with light-r 255 / light-g 138; whether D2R lights the
//!   form from it is UNRESOLVED (capture request SHAPE-C2 on the wiki page).
//!
//! Off switch: `D2R_CLIENT_ITEMSTATE=0`. New work; human approval none.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};

use crate::map_particles::cast::{tsv_rows, MissilePlan, Read};
use crate::map_particles::entity_vfx::{self, EntityVfx};

/// Off switch (module notes). ON by default.
pub const ENV: &str = "D2R_CLIENT_ITEMSTATE";
/// The cast plan keys of the item-state programs (one per program).
pub const KEY_BASE: u32 = 0x1317_5000;
/// The classic game tick (25 Hz).
pub const TICK_S: f32 = 1.0 / 25.0;

pub const STATES: &str = "data/global/excel/states.txt";
pub const OVERLAY: &str = "data/global/excel/overlay.txt";
pub const SKILLS: &str = "data/global/excel/skills.txt";
/// The item tables whose `state` property grants a state.
pub const ITEM_TABLES: [&str; 4] = ["data/global/excel/sets.txt", "data/global/excel/setitems.txt", "data/global/excel/uniqueitems.txt", "data/global/excel/runes.txt"];

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var(ENV).map_or(true, |v| v.trim() != "0"))
}

/// One overlay of an item state.
#[derive(Clone, Debug, PartialEq)]
pub struct Overlay {
    pub name: String,
    pub definition: String,
    pub program: String,
    /// The definition's entity offset.
    pub offset: [f32; 3],
    pub hard_kill: bool,
    /// The classic overlay length ([`anim_s`]).
    pub anim_s: f32,
    pub(crate) programs: Vec<EntityVfx>,
}

impl Overlay {
    fn resolved_programs(&self) -> Vec<EntityVfx> {
        if !self.programs.is_empty() {
            return self.programs.clone();
        }
        vec![EntityVfx {
            entity: String::new(),
            program: self.program.clone(),
            offset: self.offset,
            scale: 1.0,
            track: None,
            hard_kill: self.hard_kill,
        }]
    }
}

/// One item-granted state and its overlays.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemState {
    pub state: u16,
    pub name: String,
    /// The items that grant it (`table: row name`).
    pub sources: Vec<String>,
    pub cast: Option<Overlay>,
    /// overlay1, overlay2 (as `STATES_AddStateOverlays`).
    pub loops: Vec<Overlay>,
    pub remove: Option<Overlay>,
    /// Overlays named by the row that did not resolve to a program.
    pub missing: Vec<String>,
}

/// The classic length of one overlay pass (module notes, HYPOTHESIS end `Frames << 8`): `Frames * 16 / AnimRate`
/// game ticks.
pub fn anim_s(frames: u32, anim_rate: u32) -> f32 {
    if anim_rate == 0 {
        return 0.0;
    }
    (frames as f32 * 16.0 / anim_rate as f32) * TICK_S
}

fn cell<'a>(r: &'a BTreeMap<String, String>, k: &str) -> &'a str {
    r.get(k).map_or("", |v| v.trim())
}

/// The states named by an item `state` property, with the granting rows. A property column is any column whose
/// value is `state`; its parameter is the column of the same name with `Code` / `code` / `prop` / `Prop` replaced by
/// `Param` / `param` / `par` / `Par` (sets.txt FCode5 / FParam5, uniqueitems prop1 / par1, runes T1Code1 / T1Param1).
pub fn item_state_names(tables: &[(&str, Vec<BTreeMap<String, String>>)]) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (table, rows) in tables {
        for r in rows {
            for (k, v) in r {
                if !v.trim().eq_ignore_ascii_case("state") {
                    continue;
                }
                let params = [k.replace("Code", "Param"), k.replace("code", "param"), k.replace("prop", "par"), k.replace("Prop", "Par")];
                let Some(p) = params.iter().filter(|p| *p != k).find_map(|p| r.get(p.as_str()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())) else { continue };
                let who = ["index", "name", "Name", "*name", "Rune Name"].iter().map(|c| cell(r, c)).find(|c| !c.is_empty()).unwrap_or("?");
                let e = out.entry(p.to_ascii_lowercase()).or_default();
                let tag = format!("{}: {who}", table.rsplit('/').next().unwrap_or(table));
                if !e.contains(&tag) {
                    e.push(tag);
                }
            }
        }
    }
    out
}

/// An overlay.txt overlay by name -> its HD definition (Character folder) -> its resolved programs and classic length.
pub fn overlay(read: Read, name: &str, overlays: &[BTreeMap<String, String>]) -> Result<Overlay, String> {
    let o = overlays.iter().find(|r| cell(r, "overlay").eq_ignore_ascii_case(name)).ok_or(format!("overlay {name}: overlay.txt has no row"))?;
    let ch = cell(o, "Character");
    if ch.is_empty() {
        return Err(format!("overlay {name}: overlay.txt row has no Character folder"));
    }
    let (definition, def) = entity_vfx::load_overlay_json(read, ch, name)?;
    let mut programs = crate::map_particles::castapi::castoverlay::overlay_programs_for_skill(&def, &definition, None).map(|(p, _)| p)?;
    for vfx in &mut programs {
        vfx.program = vfx.program.to_ascii_lowercase();
    }
    let first = &programs[0];
    let n = |k: &str| cell(o, k).parse::<u32>().unwrap_or(0);
    Ok(Overlay {
        name: name.to_string(),
        definition,
        program: first.program.clone(),
        offset: first.offset,
        hard_kill: first.hard_kill,
        anim_s: anim_s(n("*Frames"), n("AnimRate")),
        programs,
    })
}

/// The item-granted states of the installed tables (module notes): a state named by an item `state` property and
/// by no skills.txt state column, with its states.txt castoverlay, overlay1 / overlay2 and removerlay.
pub fn item_states(read: Read) -> Result<Vec<ItemState>, String> {
    let rows = |p: &str| read(p).map(|b| tsv_rows(&b).iter().cloned().collect::<Vec<_>>());
    let states = rows(STATES)?;
    let overlays = rows(OVERLAY)?;
    let skills = rows(SKILLS)?;
    let tables: Vec<(&str, Vec<BTreeMap<String, String>>)> = ITEM_TABLES.iter().filter_map(|t| rows(t).ok().map(|r| (*t, r))).collect();
    let skill_states: BTreeSet<String> = skills.iter().flat_map(|r| r.iter().filter(|(k, v)| k.to_ascii_lowercase().contains("state") && !v.trim().is_empty()).map(|(_, v)| v.trim().to_ascii_lowercase())).collect();
    let mut out = Vec::new();
    for (name, sources) in item_state_names(&tables) {
        if skill_states.contains(&name) {
            continue;
        }
        let Some((i, r)) = states.iter().enumerate().find(|(_, r)| cell(r, "state").eq_ignore_ascii_case(&name)) else { continue };
        let Ok(state) = u16::try_from(i) else { continue };
        let mut s = ItemState { state, name: cell(r, "state").to_string(), sources, cast: None, loops: Vec::new(), remove: None, missing: Vec::new() };
        if cell(r, "nooverlays") == "1" {
            out.push(s);
            continue;
        }
        let mut get = |col: &str| -> Option<Overlay> {
            let n = cell(r, col);
            if n.is_empty() {
                return None;
            }
            overlay(read, n, &overlays).map_err(|e| s.missing.push(format!("{col} {e}"))).ok()
        };
        let cast = get("castoverlay");
        let loops: Vec<Overlay> = ["overlay1", "overlay2"].iter().filter_map(|c| get(c)).collect();
        let remove = get("removerlay");
        (s.cast, s.loops, s.remove) = (cast, loops, remove);
        out.push(s);
    }
    Ok(out)
}

/// The cast plans of the item-state programs (cast HOOK: packed and bound with the other plans).
pub fn plans(read: Read, print: bool) -> Vec<(u32, std::result::Result<MissilePlan, String>)> {
    if !on() {
        return Vec::new();
    }
    let states = match item_states(read) {
        Ok(s) => s,
        Err(e) => {
            if print {
                println!("906 itemstate WITHHELD (tables: {e})");
            }
            return Vec::new();
        }
    };
    let mut programs: Vec<String> = Vec::new();
    for s in &states {
        for o in s.cast.iter().chain(&s.loops).chain(&s.remove) {
            for vfx in o.resolved_programs() {
                crate::map_particles::castapi::state::note_hard_kill(&vfx.program, vfx.hard_kill);
                if !programs.contains(&vfx.program) {
                    programs.push(vfx.program);
                }
            }
        }
        if print {
            println!("906 itemstate state {} {} (from {}): castoverlay {} loops {:?} removerlay {}; missing {:?}", s.state, s.name, s.sources.join(", "),
                s.cast.as_ref().map_or("none".into(), |o| format!("{} -> {} ({:.2} s)", o.name, o.program, o.anim_s)), s.loops.iter().map(|o| format!("{} -> {}", o.name, o.program)).collect::<Vec<_>>(),
                s.remove.as_ref().map_or("none".into(), |o| format!("{} -> {}", o.name, o.program)), s.missing);
        }
    }
    programs.iter().enumerate().map(|(i, p)| {
        let key = KEY_BASE + i as u32;
        (key, Ok(crate::map_particles::castapi::diabclip::clip_plan(key, "itemstate", p, 1.0)))
    }).collect()
}

/// The prepared cast pack key part (cast HOOK): the pack holds the item state programs while this is on.
pub fn params() -> &'static str {
    if on() { " itemstate" } else { "" }
}

/// A plan key of this module.
pub fn is_key(key: u32) -> bool {
    (KEY_BASE..KEY_BASE + 0x100).contains(&key)
}

/// One drawn owner this frame: the ground root and the yaw about +Y (`Follow` convention: heading (sin, 0, cos)).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnerPose {
    pub id: u32,
    pub at: [f32; 3],
    pub yaw: f32,
}

/// Which overlay of a state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    Cast,
    Loop(u8),
    Remove,
}

/// One step of the lifecycle ([`plan_frame`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Start `overlay` on the owner: `running_s` of isRunning (infinite for a loop), then to its own end.
    Start { player: u32, state: u16, slot: Slot, overlay: Overlay, at: [f32; 3], yaw: f32, running_s: f32 },
    /// End a running loop: cut (hardKillOnDestroy) or a soft stop.
    End { player: u32, state: u16, slot: Slot, cut: bool },
}

/// One player's held item states: state -> (seconds held, loops started).
#[derive(Clone, Debug, Default)]
pub struct Held {
    pub states: BTreeMap<u16, (f32, bool)>,
    pub last: Option<OwnerPose>,
}

/// The lifecycle of one frame (module notes): `tracks` = last frame's held item states per player, `table` the item
/// states, `states` this frame's player state sets, `owners` the drawn owners.
pub fn plan_frame(tracks: &mut BTreeMap<u32, Held>, table: &[ItemState], states: &BTreeMap<u32, BTreeSet<u16>>, owners: &[OwnerPose], dt: f32) -> Vec<Act> {
    let mut acts = Vec::new();
    let by_state: BTreeMap<u16, &ItemState> = table.iter().map(|s| (s.state, s)).collect();
    let owner_of: BTreeMap<u32, OwnerPose> = owners.iter().map(|o| (o.id, *o)).collect();
    let end_loops = |acts: &mut Vec<Act>, player: u32, s: &ItemState, started: bool, cut_all: bool| {
        if started {
            for (i, o) in s.loops.iter().enumerate() {
                acts.push(Act::End { player, state: s.state, slot: Slot::Loop(i as u8), cut: cut_all || o.resolved_programs().iter().all(|p| p.hard_kill) });
            }
        }
    };
    // Players no longer drawn: their overlays are cut; they start anew when drawn again.
    let gone: Vec<u32> = tracks.keys().copied().filter(|id| !owner_of.contains_key(id)).collect();
    for id in gone {
        if let Some(h) = tracks.remove(&id) {
            for (state, (_, started)) in h.states {
                if let Some(s) = by_state.get(&state) {
                    end_loops(&mut acts, id, s, started, true);
                }
            }
        }
    }
    for o in owners {
        let held_now: BTreeSet<u16> = states.get(&o.id).map(|s| s.iter().copied().filter(|st| by_state.contains_key(st)).collect()).unwrap_or_default();
        let h = tracks.entry(o.id).or_default();
        // Ended states: the loops stop, the removerlay plays once at the owner.
        let ended: Vec<u16> = h.states.keys().copied().filter(|st| !held_now.contains(st)).collect();
        for st in ended {
            let (_, started) = h.states.remove(&st).unwrap_or_default();
            let s = by_state[&st];
            end_loops(&mut acts, o.id, s, started, false);
            if let Some(r) = &s.remove {
                acts.push(Act::Start { player: o.id, state: st, slot: Slot::Remove, overlay: r.clone(), at: o.at, yaw: o.yaw, running_s: r.anim_s });
            }
        }
        for st in held_now {
            let s = by_state[&st];
            let entry = h.states.entry(st);
            let fresh = matches!(entry, std::collections::btree_map::Entry::Vacant(_));
            let (age, started) = entry.or_insert((0.0, false));
            if fresh {
                if let Some(c) = &s.cast {
                    acts.push(Act::Start { player: o.id, state: st, slot: Slot::Cast, overlay: c.clone(), at: o.at, yaw: o.yaw, running_s: c.anim_s });
                }
            } else {
                *age += dt;
            }
            let cast_s = s.cast.as_ref().map_or(0.0, |c| c.anim_s);
            if !*started && *age >= cast_s {
                *started = true;
                for (i, l) in s.loops.iter().enumerate() {
                    acts.push(Act::Start { player: o.id, state: st, slot: Slot::Loop(i as u8), overlay: l.clone(), at: o.at, yaw: o.yaw, running_s: f32::INFINITY });
                }
            }
        }
        h.last = Some(*o);
        if h.states.is_empty() {
            tracks.remove(&o.id);
        }
    }
    acts
}

// ---------------------------------------------------------------------------------------------------------------
// Runtime (connected client and the mini scene)
// ---------------------------------------------------------------------------------------------------------------

/// The owner pose an overlay follows.
struct Follow {
    anchor: [f32; 3],
    pose: Mutex<([f32; 3], f32)>,
    scale: f32,
}

impl crate::map_particles::castapi::EffectMotion for Follow {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let (at, yaw) = *self.pose.lock().unwrap_or_else(|e| e.into_inner());
        (std::array::from_fn(|j| at[j] - self.anchor[j]), [yaw.sin(), 0.0, yaw.cos()])
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn scale_at(&self, _t: f32) -> f32 {
        self.scale
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        let (s, c) = (self.pose.lock().unwrap_or_else(|e| e.into_inner()).1 * 0.5).sin_cos();
        Some([0.0, s, 0.0, c])
    }
    fn warps_with_player(&self) -> bool {
        true
    }
    fn tick_cull_safe(&self) -> bool {
        true
    }
}

struct Live {
    key: (u32, u16, Slot),
    serial: u64,
    follow: Arc<Follow>,
    hard_kill: bool,
}

#[derive(Default)]
struct Run {
    table: Option<Result<Arc<Vec<ItemState>>, String>>,
    loading: Option<crate::host_jobs::Job<Result<Vec<ItemState>, String>>>,
    tracks: BTreeMap<u32, Held>,
    live: Vec<Live>,
    started: BTreeMap<String, u64>,
    ended: u64,
    failures: BTreeMap<String, u64>,
    noted: BTreeSet<String>,
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);

pub fn discard_pending() {
    if let Some(state) = RUN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        state.loading.take();
    }
}

fn with_run<R>(f: impl FnOnce(&mut Run) -> R) -> R {
    let mut g = RUN.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Run::default))
}

fn note(r: &mut Run, line: String) {
    if r.noted.insert(line.clone()) {
        println!("world itemstate: {line}");
    }
}

/// The table, read on a thread on first ask (never blocks). `root`: the install root (`.local/extracted` below).
fn table(r: &mut Run, root: &std::path::Path) -> Option<Arc<Vec<ItemState>>> {
    if r.table.is_none() {
        match r.loading.take() {
            None => {
                let legacy = root.join(".local/extracted");
                r.loading = crate::host_jobs::Builder::new()
                    .name("itemstate tables".into())
                    .spawn(move || item_states(&|rel: &str| d2r_assets::gamefiles::read_under(&legacy, rel).map_err(|e| format!("{rel}: {e}"))))
                    .ok();
                if r.loading.is_none() {
                    r.table = Some(Err("table thread did not start".into()));
                }
            }
            Some(j) if j.is_finished() => {
                let t = j.join().unwrap_or_else(|_| Err("table thread panicked".into()));
                match &t {
                    Ok(t) => println!("world itemstate: item states {:?}", t.iter().map(|s| (s.state, s.name.as_str(), s.cast.as_ref().map(|o| o.name.as_str()), s.loops.iter().map(|o| o.name.as_str()).collect::<Vec<_>>())).collect::<Vec<_>>()),
                    Err(e) => println!("world itemstate WITHHELD (tables: {e})"),
                }
                r.table = Some(t.map(Arc::new));
            }
            Some(j) => r.loading = Some(j),
        }
    }
    r.table.as_ref()?.as_ref().ok().cloned()
}

/// The drawn owners of this frame (module notes, first match): shape form units, others actors, the local
/// avatar `local` (player id, actor) when the client draws it.
pub fn owners(others: Option<&crate::world_host::others::Others>, local: Option<(u32, &crate::map_actor::PlayerActor)>, players: impl IntoIterator<Item = u32>) -> Vec<OwnerPose> {
    let mut out: Vec<OwnerPose> = Vec::new();
    let mut seen = BTreeSet::new();
    for id in players {
        let shaped = crate::map_external_units::with_external_units(|e| e.get(crate::shapeshift::shape_key(id)).map(|u| (u.pos, u.facing)));
        if let Some((pos, facing)) = shaped {
            // The form's facing is a direction angle in XZ: heading (cos f, 0, sin f) = (sin yaw, 0, cos yaw).
            let f = facing.unwrap_or(0.0);
            out.push(OwnerPose { id, at: pos, yaw: f.cos().atan2(f.sin()) });
            seen.insert(id);
        }
    }
    if let Some(o) = others {
        for (id, a) in o.actors() {
            if seen.insert(id) {
                out.push(OwnerPose { id, at: a.at(), yaw: a.yaw() });
            }
        }
    }
    if let Some((id, a)) = local {
        if seen.insert(id) {
            out.push(OwnerPose { id, at: a.at(), yaw: a.yaw() });
        }
    }
    out
}

/// The item-state overlays of
/// this frame's players (`states`: player id -> states) on their `owners`.
pub fn frame(s: &mut crate::map_particles::ParticleStreamer, root: &std::path::Path, states: &BTreeMap<u32, BTreeSet<u16>>, owners: &[OwnerPose], dt: f32) {
    if !on() {
        return;
    }
    with_run(|r| {
        // The table loads on its thread from the first frame on, so the first state does not wait for it.
        let table = table(r, root);
        if states.values().all(|v| v.is_empty()) && r.tracks.is_empty() && r.live.is_empty() {
            return;
        }
        let Some(table) = table else { return };
        let acts = plan_frame(&mut r.tracks, &table, states, owners, dt);
        for a in acts {
            match a {
                Act::Start { player, state, slot, overlay, at, yaw, running_s } => {
                    for vfx in overlay.resolved_programs() {
                        if !s.catalogue.effects.contains_key(&vfx.program) {
                            *r.failures.entry(format!("{} not in the cast catalogue", vfx.program)).or_default() += 1;
                            note(r, format!("state {state} {} {}: program {} not in the cast catalogue (WITHHELD)", overlay.name, if slot == Slot::Cast { "castoverlay" } else { "overlay" }, vfx.program));
                            continue;
                        }
                        let follow = Arc::new(Follow { anchor: at, pose: Mutex::new((at, yaw)), scale: vfx.scale });
                        let unit = crate::map_particles::castapi::EffectUnit {
                            missile: None,
                            program: vfx.program.clone(),
                            anchor: at,
                            delay_s: 0.0,
                            life_s: running_s,
                            offset: vfx.offset,
                            track: None,
                            missile_frames: None,
                            motion: follow.clone(),
                            running_for_life: true,
                            hide_at_end: matches!(slot, Slot::Loop(_)) && vfx.hard_kill,
                            light: true,
                            label: format!("itemstate player {player} state {state} {}", overlay.name),
                            host_ints: Vec::new(),
                            seed: None,
                            policies: Vec::new(),
                            model_missile: false,
                        };
                        match crate::map_particles::cast::CastFx::equipment_fx(root, &s.catalogue, unit) {
                            Ok(fx) => {
                                note(r, format!("player {player} state {state}: {} {} -> {} started ({})", if slot == Slot::Cast { "castoverlay" } else if slot == Slot::Remove { "removerlay" } else { "overlay" }, overlay.name, vfx.program,
                                    if running_s.is_finite() { format!("isRunning {running_s:.2} s, then to its own end") } else { "for the state".into() }));
                                *r.started.entry(overlay.name.clone()).or_default() += 1;
                                r.live.push(Live { key: (player, state, slot), serial: fx.serial(), follow, hard_kill: vfx.hard_kill });
                                s.casts.push(fx);
                            }
                            Err(e) => {
                                *r.failures.entry(e.to_string()).or_default() += 1;
                                note(r, format!("state {state} {}: not started ({e})", overlay.name));
                            }
                        }
                    }
                }
                Act::End { player, state, slot, cut } => {
                    let key = (player, state, slot);
                    for l in r.live.iter().filter(|l| l.key == key) {
                        if let Some(fx) = s.casts.iter_mut().find(|fx| fx.serial() == l.serial) {
                            if cut || l.hard_kill {
                                fx.hard_kill();
                            } else {
                                fx.report.ended_by_cast = true;
                            }
                            r.ended += 1;
                        }
                    }
                    r.live.retain(|l| l.key != key);
                }
            }
        }
        // Follow the owners; forget instances that ended on their own.
        let pose: BTreeMap<u32, OwnerPose> = owners.iter().map(|o| (o.id, *o)).collect();
        r.live.retain(|l| s.casts.iter().any(|fx| fx.serial() == l.serial && !fx.report.finished));
        for l in &r.live {
            if let Some(o) = pose.get(&l.key.0) {
                *l.follow.pose.lock().unwrap_or_else(|e| e.into_inner()) = (o.at, o.yaw);
            }
        }
    })
}

/// Receipt: started overlays by name, ended, live, failures.
pub fn report() -> serde_json::Value {
    with_run(|r| serde_json::json!({"on": on(), "offSwitch": ENV, "started": r.started, "ended": r.ended, "live": r.live.len(),
        "liveKeys": r.live.iter().map(|l| format!("player {} state {} {:?}", l.key.0, l.key.1, l.key.2)).collect::<Vec<_>>(), "failures": r.failures,
        "itemStates": r.table.as_ref().and_then(|t| t.as_ref().ok()).map(|t| t.iter().map(|s| format!("{} {}: cast {:?} loops {:?}", s.state, s.name, s.cast.as_ref().map(|o| &o.name), s.loops.iter().map(|o| &o.name).collect::<Vec<_>>())).collect::<Vec<_>>())}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str) -> Vec<BTreeMap<String, String>> {
        let mut l = text.lines();
        let head: Vec<&str> = l.next().unwrap().split('\t').collect();
        l.map(|r| head.iter().map(|h| h.to_string()).zip(r.split('\t').map(str::to_string).chain(std::iter::repeat(String::new()))).collect()).collect()
    }

    fn ov(name: &str, anim_s: f32, hard: bool) -> Overlay {
        let program = format!("p/{name}.particles");
        Overlay {
            name: name.into(),
            definition: format!("d/{name}.json"),
            program: program.clone(),
            offset: [0.0; 3],
            hard_kill: hard,
            anim_s,
            programs: vec![EntityVfx {
                entity: String::new(),
                program,
                offset: [0.0; 3],
                scale: 1.0,
                track: None,
                hard_kill: hard,
            }],
        }
    }

    #[test]
    fn overlay_length_follows_frames_and_rate() {
        // fire_cast_2: 16 frames at AnimRate 16 = 16 ticks = 0.64 s; rate 8 doubles it; rate 0 = no length.
        assert!((anim_s(16, 16) - 0.64).abs() < 1e-6);
        assert!((anim_s(16, 8) - 1.28).abs() < 1e-6);
        assert_eq!(anim_s(16, 0), 0.0);
    }

    #[test]
    fn item_state_names_come_from_the_state_property() {
        let sets = rows("index\tFCode5\tFParam5\tFCode6\tFParam6\nImmortal King\tstate\tfullsetgeneric\tac\t5\nTrang-Oul's Avatar\tstate\tmonsterset\t\t\nNatalya's Odium\tres-all\t\t\t");
        let uniq = rows("index\tprop1\tpar1\nX\tstate\tsomestate");
        let names = item_state_names(&[("data/global/excel/sets.txt", sets), ("data/global/excel/uniqueitems.txt", uniq)]);
        assert_eq!(names.keys().cloned().collect::<Vec<_>>(), vec!["fullsetgeneric", "monsterset", "somestate"]);
        assert_eq!(names["fullsetgeneric"], vec!["sets.txt: Immortal King".to_string()]);
    }

    #[test]
    fn item_states_read_the_overlays_and_skip_skill_states() {
        let files: BTreeMap<&str, &str> = [
            (STATES, "state\toverlay1\toverlay2\tcastoverlay\tremoverlay\tnooverlays\nnone\t\t\t\t\t\nfullsetgeneric\taura_fanatic\t\t\t\t\nmonsterset\t\t\tfire_cast_2\t\t\nskillstate\taura_fanatic\t\t\t\t\nhidden\taura_fanatic\t\t\t\t1"),
            (OVERLAY, "overlay\t*Frames\tCharacter\tAnimRate\naura_fanatic\t20\tpaladin\t16\nfire_cast_2\t16\tsorceress\t16"),
            (SKILLS, "skill\taurastate\nsomeskill\tskillstate"),
            ("data/global/excel/sets.txt", "index\tFCode5\tFParam5\nA\tstate\tfullsetgeneric\nB\tstate\tmonsterset\nC\tstate\tskillstate\nD\tstate\thidden"),
            ("data/hd/overlays/paladin/aura_fanatic.json", r#"{"entities":[{"components":[{"type":"VfxDefinitionComponent","filename":"data/hd/vfx/particles/overlays/paladin/aura_fanatic/aura_fanatic.particles","hardKillOnDestroy":false}]}]}"#),
            ("data/hd/overlays/sorceress/fire_cast_2.json", r#"{"entities":[{"components":[{"type":"VfxDefinitionComponent","filename":"data/hd/vfx/particles/overlays/sorceress/fire_cast_2/fire_cast_2.particles","hardKillOnDestroy":true}]}]}"#),
        ].into_iter().collect();
        let read = |p: &str| files.get(p).map(|s| s.as_bytes().to_vec()).ok_or_else(|| p.to_string());
        let t = item_states(&read).unwrap();
        let names: Vec<(u16, &str)> = t.iter().map(|s| (s.state, s.name.as_str())).collect();
        assert_eq!(names, vec![(1, "fullsetgeneric"), (4, "hidden"), (2, "monsterset")]);
        let full = &t[0];
        assert!(full.cast.is_none() && full.remove.is_none());
        assert_eq!(full.loops.len(), 1);
        assert_eq!(full.loops[0].program, "data/hd/vfx/particles/overlays/paladin/aura_fanatic/aura_fanatic.particles");
        assert!(!full.loops[0].hard_kill);
        let hidden = &t[1];
        assert!(hidden.cast.is_none() && hidden.loops.is_empty(), "nooverlays adds none");
        let vamp = &t[2];
        assert!(vamp.loops.is_empty());
        let c = vamp.cast.as_ref().unwrap();
        assert_eq!(c.name, "fire_cast_2");
        assert!((c.anim_s - 0.64).abs() < 1e-6);
    }

    #[test]
    fn overlay_and_plans_resolve_norm_key_and_multi_vfx_and_preserve_errors() {
        let multi = r#"{"entities":[
            {"name":"main","components":[{"type":"VfxDefinitionComponent","filename":"Data/HD/vfx/test/itemstate_multi_main.particles","hardKillOnDestroy":false}]},
            {"name":"light","components":[{"type":"VfxDefinitionComponent","filename":"Data/HD/vfx/test/itemstate_multi_light.particles","hardKillOnDestroy":true},{"type":"TransformDefinitionComponent","position":{"y":2},"scale":{"x":1.2,"y":1.2,"z":1.2}}]}
        ]}"#;
        let files: BTreeMap<&str, &str> = [
            (STATES, "state\toverlay1\toverlay2\tcastoverlay\tremoverlay\tnooverlays\nnone\t\t\t\t\t\nmultifx\tsetfx2\t\t\t\t"),
            (OVERLAY, "overlay\t*Frames\tCharacter\tAnimRate\nsetfx2\t20\tpaladin\t16\nempty\t10\tpaladin\t16\nmissing2\t10\tpaladin\t16\nbadfilter\t10\tpaladin\t16"),
            (SKILLS, "skill\taurastate"),
            ("data/global/excel/sets.txt", "index\tFCode5\tFParam5\nTestSet\tstate\tmultifx"),
            ("data/hd/overlays/paladin/setfx_2.json", multi),
            ("data/hd/overlays/paladin/empty.json", r#"{"entities":[]}"#),
            ("data/hd/overlays/paladin/badfilter.json", r#"{"entities":[{"components":[{"type":"VfxDefinitionComponent","filename":"a.particles"},{"type":"UnitSourceSkillFilterComponent","sourceSkill":""}]}]}"#),
        ].into_iter().collect();
        let read = |p: &str| files.get(p).map(|s| s.as_bytes().to_vec()).ok_or_else(|| format!("{p} missing"));
        let overlays = rows(files[OVERLAY]);

        let ov = overlay(&read, "setfx2", &overlays).unwrap();
        assert_eq!(ov.definition, "data/hd/overlays/paladin/setfx_2.json");
        assert_eq!(ov.program, "data/hd/vfx/test/itemstate_multi_main.particles");
        assert!(!ov.hard_kill);
        assert_eq!(ov.programs.len(), 2);
        assert_eq!(ov.programs[1].program, "data/hd/vfx/test/itemstate_multi_light.particles");
        assert_eq!(ov.programs[1].offset, [0.0, 2.0, 0.0]);
        assert!(ov.programs[1].hard_kill);
        assert_eq!(ov.programs[1].scale, 1.2);

        let built = plans(&read, false);
        let built_progs: Vec<String> = built.into_iter().filter_map(|(_, r)| r.ok()).map(|p| p.program).collect();
        assert_eq!(built_progs, vec![
            "data/hd/vfx/test/itemstate_multi_main.particles",
            "data/hd/vfx/test/itemstate_multi_light.particles",
        ]);
        assert_eq!(crate::map_particles::castapi::state::hard_kill_of("data/hd/vfx/test/itemstate_multi_main.particles"), Some(false));
        assert_eq!(crate::map_particles::castapi::state::hard_kill_of("data/hd/vfx/test/itemstate_multi_light.particles"), Some(true));

        assert!(overlay(&read, "empty", &overlays).unwrap_err().contains("no program"));
        assert!(overlay(&read, "missing2", &overlays).unwrap_err().contains("missing2.json missing"));
        assert!(overlay(&read, "badfilter", &overlays).unwrap_err().contains("invalid sourceSkill"));
    }

    #[test]
    fn mixed_hard_kill_loop_preserves_per_layer_end_and_cuts_out_of_view() {
        let mixed = Overlay {
            name: "mixed".into(),
            definition: "d/mixed.json".into(),
            program: "p/hard.particles".into(),
            offset: [0.0; 3],
            hard_kill: true,
            anim_s: 0.4,
            programs: vec![
                EntityVfx { entity: "hard".into(), program: "p/hard.particles".into(), offset: [0.0; 3], scale: 1.0, track: None, hard_kill: true },
                EntityVfx { entity: "soft".into(), program: "p/soft.particles".into(), offset: [0.0; 3], scale: 1.0, track: None, hard_kill: false },
            ],
        };
        let t = vec![ItemState { state: 77, name: "mixed".into(), sources: vec![], cast: None, loops: vec![mixed], remove: None, missing: vec![] }];
        let owner = [OwnerPose { id: 5, at: [0.0; 3], yaw: 0.0 }];
        let st = |s: &[u16]| -> BTreeMap<u32, BTreeSet<u16>> { [(5u32, s.iter().copied().collect())].into_iter().collect() };

        let mut tracks = BTreeMap::new();
        assert_eq!(starts(&plan_frame(&mut tracks, &t, &st(&[77]), &owner, 0.04)), vec![(5, 77, Slot::Loop(0))]);
        let end_normal = plan_frame(&mut tracks, &t, &st(&[]), &owner, 0.04);
        assert_eq!(ends(&end_normal), vec![(5, 77, Slot::Loop(0), false)]);

        assert_eq!(starts(&plan_frame(&mut tracks, &t, &st(&[77]), &owner, 0.04)), vec![(5, 77, Slot::Loop(0))]);
        let end_gone = plan_frame(&mut tracks, &t, &st(&[77]), &[], 0.04);
        assert_eq!(ends(&end_gone), vec![(5, 77, Slot::Loop(0), true)]);
    }

    fn table() -> Vec<ItemState> {
        vec![
            ItemState { state: 175, name: "fullsetgeneric".into(), sources: vec![], cast: None, loops: vec![ov("aura_fanatic", 0.8, false)], remove: None, missing: vec![] },
            ItemState { state: 176, name: "monsterset".into(), sources: vec![], cast: Some(ov("fire_cast_2", 0.64, true)), loops: vec![], remove: None, missing: vec![] },
            ItemState { state: 99, name: "chain".into(), sources: vec![], cast: Some(ov("c", 0.2, false)), loops: vec![ov("l", 0.4, true)], remove: Some(ov("r", 0.3, false)), missing: vec![] },
        ]
    }

    fn starts(a: &[Act]) -> Vec<(u32, u16, Slot)> {
        a.iter().filter_map(|a| match a { Act::Start { player, state, slot, .. } => Some((*player, *state, *slot)), _ => None }).collect()
    }
    fn ends(a: &[Act]) -> Vec<(u32, u16, Slot, bool)> {
        a.iter().filter_map(|a| match a { Act::End { player, state, slot, cut } => Some((*player, *state, *slot, *cut)), _ => None }).collect()
    }

    #[test]
    fn full_set_glow_starts_once_follows_and_ends_softly() {
        let t = table();
        let mut tracks = BTreeMap::new();
        let owner = [OwnerPose { id: 7, at: [1.0, 0.0, 2.0], yaw: 0.0 }];
        let st = |s: &[u16]| -> BTreeMap<u32, BTreeSet<u16>> { [(7u32, s.iter().copied().collect())].into_iter().collect() };
        // A state the table does not list (wolf 139) is ignored; the full-set state starts its loop at once.
        let a = plan_frame(&mut tracks, &t, &st(&[139, 175]), &owner, 1.0 / 60.0);
        assert_eq!(starts(&a), vec![(7, 175, Slot::Loop(0))]);
        for _ in 0..120 {
            assert!(plan_frame(&mut tracks, &t, &st(&[139, 175]), &owner, 1.0 / 60.0).is_empty(), "a held state starts nothing again");
        }
        // The set breaks: a soft stop (hardKillOnDestroy false), no removerlay.
        let a = plan_frame(&mut tracks, &t, &st(&[139]), &owner, 1.0 / 60.0);
        assert_eq!(ends(&a), vec![(7, 175, Slot::Loop(0), false)]);
        assert!(starts(&a).is_empty());
        assert!(tracks.is_empty());
        // Re-equipped: it starts again (the cue rule for states: it plays again after leaving and re-entering).
        let a = plan_frame(&mut tracks, &t, &st(&[175]), &owner, 1.0 / 60.0);
        assert_eq!(starts(&a), vec![(7, 175, Slot::Loop(0))]);
    }

    #[test]
    fn trang_oul_castoverlay_plays_once_and_chains_after_its_length() {
        let t = table();
        let mut tracks = BTreeMap::new();
        let owner = [OwnerPose { id: 3, at: [0.0; 3], yaw: 1.0 }];
        let st = |s: &[u16]| -> BTreeMap<u32, BTreeSet<u16>> { [(3u32, s.iter().copied().collect())].into_iter().collect() };
        let a = plan_frame(&mut tracks, &t, &st(&[176]), &owner, 0.04);
        assert_eq!(starts(&a), vec![(3, 176, Slot::Cast)]);
        match &a[0] {
            Act::Start { running_s, at, yaw, .. } => {
                assert!((running_s - 0.64).abs() < 1e-6);
                assert_eq!((*at, *yaw), ([0.0; 3], 1.0));
            }
            _ => unreachable!(),
        }
        for _ in 0..100 {
            assert!(plan_frame(&mut tracks, &t, &st(&[176]), &owner, 0.04).is_empty());
        }
        // The chain state: the cast first, the loop once the cast length passed, the removerlay at the end.
        let mut tracks = BTreeMap::new();
        let st = |s: &[u16]| -> BTreeMap<u32, BTreeSet<u16>> { [(3u32, s.iter().copied().collect())].into_iter().collect() };
        assert_eq!(starts(&plan_frame(&mut tracks, &t, &st(&[99]), &owner, 0.1)), vec![(3, 99, Slot::Cast)]);
        assert!(plan_frame(&mut tracks, &t, &st(&[99]), &owner, 0.1).is_empty(), "0.1 s < 0.2 s");
        assert_eq!(starts(&plan_frame(&mut tracks, &t, &st(&[99]), &owner, 0.1)), vec![(3, 99, Slot::Loop(0))]);
        let a = plan_frame(&mut tracks, &t, &st(&[]), &owner, 0.1);
        assert_eq!(ends(&a), vec![(3, 99, Slot::Loop(0), true)], "hardKillOnDestroy loop is cut");
        assert_eq!(starts(&a), vec![(3, 99, Slot::Remove)]);
    }

    #[test]
    fn an_owner_out_of_view_cuts_and_starts_anew() {
        let t = table();
        let mut tracks = BTreeMap::new();
        let owner = [OwnerPose { id: 9, at: [0.0; 3], yaw: 0.0 }];
        let st: BTreeMap<u32, BTreeSet<u16>> = [(9u32, [175u16, 176].into_iter().collect())].into_iter().collect();
        let a = plan_frame(&mut tracks, &t, &st, &owner, 0.04);
        assert_eq!(starts(&a), vec![(9, 175, Slot::Loop(0)), (9, 176, Slot::Cast)]);
        // Not drawn this frame (out of view, or the form kind not Ready yet): its overlays are cut.
        let a = plan_frame(&mut tracks, &t, &st, &[], 0.04);
        assert_eq!(ends(&a), vec![(9, 175, Slot::Loop(0), true)]);
        assert!(tracks.is_empty());
        // Drawn again: the states start anew (the classic 0xAA on entering view).
        let a = plan_frame(&mut tracks, &t, &st, &owner, 0.04);
        assert_eq!(starts(&a), vec![(9, 175, Slot::Loop(0)), (9, 176, Slot::Cast)]);
        // Players without item states never get a track.
        let none: BTreeMap<u32, BTreeSet<u16>> = [(4u32, [139u16].into_iter().collect())].into_iter().collect();
        let mut tracks = BTreeMap::new();
        assert!(plan_frame(&mut tracks, &t, &none, &[OwnerPose { id: 4, at: [0.0; 3], yaw: 0.0 }], 0.04).is_empty());
        assert!(tracks.is_empty());
    }

    /// Installed data: exactly the two item states, their programs and lengths (sets.txt full-set bonuses).
    #[test]
    #[ignore = "needs the installed game files (D2R_GAME_FILES)"]
    fn installed_item_states() {
        let _ = d2r_assets::gamefiles::init_from_env();
        let legacy = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../.local/extracted");
        let read = move |rel: &str| d2r_assets::gamefiles::read_under(&legacy, rel).map_err(|e| format!("{rel}: {e}"));
        let t = item_states(&read).unwrap();
        println!("{t:#?}");
        let names: Vec<(u16, &str)> = t.iter().map(|s| (s.state, s.name.as_str())).collect();
        assert_eq!(names, vec![(175, "fullsetgeneric"), (176, "monsterset")]);
        let full = &t[0];
        assert_eq!(full.sources.len(), 6, "{:?}", full.sources);
        assert!(full.sources.iter().any(|s| s.contains("Tal Rasha")) && full.sources.iter().any(|s| s.contains("Horazon")));
        assert_eq!(full.loops.iter().map(|o| o.program.as_str()).collect::<Vec<_>>(), vec!["data/hd/vfx/particles/overlays/paladin/aura_fanatic/aura_fanatic.particles"]);
        assert!(full.cast.is_none() && full.remove.is_none() && full.missing.is_empty());
        let vamp = &t[1];
        assert_eq!(vamp.sources, vec!["sets.txt: Trang-Oul's Avatar".to_string()]);
        assert!(vamp.loops.is_empty() && vamp.remove.is_none() && vamp.missing.is_empty());
        let c = vamp.cast.as_ref().unwrap();
        assert_eq!(c.name, "fire_cast_2");
        assert!((c.anim_s - 0.64).abs() < 1e-6, "{}", c.anim_s);
        // The Trang-Oul form: state 176 -> vampire5 (HD dir vampire1), its monstats2 flags, the kind load (flag rule)
        // and the clips the D2MOO mode conversion draws.
        let forms = crate::shapeshift::Tables::read(&read).unwrap();
        let v = forms.forms.iter().find(|f| f.state == 176).expect("monsterset form");
        assert_eq!((v.monstats.as_str(), v.hd_dir.as_str()), ("vampire5", "vampire1"));
        let names: Vec<&str> = crate::shapeshift::MONMODES.iter().enumerate().filter(|(i, _)| v.flags & (1 << i) != 0).map(|(_, m)| *m).collect();
        println!("ITEM vampire5 monstats2 flags {names:?}");
        use crate::map_units::UnitKind;
        let (cows, loaded) = crate::map_cows::Cows::load_kinds_selectable(&read, vec![UnitKind::blank("vampire5", "vampire1")], 1);
        assert_eq!(loaded.iter().map(|k| k.monstats.as_str()).collect::<Vec<_>>(), vec!["vampire5"], "withheld {:?}", cows.withheld);
        let clips: Vec<(&str, Option<f32>)> = ["neutral", "walk", "run", "attack1", "attack2", "cast", "gethit", "death", "dead", "knockback", "skill1"].iter().map(|c| (*c, cows.clip_seconds("vampire5", c))).collect();
        println!("ITEM vampire5 clips {clips:?}");
        for c in ["neutral", "walk", "attack1"] {
            assert!(cows.clip_seconds("vampire5", c).is_some(), "vampire5 {c}");
        }
        // plrmode.txt rows (DT NU WL RN GH TN TW A1 A2 BL SC TH KK S1 ...): what the form draws, for the record.
        for (row, name) in [(1u8, "NU"), (2, "WL"), (3, "RN"), (5, "TN"), (6, "TW"), (7, "A1"), (8, "A2"), (10, "SC"), (13, "S1")] {
            let m = crate::shapeshift::convert_mode(row, v.flags);
            println!("ITEM vampire5 player mode {name} -> {}", crate::shapeshift::MONMODES[usize::from(m)]);
        }
        assert_eq!(crate::shapeshift::MONMODES[usize::from(crate::shapeshift::convert_mode(3, v.flags))], "WL", "vampire5 has no RN: Run draws WL");
    }
}
