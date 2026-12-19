//! castoverlay (monfx part 3): the skills.txt
//! `castoverlay` of a **monster** skill, drawn on the casting unit from the original HD overlay definition.
//!
//! # SOURCE tables
//! - skills.txt `castoverlay` of a row without `charclass` (25 monster rows in the installed tables, e.g. Resurrect
//!   181 / Resurrect2 327 / ZakarumHeal 179 / Bestow 182 -> `healing`, MonTeleport 184 -> `teleport`, Baal Nova 316 ->
//!   `fire_cast_2`).
//! - overlay.txt `Character` of that overlay names the HD folder: `data/hd/overlays/<Character>/<overlay>.json`
//!   (OverlayDefinition, one VfxDefinitionComponent on `entity_root`). HYPOTHESIS that the column is the folder;
//!   all 25 monster rows resolve to a present definition with it.
//! - **ShamanFire (160) names no castoverlay** (its row has no `castoverlay`, `stsound` or overlay column). What
//!   monster REPORT 27 listed as the missing "shamanexp (cast overlay)" is shafire1's `ExplosionMissile` (the
//!   impact, missiles.json -> shaman_fireball_explode_final), drawn by monfx part 1 (impact route), and the
//!   cast flash is the fallenshaman1 attack2 SpawnVFX (vfx_fallenshaman1_attack1_cast on L_weapon_attach), drawn by
//!   the monfx part 1 clip effects. Both are on int12-next54; branch shaman 3d2fa1fbc predates them.
//!
//! # Host policies and open items
//! - Trigger: monster `SkillStarted { skill_id, .. }` events, read with an own cursor ([`skill_starts`]); one
//!   instance per matching program.
//! - PORT of the approved player caster overlay rule (cast `CasterPlan`: one program instance on the
//!   caster from the cast start, actor world, identity transform, isRunning to the cast clip end,
//!   hardKillOnDestroy false lets born particles finish). The cast clip = the unit's drawn clip on the first frame
//!   after the event (HOST POLICY); its remaining time is the running time.
//! - HOST POLICY place: the unit root (ground position) + the entity offset, following the unit; orientation = unit facing.
//! - classic overlay.txt timing (`*Frames`, `AnimRate`, `LoopWaitTime`), light (`Radius`, colour), `PreDraw`,
//!   `StartSound` NOT ported (UNRESOLVED; the HD program carries its own timing).
//! - HOST TEST switch `D2R_MONFX_CASTOVERLAY_TEST=<skill id>`: every unit entering attack1 / attack2 counts as
//!   starting that skill (default off; for proofs only, because monster's casting units are not merged here).
//! - Off: `D2R_MONFX_CASTOVERLAY=0`.
//!
//! New work: no approval fixture covers a monster cast overlay. Human approval: none.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::super::cast::{tsv_rows, MissilePlan, Read, SKILLS_TXT, SubRole};
use super::{EffectMotion, EffectUnit};
use super::super::entity_vfx::{self, EntityVfx};
use super::super::cast::entity_units;

/// Off switch of the monster cast overlays.
pub const OFF_ENV_CASTOVERLAY: &str = "D2R_MONFX_CASTOVERLAY";
/// HOST TEST switch: a skill id every unit entering attack1 / attack2 starts.
pub const TEST_ENV_CASTOVERLAY: &str = "D2R_MONFX_CASTOVERLAY_TEST";
pub const OVERLAY_TXT: &str = "data/global/excel/overlay.txt";
/// Plan keys: base + overlay.txt `*ID` (one plan per overlay, shared by the skills that name it).
pub const CASTOVERLAY_KEY_BASE: u32 = 0x1160_e000;

pub fn castoverlay_on() -> bool {
    std::env::var(OFF_ENV_CASTOVERLAY).map_or(true, |v| v != "0")
}

fn test_skill() -> Option<i32> {
    std::env::var(TEST_ENV_CASTOVERLAY).ok().and_then(|v| v.trim().parse().ok())
}

/// One monster skill's cast overlay: skills.txt row -> overlay.txt row -> HD definition -> program.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct MonOverlay {
    pub skill_id: i32,
    pub skill: String,
    pub overlay: String,
    pub overlay_id: u32,
    pub definition: String,
    /// Primary program path (`programs[0]` mirror for external consumers).
    pub program: String,
    pub offset: [f32; 3],
    pub hard_kill_on_destroy: bool,
    pub(crate) programs: Vec<EntityVfx>,
}

impl MonOverlay {
    fn units(&self, anchor: [f32; 3], life_s: f32, motion: Arc<dyn EffectMotion>, label: String, policies: Vec<String>) -> Vec<EffectUnit> {
        let base = EffectUnit {
            missile: None,
            program: self.programs[0].program.clone(), anchor, delay_s: 0.0, life_s,
            offset: self.programs[0].offset, track: None, missile_frames: None, motion,
            running_for_life: true, hide_at_end: false, light: false, label, host_ints: Vec::new(),
            seed: None, policies, model_missile: false,
        };
        entity_units(&self.programs, base, None)
    }
}

/// The monster skill rows that name a castoverlay: (skill id, skill name, overlay name). Rows with a `charclass`
/// are player skills (cast's caster overlay).
pub fn monster_overlay_rows(skills: &[BTreeMap<String, String>]) -> Vec<(i32, String, String)> {
    skills
        .iter()
        .filter(|s| s.get("charclass").map_or(true, |c| c.is_empty()))
        .filter_map(|s| {
            let o = s.get("castoverlay").filter(|v| !v.is_empty())?;
            let id = s.get("*Id").and_then(|v| v.parse().ok())?;
            Some((id, s.get("skill").cloned().unwrap_or_default(), o.clone()))
        })
        .collect()
}

/// The single VfxDefinitionComponent program of an OverlayDefinition (cast caster overlay parse rules).
pub fn overlay_program(def: &Value, definition: &str) -> Result<(String, [f32; 3], bool), String> {
    overlay_program_for_skill(def, definition, None)
        .map(|p| (p.program, p.offset, p.hard_kill_on_destroy))
}

#[derive(Debug)]
pub(crate) struct OverlayProgram {
    pub program: String,
    pub offset: [f32; 3],
    pub hard_kill_on_destroy: bool,
    /// Only for distinguishing prepared caster bundles after selection.
    #[cfg_attr(not(test), allow(dead_code))]
    pub filtered_entity: Option<usize>,
}

fn validate_and_find_filtered_entity(
    def: &Value,
    definition: &str,
    source_skill: Option<&str>,
) -> Result<Option<usize>, String> {
    let mut filtered_entity = None;
    for (index, entity) in def["entities"].as_array().into_iter().flatten().enumerate() {
        let components = || entity["components"].as_array().into_iter().flatten();
        let mut effects = components().filter(|c| c["type"] == "VfxDefinitionComponent");
        let Some(effect) = effects.next() else { continue };
        let mut filters = components().filter(|c| c["type"] == "UnitSourceSkillFilterComponent");
        let Some(filter) = filters.next() else { continue };
        let Some(name) = filter["sourceSkill"].as_str().filter(|s| !s.trim().is_empty()) else {
            return Err(format!("{definition}: entity {index} has invalid sourceSkill"));
        };
        if filters.next().is_some() {
            return Err(format!("{definition}: entity {index} has multiple source skill filters"));
        }
        if source_skill == Some(name) {
            if effects.next().is_some() {
                return Err(format!("{definition}: entity {index} has multiple VFX components"));
            }
            if effect["filename"].as_str().is_some_and(|s| !s.is_empty()) {
                filtered_entity.get_or_insert(index);
            }
        }
    }
    Ok(filtered_entity)
}

/// Match the exact internal skills.txt name on each entity before checking its transform
/// or counting programs. No source context can authorize a skill-specific component.
pub(crate) fn overlay_program_for_skill(
    def: &Value,
    definition: &str,
    source_skill: Option<&str>,
) -> Result<OverlayProgram, String> {
    let filtered_entity = validate_and_find_filtered_entity(def, definition, source_skill)?;
    let selected = entity_vfx::resolve_one(def, definition, source_skill)?;
    Ok(OverlayProgram {
        program: selected.program, offset: selected.offset,
        hard_kill_on_destroy: selected.hard_kill, filtered_entity,
    })
}

pub(crate) fn overlay_programs_for_skill(
    def: &Value,
    definition: &str,
    source_skill: Option<&str>,
) -> Result<(Vec<EntityVfx>, Option<usize>), String> {
    let filtered_entity = validate_and_find_filtered_entity(def, definition, source_skill)?;
    let programs = overlay_programs(def, definition, source_skill)?;
    Ok((programs, filtered_entity))
}

pub(crate) fn overlay_programs(def: &Value, definition: &str, source_skill: Option<&str>) -> Result<Vec<EntityVfx>, String> {
    let programs = entity_vfx::resolve(def, definition, source_skill)?;
    if programs.is_empty() {
        return Err(format!("{definition}: no program"));
    }
    Ok(programs)
}

/// All monster cast overlays of the installed tables; per-row errors are returned beside the good rows.
pub fn load_overlays(read: Read) -> Result<(Vec<MonOverlay>, Vec<String>), String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let overlays = tsv_rows(&read(OVERLAY_TXT)?);
    let mut good = Vec::new();
    let mut bad = Vec::new();
    for (skill_id, skill, overlay) in monster_overlay_rows(&skills) {
        let Some(o) = overlays.iter().find(|r| r.get("overlay").is_some_and(|n| n.eq_ignore_ascii_case(&overlay))) else {
            bad.push(format!("{skill} ({skill_id}): overlay.txt has no {overlay}"));
            continue;
        };
        let ch = o.get("Character").map(String::as_str).unwrap_or("");
        let overlay_id = o.get("*ID").and_then(|v| v.parse().ok()).unwrap_or(0u32);
        if ch.is_empty() {
            bad.push(format!("{skill} ({skill_id}): overlay {overlay} has no Character folder"));
            continue;
        }
        match entity_vfx::load_overlay_json(read, ch, &overlay)
            .and_then(|(definition, d)| overlay_programs(&d, &definition, Some(&skill)).map(|programs| (definition, programs)))
        {
            Ok((definition, programs)) => {
                for vfx in &programs {
                    super::state::note_hard_kill(&vfx.program, vfx.hard_kill);
                }
                let (program, offset, hard_kill_on_destroy) = (programs[0].program.clone(), programs[0].offset, programs[0].hard_kill);
                good.push(MonOverlay { skill_id, skill, overlay: overlay.to_ascii_lowercase(), overlay_id, definition, program, offset, hard_kill_on_destroy, programs });
            }
            Err(e) => bad.push(format!("{skill} ({skill_id}): {e}")),
        }
    }
    Ok((good, bad))
}

pub const CASTOVERLAY_POLICY: &str = "monfx cast overlay: skills.txt castoverlay of a monster skill -> overlay.txt Character folder -> data/hd/overlays OverlayDefinition program (SOURCE tables, folder = Character HYPOTHESIS); one instance per program on the caster from SkillStarted to the drawn cast clip end, hardKillOnDestroy from the definition (PORT of the approved player caster overlay rule); place = unit root + entity offset following the unit, unit facing (HOST POLICY); classic overlay timing / light / sound NOT ported (UNRESOLVED); new work, human approval none; D2R_MONFX_CASTOVERLAY=0 off";

static OVERLAYS: Mutex<BTreeMap<i32, Arc<MonOverlay>>> = Mutex::new(BTreeMap::new());

/// Player-class skills cast by bosses and monsters in connected gameplay whose cast overlays
/// reuse already-packed player caster bundles (Izual Frost Nova 44, Mephisto Blizzard 59,
/// Uber Izual / Uber Baal Chilling Armor 60, Nova 48, Meteor 56).
const SHARED_SERVER_OVERLAY_SKILLS: &[i32] = &[44, 48, 56, 59, 60];

fn load_shared_server_overlays(read: Read) -> Vec<MonOverlay> {
    let Ok(sk_bytes) = read(SKILLS_TXT) else { return Vec::new() };
    let Ok(ov_bytes) = read(OVERLAY_TXT) else { return Vec::new() };
    let skills = tsv_rows(&sk_bytes);
    let overlays = tsv_rows(&ov_bytes);
    let mut out = Vec::new();
    for s in skills.iter() {
        let Some(skill_id) = s.get("*Id").and_then(|v| v.parse::<i32>().ok()) else { continue };
        if !SHARED_SERVER_OVERLAY_SKILLS.contains(&skill_id) || !crate::skill_identity::retail(skill_id as u32) {
            continue;
        }
        let Some(overlay) = s.get("castoverlay").filter(|v| !v.is_empty()) else { continue };
        let Some(o) = overlays.iter().find(|r| r.get("overlay").is_some_and(|n| n.eq_ignore_ascii_case(overlay))) else { continue };
        let ch = o.get("Character").map(String::as_str).unwrap_or("");
        let overlay_id = o.get("*ID").and_then(|v| v.parse().ok()).unwrap_or(0u32);
        if ch.is_empty() {
            continue;
        }
        let skill = s.get("skill").cloned().unwrap_or_default();
        if let Ok((definition, programs)) = entity_vfx::load_overlay_json(read, ch, overlay)
            .and_then(|(definition, d)| overlay_programs(&d, &definition, Some(&skill)).map(|programs| (definition, programs)))
        {
            for vfx in &programs {
                super::state::note_hard_kill(&vfx.program, vfx.hard_kill);
            }
            let (program, offset, hard_kill_on_destroy) = (programs[0].program.clone(), programs[0].offset, programs[0].hard_kill);
            out.push(MonOverlay { skill_id, skill, overlay: overlay.to_ascii_lowercase(), overlay_id, definition, program, offset, hard_kill_on_destroy, programs });
        }
    }
    out
}

/// One program-only plan per overlay named by a monster skill.
pub fn castoverlay_plans(read: Read, print: bool) -> Vec<(u32, std::result::Result<MissilePlan, String>)> {
    if !castoverlay_on() {
        if print {
            println!("906 monfx cast overlays off ({OFF_ENV_CASTOVERLAY}=0)");
        }
        return Vec::new();
    }
    let (good, bad) = match load_overlays(read) {
        Ok(v) => v,
        Err(e) => {
            if print {
                println!("906 monfx cast overlays WITHHELD ({e})");
            }
            return vec![(CASTOVERLAY_KEY_BASE, Err(format!("castoverlay: {e}")))];
        }
    };
    let mut plans: Vec<(u32, Result<MissilePlan, String>)> = Vec::new();
    for o in &good {
        let key = CASTOVERLAY_KEY_BASE + o.overlay_id;
        if let Some((_, Ok(plan))) = plans.iter_mut().find(|(id, _)| *id == key) {
            for entry in &o.programs {
                if !plan.programs.iter().any(|p| p.program == entry.program) {
                    plan.programs.push(entry.clone());
                }
            }
        } else {
            let mut plan = super::diabclip::clip_plan(key, &format!("monfx cast overlay {}", o.overlay), &o.programs[0].program, 1.0);
            plan.programs.clone_from(&o.programs);
            plan.offset = o.programs[0].offset;
            plans.push((key, Ok(plan)));
        }
    }
    if print {
        for o in &good {
            for vfx in &o.programs {
                println!("906 monfx cast overlay {} ({}) -> {} -> {} (SOURCE)", o.skill, o.skill_id, o.definition, vfx.program);
            }
        }
        for b in &bad {
            println!("906 monfx cast overlay WITHHELD {b}");
        }
        if let Ok(mut g) = OVERLAYS.lock() {
            let mut map: BTreeMap<i32, Arc<MonOverlay>> = good.into_iter().map(|o| (o.skill_id, Arc::new(o))).collect();
            for shared in load_shared_server_overlays(read) {
                map.entry(shared.skill_id).or_insert_with(|| Arc::new(shared));
            }
            *g = map;
        }
    }
    plans
}

/// The monster cast overlay plans packed
/// beside `plans` (the player's skill plans, already collected). A program that a player caster overlay packs
/// (light_cast_1 / 2, fire_cast_1 / 2, ice_cast_2 / 3, teleport) is left out: packing it as a clip plan made cast
/// skip the player's caster bundle (`fx-1137cast<overlay>`, EffectOverlay host) and pack the program as a missile job.
/// The monster overlay of such a program draws the player's caster bundle instead (same program, looked up by
/// program in the catalogue: the caster loop binds it under the program), so the player's pack is unchanged. The
/// runtime plan list (build_cast_state, `print`) takes the same filter, so it names the bundles the pack wrote.
pub fn pack_plans(read: Read, plans: &[MissilePlan], print: bool) -> Vec<(u32, std::result::Result<MissilePlan, String>)> {
    let casters: std::collections::BTreeSet<String> = plans.iter().flat_map(|p| {
        p.caster.iter().map(|c| c.program.to_ascii_lowercase()).chain(
            p.subs.iter().filter(|s| s.role == SubRole::Caster)
                .flat_map(|s| s.plan.programs.iter().map(|v| v.program.to_ascii_lowercase()))
        )
    }).collect();
    let mut overlays = castoverlay_plans(read, print);
    overlays.retain_mut(|(_, result)| {
        let Ok(plan) = result else { return true };
        plan.programs.retain(|p| !casters.contains(&p.program.to_ascii_lowercase()));
        let Some(first) = plan.programs.first() else { return false };
        plan.program.clone_from(&first.program);
        plan.offset = first.offset;
        true
    });
    overlays
}

/// The casts in monster events read with `cursor`: one (unit, skill id) per `SkillStarted` (item 5 of root 09:02:
/// the overlay starts from the event itself, no hook in monster).
pub fn skill_starts(events: &[crate::map_units::UnitEvent]) -> Vec<(u64, i32)> {
    events.iter().filter_map(|e| match &e.kind {
        crate::map_units::UnitEventKind::SkillStarted { skill_id, .. } => Some((e.id, *skill_id)),
        _ => None,
    }).collect()
}

/// Owner motion: the unit root (ground position) as it moves, the facing at the start.
pub struct UnitFollow {
    pub unit: u64,
    pub anchor: [f32; 3],
    pub dir: [f32; 3],
    last: Mutex<[f32; 3]>,
}
impl UnitFollow {
    pub fn new(unit: u64, anchor: [f32; 3], dir: [f32; 3]) -> Self {
        Self { unit, anchor, dir, last: Mutex::new(anchor) }
    }
}
impl EffectMotion for UnitFollow {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(u) = crate::map_units::unit(self.unit) {
            *last = u.pos;
        }
        (std::array::from_fn(|j| last[j] - self.anchor[j]), self.dir)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
}

#[derive(Default)]
struct State {
    /// HOST TEST: the last clip seen per unit.
    clips: BTreeMap<u64, String>,
    printed: Vec<String>,
    /// overlay -> instances started.
    counts: BTreeMap<String, u64>,
    /// SkillStarted of a skill without an overlay (skill id -> count).
    none: BTreeMap<i32, u64>,
    failures: u64,
    /// monster event cursor (`SkillStarted` events).
    cursor: u64,
}
static STATE: Mutex<Option<State>> = Mutex::new(None);

/// HOST TEST: true when the unit entered an attack clip this frame.
fn entered_attack(prev: Option<&String>, clip: &str) -> bool {
    (clip == "attack1" || clip == "attack2") && prev.map_or(false, |p| p != clip)
}

/// Scene HOOK, every frame after the clip effects: the overlays of the casts started since the last frame.
pub fn castoverlay_frame(s: &mut super::super::ParticleStreamer, root: &std::path::Path) {
    if !castoverlay_on() {
        return;
    }
    let Ok(table) = OVERLAYS.lock().map(|g| g.clone()) else { return };
    let units = crate::map_units::unit_clips();
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = guard.get_or_insert_with(State::default);
    let mut started = skill_starts(&crate::map_units::take_unit_events(&mut st.cursor));
    if let Some(test) = test_skill() {
        let present: std::collections::BTreeSet<u64> = units.iter().map(|u| u.id).collect();
        st.clips.retain(|u, _| present.contains(u));
        for uc in &units {
            let prev = st.clips.insert(uc.id, uc.clip.clone());
            if entered_attack(prev.as_ref(), &uc.clip) {
                started.push((uc.id, test));
            }
        }
    }
    for (id, skill_id) in started {
        let Some(o) = table.get(&skill_id) else {
            *st.none.entry(skill_id).or_default() += 1;
            continue;
        };
        let (Some(u), Some(uc)) = (crate::map_units::unit(id), units.iter().find(|c| c.id == id)) else { continue };
        let dir = [u.facing.cos(), 0.0, u.facing.sin()];
        let life = (uc.dur - uc.t).max(0.0);
        let first = !st.printed.contains(&o.overlay);
        let mut started_any = false;
        let layers = o.units(u.pos, life,
            Arc::new(UnitFollow::new(id, u.pos, dir)),
            format!("{} {} cast overlay {} (monfx, unit {id})", u.monstats, o.skill, o.overlay),
            if first { vec![CASTOVERLAY_POLICY.into()] } else { Vec::new() },
        );
        for unit in layers {
            match super::super::cast::CastFx::equipment_fx(root, &s.catalogue, unit) {
                Ok(fx) => {
                    s.casts.push(fx);
                    if !started_any { *st.counts.entry(o.overlay.clone()).or_default() += 1; }
                    if first && !started_any {
                        st.printed.push(o.overlay.clone());
                        println!("906 monfx cast overlay {} of {} ({}) at {:?} clip {} life {life:.3} s (unit {id}); {CASTOVERLAY_POLICY}", o.overlay, o.skill, o.skill_id, u.pos, uc.clip);
                    }
                    started_any = true;
                }
                Err(err) => {
                    if st.failures == 0 {
                        println!("906 monfx cast overlay {} not started ({err})", o.overlay);
                    }
                    st.failures += 1;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Server monsters (connected world): the host pushes every non-queued monster `0x4C` / `0x4D` cast
// ([`push_server_cast`]); [`castoverlay_server_frame`] starts the skill's overlay on the external unit once it
// plays the cast clip. The offline `SkillStarted` path above never sees these units.
// ---------------------------------------------------------------------------------------------------------------

pub const CASTOVERLAY_SERVER_POLICY: &str = "monfx cast overlay of a server monster: every non-queued 0x4C / 0x4D cast of a monster skill with a castoverlay starts each program on the caster (SOURCE tables as above), not again while the same overlay still runs on that unit; it starts when the unit plays the cast clip (the server's mode, or the sq state clip) and runs to that clip's end (HOST POLICY, as the offline path); a cast whose unit plays no fresh cast clip within 0.25 s is withheld (HOST POLICY); place = unit root + entity offset following the unit, unit facing (HOST POLICY)";

/// How long a pushed cast waits for its unit to play the cast clip (s, HOST POLICY).
pub const SERVER_WAIT_S: f32 = 0.25;
/// Clip clock slack over the cast's age: one host frame plus the inbox hand-over (s, HOST POLICY).
const SERVER_SLACK_S: f32 = 0.1;

#[derive(Clone, Debug, PartialEq)]
struct ServerCast {
    server_id: u32,
    skill_id: i32,
    age_s: f32,
}

#[derive(Default)]
struct Server {
    pending: Vec<ServerCast>,
    /// (external key, overlay) -> seconds the started instance still runs.
    running: BTreeMap<(u64, String), f32>,
    counts: BTreeMap<String, u64>,
    withheld: BTreeMap<String, u64>,
    printed: Vec<String>,
    failures: u64,
}
static SERVER: Mutex<Option<Server>> = Mutex::new(None);

/// A server monster's non-queued `0x4C` / `0x4D` cast of `skill_id` by unit `server_id`.
pub fn push_server_cast(server_id: u32, skill_id: i32) {
    if !castoverlay_on() {
        return;
    }
    let mut g = SERVER.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(Server::default).pending.push(ServerCast { server_id, skill_id, age_s: 0.0 });
}

/// The modes a monster casts a skill in (A1, A2, SC, S1..S3, SQ).
pub fn cast_mode(mode: crate::map_units::UnitMode) -> bool {
    use crate::map_units::UnitMode as M;
    matches!(mode, M::Attack1 | M::Attack2 | M::Cast | M::Skill1 | M::Skill2 | M::Skill3 | M::HirelingJab)
}

/// What one pushed cast does this frame.
#[derive(Clone, Debug, PartialEq)]
pub enum ServerStep {
    Wait,
    /// The same overlay still runs on the unit: nothing new.
    Running,
    Withhold(&'static str),
    /// Start with this running time (s).
    Start(f32),
}

/// The drawn state of the casting unit: mode, clip clock (s since the mode began) and the drawn clip's length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CastUnit {
    pub mode: crate::map_units::UnitMode,
    pub clip_t: f32,
    pub clip_s: Option<f32>,
}

/// The rule for a cast pushed `age_s` ago: start once the unit plays a cast clip that began no earlier than the cast
/// (its clock at most the age plus the slack), for the rest of that clip; wait up to [`SERVER_WAIT_S`].
pub fn server_step(age_s: f32, unit: Option<CastUnit>, running: bool) -> ServerStep {
    if running {
        return ServerStep::Running;
    }
    let late = age_s > SERVER_WAIT_S;
    let Some(u) = unit else {
        return if late { ServerStep::Withhold("no drawn unit") } else { ServerStep::Wait };
    };
    if !cast_mode(u.mode) || u.clip_t > age_s + SERVER_SLACK_S {
        return if late { ServerStep::Withhold("no fresh cast clip") } else { ServerStep::Wait };
    }
    match u.clip_s {
        Some(d) => ServerStep::Start((d - u.clip_t).max(0.0)),
        None => ServerStep::Withhold("cast clip not loaded"),
    }
}

/// Owner motion of a server unit: its root (ground position) as it moves, the facing at the start.
pub struct ExternalFollow {
    pub key: u64,
    pub anchor: [f32; 3],
    pub dir: [f32; 3],
    last: Mutex<[f32; 3]>,
}
impl ExternalFollow {
    pub fn new(key: u64, anchor: [f32; 3], dir: [f32; 3]) -> Self {
        Self { key, anchor, dir, last: Mutex::new(anchor) }
    }
}
impl EffectMotion for ExternalFollow {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = crate::map_external_units::with_external_units(|s| s.get(self.key).map(|u| u.pos)) {
            *last = p;
        }
        (std::array::from_fn(|j| last[j] - self.anchor[j]), self.dir)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
}

/// The latest spawn of server unit `server_id`: (external key, unit, the drawn clip).
fn server_unit(server_id: u32) -> Option<(u64, crate::map_external_units::ExternalUnit, &'static str)> {
    crate::map_external_units::with_external_units(|s| {
        let (key, u) = s
            .iter()
            .filter_map(|(k, u)| crate::world_frame::server_unit(k).filter(|(sid, _)| *sid == server_id).map(|(_, g)| (g, k, u)))
            .max_by_key(|(g, _, _)| *g)
            .map(|(_, k, u)| (k, u.clone()))?;
        let id = crate::map_external_units::external_id(key)?;
        let clip = s.clips().get(&id).copied().unwrap_or(u.mode.clip());
        Some((key, u, clip))
    })
}

/// Scene HOOK, every frame after the offline cast overlays: the overlays of the server monsters' pushed casts.
/// `clip_s(monstats, clip)` = the loaded clip length.
pub fn castoverlay_server_frame(s: &mut super::super::ParticleStreamer, root: &std::path::Path, dt: f32, clip_s: &dyn Fn(&str, &str) -> Option<f32>) {
    if !castoverlay_on() {
        return;
    }
    let mut guard = SERVER.lock().unwrap_or_else(|e| e.into_inner());
    let Some(st) = guard.as_mut() else { return };
    let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
    st.running.retain(|_, left| {
        *left -= dt;
        *left > 0.0
    });
    if st.pending.is_empty() {
        return;
    }
    let Ok(table) = OVERLAYS.lock().map(|g| g.clone()) else { return };
    let pending = std::mem::take(&mut st.pending);
    for mut cast in pending {
        cast.age_s += dt;
        let Some(o) = table.get(&cast.skill_id) else { continue };
        let found = server_unit(cast.server_id);
        let unit = found.as_ref().map(|(_, u, clip)| CastUnit { mode: u.mode, clip_t: u.clip_t, clip_s: clip_s(&u.monstats, clip) });
        let running = found.as_ref().is_some_and(|(key, _, _)| st.running.contains_key(&(*key, o.overlay.clone())));
        let life = match server_step(cast.age_s, unit, running) {
            ServerStep::Wait => {
                st.pending.push(cast);
                continue;
            }
            ServerStep::Running => continue,
            ServerStep::Withhold(why) => {
                let n = st.withheld.entry(format!("{} {why}", o.overlay)).or_default();
                if *n == 0 {
                    println!("906 monfx cast overlay {} of {} ({}) WITHHELD on server unit {}: {why}", o.overlay, o.skill, o.skill_id, cast.server_id);
                }
                *n += 1;
                continue;
            }
            ServerStep::Start(life) => life,
        };
        let Some((key, u, clip)) = found else { continue };
        let facing = u.facing.unwrap_or(0.0);
        let dir = [facing.cos(), 0.0, facing.sin()];
        let first = !st.printed.contains(&o.overlay);
        let mut started_any = false;
        let layers = o.units(u.pos, life,
            Arc::new(ExternalFollow::new(key, u.pos, dir)),
            format!("{} {} cast overlay {} (monfx, server unit {})", u.monstats, o.skill, o.overlay, cast.server_id),
            if first { vec![CASTOVERLAY_POLICY.into(), CASTOVERLAY_SERVER_POLICY.into()] } else { Vec::new() },
        );
        for unit in layers {
            match super::super::cast::CastFx::equipment_fx(root, &s.catalogue, unit) {
                Ok(fx) => {
                    s.casts.push(fx);
                    st.running.insert((key, o.overlay.clone()), life.max(1e-3));
                    if !started_any { *st.counts.entry(o.overlay.clone()).or_default() += 1; }
                    if first && !started_any {
                        st.printed.push(o.overlay.clone());
                        println!("906 monfx cast overlay {} of {} ({}) at {:?} clip {clip} life {life:.3} s (server unit {}); {CASTOVERLAY_SERVER_POLICY}", o.overlay, o.skill, o.skill_id, u.pos, cast.server_id);
                    }
                    started_any = true;
                }
                Err(err) => {
                    if st.failures == 0 {
                        println!("906 monfx cast overlay {} not started on server unit {} ({err})", o.overlay, cast.server_id);
                    }
                    st.failures += 1;
                }
            }
        }
    }
}

/// Play report receipt.
pub fn castoverlay_report() -> serde_json::Value {
    let g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let srv = SERVER.lock().unwrap_or_else(|e| e.into_inner());
    serde_json::json!({
        "on": castoverlay_on(),
        "offSwitch": OFF_ENV_CASTOVERLAY,
        "testSwitch": TEST_ENV_CASTOVERLAY,
        "started": g.as_ref().map(|s| s.counts.clone()).unwrap_or_default(),
        "skillsWithoutOverlay": g.as_ref().map(|s| s.none.iter().map(|(k, v)| (k.to_string(), *v)).collect::<BTreeMap<_, _>>()).unwrap_or_default(),
        "startFailures": g.as_ref().map_or(0, |s| s.failures),
        "server": {
            "started": srv.as_ref().map(|s| s.counts.clone()).unwrap_or_default(),
            "withheld": srv.as_ref().map(|s| s.withheld.clone()).unwrap_or_default(),
            "startFailures": srv.as_ref().map_or(0, |s| s.failures),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kv: &[(&str, &str)]) -> BTreeMap<String, String> {
        kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn only_monster_rows_with_an_overlay() {
        let skills = vec![
            row(&[("skill", "ShamanFire"), ("*Id", "160"), ("castoverlay", "")]),
            row(&[("skill", "Resurrect"), ("*Id", "181"), ("castoverlay", "healing")]),
            row(&[("skill", "Nova"), ("*Id", "48"), ("castoverlay", "light_cast_1"), ("charclass", "sor")]),
        ];
        assert_eq!(monster_overlay_rows(&skills), vec![(181, "Resurrect".to_string(), "healing".to_string())]);
    }

    #[test]
    fn source_skill_overlay_filters_before_transform_and_uniqueness() {
        use serde_json::json;

        let other = json!({"components": [
            {"type": "UnitSourceSkillFilterComponent", "sourceSkill": "Other"},
            {"type": "TransformDefinitionComponent", "scale": {"x": 2}},
            {"type": "VfxDefinitionComponent", "filename": "other"}
        ]});
        let selected = json!({"components": [
            {"type": "VfxDefinitionComponent", "filename": "chosen", "hardKillOnDestroy": true},
            {"type": "TransformDefinitionComponent", "position": {"x": 3, "y": -2, "z": 1},
             "orientation": {"w": 1}, "scale": {"x": 1, "y": 1, "z": 1}},
            {"type": "UnitSourceSkillFilterComponent", "sourceSkill": "Exact Name"}
        ]});
        let def = json!({"entities": [other, selected]});
        let pick = |d: &Value, name: &str| overlay_program_for_skill(d, "test", Some(name));
        let p = pick(&def, "Exact Name").unwrap();
        assert_eq!(p.program, "chosen");
        assert_eq!(p.offset, [3., -2., 1.]);
        assert!(p.hard_kill_on_destroy);
        assert!(pick(&def, "Other").unwrap_err().contains("scale"));
        for name in ["", "Unknown", "exact name", "Exact", "Exact Name "] {
            assert!(pick(&def, name).unwrap_err().contains("no program"), "{name:?}");
        }
        assert!(overlay_program(&json!({"entities": [selected]}), "test").is_err());

        let plain = json!({"components": [{"type": "VfxDefinitionComponent", "filename": "plain"}]});
        let single = json!({"entities": [plain]});
        assert_eq!(overlay_program(&single, "test").unwrap(), ("plain".into(), [0.; 3], false));
        assert_eq!(pick(&single, "Exact Name").unwrap().filtered_entity, None);
        for ambiguous in [
            json!({"entities": [selected, selected]}),
            json!({"entities": [plain, selected]}),
            json!({"entities": [plain, plain]}),
        ] {
            assert!(pick(&ambiguous, "Exact Name").unwrap_err().contains("2 programs"));
        }
    }

    #[test]
    fn source_skill_overlay_rejects_malformed_filters_and_multiple_matches() {
        use serde_json::json;

        let vfx = json!({"type": "VfxDefinitionComponent", "filename": "test"});
        let filter = json!({"type": "UnitSourceSkillFilterComponent", "sourceSkill": "A"});
        for components in [
            json!([vfx, {"type": "UnitSourceSkillFilterComponent"}]),
            json!([vfx, {"type": "UnitSourceSkillFilterComponent", "sourceSkill": ""}]),
            json!([vfx, {"type": "UnitSourceSkillFilterComponent", "sourceSkill": 1}]),
            json!([vfx, filter, filter]),
            json!([vfx, filter, vfx]),
        ] {
            let def = json!({"entities": [{"components": components}]});
            assert!(overlay_program_for_skill(&def, "test", Some("A")).is_err());
        }
    }

    #[test]
    fn layered_overlay_filters_and_scales_each_program() {
        let def = serde_json::json!({"entities": [
            {"components":[{"type":"VfxDefinitionComponent","filename":"base"}]},
            {"components":[
                {"type":"VfxDefinitionComponent","filename":"glow","hardKillOnDestroy":true},
                {"type":"TransformDefinitionComponent","position":{"y":4},"scale":{"x":1.5,"y":1.5,"z":1.5}},
                {"type":"UnitSourceSkillFilterComponent","sourceSkill":"Alpha"}
            ]}
        ]});
        let read = |path: &str| match path {
            SKILLS_TXT => Ok(b"*Id\tskill\tcastoverlay\n1\tAlpha\tcast\n2\tBeta\tcast".to_vec()),
            OVERLAY_TXT => Ok(b"*ID\toverlay\tCharacter\n8\tcast\tcommon".to_vec()),
            "data/hd/overlays/common/cast.json" => Ok(def.to_string().into_bytes()),
            _ => Err(path.to_string()),
        };
        let (rows, bad) = load_overlays(&read).unwrap();
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(rows[1].programs.len(), 1);
        let motion: Arc<dyn EffectMotion> = Arc::new(super::super::Fixed { dir: [1., 0., 0.] });
        let units = rows[0].units([0.; 3], 1., motion.clone(), String::new(), Vec::new());
        assert_eq!(units.len(), 2);
        assert!(Arc::ptr_eq(&motion, &units[0].motion));
        assert_eq!(units[0].motion.scale_at(0.), 1.);
        assert_eq!(units[1].motion.scale_at(0.), 1.5);
        assert_eq!(units[1].program, "glow");
        assert_eq!(units[1].offset, [0., 4., 0.]);
        assert!(units[1].hide_at_end);
        assert_eq!(units[1].motion.path(0.5), motion.path(0.5));
    }

    #[test]
    fn load_overlays_resolves_norm_key_and_multi_vfx_and_preserves_errors() {
        let def = serde_json::json!({"entities": [
            {"name": "main", "components": [
                {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/test/castoverlay_multi_main.particles", "hardKillOnDestroy": false}
            ]},
            {"name": "light", "components": [
                {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/test/castoverlay_multi_light.particles", "hardKillOnDestroy": true},
                {"type": "TransformDefinitionComponent", "position": {"y": 2}, "scale": {"x": 1.25, "y": 1.25, "z": 1.25}}
            ]}
        ]});
        let read = |path: &str| match path {
            SKILLS_TXT => Ok(b"*Id\tskill\tcastoverlay\n10\tMultiCast\tcastfx2\n11\tEmptyCast\temptyov\n12\tMissingCast\tmissing2".to_vec()),
            OVERLAY_TXT => Ok(b"*ID\toverlay\tCharacter\n1\tcastfx2\tcommon\n2\temptyov\tcommon\n3\tmissing2\tcommon".to_vec()),
            "data/hd/overlays/common/castfx_2.json" => Ok(def.to_string().into_bytes()),
            "data/hd/overlays/common/emptyov.json" => Ok(br#"{"entities":[]}"#.to_vec()),
            _ => Err(format!("{path} missing")),
        };
        let (rows, bad) = load_overlays(&read).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].definition, "data/hd/overlays/common/castfx_2.json");
        assert_eq!(rows[0].programs.len(), 2);
        assert_eq!(rows[0].program, "data/hd/vfx/test/castoverlay_multi_main.particles");
        assert!(!rows[0].hard_kill_on_destroy);
        assert_eq!(super::super::state::hard_kill_of("data/hd/vfx/test/castoverlay_multi_main.particles"), Some(false));
        assert_eq!(super::super::state::hard_kill_of("data/hd/vfx/test/castoverlay_multi_light.particles"), Some(true));
        let motion: Arc<dyn EffectMotion> = Arc::new(super::super::Fixed { dir: [1., 0., 0.] });
        let units = rows[0].units([0.; 3], 1., motion, String::new(), Vec::new());
        assert_eq!(units.len(), 2);
        assert_eq!(units[1].program, "data/hd/vfx/test/castoverlay_multi_light.particles");
        assert_eq!(units[1].offset, [0., 2., 0.]);
        assert_eq!(units[1].motion.scale_at(0.), 1.25);
        assert!(units[1].hide_at_end);
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(bad.iter().any(|b| b.contains("emptyov.json: no program")), "{bad:?}");
        assert!(bad.iter().any(|b| b.contains("missing2.json missing")), "{bad:?}");
    }

    #[test]
    fn pack_plans_filters_secondary_player_caster_sub_programs() {
        let shared_ov = serde_json::json!({"entities": [
            {"name": "primary", "components": [{"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/test/shared_primary.particles"}]},
            {"name": "secondary", "components": [{"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/test/shared_secondary.particles"}]}
        ]});
        let mixed_ov = serde_json::json!({"entities": [
            {"name": "secondary", "components": [{"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/test/shared_secondary.particles"}]},
            {"name": "monster", "components": [
                {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/test/monster_only.particles"},
                {"type": "TransformDefinitionComponent", "position": {"y": 3}}
            ]}
        ]});
        let read = |path: &str| match path {
            SKILLS_TXT => Ok(b"*Id\tskill\tcastoverlay\n20\tSharedMon\tsharedov\n21\tMixedMon\tmixedov".to_vec()),
            OVERLAY_TXT => Ok(b"*ID\toverlay\tCharacter\n1\tsharedov\tcommon\n2\tmixedov\tcommon".to_vec()),
            "data/hd/overlays/common/sharedov.json" => Ok(shared_ov.to_string().into_bytes()),
            "data/hd/overlays/common/mixedov.json" => Ok(mixed_ov.to_string().into_bytes()),
            _ => Err(format!("{path} missing")),
        };
        let mut player = super::super::diabclip::clip_plan(1, "PlayerSkill", "data/hd/vfx/test/missile.particles", 1.0);
        player.caster = Some(super::super::super::cast::CasterPlan {
            overlay: "sharedov".into(),
            definition: "data/hd/overlays/common/sharedov.json".into(),
            program: "data/hd/vfx/test/shared_primary.particles".into(),
            offset: [0.0; 3],
            hard_kill_on_destroy: false,
        });
        player.add_caster_layers(vec![
            EntityVfx { entity: "primary".into(), program: "data/hd/vfx/test/shared_primary.particles".into(), offset: [0.0; 3], scale: 1.0, track: None, hard_kill: false },
            EntityVfx { entity: "secondary".into(), program: "data/hd/vfx/test/shared_secondary.particles".into(), offset: [0.0; 3], scale: 1.0, track: None, hard_kill: false },
        ]);
        let packed = pack_plans(&read, &[player], false);
        assert_eq!(packed.len(), 1);
        let plan = packed[0].1.as_ref().unwrap();
        assert_eq!(plan.program, "data/hd/vfx/test/monster_only.particles");
        assert_eq!(plan.offset, [0.0, 3.0, 0.0]);
        assert_eq!(plan.programs.len(), 1);
        assert_eq!(plan.programs[0].program, "data/hd/vfx/test/monster_only.particles");
    }

    #[test]
    fn overlay_definition_single_program() {
        let def: Value = serde_json::from_str(r#"{"type":"OverlayDefinition","name":"healing","entities":[{"type":"Entity","name":"entity_root","components":[{"type":"VfxDefinitionComponent","filename":"data/hd/vfx/particles/overlays/common/healing/fx_healing.particles","hardKillOnDestroy":false}]}]}"#).unwrap();
        let (p, o, h) = overlay_program(&def, "healing.json").unwrap();
        assert_eq!((p.as_str(), o, h), ("data/hd/vfx/particles/overlays/common/healing/fx_healing.particles", [0.0; 3], false));
    }

    /// Item 5: one cast per `SkillStarted` event, other kinds ignored.
    #[test]
    fn skill_started_events_start_casts() {
        use crate::map_units::{UnitEvent, UnitEventKind as K};
        let ev = |seq: u64, id: u64, kind: K| UnitEvent { seq, id, monstats: "fallenshaman".into(), kind, world: [0.0; 3], class: Default::default(), get_hit: false, hit_class: None };
        let events = vec![
            ev(1, 7, K::AttackStarted { clip: "attack2".into() }),
            ev(2, 7, K::SkillStarted { skill: "Resurrect".into(), skill_id: 181, sequence: "seq_shamanresurrect".into(), clip: "attack2".into(), target: [0.0; 3] }),
            ev(3, 9, K::SkillStarted { skill: "ShamanFire".into(), skill_id: 160, sequence: String::new(), clip: "attack1".into(), target: [0.0; 3] }),
        ];
        assert_eq!(skill_starts(&events), vec![(7, 181), (9, 160)]);
    }

    #[test]
    fn test_switch_fires_on_attack_entry_only() {
        assert!(entered_attack(Some(&"walk".to_string()), "attack2"));
        assert!(!entered_attack(Some(&"attack2".to_string()), "attack2"));
        assert!(!entered_attack(None, "attack1"));
        assert!(!entered_attack(Some(&"walk".to_string()), "gethit"));
    }

    /// Server monsters: the overlay starts once the unit plays a fresh cast clip, for the rest of that clip; it waits
    /// up to 0.25 s, is withheld after, and is not started again while the same overlay runs on the unit.
    #[test]
    fn server_casts_start_on_the_fresh_cast_clip() {
        use crate::map_units::UnitMode as M;
        let u = |mode, clip_t, clip_s| Some(CastUnit { mode, clip_t, clip_s });
        // The mode update arrived with the cast: SQ (Resurrect's attack2 state clip, 1.25 s) 0.0625 s in.
        assert_eq!(server_step(0.016, u(M::HirelingJab, 0.0625, Some(1.25)), false), ServerStep::Start(1.1875));
        assert_eq!(server_step(0.016, u(M::Attack2, 0.0, Some(0.8)), false), ServerStep::Start(0.8));
        // Not yet in the cast mode, or still the previous cast's clock: wait, then withhold.
        assert_eq!(server_step(0.1, u(M::Walk, 0.0, Some(1.0)), false), ServerStep::Wait);
        assert_eq!(server_step(0.05, u(M::Attack2, 0.6, Some(0.8)), false), ServerStep::Wait);
        assert_eq!(server_step(0.3, u(M::Neutral, 0.0, Some(1.0)), false), ServerStep::Withhold("no fresh cast clip"));
        assert_eq!(server_step(0.1, None, false), ServerStep::Wait);
        assert_eq!(server_step(0.3, None, false), ServerStep::Withhold("no drawn unit"));
        // A clip clock past the clip end gives no running time; an unloaded clip is withheld.
        assert_eq!(server_step(0.2, u(M::Cast, 0.25, Some(0.2)), false), ServerStep::Start(0.0));
        assert_eq!(server_step(0.0, u(M::Cast, 0.0, None), false), ServerStep::Withhold("cast clip not loaded"));
        // The same overlay still runs on the unit.
        assert_eq!(server_step(0.0, u(M::HirelingJab, 0.0, Some(1.2)), true), ServerStep::Running);
        for m in [M::Attack1, M::Attack2, M::Cast, M::Skill1, M::Skill2, M::Skill3, M::HirelingJab] {
            assert!(cast_mode(m), "{m:?}");
        }
        for m in [M::Neutral, M::Walk, M::Run, M::GetHit, M::Block, M::Knockback, M::Death, M::Dead] {
            assert!(!cast_mode(m), "{m:?}");
        }
    }

    /// Installed tables: ShamanFire names nothing, Resurrect -> common/healing -> fx_healing, all monster rows bind.
    #[test]
    fn installed_monster_overlays() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read(rel).map_err(|e| format!("{rel}: {}", e.0));
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let rows = monster_overlay_rows(&skills);
        assert!(!rows.iter().any(|r| r.0 == 160), "ShamanFire names no castoverlay");
        let (good, bad) = load_overlays(&read).unwrap();
        for o in &good {
            println!("{} {} {} {:?}", o.skill_id, o.skill, o.definition, o.programs);
        }
        // death_sentry.json (mon death sentry 312, Sigil Death Explosion 403) is an empty OverlayDefinition (SOURCE):
        // nothing to draw, withheld with a console line.
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert!(bad.iter().all(|b| b.contains("death_sentry.json: no program")), "{bad:?}");
        assert_eq!(good.len() + bad.len(), rows.len());
        let r = good.iter().find(|o| o.skill_id == 181).unwrap();
        assert_eq!((r.definition.as_str(), r.programs[0].program.as_str()), ("data/hd/overlays/common/healing.json", "data/hd/vfx/particles/overlays/common/healing/fx_healing.particles"));
    }

    fn read_flare(rel: &str) -> std::result::Result<Vec<u8>, String> {
        use std::path::{Path, PathBuf};
        let repo = std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        d2r_assets::gamefiles::read_under(&repo.join(super::super::super::cast::EXTRACTED), rel).map_err(|e| format!("{rel}: {e}"))
    }

    /// Root 10:27 blocker: with Telekinesis 43 (castoverlay light_cast_2) in the plans, the monster plans of the
    /// light_cast_2 program are not packed; those of programs no player caster uses (healing) still are.
    #[test]
    #[ignore = "reads the installed tables (D2R_ROOT)"]
    fn pack_plans_leave_player_caster_programs() {
        let tk = crate::map_particles::castapi::plan_of(&read_flare, 43).unwrap();
        let cp = tk.caster.clone().expect("Telekinesis castoverlay");
        assert_eq!(cp.overlay.to_ascii_lowercase(), "light_cast_2");
        let all: Vec<String> = castoverlay_plans(&read_flare, false).into_iter().filter_map(|(_, p)| p.ok()).map(|p| p.program).collect();
        assert!(all.iter().any(|p| p.eq_ignore_ascii_case(&cp.program)), "a monster overlay (Colossal Thunder Storm 414) shares light_cast_2: {all:?}");
        let packed: Vec<String> = pack_plans(&read_flare, &[tk], false).into_iter().filter_map(|(_, p)| p.ok()).map(|p| p.program).collect();
        assert!(!packed.iter().any(|p| p.eq_ignore_ascii_case(&cp.program)), "{packed:?}");
        assert!(packed.iter().any(|p| p.ends_with("fx_healing.particles")), "{packed:?}");
        assert_eq!(packed.len() + 1, all.len());
    }

    /// Root 10:27 blocker proof: the player's caster bundle of a program a monster cast overlay shares (Telekinesis
    /// 43 -> light_cast_2, shared with Colossal Thunder Storm 414) is present and byte-identical with and without the
    /// monster cast overlay plans (`D2R_MONFX_CASTOVERLAY=0`). Two fresh caches; run alone (sets the env var).
    #[test]
    #[ignore = "packs the installed Telekinesis cast entry twice (D2R_ROOT); run alone, it sets D2R_MONFX_CASTOVERLAY"]
    fn player_caster_bundle_unchanged_by_monster_overlays() {
        use super::super::super::cast::{CastSorc, EXTRACTED};
        use std::path::{Path, PathBuf};
        let repo = std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let cp = crate::map_particles::castapi::plan_of(&read_flare, 43).unwrap().caster.expect("Telekinesis castoverlay");
        let key = format!("fx-{}", cp.bundle_key());
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo.join(EXTRACTED)]);
        let pack = |on: bool| -> BTreeMap<String, Vec<u8>> {
            unsafe { std::env::set_var(OFF_ENV_CASTOVERLAY, if on { "1" } else { "0" }) };
            let dir = std::env::temp_dir().join(format!("castoverlay-pack-{}-{on}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
            let entry = cache.ensure(&CastSorc(vec![43]), &src).unwrap();
            let mut files = BTreeMap::new();
            let mut stack = vec![entry.dir.clone()];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).unwrap().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else {
                        let rel = p.strip_prefix(&entry.dir).unwrap().to_string_lossy().replace('\\', "/");
                        if rel.contains(&key) {
                            files.insert(rel, std::fs::read(&p).unwrap());
                        }
                    }
                }
            }
            let _ = std::fs::remove_dir_all(&dir);
            files
        };
        let with = pack(true);
        let without = pack(false);
        unsafe { std::env::remove_var(OFF_ENV_CASTOVERLAY) };
        println!("{key}: {} files with the monster overlays, {} without; {} bytes", with.len(), without.len(), with.values().map(Vec::len).sum::<usize>());
        assert!(!with.is_empty(), "the player's caster bundle {key} is packed with the monster cast overlays");
        assert_eq!(with.keys().collect::<Vec<_>>(), without.keys().collect::<Vec<_>>());
        for (k, v) in &with {
            assert!(v == &without[k], "{k} differs");
        }
    }
}
