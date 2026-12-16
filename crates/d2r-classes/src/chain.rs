//! The generic chain of every class and skill (see the crate doc for the sources of each link).
use crate::names::function_name;
use crate::tables::Tables;
use crate::{Exists, Read};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Missile columns of a skills.txt row (server first, then client).
pub const SKILL_MISSILE_COLS: [&str; 9] = ["srvmissile", "srvmissilea", "srvmissileb", "srvmissilec", "cltmissile", "cltmissilea", "cltmissileb", "cltmissilec", "cltmissiled"];
/// Overlay columns of a skills.txt row.
pub const SKILL_OVERLAY_COLS: [&str; 8] = ["castoverlay", "srvoverlay", "tgtoverlay", "prgoverlay", "cltoverlaya", "cltoverlayb", "sumoverlay", "ItemCastOverlay"];
/// State columns of a skills.txt row.
pub const SKILL_STATE_COLS: [&str; 6] = ["aurastate", "auratargetstate", "passivestate", "State1", "State2", "State3"];
/// Sound columns of a skills.txt row.
pub const SKILL_SOUND_COLS: [&str; 6] = ["stsound", "dosound", "dosound a", "dosound b", "tgtsound", "prgsound"];
/// Function columns of a skills.txt row.
pub const SKILL_FUNC_COLS: [&str; 12] =
    ["srvstfunc", "srvdofunc", "srvstopfunc", "srvprgfunc1", "srvprgfunc2", "srvprgfunc3", "cltstfunc", "cltdofunc", "cltstopfunc", "cltprgfunc1", "cltprgfunc2", "cltprgfunc3"];
/// Function columns of a missiles.txt row.
pub const MISSILE_FUNC_COLS: [&str; 5] = ["pSrvDoFunc", "pSrvHitFunc", "pSrvDmgFunc", "pCltDoFunc", "pCltHitFunc"];
/// Missiles a missiles.txt row creates by name.
pub const MISSILE_CHILD_COLS: [&str; 15] = [
    "ExplosionMissile", "SubMissile1", "SubMissile2", "SubMissile3", "HitSubMissile1", "HitSubMissile2", "HitSubMissile3", "HitSubMissile4", "CltSubMissile1", "CltSubMissile2",
    "CltSubMissile3", "CltHitSubMissile1", "CltHitSubMissile2", "CltHitSubMissile3", "CltHitSubMissile4",
];
/// Sound columns of a missiles.txt row.
pub const MISSILE_SOUND_COLS: [&str; 4] = ["TravelSound", "HitSound", "OnDiedSound", "ProgSound"];
/// Overlay columns of states.txt.
pub const STATE_OVERLAY_COLS: [&str; 7] = ["overlay1", "overlay2", "overlay3", "overlay4", "pgsvoverlay", "castoverlay", "removerlay"];
/// AUTHORED cut of the missile tree walk (sub-missiles of sub-missiles ...); deeper rows are listed as cut.
pub const MISSILE_DEPTH: usize = 4;

/// AUTHORED (project state, not game data): the skills.txt `skill` names that already have their own engine
/// port in the viewer (cast ADMITTED + the castapi REGISTRY Sorceress entries on int12-next54
/// 73062455a). They keep their approved path; the generic path never replaces them. A d2r-render CPU test is to
/// keep this list equal to the registry (hook, see the lane README).
pub const ENGINE_PORTS: &[&str] = &[
    "Fire Bolt", "Ice Bolt", "Frost Nova", "Ice Blast", "Fire Ball", "Nova", "Glacial Spike", "Frozen Orb", "Hydra", "Fire Wall", "Blaze", "Inferno", "Meteor", "Charged Bolt",
    "Lightning", "Blizzard", "Energy Shield", "Frozen Armor", "Shiver Armor", "Chilling Armor", "Enchant", "Chain Lightning", "Static Field", "Telekinesis", "Teleport",
    "Thunder Storm",
];

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Found {
    pub path: String,
    pub present: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Clip {
    /// Weapon family key of the state binding (`hth`, `bow`, `1hs`, ...).
    pub family: String,
    pub clip: String,
    /// The class's clip bundle `combined.animations` (the single `.animation` files of the state machine `animations`
    /// list are not in the storage); present when the bundle's own index names the clip.
    pub file: Option<Found>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Release {
    pub clip: String,
    pub seconds: f64,
    pub bone: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct AnimLink {
    /// skills.txt `anim` (plrmode code).
    pub mode: String,
    /// Row of the code in plrmode.txt (= the state machine `modeId`).
    pub mode_id: Option<i32>,
    /// The HD state: its `_name`, and whether it is the skill's own (`skillIndex`) state.
    pub state: Option<String>,
    pub own_state: bool,
    /// Number of steps of the skill's own state sequence (states with this `skillIndex`).
    pub steps: usize,
    pub seqtrans: String,
    pub seqnum: String,
    pub clips: Vec<Clip>,
    /// AUTHORED test family: `hth` when bound, else the first bound family.
    pub test_clip: Option<String>,
    /// `AnimationReleasePoint` of the test clip in `combined.timelines` (None: no event or no timeline).
    pub release: Option<Release>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FuncRef {
    pub column: String,
    pub number: i32,
    /// Public name (names.rs), None = not in the public tables (client columns).
    pub name: Option<String>,
    /// skills.txt / missiles.txt rows naming the same number in the same column.
    pub rows_sharing: usize,
    /// Class skills (of any class) naming it, by `skill` name.
    pub class_skills_sharing: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct OverlayLink {
    pub column: String,
    pub name: String,
    pub row_found: bool,
    /// overlay.txt `Character` (the HD folder).
    pub character: String,
    pub definition: Option<Found>,
    pub programs: Vec<Found>,
}

#[derive(Clone, Debug, Serialize)]
pub struct StateLink {
    pub column: String,
    pub name: String,
    pub row_found: bool,
    pub overlays: Vec<OverlayLink>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SoundLink {
    pub owner: String,
    pub column: String,
    pub name: String,
    /// sounds.txt row reached through `Redirect`; None = unknown (bank not loaded).
    pub row_found: Option<bool>,
    pub file: Option<Found>,
    pub group: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Program {
    pub entity: String,
    pub file: Found,
    /// `UnitSourceSkillFilterComponent.sourceSkill` of the entity ("" = none / default).
    pub filter: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct MissileLink {
    /// Who names it: a skills.txt column, or `<parent missile>.<column>`.
    pub named_by: Vec<String>,
    pub name: String,
    pub depth: usize,
    pub row_found: bool,
    pub functions: Vec<FuncRef>,
    /// missiles.json entity of the missile (None: no HD entry).
    pub entity: Option<Found>,
    /// Programs the cast entity rule picks for this skill (filter empty or this skill).
    pub programs: Vec<Program>,
    /// Programs skipped because their entity names another source skill.
    pub skipped_programs: usize,
    pub overlays: Vec<OverlayLink>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// `passive` 1: nothing is cast.
    Passive,
    /// No skill function at all: the classic default creation (one `srvmissile` toward the target, cast
    /// Single) or no missile (animation, overlays and sound only).
    DataOnly,
    /// Every function it names is shared by two or more class skills: one generic handler per function number
    /// covers it (no per-skill code).
    SharedFunctions,
    /// It names a function no other class skill uses: custom work (unless an engine port exists).
    SingleSkillFunction,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Passive => "passive",
            Kind::DataOnly => "data only",
            Kind::SharedFunctions => "shared functions",
            Kind::SingleSkillFunction => "single-skill function",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SkillChain {
    pub id: i32,
    pub skill: String,
    pub display: Option<String>,
    pub class_code: String,
    pub passive: bool,
    pub aura: bool,
    /// skills.txt `summon` (monstats id of the summoned unit).
    pub summon: String,
    pub anim: Option<AnimLink>,
    pub functions: Vec<FuncRef>,
    pub missiles: Vec<MissileLink>,
    pub overlays: Vec<OverlayLink>,
    pub states: Vec<StateLink>,
    pub sounds: Vec<SoundLink>,
    pub kind: Kind,
    /// Engine port that keeps its own path (see [`ENGINE_PORTS`]).
    pub engine_port: bool,
    /// Missing links, one line each (empty = every named link resolves).
    pub missing: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ClassChain {
    pub name: String,
    pub code: String,
    pub charstats_row: bool,
    pub entity: Found,
    pub state_machine: Option<Found>,
    pub skeleton: Option<Found>,
    /// Part models of the entity: (listed, present in the storage).
    pub models: (usize, usize),
    /// Weapon families bound by the state machine.
    pub families: Vec<String>,
    /// State machine animation files: (listed, present).
    pub animations: (usize, usize),
    pub skills: Vec<SkillChain>,
    pub missing: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Listing {
    pub classes: Vec<ClassChain>,
    pub sounds_err: Option<String>,
}

fn json(read: Read, rel: &str) -> Option<Value> {
    read(rel).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

fn found(exists: Exists, path: &str) -> Found {
    Found { path: path.to_owned(), present: exists(path) }
}

/// A model path or its `_lod0` file (the storage names part models `<part>_lod0.model`; the entity lists `<part>.model`).
fn model_found(exists: Exists, path: &str) -> Found {
    if exists(path) {
        return Found { path: path.to_owned(), present: true };
    }
    let lod = path.strip_suffix(".model").map(|p| format!("{p}_lod0.model"));
    match lod {
        Some(l) if exists(&l) => Found { path: l, present: true },
        _ => Found { path: path.to_owned(), present: false },
    }
}

fn comps(e: &Value) -> Vec<&Value> {
    e["components"].as_array().into_iter().flatten().collect()
}

fn comp<'a>(cs: &[&'a Value], t: &str) -> Option<&'a Value> {
    cs.iter().find(|c| c["type"] == t).copied()
}

/// Programs of an HD entity definition: every entity with a VfxDefinitionComponent; `filter` from its
/// UnitSourceSkillFilterComponent. PORT of the cast entity rule: an entity naming another source skill is skipped.
fn programs(def: &Value, exists: Exists, skill: &str) -> (Vec<Program>, usize) {
    let (mut v, mut skipped) = (Vec::new(), 0);
    for e in def["entities"].as_array().into_iter().flatten() {
        let cs = comps(e);
        let Some(file) = comp(&cs, "VfxDefinitionComponent").and_then(|c| c["filename"].as_str()).filter(|f| !f.is_empty()) else { continue };
        let filter = comp(&cs, "UnitSourceSkillFilterComponent").and_then(|c| c["sourceSkill"].as_str()).unwrap_or("").to_owned();
        if !filter.is_empty() && !filter.eq_ignore_ascii_case(skill) {
            skipped += 1;
            continue;
        }
        v.push(Program { entity: e["name"].as_str().unwrap_or("").to_owned(), file: found(exists, file), filter });
    }
    (v, skipped)
}

struct Ctx<'a> {
    t: &'a Tables,
    read: Read<'a>,
    exists: Exists<'a>,
    /// (column lower, number) -> rows naming it.
    skill_funcs: HashMap<(String, i32), (usize, Vec<String>)>,
    missile_funcs: HashMap<(String, i32), usize>,
    class_codes: BTreeSet<String>,
}

impl<'a> Ctx<'a> {
    fn new(t: &'a Tables, read: Read<'a>, exists: Exists<'a>, class_codes: BTreeSet<String>) -> Self {
        let mut skill_funcs: HashMap<(String, i32), (usize, Vec<String>)> = HashMap::new();
        for r in 0..t.skills.len() {
            let cls = t.skills.get(r, "charclass");
            for c in SKILL_FUNC_COLS {
                let n = t.skills.int(r, c);
                if n != 0 {
                    let e = skill_funcs.entry((c.to_ascii_lowercase(), n)).or_default();
                    e.0 += 1;
                    if class_codes.contains(cls) {
                        e.1.push(t.skills.get(r, "skill").to_owned());
                    }
                }
            }
        }
        let mut missile_funcs = HashMap::new();
        for r in 0..t.missiles.len() {
            for c in MISSILE_FUNC_COLS {
                let n = t.missiles.int(r, c);
                if n != 0 {
                    *missile_funcs.entry((c.to_ascii_lowercase(), n)).or_insert(0) += 1;
                }
            }
        }
        Ctx { t, read, exists, skill_funcs, missile_funcs, class_codes }
    }

    fn overlay(&self, column: &str, name: &str) -> OverlayLink {
        let t = self.t;
        let row = t.overlay_row(name);
        let character = row.map(|r| t.overlay.get(r, "Character").to_owned()).unwrap_or_default();
        let (definition, programs) = if row.is_some() {
            let p = format!("data/hd/overlays/{}/{}.json", character.to_ascii_lowercase(), name.to_ascii_lowercase());
            let f = found(self.exists, &p);
            let progs = if f.present { json(self.read, &p).map(|d| programs(&d, self.exists, "").0.into_iter().map(|p| p.file).collect()).unwrap_or_default() } else { Vec::new() };
            (Some(f), progs)
        } else {
            (None, Vec::new())
        };
        OverlayLink { column: column.to_owned(), name: name.to_owned(), row_found: row.is_some(), character, definition, programs }
    }

    fn sound(&self, owner: &str, column: &str, name: &str) -> SoundLink {
        let (row_found, file, group) = match &self.t.sounds {
            None => (None, None, 0),
            Some(bank) => match bank.resolve(name) {
                Err(_) => (Some(false), None, 0),
                Ok(res) => {
                    let row = &bank.rows[res.base];
                    let paths = row.paths();
                    let f = paths.iter().find(|p| (self.exists)(p)).map(|p| Found { path: p.clone(), present: true }).unwrap_or(Found { path: paths[0].clone(), present: false });
                    (Some(true), Some(f), res.count)
                }
            },
        };
        SoundLink { owner: owner.to_owned(), column: column.to_owned(), name: name.to_owned(), row_found, file, group }
    }

    fn skill_func(&self, column: &str, n: i32) -> FuncRef {
        let (rows, cls) = self.skill_funcs.get(&(column.to_ascii_lowercase(), n)).cloned().unwrap_or_default();
        FuncRef { column: column.to_owned(), number: n, name: function_name(column, n), rows_sharing: rows, class_skills_sharing: cls }
    }

    fn missile_func(&self, column: &str, n: i32) -> FuncRef {
        let rows = self.missile_funcs.get(&(column.to_ascii_lowercase(), n)).copied().unwrap_or(0);
        FuncRef { column: column.to_owned(), number: n, name: function_name(column, n), rows_sharing: rows, class_skills_sharing: Vec::new() }
    }

    fn missiles(&self, row: usize, skill: &str) -> (Vec<MissileLink>, Vec<SoundLink>) {
        let t = self.t;
        let mut order: Vec<(String, Vec<String>, usize)> = Vec::new();
        let push = |order: &mut Vec<(String, Vec<String>, usize)>, name: &str, by: String, depth: usize| -> bool {
            if let Some(e) = order.iter_mut().find(|e| e.0.eq_ignore_ascii_case(name)) {
                e.1.push(by);
                false
            } else {
                order.push((name.to_owned(), vec![by], depth));
                true
            }
        };
        for c in SKILL_MISSILE_COLS {
            let m = t.skills.get(row, c);
            if !m.is_empty() {
                push(&mut order, m, c.to_owned(), 0);
            }
        }
        let mut i = 0;
        let mut sounds = Vec::new();
        let mut out = Vec::new();
        while i < order.len() {
            let (name, by, depth) = order[i].clone();
            i += 1;
            let r = t.missile_row(&name);
            let mut functions = Vec::new();
            let mut overlays = Vec::new();
            if let Some(r) = r {
                for c in MISSILE_FUNC_COLS {
                    let n = t.missiles.int(r, c);
                    if n != 0 {
                        functions.push(self.missile_func(c, n));
                    }
                }
                for c in MISSILE_SOUND_COLS {
                    let s = t.missiles.get(r, c);
                    if !s.is_empty() {
                        sounds.push(self.sound(&name, c, s));
                    }
                }
                let po = t.missiles.get(r, "ProgOverlay");
                if !po.is_empty() {
                    overlays.push(self.overlay("ProgOverlay", po));
                }
                if depth < MISSILE_DEPTH {
                    for c in MISSILE_CHILD_COLS {
                        let ch = t.missiles.get(r, c).to_owned();
                        if !ch.is_empty() {
                            push(&mut order, &ch, format!("{name}.{c}"), depth + 1);
                        }
                    }
                }
            }
            let (entity, programs, skipped) = match t.hd_missile(&name) {
                None => (None, Vec::new(), 0),
                Some(e) => {
                    let p = format!("data/hd/missiles/{}.json", e.to_ascii_lowercase());
                    let f = found(self.exists, &p);
                    let (progs, skipped) = if f.present { json(self.read, &p).map(|d| programs(&d, self.exists, skill)).unwrap_or_default() } else { (Vec::new(), 0) };
                    (Some(f), progs, skipped)
                }
            };
            out.push(MissileLink { named_by: by, name, depth, row_found: r.is_some(), functions, entity, programs, skipped_programs: skipped, overlays });
        }
        (out, sounds)
    }
}

/// Per class code: the parsed state machine and timelines (read once per class).
struct ClassHd {
    sm: Option<Value>,
    timelines: Option<Value>,
    /// The class's clip bundle (the map_actor rule, PORT: `<skeleton directory parent>/animation/combined.animations`)
    /// and the clip names of its own index (`d2r_animation::decode::animation_names`); None = not readable.
    bundle: Option<(String, Result<BTreeSet<String>, String>)>,
}

impl ClassHd {
    fn bundle_of(skeleton: Option<&str>, read: Read) -> Option<(String, Result<BTreeSet<String>, String>)> {
        let parent = d2r_assets::actor::skeleton_parent_dir(skeleton?)?;
        let path = format!("{parent}/animation/combined.animations");
        let names = read(&path).and_then(|b| {
            let mut r = d2r_assets::gr2::Reader::new(&b).map_err(|e| e.to_string())?;
            d2r_animation::decode::animation_names(&mut r).map(|v| v.into_iter().collect()).map_err(|e| e.to_string())
        });
        Some((path, names))
    }
    /// The clip `name` in the class bundle (the single `.animation` files are not in the storage).
    /// None (unknown) without a skeleton path to find the bundle by.
    fn clip_found(&self, name: &str) -> Option<Found> {
        self.bundle.as_ref().map(|(path, names)| Found { path: path.clone(), present: names.as_ref().is_ok_and(|n| n.contains(name)) })
    }
}

fn anim_link(t: &Tables, hd: &ClassHd, row: usize, id: i32) -> Option<AnimLink> {
    let mode = t.skills.get(row, "anim").to_owned();
    let mode_id = (!mode.is_empty()).then(|| t.plrmode.find("Code", &mode).map(|i| i as i32)).flatten();
    let sm = hd.sm.as_ref()?;
    let states: Vec<&Value> = sm["states"].as_array().into_iter().flatten().collect();
    let own: Vec<&&Value> = states.iter().filter(|s| s["skillIndex"].as_i64() == Some(id as i64)).collect();
    let steps = own.iter().map(|s| s["stepIndex"].as_i64().unwrap_or(0)).collect::<BTreeSet<_>>().len();
    let pick = own
        .iter()
        .find(|s| s["stepIndex"].as_i64().unwrap_or(0) == 0)
        .copied()
        .copied()
        .or_else(|| mode_id.and_then(|m| states.iter().find(|s| s["modeId"].as_i64() == Some(m as i64) && s["skillIndex"].as_i64() == Some(-1)).copied()));
    let files: HashMap<&str, &str> = sm["animations"].as_array().into_iter().flatten().filter_map(|a| Some((a["name"].as_str()?, a["filename"].as_str()?))).collect();
    let mut clips = Vec::new();
    if let Some(s) = pick {
        if let Some(b) = s["animationBindings"].as_object() {
            for (fam, v) in b {
                if let Some(c) = v.as_array().and_then(|a| a.first()).and_then(Value::as_str).filter(|c| !c.is_empty()) {
                    clips.push(Clip { family: fam.clone(), clip: c.to_owned(), file: files.get(c).and_then(|_| hd.clip_found(c)) });
                }
            }
        }
    }
    let test_clip = clips.iter().find(|c| c.family == "hth").or(clips.first()).map(|c| c.clip.clone());
    let release = test_clip.as_ref().and_then(|c| {
        let ev = hd.timelines.as_ref()?["timelines"][c.as_str()]["animationEvents"].as_array()?.iter().find(|e| e["type"] == "AnimationReleasePoint")?.clone();
        let bone = ev["eventParams"].as_array().into_iter().flatten().find(|p| p["parameterName"] == "boneName").and_then(|p| p["value"].as_str()).unwrap_or("").to_owned();
        Some(Release { clip: c.clone(), seconds: ev["eventTimestamp"].as_f64().unwrap_or(0.), bone })
    });
    Some(AnimLink {
        mode,
        mode_id,
        state: pick.and_then(|s| s["_name"].as_str()).map(str::to_owned),
        own_state: pick.is_some_and(|s| s["skillIndex"].as_i64() == Some(id as i64)),
        steps,
        seqtrans: t.skills.get(row, "seqtrans").to_owned(),
        seqnum: t.skills.get(row, "seqnum").to_owned(),
        clips,
        test_clip,
        release,
    })
}

fn skill_chain(cx: &Ctx, hd: &ClassHd, row: usize) -> SkillChain {
    let t = cx.t;
    let id = t.skills.int(row, "*Id");
    let skill = t.skills.get(row, "skill").to_owned();
    let passive = t.skills.flag(row, "passive");
    let anim = anim_link(t, hd, row, id);
    let functions: Vec<FuncRef> = SKILL_FUNC_COLS.iter().filter_map(|c| Some(t.skills.int(row, c)).filter(|n| *n != 0).map(|n| cx.skill_func(c, n))).collect();
    let (missiles, mut sounds) = cx.missiles(row, &skill);
    let overlays: Vec<OverlayLink> = SKILL_OVERLAY_COLS.iter().filter_map(|c| Some(t.skills.get(row, c)).filter(|v| !v.is_empty()).map(|v| cx.overlay(c, v))).collect();
    let states: Vec<StateLink> = SKILL_STATE_COLS
        .iter()
        .filter_map(|c| {
            let v = t.skills.get(row, c);
            (!v.is_empty()).then(|| {
                let r = t.state_row(v);
                let overlays = r
                    .map(|r| STATE_OVERLAY_COLS.iter().filter_map(|oc| Some(t.states.get(r, oc)).filter(|o| !o.is_empty()).map(|o| cx.overlay(oc, o))).collect())
                    .unwrap_or_default();
                StateLink { column: c.to_string(), name: v.to_owned(), row_found: r.is_some(), overlays }
            })
        })
        .collect();
    let mut skill_sounds: Vec<SoundLink> = SKILL_SOUND_COLS.iter().filter_map(|c| Some(t.skills.get(row, c)).filter(|v| !v.is_empty()).map(|v| cx.sound(&skill, c, v))).collect();
    skill_sounds.append(&mut sounds);
    let sounds = skill_sounds;

    let mis_special: Vec<&FuncRef> = missiles.iter().flat_map(|m| m.functions.iter()).filter(|f| !basic_missile_func(f)).collect();
    let kind = if passive {
        Kind::Passive
    } else if functions.is_empty() && mis_special.is_empty() {
        Kind::DataOnly
    } else if functions.iter().any(|f| f.class_skills_sharing.len() < 2) || mis_special.iter().any(|f| f.rows_sharing < 2) {
        Kind::SingleSkillFunction
    } else {
        Kind::SharedFunctions
    };

    let mut missing = Vec::new();
    if !passive {
        match &anim {
            None => missing.push("animation: class state machine not read".to_owned()),
            // An empty `anim` names no animation (Paladin auras: DATA); nothing is missing.
            Some(a) if a.mode.is_empty() => {}
            Some(a) if a.clips.is_empty() => missing.push(format!("animation: no state / clip for anim {:?}", a.mode)),
            Some(a) => {
                // Only the test clip counts; other weapon families' absent clips are listed in the animation cell
                // (weaponcast owns the weapon-family fallback).
                let lost = a.clips.iter().find(|c| Some(&c.clip) == a.test_clip.as_ref()).and_then(|c| c.file.as_ref()).filter(|f| !f.present);
                if lost.is_some() {
                    missing.push(format!("animation: test clip {} not in its bundle", a.test_clip.as_deref().unwrap_or("?")));
                }
            }
        }
    }
    for m in &missiles {
        if !m.row_found {
            missing.push(format!("missile {}: no missiles.txt row", m.name));
            continue;
        }
        match &m.entity {
            None => missing.push(format!("missile {}: no missiles.json entry (no HD visual)", m.name)),
            Some(e) if !e.present => missing.push(format!("missile {}: entity {} not in storage", m.name, e.path)),
            Some(_) if m.programs.is_empty() => missing.push(format!("missile {}: entity has no program for this skill", m.name)),
            _ => {}
        }
        for p in m.programs.iter().filter(|p| !p.file.present) {
            missing.push(format!("missile {}: program {} not in storage", m.name, p.file.path));
        }
    }
    let ov_missing = |missing: &mut Vec<String>, o: &OverlayLink, owner: &str| {
        if !o.row_found {
            missing.push(format!("{owner}{} {}: no overlay.txt row", o.column, o.name));
        } else if o.definition.as_ref().is_some_and(|d| !d.present) {
            missing.push(format!("{owner}{} {}: HD definition {} not found", o.column, o.name, o.definition.as_ref().map_or("", |d| d.path.as_str())));
        }
    };
    for o in &overlays {
        ov_missing(&mut missing, o, "");
    }
    for m in &missiles {
        for o in &m.overlays {
            ov_missing(&mut missing, o, &format!("missile {} ", m.name));
        }
    }
    for s in &states {
        if !s.row_found {
            missing.push(format!("{} {}: no states.txt row", s.column, s.name));
        }
        for o in &s.overlays {
            ov_missing(&mut missing, o, &format!("state {} ", s.name));
        }
    }
    for s in &sounds {
        match (s.row_found, &s.file) {
            (Some(false), _) => missing.push(format!("sound {} {}: no sounds.txt row", s.column, s.name)),
            (Some(true), Some(f)) if !f.present => missing.push(format!("sound {} {}: file {} not in storage", s.column, s.name, f.path)),
            _ => {}
        }
    }
    let _ = &cx.class_codes;
    SkillChain {
        id,
        display: t.skill_display(row),
        class_code: t.skills.get(row, "charclass").to_owned(),
        passive,
        aura: t.skills.flag(row, "aura"),
        summon: t.skills.get(row, "summon").to_owned(),
        anim,
        functions,
        missiles,
        overlays,
        states,
        sounds,
        kind,
        engine_port: ENGINE_PORTS.iter().any(|p| p.eq_ignore_ascii_case(&skill)),
        missing,
        skill,
    }
}

/// The missile functions of a plain flying missile: server do 1 (`BasicMissile`: collision only, cast Single),
/// client do 1, and any damage function (numbers only, no visual).
pub fn basic_missile_func(f: &FuncRef) -> bool {
    let c = f.column.to_ascii_lowercase();
    c == "psrvdmgfunc" || ((c == "psrvdofunc" || c == "pcltdofunc") && f.number == 1)
}

/// HYPOTHESIS (verified by presence for every installed class): the HD folder of a class is its playerclass.txt
/// name in lower case (`data/hd/character/player/<folder>.json`).
pub fn class_folder(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// The listing of every class (playerclass.txt rows with a code) and every skill of it (skills.txt `charclass`).
pub fn listing(t: &Tables, read: Read, exists: Exists) -> Listing {
    let classes: Vec<(String, String)> = (0..t.playerclass.len())
        .map(|r| (t.playerclass.get(r, "Player Class").to_owned(), t.playerclass.get(r, "Code").to_owned()))
        .filter(|(_, c)| !c.is_empty())
        .collect();
    let codes: BTreeSet<String> = classes.iter().map(|(_, c)| c.clone()).collect();
    let cx = Ctx::new(t, read, exists, codes);
    let mut out = Vec::new();
    for (name, code) in classes {
        let folder = class_folder(&name);
        let entity_path = format!("data/hd/character/player/{folder}.json");
        let entity = found(exists, &entity_path);
        let def = if entity.present { json(read, &entity_path) } else { None };
        let root = def.as_ref().and_then(|d| d["entities"].as_array().into_iter().flatten().find(|e| e["name"] == "entity_root").cloned());
        let rc = root.as_ref().map(comps).unwrap_or_default();
        let sm_path = comp(&rc, "UnitRootComponent").and_then(|c| c["state_machine_filename"].as_str()).filter(|s| !s.is_empty()).map(str::to_owned);
        let sk_path = comp(&rc, "SkeletonDefinitionComponent").and_then(|c| c["filename"].as_str()).map(str::to_owned);
        let state_machine = sm_path.as_deref().map(|p| found(exists, p));
        let skeleton = sk_path.as_deref().map(|p| found(exists, p));
        let mut models = (0, 0);
        for e in def.as_ref().and_then(|d| d["entities"].as_array()).into_iter().flatten() {
            if let Some(f) = comp(&comps(e), "ModelDefinitionComponent").and_then(|c| c["filename"].as_str()) {
                models.0 += 1;
                if model_found(exists, f).present {
                    models.1 += 1;
                }
            }
        }
        let sm = sm_path.as_deref().filter(|_| state_machine.as_ref().is_some_and(|f| f.present)).and_then(|p| json(read, p));
        let timelines = json(read, &format!("data/hd/character/player/{folder}/animation/combined.timelines"));
        let mut families = BTreeSet::new();
        let mut animations = (0, 0);
        if let Some(sm) = &sm {
            for s in sm["states"].as_array().into_iter().flatten() {
                for (f, v) in s["animationBindings"].as_object().into_iter().flatten() {
                    if v.as_array().is_some_and(|a| a.iter().any(|x| x.as_str().is_some_and(|x| !x.is_empty()))) {
                        families.insert(f.clone());
                    }
                }
            }
        }
        let bundle = ClassHd::bundle_of(sk_path.as_deref(), read);
        let hd = ClassHd { sm, timelines, bundle };
        if let Some(sm) = &hd.sm {
            for a in sm["animations"].as_array().into_iter().flatten() {
                if let Some(n) = a["name"].as_str() {
                    animations.0 += 1;
                    if hd.clip_found(n).is_some_and(|f| f.present) {
                        animations.1 += 1;
                    }
                }
            }
        }
        let skills: Vec<SkillChain> = (0..t.skills.len()).filter(|&r| t.skills.get(r, "charclass") == code).map(|r| skill_chain(&cx, &hd, r)).collect();
        let mut missing = Vec::new();
        if !entity.present {
            missing.push(format!("class entity {entity_path} not in storage"));
        }
        if let Some((p, Err(e))) = &hd.bundle {
            missing.push(format!("clip bundle {p} not readable: {e}"));
        }
        if !state_machine.as_ref().is_some_and(|f| f.present) {
            missing.push("state machine not found".to_owned());
        }
        if models.1 < models.0 {
            missing.push(format!("{} of {} part models not in storage", models.0 - models.1, models.0));
        }
        let charstats_row = t.charstats.find("class", &name).is_some();
        if !charstats_row {
            missing.push("no charstats.txt row".to_owned());
        }
        out.push(ClassChain {
            name,
            code,
            charstats_row,
            entity,
            state_machine,
            skeleton,
            models,
            families: families.into_iter().collect(),
            animations,
            skills,
            missing,
        });
    }
    Listing { classes: out, sounds_err: t.sounds_err.clone() }
}

impl Listing {
    /// Counts per kind over every class skill.
    pub fn kinds(&self) -> BTreeMap<Kind, usize> {
        let mut m = BTreeMap::new();
        for c in &self.classes {
            for s in &c.skills {
                *m.entry(s.kind).or_insert(0) += 1;
            }
        }
        m
    }
}
