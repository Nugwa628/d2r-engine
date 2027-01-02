//! cast: Sorceress skill casts of the map viewer from the original skill programs.
//!
//! A cast is played only when every link of its chain comes from an original source; any missing
//! link withholds the skill with that link named (`906 skill <name> WITHHELD (<missing item>)`, the
//! HUD slot greyed by skills). Nothing is replaced and no value is tuned.
//!
//! Chain of an admitted single-missile skill ([`ADMITTED`]), read from the installed tables at
//! start ([`plan`]):
//! - `skills.txt`: no `srvdofunc`, `srvmissile` set, `lob` unset -> classic default missile creation
//!   (D2MOO 2eef3a65 Skills.cpp:2557 `SKILLS_CreateMissileAtOffset`, one missile from the caster toward the
//!   target point; classic reconstruction, D2R equivalence UNVERIFIED).
//! - `missiles.txt` row of that missile: `pSrvDoFunc` 1 (MissMode.cpp:4988 `MISSMODE_SrvDo01_BasicMissile`:
//!   collision handling only, straight flight), `Vel`/`VelLev` (Missiles.cpp:127, speed
//!   ((Vel + lvl * VelLev / 8) << 8) * 75 / 100 = [`classic_subtiles_per_frame`]), `Range` frames at 25 Hz
//!   (Missiles.cpp:211; the D2R table has no `LevRange` column), `Light`, `ExplosionMissile`, `AlwaysExplode`.
//! - `data/hd/missiles/missiles.json` -> the HD entity -> its one `.particles` program (entities with a
//!   `UnitSourceSkillFilterComponent` naming another skill are skipped) and the entity
//!   `TransformDefinitionComponent` position.
//! - The program runs live in the Rust PVM (one 60 Hz tick per elapsed 1/60 s), packaged per frame by the
//!   862 port ([`NativeEffect`]); static record data from the prepared entry [`ENTRY`] (packaging on
//!   the host's install, nothing game-derived ships).
//!
//! Host policies and gaps (console + report, labelled):
//! - release time: the cast clip's `AnimationReleasePoint` event of the Sorceress `combined.timelines`
//!   (hth_cast 0.333 s, bone `L_weapon_attach`): SOURCE. The missile unit starts there.
//! - TrackReleasePoint (`transitionTime` of the entity): HYPOTHESIS from the native blend arithmetic
//!   (wiki Technical/Fire Ball flight and impact, "Original TrackReleasePoint runtime blend": weight
//!   min(t / transition, 1) on the initial position, complement on the release anchor). Mapping
//!   used: emitter offset from the unit = w * entity offset + (1 - w) * (release bone - unit start). Spaces
//!   and time producer UNRESOLVED there; `D2R_CAST_TRACK=0` keeps the entity offset only.
//! - unit height: the cast origin floor (HD missile height rule UNRESOLVED), plus the entity offset.
//! - skill level 1 (AUTHORED: the viewer has no character level).
//! - no hits: no monsters, and wall collision UNRESOLVED; the classic basic missile ends at its Range
//!   without an explosion unless `AlwaysExplode` (MissMode.cpp:5227), so `ExplosionMissile` is not played.
//! - after the Range the unit is gone; the program keeps ticking at the end point until it draws
//!   nothing (`hardKillOnDestroy` false), at most [`AFTER_RANGE_CAP_S`] (AUTHORED cleanup bound). A program whose
//!   HD missile entity declares `hardKillOnDestroy` true is hidden at once with its unit (ancients-fx 1211,
//!   [`missile_hard_kill_end`]).
//! - missile `Light`: not drawn (moving point-light path is a later light1124 task); sound: none.
use super::diablo::{classic_subtiles_per_frame, heading_quat, CLASSIC_HZ};
use d2r_game::missile_collision::{cell_of, hit_result, trace, world_to_q16, Contact, EndKind, MissileRow, UnknownPolicy};
use d2r_game::walkability::CollisionGrid;
use super::native_particles::{NativeEffect, cast_instance_config};
use super::castapi::{EffectMotion, EffectUnit, Scaled};
use super::entity_vfx::{self, EntityVfx};
use crate::skill_identity::retail;
use super::*;
use crate::map_avatar::{AvatarId, Avatars, CastState, PendingCast};
use d2r_particles::pvm::set::root_word_policy;
use d2r_particles::pvm::{EffectInstance, InstanceConfig, SeedPolicy, SlotRule};
use serde_json::{Value, json};
use std::sync::Mutex;

/// Prepared cache entry of the admitted Sorceress missile programs.
pub const ENTRY: &str = "cast-sorc";
/// Skills cast by this module (skills.txt *Id), ON by default. A ported
/// skill that runs goes in ON by default with its open differences in the report and the README; withholding is
/// only for skills that cannot run (missing source). Frozen Orb: `D2R_CAST_ORB=0` turns it (and its ice_cast_3
/// caster) off. Nova 48 and Glacial Spike 55: ribbon renderers through packaging and native_particles (prep ribbon
/// 665af6a6), packed in flight (castrib b6663be8); wiki status partial-sequence / component-preview-only.
pub const ADMITTED: [u32; 8] = [36, 39, 44, 45, 47, 48, 55, 64];
/// Skills whose chain passes its CPU tests from the installed tables (`*_plan_from_the_tables` and
/// `pack_candidates_on_the_host`: packaging packs the program), not admitted until their GPU frame (GPU HALT
/// 2026-11-19 13:16). Withheld with [`READY_REASON`]. Frost Nova and Ice Blast need the pvmfn
/// functions (`effect.velocity`, `_pksi_vvHasTeleported`), merged on this branch.
/// Fire Bolt and Fire Ball pack with `axial_quads` (prep axial_pack, 2 and 3 records).
/// Empty because a skill that runs is ON by default.
pub const READY: [u32; 0] = [];
pub const READY_REASON: &str = "missile chain passes its CPU test, its GPU frame pending (cast)";
/// Streamer serials of cast missiles: [1 << 43, 1 << 44) (orbs 1 << 40, Diablo 1 << 41, skulls 1 << 42).
pub const CAST_SERIAL_BASE: u64 = 1 << 43;
/// AUTHORED: skill level of every cast (no character level in the viewer).
pub const SKILL_LEVEL: i32 = 1;
/// AUTHORED cleanup bound after the missile's Range (the program may loop).
pub const AFTER_RANGE_CAP_S: f32 = 4.0;
pub const CAST_TICK_CULL_MARGIN: f32 = 32.0;
pub const CAST_REENTRY_CATCH_UP: usize = 4;
/// ancients-fx 1211 off switch: `D2R_MISSILE_HARD_KILL_END=0` keeps a hard-kill missile ticking after its Range
/// end (the former look: a thrown axe spun in place until [`AFTER_RANGE_CAP_S`]).
pub const MISSILE_HARD_KILL_END_ENV: &str = "D2R_MISSILE_HARD_KILL_END";
/// ancients-fx 1211: the `hardKillOnDestroy` of each missile program's `VfxDefinitionComponent` (installed
/// `data/hd/missiles/<entity>.json`), noted by [`entity_program`]; None = two entities disagree (left as before).
static MISSILE_HARD_KILL: Mutex<BTreeMap<String, Option<bool>>> = Mutex::new(BTreeMap::new());

/// ancients-fx 1211: note the HD missile entity's `hardKillOnDestroy` of `program` (a disagreement keeps None).
pub fn note_missile_hard_kill(program: &str, hard_kill: bool) {
    if let Ok(mut m) = MISSILE_HARD_KILL.lock() {
        let e = m.entry(program.to_string()).or_insert(Some(hard_kill));
        if *e != Some(hard_kill) {
            *e = None;
        }
    }
}

/// ancients-fx 1211: a castapi unit is hidden at the end of its life when it asks for it, or when it is a missile
/// unit (missile clock set, finite life) of a hard-kill HD entity ([`missile_hard_kill_end`]).
pub fn unit_hides_at_end(u: &super::castapi::EffectUnit) -> bool {
    u.hide_at_end || (u.missile_frames.is_some() && u.life_s.is_finite() && missile_hard_kill_end(&u.program))
}

/// ancients-fx 1211 (the Ancients' thrown axes stopped and spun in place): true when a missile
/// unit of `program` is removed at the end of its life (Range end, wall or unit contact) instead of ticking on at the
/// end point. SOURCE: the classic client removes the missile when its frames run out (redivivus `Missile.cpp`
/// `MISSILE_CltDoFn01` -> `MISSILE_ClientHitExplode` -> `RemoveObjectFromServerObjectTable`, public legacy-code
/// reconstruction) and the installed HD entity's `VfxDefinitionComponent.hardKillOnDestroy` true removes its program
/// with the unit (false: born particles finish). Off: [`MISSILE_HARD_KILL_END_ENV`]`=0`.
pub fn missile_hard_kill_end(program: &str) -> bool {
    std::env::var(MISSILE_HARD_KILL_END_ENV).map_or(true, |v| v.trim() != "0")
        && MISSILE_HARD_KILL.lock().is_ok_and(|m| m.get(program).copied().flatten() == Some(true))
}
pub const SKILLS_TXT: &str = "data/global/excel/skills.txt";
pub const MISSILES_TXT: &str = "data/global/excel/missiles.txt";
pub const MISSILES_JSON: &str = "data/hd/missiles/missiles.json";
pub const SORC_TIMELINES: &str = "data/hd/character/player/sorceress/animation/combined.timelines";
pub(crate) const EXTRACTED: &str = ".local/extracted";

/// Missing item of every skill not admitted. Printed
/// as the WITHHELD reason and shown by the greyed HUD slot.
pub fn pending_reason(skill: u32) -> Option<&'static str> {
    // castapi: a registry skill's own reason (cannot run, or its off switch) wins over the list below.
    if let Some(k) = super::castapi::lookup_skill(skill) {
        if let Some(w) = k.withheld().or(k.off_switch().map(|(_, r)| r)) {
            return Some(w);
        }
    }
    if !retail(skill) { return None; }
    Some(match skill {
        // Diablo (Flame Circle 195 is diablo's).
        188 => "fire wall maker program vfx_vampirefirewallmaker not yet checked; maker funcs 6/5 not yet sourced",
        193 => "srvdofunc 152 and the diablolightning program not yet checked",
        194 => "no missile (srvdofunc 100) not yet sourced",
        197 => "funcs 12/16 and the diabwall programs not yet checked",
        198 => "charge movement not yet sourced",
        199 => "bone prison objects not yet sourced",
        _ => return None,
    })
}

/// How the skill creates its missiles (skills.txt `srvdofunc`).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub enum Creation {
    /// No `srvdofunc`: classic default creation, one missile from the caster toward the target point
    /// (D2MOO 2eef3a65 Skills.cpp:2557 `SKILLS_CreateMissileAtOffset`).
    Single,
    /// `srvdofunc 22` = `SKILLS_SrvDo022_NovaAttack` (D2MOO SkillSor.cpp:595): `SKILLS_CreateMissileRing`
    /// (Skills.cpp:3267), 64 missiles from the caster along the offset tables, velocity override
    /// `calc1 + Vel` (Missiles.cpp:126 flag 4).
    Ring,
}

/// Missiles created by a missile's own functions (missiles.txt `pSrvDoFunc` / `pSrvHitFunc`).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub enum SubRole {
    /// `pSrvDoFunc 15` = `MISSMODE_SrvDo15_FrozenOrb` (D2MOO MissMode.cpp:1259): while the parent flies, every
    /// `every` frames (remaining % Param1 == 0) one `SubMissile1` from the parent's position toward the offset-table
    /// entry `index` (flag 2: target relative to the origin), then index = (index + `step`) % 64 (Param2).
    Spiral { every: i32, step: i32 },
    /// `pSrvHitFunc 29` = `MISSMODE_SrvHit29_FrozenOrb` (MissMode.cpp:3515) at the parent's end (`AlwaysExplode`):
    /// `HitSubMissile1` toward every `every`-th table entry (HitPar1, at least 1). With its `pSrvDoFunc 16`
    /// (`MISSMODE_SrvDo16_FrozenOrbNova`, MissMode.cpp:1312) the relative target (x, y) becomes
    /// ((x - y) / 2, (x + y) / 2) when remaining frames < `turn.0` (Param1) and remaining % `turn.1` == 0 (Param2).
    EndRing { every: i32, turn: Option<(i32, i32)> },
    /// castapi: a program a custom skill places itself (`CastSkill::spawn`: ground effect, child unit);
    /// packed and bound at start like a sub-missile, never created by the table chain.
    Unit,
    /// A missile the wall hit places (ExplosionMissile, client hit sub-missile); packed and bound at
    /// start, placed by the table chain at a traced wall contact. Optional: a bind failure drops only it.
    WallHit,
    Caster,
}

/// A missile created by its parent's functions.
#[derive(Clone, Debug, serde::Serialize)]
pub struct SubPlan {
    pub role: SubRole,
    pub plan: MissilePlan,
}

/// One admitted skill's missile chain, every field from the installed tables.
#[derive(Clone, Debug, serde::Serialize)]
pub struct MissilePlan {
    pub skill: u32,
    pub skill_name: String,
    pub creation: Creation,
    pub missile: String,
    /// `(Vel + lvl * VelLev / 8)` (Missiles.cpp:127).
    pub vel: i32,
    pub subtiles_per_frame: f32,
    /// x 2 world units per subtile x 25 Hz (diablo conversion).
    pub speed_world_per_s: f32,
    /// `Range` frames at 25 Hz.
    pub range_frames: f32,
    /// `Accel` (stored-velocity change every 5 path updates, PathMisc.cpp:1164); 0 = constant speed.
    pub accel: i32,
    pub light: Option<i32>,
    pub explosion: Option<String>,
    pub always_explode: bool,
    pub entity: String,
    /// Original program path (catalogue key).
    pub program: String,
    /// Resolved HD entity VFX entries (`programs[0]` mirrors `program`/`offset` when populated).
    pub programs: Vec<super::entity_vfx::EntityVfx>,
    /// Entity TransformDefinition position (unit root space).
    pub offset: [f32; 3],
    /// TrackReleasePoint `transitionTime`, if the entity declares one.
    pub track_transition: Option<f32>,
    /// Missiles this missile creates (Frozen Orb: bolts while it flies, the nova at its end).
    pub subs: Vec<SubPlan>,
    /// The skill's caster overlay (skills.txt `castoverlay`), set on the top plan only.
    pub caster: Option<CasterPlan>,
    /// Why the caster overlay is not played (unreadable definition, pack refusal, bind error).
    pub caster_withheld: Option<String>,
    #[serde(default)]
    pub model_missile: bool,
}

/// skills caster overlay port: skills.txt `castoverlay` -> `data/hd/overlays/<class>/<name>.json`
/// (OverlayDefinition: one VfxDefinitionComponent on `entity_root`) -> its particle program. Played as one program
/// instance on the caster from the cast start (reference fire projectile cast layer: actor world, identity
/// transform, active from 0 to the cast clip end); `hardKillOnDestroy=false` lets the stream outlive the clip
/// (reference Ice Blast correction / Frost Nova notes).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CasterPlan {
    pub overlay: String,
    pub definition: String,
    pub program: String,
    /// Entity TransformDefinition position (caster root space; identity when the entity has none).
    pub offset: [f32; 3],
    pub hard_kill_on_destroy: bool,
}
impl CasterPlan {
    pub fn bundle_key(&self) -> String {
        format!("1137cast{}", self.overlay.to_ascii_lowercase())
    }
}

/// `charclass` column -> the overlay folder under data/hd/overlays (only the Sorceress is cast here).
fn overlay_class(charclass: &str) -> Option<&'static str> {
    match charclass {
        "sor" => Some("sorceress"),
        "dru" => Some("druid"),
        _ => None,
    }
}

/// The overlay definitions tried for `name` in `dir`: the name, the name with `_` before its first
/// digit run (states.txt cyclonearmor1front -> overlays/druid/cyclonearmor_1front.json), then the same in
/// overlays/common (druid_fire_cast_1, arctic_blast_cast, wolf_into, oak_sage, ...). Sorceress: the name only.
fn overlay_paths(dir: &str, name: &str) -> Vec<String> {
    let lower = name.to_ascii_lowercase();
    if dir != "druid" {
        return vec![format!("data/hd/overlays/{dir}/{lower}.json")];
    }
    let mut names = vec![lower.clone()];
    if let Some(i) = lower.find(|c: char| c.is_ascii_digit()).filter(|i| *i > 0 && !lower[..*i].ends_with('_')) {
        names.push(format!("{}_{}", &lower[..i], &lower[i..]));
    }
    let mut out = Vec::new();
    for d in [dir, "common"] {
        out.extend(names.iter().map(|n| format!("data/hd/overlays/{d}/{n}.json")));
    }
    out
}

/// The caster overlay of a skills.txt row; `Ok(None)` = the row names none.
pub fn caster_plan(read: Read, s: &BTreeMap<String, String>) -> std::result::Result<Option<CasterPlan>, String> {
    Ok(caster_programs(read, s)?.map(|(caster, _)| caster))
}

pub(crate) fn caster_programs(read: Read, s: &BTreeMap<String, String>) -> std::result::Result<Option<(CasterPlan, Vec<EntityVfx>)>, String> {
    let Some(overlay) = s.get("castoverlay").filter(|v| !v.is_empty()).cloned() else { return Ok(None) };
    let class = s.get("charclass").map(String::as_str).unwrap_or("");
    let dir = overlay_class(class).ok_or(format!("castoverlay {overlay}: charclass {class:?} overlay folder not ported"))?;
    // First readable of the druid / common candidates (Sorceress: the one path as before).
    let candidates = overlay_paths(dir, &overlay);
    let (definition, def) = candidates.iter().find_map(|p| json_of(read, p).ok().map(|d| (p.clone(), d))).ok_or_else(|| match json_of(read, &candidates[0]) {
        Err(e) => e,
        Ok(_) => format!("{}: unreadable", candidates[0]),
    })?;
    let programs = super::castapi::castoverlay::overlay_programs(&def, &definition, s.get("skill").map(String::as_str))?;
    for vfx in &programs {
        super::castapi::state::note_hard_kill(&vfx.program, vfx.hard_kill);
    }
    let vfx = &programs[0];
    Ok(Some((CasterPlan {
        overlay, definition, program: vfx.program.clone(), offset: vfx.offset, hard_kill_on_destroy: vfx.hard_kill,
    }, programs)))
}

pub(crate) struct TableMotion {
    pub(crate) dir: [f32; 3],
    pub(crate) ticks: Vec<OrbTick>,
    pub(crate) dist: Vec<f32>,
    pub(crate) speed: f32,
}

impl EffectMotion for TableMotion {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        if let (Some(first), Some(last)) = (self.ticks.first(), self.ticks.last()) {
            return orb_sample(&self.ticks, t).unwrap_or_else(|| (q16_world(last.after, first.before), q12_world(last.direction)));
        }
        if self.dist.len() >= 2 {
            // Linear between the 25 Hz updates (the reference Frost Nova display interpolation).
            let x = t * CLASSIC_HZ;
            let i = (x.floor() as usize).min(self.dist.len() - 2);
            let z = self.dist[i] + (self.dist[i + 1] - self.dist[i]) * (x - i as f32);
            return (self.dir.map(|c| c * z), self.dir);
        }
        (self.dir.map(|c| c * self.speed * t), self.dir)
    }

    /// Owner speed (world/s) at missile age `t`: the current update's step x 25 with `Accel`, else the constant speed.
    fn speed_at(&self, t: f32) -> f32 {
        if self.dist.len() >= 2 {
            let i = ((t * CLASSIC_HZ).floor().max(0.0) as usize).min(self.dist.len() - 2);
            return (self.dist[i + 1] - self.dist[i]) * CLASSIC_HZ;
        }
        self.speed
    }
}

fn apply_scale(unit: &mut EffectUnit, scale: f32) {
    if scale != 1.0 {
        unit.motion = Arc::new(Scaled { inner: unit.motion.clone(), scale });
    }
}

pub(crate) fn entity_units(entries: &[EntityVfx], unit: EffectUnit, release_rel: Option<[f32; 3]>) -> Vec<EffectUnit> {
    let release = release_rel.or_else(|| unit.track.map(|(_, rel)| rel));
    let track = std::env::var("D2R_CAST_TRACK").map_or(true, |v| v != "0");
    entries.iter().enumerate().map(|(index, vfx)| {
        let mut layer = unit.clone();
        // Only the primary layer (index 0) carries the logical missile identity for ground-contact dispatch.
        if index > 0 {
            layer.missile = None;
        }
        layer.program = vfx.program.clone();
        layer.offset = vfx.offset;
        layer.track = vfx.track.filter(|&t| track && t > 0.0).zip(release);
        layer.hide_at_end |= vfx.hard_kill && (layer.missile_frames.is_none()
            || std::env::var(MISSILE_HARD_KILL_END_ENV).map_or(true, |v| v.trim() != "0"));
        apply_scale(&mut layer, vfx.scale);
        layer
    }).collect()
}

impl MissilePlan {
    pub fn is_visible(&self) -> bool {
        !self.program.is_empty() || self.model_missile
    }

    pub(crate) fn add_caster_layers(&mut self, programs: Vec<EntityVfx>) {
        let Some(caster) = &self.caster else { return };
        if programs.len() == 1 && programs[0].scale == 1.0 { return; }
        let mut layers = super::castapi::diabclip::clip_plan(self.skill, &self.skill_name, &caster.program, 1.0);
        layers.entity.clone_from(&caster.definition);
        layers.offset = caster.offset;
        layers.programs = programs;
        self.subs.push(SubPlan { role: SubRole::Caster, plan: layers });
    }

    pub(crate) fn table_units(&self, anchor: [f32; 3], dir: [f32; 3], ticks: Vec<OrbTick>, delay_s: f32, life_s: f32, track: Option<(f32, [f32; 3])>) -> Vec<EffectUnit> {
        let hide_at_end = !ticks.is_empty();
        let dist = if hide_at_end { Vec::new() } else { tick_distances(self) };
        let motion = TableMotion { dir, ticks, dist, speed: self.speed_world_per_s };
        self.effect_units(EffectUnit {
            missile: None,
            program: self.program.clone(), anchor, delay_s, life_s, offset: self.offset, track,
            missile_frames: Some((self.range_frames, CLASSIC_HZ)), motion: Arc::new(motion),
            running_for_life: false, hide_at_end, light: true, label: self.skill_name.clone(),
            host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: self.model_missile,
        }, None)
    }

    pub(crate) fn effect_units(&self, mut unit: EffectUnit, release_rel: Option<[f32; 3]>) -> Vec<EffectUnit> {
        if unit.program == self.program {
            unit.missile.get_or_insert_with(|| self.missile.clone());
        }
        let entries = self.entries();
        if entries.is_empty() || unit.program != self.program {
            return vec![unit];
        }
        if let [vfx] = entries && vfx.scale == 1.0 {
            return vec![unit];
        }
        entity_units(entries, unit, release_rel)
    }

    pub(crate) fn units_for_program(&self, unit: EffectUnit, release_rel: Option<[f32; 3]>) -> Vec<EffectUnit> {
        match self.all().into_iter().find(|p| p.program == unit.program) {
            Some(plan) => plan.effect_units(unit, release_rel),
            None => vec![unit],
        }
    }

    pub(crate) fn entries(&self) -> &[EntityVfx] {
        self.programs.first().filter(|p| p.program == self.program).map_or(&[], |_| &self.programs)
    }

    fn bindings(&self) -> impl Iterator<Item = (&Self, std::borrow::Cow<'_, Self>)> {
        self.all().into_iter().flat_map(|plan| {
            let caster = self.subs.iter().any(|s| s.role == SubRole::Caster && std::ptr::eq(&s.plan, plan));
            (!caster).then_some((plan, std::borrow::Cow::Borrowed(plan))).into_iter().chain(
                plan.entries().iter().skip(1).map(move |vfx| {
                    let mut layer = plan.clone();
                    layer.program = vfx.program.clone();
                    layer.offset = vfx.offset;
                    layer.track_transition = vfx.track;
                    (plan, std::borrow::Cow::Owned(layer))
                })
            )
        })
    }

    pub fn range_s(&self) -> f32 {
        self.range_frames / CLASSIC_HZ
    }
    pub fn bundle_key(&self) -> String {
        if let Some(index) = self.programs.iter().position(|p| p.program == self.program).filter(|&i| i > 0) {
            return format!("1137{}-{}-vfx{index}", self.missile.to_ascii_lowercase(), self.skill);
        }
        // The same missile row has distinct skill-filtered HD entities for Fire Ball and Corpse Explosion.
        if retail(self.skill) && self.skill == 74 && self.missile == "explodingarrowexp" {
            return "1137explodingarrowexp-corpse-explosion".into();
        }
        // CL1.skill-121: the Fist of the Heavens strike is the target overlay handofgod (no missiles.txt row).
        if retail(self.skill) && self.skill == crate::classfx::fist_of_heavens::ID && self.missile.is_empty() {
            return format!("1137{}-overlay121", self.entity.to_ascii_lowercase());
        }
        format!("1137{}", self.missile.to_ascii_lowercase())
    }
    /// This plan and its sub-missile plans (depth first).
    pub fn all(&self) -> Vec<&MissilePlan> {
        let mut v = vec![self];
        for sp in &self.subs {
            v.extend(sp.plan.all());
        }
        v
    }
}

fn unique_bindings(plans: &[MissilePlan]) -> Vec<MissilePlan> {
    let mut seen = BTreeSet::new();
    plans.iter().flat_map(MissilePlan::bindings)
        .filter(|(_, p)| !p.program.is_empty() && seen.insert(p.program.clone()))
        .map(|(_, p)| p.into_owned()).collect()
}

/// Every plan of `plans` (with sub-missiles) once per program, first wins: one packed bundle and one bound
/// program per program file (memory rule), whichever missile row asked first. A plan without a program (castapi
/// caster-only skill: no missile, the caster overlay alone) packs and binds nothing here.
pub fn unique_programs(plans: &[MissilePlan]) -> Vec<&MissilePlan> {
    let mut seen = BTreeSet::new();
    plans.iter().flat_map(|p| p.all()).filter(|p| !p.program.is_empty() && seen.insert(p.program.clone())).collect()
}

/// The bundle key of each program as the prepared report recorded it (a missile row with `key`
/// and `source`, no `caster`, not refused) replaces the key derived from the load-side plan order.
pub fn report_keys(report: &[Value], keys: &mut BTreeMap<String, String>) {
    for r in report.iter().filter(|r| r["caster"].is_null() && r["refused"].is_null()) {
        if let (Some(source), Some(key)) = (r["source"].as_str(), r["key"].as_str()) {
            if let Some(k) = keys.get_mut(source) {
                *k = key.to_string();
            }
        }
    }
}

/// Rows of an installed tab-separated table keyed by header.
/// Shared rows, one parse per table inside a load scope (`shared_tsv`).
pub fn tsv_rows(bytes: &[u8]) -> super::shared_tsv::Rows {
    super::shared_tsv::rows(bytes, parse_tsv)
}

fn parse_tsv(bytes: &[u8]) -> Vec<BTreeMap<String, String>> {
    let _span = d2r_assets::hitch::span("table parse");
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines();
    let Some(head) = lines.next() else { return vec![] };
    let head: Vec<&str> = head.split('\t').collect();
    lines
        .filter(|l| !l.trim().is_empty())
        .map(|l| head.iter().zip(l.split('\t').chain(std::iter::repeat(""))).map(|(h, v)| (h.to_string(), v.trim().to_string())).collect())
        .collect()
}

/// Integer column of a table row (empty or unparsable -> None); castapi skills read rows with it.
pub fn int(r: &BTreeMap<String, String>, k: &str) -> Option<i32> {
    r.get(k).filter(|v| !v.is_empty()).and_then(|v| v.parse().ok())
}

/// `missiles.json` key of a missiles.txt name: the name, else `_` before its trailing digits (blizzard1 -> blizzard_1).
pub fn hd_missile(map: &Value, name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    if let Some(v) = map.get(&lower).and_then(Value::as_str) {
        return Some(v.to_string());
    }
    // `_` before the trailing digits of `key` (blizzard1 -> blizzard_1), when the name has a non-digit head.
    let split = |key: &str| {
        let digits = key.len() - key.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        (1..key.len()).contains(&digits).then(|| format!("{}_{}", &key[..key.len() - digits], &key[key.len() - digits..]))
    };
    if let Some(v) = split(&lower).and_then(|k| map.get(k)?.as_str().map(str::to_string)) {
        return Some(v);
    }
    // Spaces and hyphens become `_`, the rule
    // the alias list below spells out row by row.
    let under = lower.replace([' ', '-'], "_");
    if under != lower {
        if let Some(v) = map.get(&under).and_then(Value::as_str) {
            return Some(v.to_string());
        }
        // Both rules at once, as the original normalizer replaces and inserts delimiters in one pass
        // (installed rows `frozenhorror arcticblast1` / `2` ->
        // `frozenhorror_arcticblast_1` / `_2`, which no other rule reaches).
        if let Some(v) = split(&under).and_then(|k| map.get(k)?.as_str().map(str::to_string)) {
            return Some(v);
        }
    }
    // These installed rows use different separators in missiles.txt and the HD map.
    let alias = match lower.as_str() {
        "baal inferno" => "baal_inferno",
        "baal nova" => "baal_nova",
        "volcano overlay fire" => "volcano_overlay_fire",
        "volcano debris 2" => "volcano_debris_2",
        "volcano explosion" => "volcano_explosion",
        "volcano small fire" => "volcano_small_fire",
        "moltenboulder-flyingrocks" => "moltenboulder_flyingrocks",
        // Eruption rows.
        "erruption center" => "erruption_center",
        "erruption crack 1" => "erruption_crack_1",
        "erruption crack 2" => "erruption_crack_2",
        "erruption smoke 1" => "erruption_smoke_1",
        "erruption smoke 2" => "erruption_smoke_2",
        _ => return None,
    };
    map.get(alias).and_then(Value::as_str).map(str::to_string)
}

/// Reader of original files (`rel` game path -> bytes).
pub type Read<'a> = &'a dyn Fn(&str) -> std::result::Result<Vec<u8>, String>;

pub fn json_of(read: Read, rel: &str) -> std::result::Result<Value, String> {
    super::shared_tsv::json(&read(rel)?).map_err(|e| format!("{rel}: {e}"))
}

fn catalogue_plan(read: Read, skill: u32) -> std::result::Result<MissilePlan, String> {
    let mut plan = super::castapi::plan_of(read, skill)?;
    if let Some(caster) = &plan.caster
        && !plan.subs.iter().any(|s| s.role == SubRole::Caster)
        && d2r_assets::gamefiles::active().is_some_and(|game| game.has_overlays())
        && caster.definition.starts_with("data/hd/overlays/")
    {
        let def = json_of(read, &caster.definition)?;
        let programs = super::castapi::castoverlay::overlay_programs(&def, &caster.definition, Some(&plan.skill_name))?;
        if programs[0].program == caster.program {
            plan.add_caster_layers(programs);
        }
    }
    Ok(plan)
}

/// The chain of `skill` from the installed tables; `Err` names the first missing link.
pub fn plan(read: Read, skill: u32) -> std::result::Result<MissilePlan, String> {
    if !super::defenders::sizes_loaded() {
        super::defenders::note_sizes(read);
    }
    super::generic::create::table_plan(read, skill, SKILL_LEVEL)
}

/// Target `ProgOverlay` sub-plan for Sorceress client hit function 10 skills whose missile row
/// (Frost Nova `frostnova` -> `ice_explode`, Nova `nova` -> `lightning`) or hit sub-missile
/// (Lightning `lightningbolt` -> `CltSubMissile1 = lightninghit` -> `lightning`) starts a unit
/// overlay on contact.
pub(crate) fn sorceress_hit_overlay_plan(
    read: Read,
    missiles: &[BTreeMap<String, String>],
    m: &BTreeMap<String, String>,
    skill: u32,
    name: &str,
) -> Option<MissilePlan> {
    if !retail(skill) { return None; }
    let hit_row = match skill {
        44 | 48 => m,
        49 => {
            let sub = m.get("CltSubMissile1").map(String::as_str).unwrap_or("").trim();
            if sub.is_empty() {
                return None;
            }
            missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some(sub))?
        }
        _ => return None,
    };
    if int(hit_row, "pCltHitFunc") != Some(10) {
        return None;
    }
    let overlay = hit_row.get("ProgOverlay").map(String::as_str).unwrap_or("").trim();
    if overlay.is_empty() {
        return None;
    }
    overlay_unit_plan(read, overlay, skill, name).ok()
}

/// The standing unit plan of an overlays.txt overlay (hit or target overlay); `Err` names the first missing link.
pub(crate) fn overlay_unit_plan(read: Read, overlay: &str, skill: u32, name: &str) -> std::result::Result<MissilePlan, String> {
    if overlay.eq_ignore_ascii_case(super::castapi::units::TARGET_OVERLAY) {
        let program = super::castapi::units::overlay_program(read, overlay)?;
        let mut hp = super::castapi::units::impact_plan(skill, name, &program);
        hp.missile = overlay.to_ascii_lowercase();
        return Ok(hp);
    }
    let overlays = tsv_rows(&read(super::castapi::castoverlay::OVERLAY_TXT)?);
    let orow = overlays.iter().find(|r| r.get("overlay").is_some_and(|v| v.eq_ignore_ascii_case(overlay))).ok_or(format!("overlay.txt has no row {overlay}"))?;
    let folder = orow.get("Character").map(String::as_str).unwrap_or("").trim().to_ascii_lowercase();
    if folder.is_empty() {
        return Err(format!("overlay {overlay}: no Character folder"));
    }
    let path = format!("data/hd/overlays/{folder}/{}.json", overlay.to_ascii_lowercase());
    let def = json_of(read, &path)?;
    let programs = super::castapi::castoverlay::overlay_programs(&def, &path, Some(name))?;
    let vfx = &programs[0];
    let life_s = super::castapi::overlay_clock::overlay_clock(read, overlay)?.owner_seconds();
    Ok(MissilePlan {
        skill,
        skill_name: name.to_string(),
        creation: Creation::Single,
        missile: overlay.to_ascii_lowercase(),
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames: (life_s * CLASSIC_HZ).max(1.0),
        accel: 0,
        light: None,
        explosion: None,
        always_explode: false,
        entity: path,
        program: vfx.program.clone(),
        offset: vfx.offset,
        track_transition: vfx.track,
        programs,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    })
}

/// Target `ProgOverlay` unit spawned on monster contact for Frost Nova (44), Nova (48), and Lightning (49).
fn sorceress_unit_hit_overlay(
    e: &super::hitend::UnitHitEvent,
    plan: &MissilePlan,
) -> Option<super::castapi::EffectUnit> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static HIT_OVERLAY_SEED: AtomicUsize = AtomicUsize::new(0);
    if !retail(e.skill_id) { return None; }
    let (overlay, is_lightning) = match e.skill_id {
        44 if e.strike.hit.client_hit_func == Some(10) => ("ice_explode", false),
        48 if e.strike.hit.client_hit_func == Some(10) => ("lightning", true),
        49 if e.strike.hit.client_dispatch => ("lightning", true),
        _ => return None,
    };
    let xp = plan
        .subs
        .iter()
        .find(|sp| sp.role == SubRole::WallHit && sp.plan.missile.eq_ignore_ascii_case(overlay))
        .map(|sp| &sp.plan)?;
    let at = crate::map_units::unit(e.strike.unit as u64)
        .map(|u| u.pos)
        .unwrap_or(e.strike.world);
    let seed = is_lightning.then(|| {
        let index = HIT_OVERLAY_SEED.fetch_add(1, Ordering::Relaxed);
        super::castapi::units::impact_seed(index)
    });
    let dir = if is_lightning { [0.0, 0.0, 1.0] } else { e.dir };
    Some(super::castapi::EffectUnit {
        missile: None,
        program: xp.program.clone(),
        anchor: [at[0], e.strike.world[1], at[2]],
        delay_s: 0.0,
        life_s: if is_lightning { super::castapi::units::IMPACT_LIFE_S } else { xp.range_s() },
        offset: xp.offset,
        track: None,
        missile_frames: None,
        motion: Arc::new(super::castapi::Fixed { dir }) as Arc<dyn super::castapi::EffectMotion>,
        running_for_life: !is_lightning,
        hide_at_end: false,
        light: true,
        label: format!("{} ProgOverlay {}", e.skill, overlay),
        host_ints: Vec::new(),
        seed,
        policies: Vec::new(),
        model_missile: false,
    })
}

/// The HD entity program of a missiles.txt missile: (entity, program, entity offset, TrackReleasePoint transition).
/// Entities whose `UnitSourceSkillFilterComponent` names another skill than `name` are skipped.
pub fn entity_program(read: Read, map: &Value, missile: &str, name: &str) -> std::result::Result<(String, String, [f32; 3], Option<f32>), String> {
    let (entity, programs) = entity_programs(read, map, missile, name)?;
    let vfx = &programs[0];
    Ok((entity, vfx.program.clone(), vfx.offset, vfx.track))
}

pub(crate) fn entity_programs(read: Read, map: &Value, missile: &str, name: &str) -> std::result::Result<(String, Vec<EntityVfx>), String> {
    let entity = hd_missile(map, missile).ok_or(format!("{MISSILES_JSON} has no entry for {missile}"))?;
    let entity_path = format!("data/hd/missiles/{entity}.json");
    let def = json_of(read, &entity_path)?;
    let programs = entity_vfx::resolve(&def, &entity_path, (!name.is_empty()).then_some(name))?;
    if programs.is_empty() {
        return Err(format!("{entity_path}: no program"));
    }
    for vfx in &programs {
        note_missile_hard_kill(&vfx.program, vfx.hard_kill);
    }
    Ok((entity, programs))
}

/// The missiles a basic missile's wall hit places: `ExplosionMissile`, and `CltHitSubMissile1` of the
/// ported client hit functions (1 = Fire Ball disc, 14 = Glacial Spike centre piece).
pub fn wall_hit_missiles(m: &BTreeMap<String, String>) -> Vec<String> {
    let mut v: Vec<String> = m.get("ExplosionMissile").filter(|x| !x.is_empty()).cloned().into_iter().collect();
    if matches!(int(m, "pCltHitFunc"), Some(1) | Some(14) | Some(25))
        || (m.get("Missile").is_some_and(|name| name == "holybolt") && int(m, "pCltHitFunc") == Some(9))
    {
        v.extend(m.get("CltHitSubMissile1").filter(|x| !x.is_empty()).cloned());
    }
    v
}

/// Integer cell offsets `(dx, dz)` with `dx^2 + dz^2 <= r^2`, row by row: the Fire Ball client hit 1 disc (radius
/// cHitPar1 3 gives 29 children; wiki Technical/Fire Ball flight and impact).
pub fn hit_disc(r: i64) -> Vec<[i64; 2]> {
    let mut v = Vec::new();
    for dz in -r..=r {
        for dx in -r..=r {
            if dx * dx + dz * dz <= r * r {
                v.push([dx, dz]);
            }
        }
    }
    v
}

/// collide wall hit: the plan of a missile's `ExplosionMissile`, a standing unit at the contact (no motion;
/// the Range of its row is its missile clock). Listed as a [`SubRole::Unit`] so it is packed and bound at start.
pub fn explosion_plan(read: Read, map: &Value, missiles: &[BTreeMap<String, String>], explosion: &str, skill: u32, name: &str) -> std::result::Result<MissilePlan, String> {
    let m = missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some(explosion)).ok_or(format!("missiles.txt has no row {explosion}"))?;
    let (entity, programs) = entity_programs(read, map, explosion, name)?;
    let vfx = &programs[0];
    Ok(MissilePlan {
        skill,
        skill_name: name.to_string(),
        creation: Creation::Single,
        missile: explosion.to_string(),
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames: int(m, "Range").unwrap_or(0).max(1) as f32,
        accel: 0,
        light: int(m, "Light"),
        explosion: None,
        always_explode: false,
        entity,
        program: vfx.program.clone(),
        offset: vfx.offset,
        track_transition: vfx.track,
        programs,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    })
}

/// The missile unit of one missiles.txt row: motion from the row, program from its HD entity.
pub fn missile_unit_plan(read: Read, map: &Value, m: &BTreeMap<String, String>, skill: u32, name: &str, creation: Creation, extra_vel: i32) -> std::result::Result<MissilePlan, String> {
    missile_unit_plan_at(read, map, m, skill, name, creation, extra_vel, SKILL_LEVEL)
}

/// [`missile_unit_plan`] at skill level `lvl`.
#[allow(clippy::too_many_arguments)]
pub fn missile_unit_plan_at(read: Read, map: &Value, m: &BTreeMap<String, String>, skill: u32, name: &str, creation: Creation, extra_vel: i32, lvl: i32) -> std::result::Result<MissilePlan, String> {
    let missile = m.get("Missile").cloned().unwrap_or_default();
    let name = name.to_string();
    let vel = int(m, "Vel").unwrap_or(0) + lvl * int(m, "VelLev").unwrap_or(0) / 8 + extra_vel;
    if vel <= 0 {
        return Err(format!("missile {missile} has no velocity"));
    }
    let range = int(m, "Range").filter(|r| *r > 0).ok_or(format!("missile {missile} has no Range"))?;
    let (entity, programs) = entity_programs(read, map, &missile, &name)?;
    let vfx = &programs[0];
    let sub = classic_subtiles_per_frame(vel);
    Ok(MissilePlan {
        skill,
        skill_name: name,
        creation,
        missile: missile.clone(),
        vel,
        subtiles_per_frame: sub,
        speed_world_per_s: sub * 2.0 * CLASSIC_HZ,
        range_frames: range as f32,
        accel: int(m, "Accel").unwrap_or(0),
        light: int(m, "Light"),
        explosion: m.get("ExplosionMissile").filter(|v| !v.is_empty()).cloned(),
        always_explode: int(m, "AlwaysExplode") == Some(1),
        entity,
        program: vfx.program.clone(),
        offset: vfx.offset,
        track_transition: vfx.track,
        programs,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    })
}

/// `AnimationReleasePoint` of a clip: (time s, bone, offset).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Release {
    pub time: f32,
    pub bone: String,
    pub offset: [f32; 3],
}
pub fn clip_release(timelines: &Value, clip: &str) -> std::result::Result<Release, String> {
    let t = &timelines["timelines"][clip];
    let ev: Vec<&Value> = t["animationEvents"].as_array().into_iter().flatten().filter(|e| e["type"] == "AnimationReleasePoint").collect();
    let e = match ev.len() {
        1 => ev[0],
        0 => return Err(format!("clip {clip}: no AnimationReleasePoint")),
        n => return Err(format!("clip {clip}: {n} AnimationReleasePoint events, selection UNRESOLVED")),
    };
    let p = |n: &str| e["eventParams"].as_array().into_iter().flatten().find(|p| p["parameterName"] == n).map(|p| &p["value"]);
    let o = p("offset").map_or([0.; 3], |v| ["x", "y", "z"].map(|c| v[c].as_f64().unwrap_or(0.) as f32));
    Ok(Release { time: e["eventTimestamp"].as_f64().ok_or(format!("clip {clip}: release time"))? as f32, bone: p("boneName").and_then(Value::as_str).unwrap_or("").to_string(), offset: o })
}

#[cfg(feature = "map-viewer")]
mod overlay_effects;
mod sched;

#[cfg(test)]
pub(crate) fn unit_overlay_plans_test(read: Read) -> Vec<(u32, std::result::Result<MissilePlan, String>)> {
    overlay_effects::plans(read)
}

/// Env switch for lazy on-demand direct PVM binding of cast/monster/overlay programs.
/// On by default (`D2R_CAST_LAZY_BIND=0` restores eager binding of all ~476 programs at startup).
pub const LAZY_BIND_ENV: &str = "D2R_CAST_LAZY_BIND";

pub fn lazy_bind_on() -> bool {
    lazy_bind_mode(std::env::var(LAZY_BIND_ENV).ok().as_deref())
}

fn lazy_bind_mode(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

struct LazyDirect {
    repo: PathBuf,
    legacy: PathBuf,
    specs: std::collections::HashMap<
        String,
        (crate::prepared::packaging::EffectSpec, crate::prepared::packaging::PackOptions, String),
    >,
    failed: Mutex<std::collections::HashMap<String, String>>,
    /// Bound already, in this or an earlier world: the CPU programs depend on neither.
    bound: Mutex<std::collections::HashMap<String, LateBound>>,
}
type LateBound = (Arc<ParticleEffect>, Arc<NativeEffect>);

impl LazyDirect {
    fn has_spec(&self, program: &str) -> bool {
        let key = program.to_ascii_lowercase();
        self.specs.contains_key(&key)
            && !self.failed.lock().unwrap_or_else(|p| p.into_inner()).contains_key(&key)
    }

    fn bound(&self, program: &str) -> Option<LateBound> {
        self.bound.lock().unwrap_or_else(|p| p.into_inner()).get(&program.to_ascii_lowercase()).cloned()
    }

    fn refusal(&self, program: &str) -> Option<String> {
        self.failed.lock().unwrap_or_else(|p| p.into_inner()).get(&program.to_ascii_lowercase()).cloned()
    }

    fn bind_one(&self, program: &str) -> std::result::Result<LateBound, String> {
        if let Some(b) = self.bound(program) {
            return Ok(b);
        }
        let key = program.to_ascii_lowercase();
        if let Some(err) = self.failed.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
            return Err(err.clone());
        }
        let Some((spec, opt, skill_name)) = self.specs.get(&key) else {
            return Err(format!("{program} not in lazy direct spec table"));
        };
        let t0 = std::time::Instant::now();
        let res = crate::prepared::packaging::direct::DirectSession::shared(&self.legacy)
            .map_err(|e| format!("direct PVM session: {}", e.0))
            .and_then(|session| {
                crate::prepared::packaging::direct::bind_direct_effect(&session, spec, opt)
                    .map_err(|e| format!("direct bind: {}", e.0))
            })
            .and_then(|e| {
                let e = super::castapi::state::withhold_default_mesh(e, skill_name);
                NativeEffect::load(&self.legacy, e.clone())
                    .map(|n| (e, Arc::new(n)))
                    .map_err(|x| format!("program bind: {x}"))
            });
        match res {
            Ok((e, n)) => {
                println!(
                    "906 cast lazy direct bind {program} ({} records) in {:.1} ms",
                    e.records.len(),
                    t0.elapsed().as_secs_f64() * 1e3
                );
                self.bound.lock().unwrap_or_else(|p| p.into_inner()).insert(key, (e.clone(), n.clone()));
                Ok((e, n))
            }
            Err(_) if d2r_assets::stop::requested() => Err(d2r_assets::stop::STOPPED.to_string()), // no verdict on the program
            Err(err) => {
                self.failed.lock().unwrap_or_else(|p| p.into_inner()).insert(key, err.clone());
                Err(err)
            }
        }
    }
}

/// Start state of the module (filled by [`extend_catalogue`]): plan or missing link per admitted skill.
/// `Clone` for the kept late load (`castspawn::keep`); the programs are shared `Arc`s.
#[derive(Clone)]
struct State {
    plans: BTreeMap<u32, std::result::Result<MissilePlan, String>>,
    timelines: Option<Value>,
    /// Memory rule (root): one bound program per key, shared by every cast.
    effects: BTreeMap<String, Arc<NativeEffect>>,
    /// Programs whose first cast printed the full policy line.
    announced: BTreeSet<String>,
    /// The installed missiles.txt (MissileRow per cast missile).
    missiles: Option<Arc<d2r_game::skills::Tsv>>,
    /// Specs for programs deferred for lazy on-demand direct PVM binding.
    lazy: Option<Arc<LazyDirect>>,
}

impl State {
    fn has_effect_or_lazy(&self, program: &str) -> bool {
        self.effects.contains_key(program)
            || self.lazy.as_ref().is_some_and(|l| l.has_spec(program))
    }

    /// The bound program: this world's, or one an earlier world bound.
    fn bound(&mut self, program: &str) -> Option<Arc<NativeEffect>> {
        let e = match self.effects.get(program) {
            Some(e) => e.clone(),
            None => {
                let (_, e) = self.lazy.as_ref()?.bound(program)?;
                self.effects.insert(program.to_owned(), e.clone());
                e
            }
        };
        late_bind::used(self.lazy.as_ref(), program, &e);
        Some(e)
    }

    /// `program` for a new effect; a deferred one is bound on the worker, never here.
    fn ensure_effect(&mut self, program: &str) -> Result<late_bind::Bound> {
        if let Some(e) = self.bound(program) {
            return Ok(late_bind::Bound::Ready(e));
        }
        match self.lazy.as_ref().filter(|l| l.has_spec(program)) {
            Some(lazy) => Ok(late_bind::Bound::Late(late_bind::request(lazy, program, true))),
            None => Err(bad(match self.lazy.as_ref().and_then(|l| l.refusal(program)) {
                Some(why) => why,
                None => format!("{program} not bound at start"),
            })),
        }
    }
}
static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The effect plan finished binding to the catalogue and can accept a skill-test activation.
pub fn plan_ready(skill: u32) -> bool {
    STATE.lock().is_ok_and(|g| matches!(g.as_ref().and_then(|state| state.plans.get(&skill)), Some(Ok(_))))
}

/// Skills the viewer casts: [`ADMITTED`], plus [`READY`] under `D2R_CAST_READY=1` (diagnostic: the
/// GPU frame of a ready chain before its admission commit).
/// castapi: the registry ([`super::castapi::REGISTRY`]) decides; Frozen Orb's off switch is
/// `D2R_CAST_ORB=0`.
pub fn admitted() -> Vec<u32> {
    let ready = std::env::var("D2R_CAST_READY").is_ok_and(|v| v == "1");
    super::castapi::admitted_ids().into_iter().chain(READY.iter().copied().filter(|_| ready)).filter(|&id| retail(id)).collect()
}

/// Frozen Orb is ON by default; the reason shown only when `D2R_CAST_ORB=0` turned it off.
pub const ORB_OFF: &str = "turned off by D2R_CAST_ORB=0";

/// Whether `skill` casts here; `Err` = the missing item.
pub fn status(skill: u32) -> std::result::Result<(), String> {
    if !admitted().contains(&skill) {
        return Err(pending_reason(skill).unwrap_or("cast not implemented").to_string());
    }
    match STATE.lock().ok().and_then(|g| Option::as_ref(&*g).and_then(|s| s.plans.get(&skill).cloned())) {
        Some(Ok(_)) => Ok(()),
        Some(Err(e)) => Err(e),
        // castbg: the first start after an update converts the effects after the first frame.
        None => Err(super::castbg::preparing_reason().unwrap_or_else(|| "cast effects not loaded (map-viewer catalogue)".into())),
    }
}

/// Mark the skills this module plays as castable, and name the missing item of every other skill the
/// actor side has not started (DiabFire 195 and any skill already castable are left alone).
/// Prints nothing; the selection and cast lines carry it.
pub fn apply(avatars: &mut Avatars) {
    for id in [AvatarId::Sorceress, AvatarId::Diablo] {
        let ids: Vec<u32> = avatars.skills(id).iter().filter(|e| !e.passive && (e.id != 195 || !retail(e.id)) && e.cast == CastState::NotStarted).map(|e| e.id).collect();
        for skill in ids {
            match status(skill) {
                Ok(()) => avatars.set_cast(id, skill, CastState::Partial, None),
                Err(r) => avatars.set_cast(id, skill, CastState::NotStarted, Some(r)),
            };
        }
    }
}

fn missile_atlas_screen_aligned(skill: u32, program: &str, overlay: bool) -> bool {
    overlay
        || program.eq_ignore_ascii_case(crate::classfx::paladin_aura::MEDITATION)
        || super::castapi::state::atlas_screen_aligned(program)
        || super::castapi::state::dust::dust_program(program)
        || crate::classfx::assassin::fireblast_screen_aligned(program)
        || program.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/revive/revive.particles")
        || {
            #[cfg(feature = "map-viewer")]
            let sa = crate::footprint::screen_aligned(skill);
            #[cfg(not(feature = "map-viewer"))]
            let sa = {
                let _ = skill;
                false
            };
            sa
        }
}

fn caster_atlas_screen_aligned(program: &str, overlay: bool) -> bool {
    overlay || super::castapi::state::atlas_screen_aligned(program)
}

fn pack_specs(plans: &[MissilePlan]) -> Vec<crate::prepared::packaging::EffectSpec> {
    plans
        .iter()
        .map(|p| crate::prepared::packaging::EffectSpec {
            key: p.bundle_key(),
            source: p.program.clone(),
            frames: 600,
            // The Diablo capture settings (prepared): reference seed, probe slot rule, reference
            // stubs, the missile clock (Range at 25 Hz); BillboardingMode 4 capsule quads WITHHELD.
            // The hit-effect host profile (fireexplode: WeaponState 0, no scene hit) in the pack too.
            sim: {
                let mut sim = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, missile_frames: Some((p.range_frames, CLASSIC_HZ)), ..Default::default() };
                super::hitend::impact_host_pack(&p.program, &mut sim);
                sim
            },
            soft_ps: true,
            atlas_screen_aligned: missile_atlas_screen_aligned(p.skill, &p.program, d2r_assets::gamefiles::is_overlay(&p.program)),
            lit: p.program.eq_ignore_ascii_case(crate::classfx::paladin_aura::MEDITATION)
                || super::castapi::state::dust::dust_program(&p.program)
                || super::castapi::state::dust::lit_debris_program(&p.program)
                || super::castapi::monfx::fastlit_clip_program(&p.program)
                || { #[cfg(feature = "map-viewer")] let lit = crate::footprint::lit(p.skill, &p.program); #[cfg(not(feature = "map-viewer"))] let lit = false; lit },
            // BillboardingMode 4 capsules pack with the 6-vertex template under
            // axial_quads and draw from the current eye; UV0 = HYPOTHESIS (UV flag producer UNRESOLVED, as camp);
            // D2R_CAPSULE=0 skips their draws at run time.
            withhold_capsule_quads: false,
        })
        .collect()
}

/// Original gameplay capture for a single missile program.
pub fn missile_pack_spec(plan: &MissilePlan) -> crate::prepared::packaging::EffectSpec {
    pack_specs(std::slice::from_ref(plan)).pop().unwrap()
}

/// The pack simulation host of one plan: the skill's own [`super::castapi::CastSkill::pack_host`], else (under
/// map-viewer) the golem aura state host (CL1.skill-103), else `flight` along +Z up to the plan's Range.
fn pack_host(p: &MissilePlan, flight: crate::prepared::packaging::EffectFlight) -> crate::prepared::packaging::SimulationHost {
    let host = super::castapi::lookup_skill(p.skill).and_then(|k| k.pack_host(p));
    #[cfg(feature = "map-viewer")]
    let host = host.or_else(|| crate::map_cows::companions::golem_aura_pack_host(p));
    #[cfg(feature = "map-viewer")]
    let host = host.or_else(|| overlay_effects::pack_host(p, &flight.sim));
    let host = host.or_else(|| {
        (p.speed_world_per_s == 0.0 && super::castapi::units::is_hit_program(&p.program))
            .then(super::castapi::units::impact_pack_host)
    });
    host.unwrap_or_else(|| crate::prepared::packaging::SimulationHost(Arc::new(flight)))
}

pub fn missile_pack_options(spec: &crate::prepared::packaging::EffectSpec, p: &MissilePlan,
    opt: crate::prepared::packaging::PackOptions) -> crate::prepared::packaging::PackOptions {
    let q = [0.0, 0.0, 0.0, 1.0];
    #[cfg(feature = "map-viewer")]
    let q = crate::classfx::sigils::rotation(p.skill).unwrap_or(q);
    let flight = crate::prepared::packaging::EffectFlight { sim: spec.sim.clone(), velocity: [0.0, 0.0, p.speed_world_per_s], q, range_s: Some(p.range_s()) };
    // castapi: a skill may pack its own programs under another host (CastSkill::pack_host).
    let host = pack_host(p, flight);
    let hammer_body = cfg!(feature = "map-viewer") && p.skill == crate::classfx::blessed_hammer::ID
        && spec.source.eq_ignore_ascii_case(crate::classfx::blessed_hammer::PROGRAM);
    // The routed Druid / Assassin / Poison Explosion programs draw their Standard renderers as models.
    let standard_body = cfg!(feature = "map-viewer") && super::standard_body::routed(&spec.source);
    let omit_standard_mesh = opt.omit_standard_mesh || p.skill == crate::classfx::holy_shield::visual::PACK_KEY || hammer_body || standard_body;
    let omit_liquid = opt.omit_liquid || crate::classfx::corpse_explosion::omit_liquid74(&spec.source)
        || super::castapi::monfx::omit_clip_liquid(p.skill); // Monster clip death sprays
    let default_billboard_mode2 = opt.default_billboard_mode2 || super::castapi::fireball47::default_pair47(&spec.source);
    let default_billboard_mode0 = opt.default_billboard_mode0 || super::shrinepair::pair(&spec.source)
        // ancients-bloom 1212: the depetrify Glow takes the original soft default pair (VS37 / PS).
        || crate::prepared::packaging::default_soft_pair(&spec.source, crate::prepared::packaging::default_soft_glow_on());
    let cinematic_fastlit_billboards = opt.cinematic_fastlit_billboards
        || super::castapi::monfx::fastlit_clip_program(&spec.source);
    let decal_receiver = opt.decal_receiver
        || (super::cast_decals::scope() != super::cast_decals::Scope::Off
            && super::cast_decals::routed(super::cast_decals::scope(), &spec.source));
    // Bind GR2 StandardMaterial AlbedoTexture on Diablo_Standard_Mesh chasm programs
    // (mephistohole* / smithhole*) so they sample evilhole1_alb instead of white.
    let standard_mesh_albedo = opt.standard_mesh_albedo
        || (!omit_standard_mesh
            && is_smithhole_program(&spec.source)
            && std::env::var("D2R_STANDARD_MESH_ALBEDO").map_or(true, |v| v.trim() != "0"));
    crate::prepared::packaging::PackOptions { host: Some(host), normal_mapped_atlas: true, omit_standard_mesh, omit_liquid, default_billboard_mode2, default_billboard_mode0, cinematic_fastlit_billboards, decal_receiver, standard_mesh_albedo, ..opt }
}

fn is_smithhole_program(source: &str) -> bool {
    [
        "data/hd/vfx/particles/missiles/smithholebirth/vfx_smithholebirth.particles",
        "data/hd/vfx/particles/missiles/smithholeneutral/vfx_smithholeneutral.particles",
        "data/hd/vfx/particles/missiles/smithholedeath/vfx_smithholedeath.particles",
        "data/hd/vfx/particles/missiles/smithholedead/vfx_smithholedead.particles",
    ]
    .iter()
    .any(|program| source.eq_ignore_ascii_case(program))
}

// Old reports can contain a bind refusal for a cached scalar boolean
// stored in an integer slot. Successful bundles still have the same bytes.
const I4_BOOL_PARAMS: &str = " cast-i4-bool-v1";

fn missile_i4_bool(source: &str) -> bool {
    [
        "data/hd/vfx/particles/missiles/chaos_miasma/vfx_chaos_miasma_bolt_missile.particles",
        "data/hd/vfx/particles/missiles/chaos_miasma/vfx_chaos_miasma_bolt_chain.particles",
        "data/hd/vfx/particles/missiles/chaos_abyss/vfx_chaos_abyss_hole.particles",
    ].iter().any(|program| source.eq_ignore_ascii_case(program))
}

const OVERLAY_ATLAS_SA_PARAMS: &str = " overlay-atlas-sa-v1";

fn missile_pack_params_for(source: &str, is_overlay: bool) -> String {
    let mut key = String::new();
    if source.eq_ignore_ascii_case(crate::prepared::packaging::SUICIDE_CORPSE) {
        key.push_str(crate::classfx::corpse_explosion::liquid_params74());
    }
    if source.eq_ignore_ascii_case(super::castapi::fireball47::PROGRAM) {
        key.push_str(super::castapi::fireball47::sparks_params47());
    }
    if missile_i4_bool(source) {
        key.push_str(I4_BOOL_PARAMS);
    }
    if super::shrinepair::pair(source) {
        key.push_str(super::shrinepair::params());
    }
    if is_overlay {
        key.push_str(OVERLAY_ATLAS_SA_PARAMS);
    }
    key
}

/// Cache-key token for a prepared entry that packs `source` through
/// [`missile_pack_options`] under its own key (Bestiary gameplay missiles, Bestiary Diablo).
/// Include only switches and binder revisions affecting this program. The
/// aggregate cast entry accounts for its own plans separately.
pub fn missile_pack_params(source: &str) -> String {
    missile_pack_params_for(source, d2r_assets::gamefiles::is_overlay(source))
}

/// True when a `.particles` program holds a Shape sampler object.
/// The test is the sampler class name the binder matches (`d2r_particles::pvm::bind`,
/// `CParticleNodeSamplerData_Shape`). The class table stores it as plain text: all 18 Shape programs of the extracted
/// tree carry it. A per-program entry that bakes such a program's simulated samples moves one generation above the
/// one it had before the Y-up frame (25f91ed4f). A false positive only costs one more pack.
pub fn bakes_shape_samples(program: &[u8]) -> bool {
    const CLASS: &[u8] = b"CParticleNodeSamplerData_Shape";
    program.windows(CLASS.len()).any(|w| w == CLASS)
}

#[cfg(test)]
mod cast_key_tests {
    use super::{
        CastSorc, I4_BOOL_PARAMS, WARD_PARAMS, cast_plan_params, missile_pack_params,
    };
    use d2r_assets::prepared::Preparer;

    #[test]
    fn cast_key_revises_only_catalogues_with_affected_plans() {
        let ordinary = [39, 47];
        assert_eq!(cast_plan_params(&ordinary, false, None), "");
        assert_eq!(cast_plan_params(&ordinary, true, None), format!("{I4_BOOL_PARAMS}{WARD_PARAMS}"));
        for id in [395, 399, 402] {
            assert_eq!(cast_plan_params(&[id], false, None), I4_BOOL_PARAMS);
        }
        let world = cast_plan_params(&ordinary, false, Some(""));
        assert_eq!(world, " revealed-fire-wall-v1 revealed-miasma705-v2 revealed-sigils-v1");
        let fire = " revealed-warlock-fire-v1";
        let registered = cast_plan_params(&ordinary, false, Some(fire));
        assert_eq!(registered, format!("{world}{fire}{I4_BOOL_PARAMS}"));
        assert_eq!(cast_plan_params(&[395], true, Some(fire)), format!("{registered}{WARD_PARAMS}"));
    }

    #[test]
    fn cast_key_ward_revision_follows_class_plans_in_both_catalogues() {
        // Hold the other plan revisions constant, including the integer token.
        for revealed in [None, Some(""), Some(" revealed-warlock-fire-v1")] {
            let without = cast_plan_params(&[395], false, revealed);
            let with = cast_plan_params(&[395], true, revealed);
            assert!(!without.contains(WARD_PARAMS));
            assert_eq!(with.strip_suffix(WARD_PARAMS), Some(without.as_str()));
            assert_eq!(cast_plan_params(&[], true, revealed), with);
        }
        // Listing 387 alone cannot supply its class state with classes disabled.
        assert_eq!(cast_plan_params(&[387], false, None), "");
    }

    #[test]
    fn cast_key_ward_revision_reaches_the_prepared_entry() {
        let entry = CastSorc(vec![39]);
        let key = String::from_utf8(entry.params()).unwrap();
        assert_eq!(key.matches(WARD_PARAMS).count(), usize::from(crate::classfx::on()));
    }

    #[test]
    fn cast_key_i4_bool_is_per_program_for_missile_packs() {
        for program in [
            "chaos_miasma/vfx_chaos_miasma_bolt_missile",
            "chaos_miasma/vfx_chaos_miasma_bolt_chain",
            "chaos_abyss/vfx_chaos_abyss_hole",
        ] {
            let path = format!("data/hd/vfx/particles/missiles/{program}.particles");
            assert_eq!(missile_pack_params(&path), I4_BOOL_PARAMS);
            assert_eq!(missile_pack_params(&path.to_ascii_uppercase()), I4_BOOL_PARAMS);
            assert_eq!(missile_pack_params(&format!("{path}.bak")), "");
        }
        assert_eq!(missile_pack_params("data/hd/vfx/particles/missiles/unrelated.particles"), "");
    }

    #[test]
    fn cast_key_explicit_bolt_moves_the_report_without_changing_pack_version() {
        let entry = CastSorc(vec![395]);
        let key = String::from_utf8(entry.params()).unwrap();
        assert_eq!(key.matches(I4_BOOL_PARAMS).count(), 1);
        assert_eq!(entry.version(), CastSorc(vec![39]).version());
    }

    #[test]
    fn overlay_programs_enable_atlas_screen_aligned_without_changing_retail_defaults() {
        let generic = "data/hd/vfx/particles/missiles/custom_turret/custom_turret.particles";
        let retail_sa = "data/hd/vfx/particles/missiles/ice_IceFreezeExplodeCenter/fx_ice_freeze_explode_center.particles";
        assert!(!super::missile_atlas_screen_aligned(39, generic, false));
        assert!(super::missile_atlas_screen_aligned(39, generic, true));
        assert!(super::missile_atlas_screen_aligned(39, retail_sa, false));
        assert!(!super::caster_atlas_screen_aligned(generic, false));
        assert!(super::caster_atlas_screen_aligned(generic, true));
        assert!(super::caster_atlas_screen_aligned(retail_sa, false));

        let plan = super::MissilePlan {
            skill: 39,
            skill_name: "Custom".into(),
            creation: super::Creation::Single,
            missile: "custom".into(),
            vel: 0,
            subtiles_per_frame: 0.0,
            speed_world_per_s: 0.0,
            range_frames: 25.0,
            accel: 0,
            light: None,
            explosion: None,
            always_explode: false,
            entity: String::new(),
            programs: Vec::new(),
            program: generic.into(),
            offset: [0.0; 3],
            track_transition: None,
            subs: Vec::new(),
            caster: None,
            caster_withheld: None,
            model_missile: false,
        };
        assert!(!super::missile_pack_spec(&plan).atlas_screen_aligned);
        assert!(!super::missile_pack_params_for(generic, false).contains("overlay-atlas-sa-v1"));
        assert!(super::missile_pack_params_for(generic, true).contains("overlay-atlas-sa-v1"));
        let sa_plan = super::MissilePlan { program: retail_sa.into(), ..plan };
        assert!(super::missile_pack_spec(&sa_plan).atlas_screen_aligned);
    }

    #[cfg(feature = "map-viewer")]
    #[test]
    fn cast_key_world_preload_rejects_the_old_cloud_report() {
        let entry = CastSorc(vec![39]);
        let key = crate::host_kind::with_world_cast_preload(|| String::from_utf8(entry.params()).unwrap());
        assert!(key.contains(" revealed-miasma705-v2 "));
        assert!(!key.contains(" revealed-miasma "));
    }
}

#[cfg(test)]
mod bestiary_pack_keys_tests {
    /// fireball47 (Bestiary pack keys): the Shape test matches the class name only, not other sampler classes.
    #[test]
    fn shape_sampler_class_is_matched_exactly() {
        assert!(super::bakes_shape_samples(b"\0\0CParticleNodeSamplerData_Shape\0ShapeType"));
        assert!(!super::bakes_shape_samples(b"\0CParticleNodeSamplerData_Curve\0Shape\0ShapeType\0"));
        assert!(!super::bakes_shape_samples(b""));
    }
}

/// Pack spec of a caster overlay program: the missile capture settings without the missile clock.
pub fn caster_spec(c: &CasterPlan) -> crate::prepared::packaging::EffectSpec {
    crate::prepared::packaging::EffectSpec {
        key: c.bundle_key(),
        source: c.program.clone(),
        frames: 600,
        sim: InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() },
        soft_ps: true,
        atlas_screen_aligned: caster_atlas_screen_aligned(&c.program, d2r_assets::gamefiles::is_overlay(&c.program)),
        lit: false,
        withhold_capsule_quads: true,
    }
}

/// PORT: the cast stage of the internal fire projectile axis0-owner sequence (timing.cast 0.96666676 s, the
/// hth_cast clip); the caster pack simulation runs its overlay with effect.isRunning for this long.
pub const CAST_STAGE_S: f32 = 0.96666676;
/// Pack simulation of a caster overlay: the owner stands at the origin with identity heading (fire projectile
/// cast layer, transform {}), effect.isRunning true for [`CAST_STAGE_S`] then false (the stream runs out,
/// hardKillOnDestroy=false); instances through [`new_instance`] (probe_host programs such as fire_cast_1).
#[derive(Clone, Debug)]
pub struct EffectOverlay {
    pub sim: InstanceConfig,
}
impl crate::prepared::packaging::EffectSimulation for EffectOverlay {
    fn instance(&self, program: Arc<d2r_particles::pvm::EffectProgram>) -> std::result::Result<EffectInstance, String> {
        new_instance(program, self.sim.clone()).map_err(|e| format!("{e:?}"))
    }
    fn before_frame(&self, inst: &mut EffectInstance, frame: usize) {
        inst.set_owner_pose([0.0; 3], [0.0, 0.0, 0.0, 1.0]);
        inst.set_effect_running((frame as f32 / 60.0) < CAST_STAGE_S);
    }
    fn label(&self) -> String {
        format!("overlay identity owner, isRunning {CAST_STAGE_S} s, live host minimal profile, sim {:?}", self.sim)
    }
    fn complete_label(&self) -> bool {
        true // `sim` is the sole field and is in `label()`
    }
    fn reseeded(&self, root_word: u32) -> Option<crate::prepared::packaging::SimulationHost> {
        let sim = InstanceConfig { seed: SeedPolicy::Native { root_word }, ..self.sim.clone() };
        Some(crate::prepared::packaging::SimulationHost(Arc::new(Self { sim })))
    }
}

/// The entry holds one pack per bundle (`bundles/fx-<key>.pack`,
/// [`super::pack::entry_pack`]) instead of the bundle files (~14 500), each written into the
/// conversion's folder as soon as its bundle is packed (`Outputs::put_streamed`: the ~710 MiB are
/// never held at once); the textures are streamed too. `D2R_CAST_PACKED=0`: the files, kept in
/// memory until the publish, as before (another entry: the switch is part of the parameters).
pub const PACKED_ENV: &str = "D2R_CAST_PACKED";
/// Cast instances run the native seed rule (one root word per instance), the
/// pack capture one seed; a layer picked per instance by a random draw (Fire Wall / Blaze: tall flame layer 4
/// or layer 5) had records only for the capture seed's pick, so about 1 instance in 6 drew no tall flame. The
/// pack also runs this many native root words and records every slot live under any of them
/// ([`crate::prepared::packaging::PackOptions::variant_seeds`]). AUTHORED count (32: a variant picked by 1
/// seed in 10 is missed with probability 0.9^32 = 3 %). `D2R_PACK_VARIANTS=0`: off (former records; another
/// entry), `=n`: n seeds.
pub const VARIANTS_ENV: &str = "D2R_PACK_VARIANTS";
pub const VARIANT_SEEDS: u32 = 32;
pub fn variant_seeds() -> u32 {
    std::env::var(VARIANTS_ENV).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(VARIANT_SEEDS)
}
pub fn packed() -> bool {
    std::env::var(PACKED_ENV).map_or(true, |v| v != "0")
}

/// `packaging::pack_with`; packed: into a scratch set, then written as the bundle's in-entry pack.
fn pack_one(packed: bool, s: &crate::prepared::packaging::Session<'_, '_>, spec: &crate::prepared::packaging::EffectSpec, opt: &crate::prepared::packaging::PackOptions, out: &mut d2r_assets::prepared::Outputs) -> d2r_assets::Result<usize> {
    if !packed {
        return crate::prepared::packaging::pack_with(s, spec, opt, out);
    }
    let (n, rel, pack) = pack_bundle(s, spec, opt)?;
    write_bundle(out, &rel, pack)?;
    Ok(n)
}

/// first: one bundle packed into its in-entry pack (no output touched; safe on a worker thread).
fn pack_bundle(s: &crate::prepared::packaging::Session<'_, '_>, spec: &crate::prepared::packaging::EffectSpec, opt: &crate::prepared::packaging::PackOptions) -> d2r_assets::Result<(usize, String, Vec<u8>)> {
    let mut one = d2r_assets::prepared::Outputs::default();
    let n = crate::prepared::packaging::pack_with(s, spec, opt, &mut one)?;
    let t = std::time::Instant::now(); // times
    let rel = format!("bundles/fx-{}", spec.key);
    let pack = super::pack::entry_pack(&rel, &one.into_files()).map_err(|e| d2r_assets::Error(format!("{rel}: pack: {e}")))?;
    if crate::prepared::packaging::times() {
        eprintln!("pack times {}: in-entry pack {:.2} s, {:.1} MiB", spec.key, t.elapsed().as_secs_f64(), pack.len() as f64 / 1048576.0);
    }
    Ok((n, rel, pack))
}
fn write_bundle(out: &mut d2r_assets::prepared::Outputs, rel: &str, pack: Vec<u8>) -> d2r_assets::Result<()> {
    let t = std::time::Instant::now(); // times
    let size = pack.len();
    out.put_streamed(&format!("{rel}.pack"), pack)?;
    if crate::prepared::packaging::times() {
        eprintln!("pack times {rel}: streamed write {:.2} s, {:.1} MiB", t.elapsed().as_secs_f64(), size as f64 / 1048576.0);
    }
    Ok(())
}

/// first C2 (root 00:12): bundle workers of the cast conversion (`D2R_CAST_WORKERS`, 1 = one after
/// another as before; default a quarter of the machine's threads, 2-4, each with its own seed-variant batch).
pub const CAST_WORKERS_ENV: &str = "D2R_CAST_WORKERS";
pub fn cast_workers(items: usize) -> usize {
    crate::prepared::packaging::workers(CAST_WORKERS_ENV, items, |t| (t / 4).clamp(2, 4))
}

/// first C2: every job packed (in parallel on [`cast_workers`] threads when packed), each result
/// handed to `done` in job order after its pack is written (same entry files and report order as one after
/// another). A worker starts job `i` only while `i` < the next job to write + the worker count, so at
/// most about two packs per worker wait in memory.
type Job = (crate::prepared::packaging::EffectSpec, crate::prepared::packaging::PackOptions);
mod bundle_names;

/// Each job packs inside a `JobScope` on its thread; `done` also gets that
/// record (what the job read and named) and the outputs, after the job's pack is written.
fn pack_jobs(packed: bool, s: &crate::prepared::packaging::Session<'_, '_>, jobs: &[Job], out: &mut d2r_assets::prepared::Outputs, mut done: impl FnMut(usize, d2r_assets::Result<usize>, &d2r_assets::prepared::JobReads, &mut d2r_assets::prepared::Outputs)) -> d2r_assets::Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let workers = if packed { cast_workers(jobs.len()) } else { 1 };
    if workers <= 1 {
        for (i, (spec, opt)) in jobs.iter().enumerate() {
            s.input.stopped()?; // exit
            let scope = d2r_assets::prepared::JobScope::open(); // resume
            let r = pack_one(packed, s, spec, opt, out);
            let rec = scope.finish();
            done(i, r, &rec, out);
        }
        return Ok(());
    }
    let (next, written) = (AtomicUsize::new(0), AtomicUsize::new(0));
    type Sent = (usize, d2r_assets::Result<(usize, String, Vec<u8>)>, d2r_assets::prepared::JobReads);
    let (tx, rx) = std::sync::mpsc::channel::<Sent>();
    std::thread::scope(|sc| {
        for _ in 0..workers {
            let (tx, next, written) = (tx.clone(), &next, &written);
            sc.spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= jobs.len() {
                        break;
                    }
                    while i >= written.load(Ordering::SeqCst) + workers && s.input.stopped().is_ok() {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    let scope = d2r_assets::prepared::JobScope::open(); // resume
                    let r = match s.input.stopped() {
                        Ok(()) => pack_bundle(s, &jobs[i].0, &jobs[i].1),
                        Err(e) => Err(e),
                    };
                    if tx.send((i, r, scope.finish())).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut ready = BTreeMap::new();
        let mut want = 0;
        for (i, r, rec) in rx {
            ready.insert(i, (r, rec));
            while s.input.stopped().is_ok() {
                // exit: nothing more is written once a stop is asked (checked again after the scope)
                let Some((r, rec)) = ready.remove(&want) else { break };
                let r = r.and_then(|(n, rel, pack)| write_bundle(out, &rel, pack).map(|()| n));
                done(want, r, &rec, out);
                want += 1;
                written.store(want, Ordering::SeqCst);
            }
        }
    });
    s.input.stopped() // exit
}

// first C4 (root 00:12): while the conversion plans its skills, a skill plan skips loads that only the
// runtime needs (Hydra's head actors, `castapi::hydra`); `D2R_PLAN_ACTORS=1` loads them there
// as before.
thread_local! {
    static PACK_PLANS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
pub fn pack_plans() -> bool {
    PACK_PLANS.with(|c| c.get())
}
pub fn plan_actors_off() -> bool {
    std::env::var("D2R_PLAN_ACTORS").map_or(true, |v| v.trim() != "1")
}
/// Sets [`pack_plans`] on this thread until dropped (the former value back).
pub struct PackPlans(bool);
impl PackPlans {
    pub fn set(on: bool) -> Self {
        Self(PACK_PLANS.with(|c| c.replace(on)))
    }
}
impl Drop for PackPlans {
    fn drop(&mut self) {
        PACK_PLANS.with(|c| c.set(self.0));
    }
}
/// first C1: the conversion's plans read each game table once (`D2R_PLAN_MEMO=0` off).
fn plan_memo() -> bool {
    std::env::var("D2R_PLAN_MEMO").map_or(true, |v| v.trim() != "0")
}

// Both the viewer buff and confirmed state 206 pack the same Ward overlay.
// A previous pack simulation could persist a refusal for that program.
const WARD_PARAMS: &str = " psychic-ward-overlay-v2";

// Prepared reports also persist failed plans. Every connected catalogue
// includes 705, even before registration. The optional fire plans add 709.
// Class plans include Bolt independently of the explicit skill list.
fn cast_plan_params(skills: &[u32], classes: bool, revealed: Option<&str>) -> String {
    let mut params = String::new();
    if let Some(fire) = revealed {
        params.push_str(" revealed-fire-wall-v1 revealed-miasma705-v2 revealed-sigils-v1");
        params.push_str(fire);
    }
    if classes || skills.iter().any(|&id| retail(id) && matches!(id, 395 | 399 | 402))
        || revealed.is_some_and(|fire| !fire.is_empty())
    {
        params.push_str(I4_BOOL_PARAMS);
    }
    if classes {
        params.push_str(WARD_PARAMS);
    }
    params
}

/// The prepared entry: the program of every listed skill packed on the host (refusals in the report).
/// The viewer lists [`ADMITTED`]; CPU tests list candidates.
pub struct CastSorc(pub Vec<u32>);
impl d2r_assets::prepared::Preparer for CastSorc {
    fn kind(&self) -> String {
        ENTRY.into()
    }
    fn version(&self) -> u32 {
        42 // 42: move (bffcd77a6) systemic fixes: omit unbound Diablo_Liquid.pkma renderers across all programs (no white bloodspray/shrine stripes) & upload native BC4/mip-biased particle.texture chains (Inner Sight smooth edges); 41: drharro HOOK Diablo_Default_Mesh writes shared entry-level native BC3 sRGB (tag 62) `.texture` containers via Session::native_texture_shared (compatible with cpack bundles) + COLORS=1; 40: drharro HOOK Diablo_Default_Mesh packs COLORS=1 (per-particle Diffuse.Color) and native BC3 sRGB (tag 62) diffuse textures via native_material_image (fixes Stamina/Exp/all shrine mesh blowout); 39: drharro HOOK default_mesh packs Fresnel.ApplyToColor / ApplyToAlpha / DoubleSided as 0/1 (not raw 0xFFFFFFFF; fixes blown-out white Stamina/Exp shrine shells) and vfx_shrine_mana_regen packs with UpdateContext::Update; 38: move HOOK the Double Throw plan (140, D2R_DOUBLE_THROW) packs the thrown weapon programs of weapons.txt missiletype (missile_hand_axe..); an entry packed by 37 refused 140 as srvdofunc 74; 37: druid HOOK s1-objfx the summon / wereform skill1 timeline plans (0x1300_03dd..) pack their SpawnObjectEffect programs with their object-effect context models, and HOOK fall-capacity the Armageddon rock reserves slots on its DualMissileWithZ fall, and HOOK armageddon-fire packs the rock's CltHitSubMissile2 armageddonfire (an entry packed by 36 lacks all three; D2R_S1_OBJFX=0 / D2R_ARMAGEDDON_FALL=0 / D2R_ARMAGEDDON_FIRE=0 drop them, the last two under their own keys); 36: druid HOOK summon-body the Raven / Spirit Wolf / Fenris / Grizzly body effect plans (0x1300_02dd / 0x1300_02e3 / 0x1300_02ed / 0x1300_02f7) pack with the Druid plans (an entry packed by 35 lacks their bundles; D2R_SUMMON_BODY_FX=0 drops them); 35: druid HOOK leech-overlay the steallife / stealmana overlay plans (0x1300_0151 / 0x1300_0152) pack with the Druid plans (an entry packed by 34 lacks their bundles; D2R_LEECH_OVERLAY=0 drops them); 34: druid HOOK prgoverlay Arctic Blast packs its cltstfunc 15 caster overlay arctic_blast_cast (an entry packed by 33 lacks that caster bundle) and Volcano no longer packs its layerless dummy pool program (volcano-pool; packed by 33 it withheld the whole Volcano cast); 33: CL1.skill-103 the golem aura plans (0x1160_b400 Holy Fire, 0x1160_b401 Thorns), which pack the Paladin aura programs first, pack on the class aura state host (Still: no missile clock, always running, as their units and the Paladin aura units run); an entry packed by 32 holds the Thorns bundle of the range-0 flight host (2 of the 18 spikes); 32: prep HOOK host_flight EffectFlight packs probe_host programs under the cast probe_host profile (the lightning Skeleton Mage wrist; an entry packed by 31 refused it; D2R_FLIGHT_HOST=0 = former refusal, own key); 31: shape_frame Shape samples in the graph's Y-up frame (meteor target indicator, explosion and hit programs with Shape samplers; D2R_SHAPE_FRAME=0 = former frame, own key); 30: diablo HOOK curse (monfx part 5): the curse umod overlays curseamplifydamage / curse_hit packed with the enchant plans (an entry packed by 29 lacks their bundles); 29: diablo HOOK castoverlay fix: monster cast overlays no longer pack the programs of player caster overlays as missile jobs (an entry packed by 28 lacks the player caster bundles fx-1137cast<overlay> of light_cast_1 / 2, fire_cast_1 / 2, ice_cast_2 / 3, teleport); 28: meteor_indicator HOOK the Meteor target indicator sub-plan (meteorcenter -> vfx_meteor_target_indicator; packaging DRAW_LIMIT above 512): an entry packed before it lacks its bundle; 27: sorccold HOOK icesa Ice Blast hit (fx_ice_freeze_explode_center) atlas mode-0 quads carry screen-aligned.d12 (current-eye basis, camp policy; D2R_ICE_SCREEN_ALIGNED=0 = former pack, own key); 26: diablo HOOK prison DiabPrison bone prison debris sub-plans (boneprison_skill1_debris, skill1 timelines of boneprison1..4): an entry packed before them lacks their bundles (the skill is then withheld); 25: diablo HOOK SpawnObjectEffect programs (vfx_diablo_skill2_objfx, skill3 rhand / lhand objfx) pack their context model (rhandVFX / lhandVFX) as the mesh of the empty-General.Mesh renderer and simulate with the object-effect context: an older entry packed their renderer as omitted; 24: diablo HOOK DiabLight connected hand lightning sub-plans (Diablo_lightning_hands, _loop): an entry packed before them lacks their bundles (the skill is then withheld); 23: sorclight HOOK atlasribbon Atlas ribbons on the UV_MODE 2 ribbon pair (ribbon-atlas-source.d12, light_cast_2 Runes; D2R_RIBBON_ATLAS=0 = former quads, own key); 22: sorclight HOOK typed_integer_events named integer event payloads in the pack simulation (light_cast_2 MainBranch 288 / Runes 96 / Plasma 20 as the reference caster capture; D2R_TYPED_INT=0 = former single carrier, own key); 21: root merge of enchant_c (20) and varcov (its 19): both pack-byte changes together; varcov: the Blizzard / state overlay, impact overlay, Hydra standing and Thunder Storm strike pack hosts are seed-variant sampled too (EffectSimulation::reseeded: Still, HitStill, Standing, StrikeFall; were the static floor only, 7 programs 1 to 3 slots short); 18: fwblaze seed-variant slots (PackOptions::variant_seeds, D2R_PACK_VARIANTS; static-floor atlas records load from tile 0, 0576fb0b) + sorcfire HOOK missile capsule quads packed (capsule; capfix: an atlas capsule keeps its record withhold); 17: lane caches only, never shipped (fwblaze before capfix: Meteor / Fire Ball wall hit refused); 16: sorclight HOOK strike the Thunder Storm strike (lightning_Bolt_Big) packed under its own fall (StrikeFall; 5 records, no visible bolt); 15: sorclight HOOK hitfx the lightning hit overlay (ShockhitSm) packed with the native19 update context (UpdateContext::Update); 14: sorcfire Meteor falling meteor sub-plan (vfx_meteor); 13: sorccold HOOK the Energy Shield orb records carry native05 stored texture levels and source view tags (source-texture-levels.d12); 12: cpack bundles written as in-entry packs (D2R_CAST_PACKED); 11: sorccold HOOK Diablo_Default_Mesh records bound with the Default-mesh adapter (default_mesh); 10: sorclight storm_g Thunder Storm state programs (thundercastoverlay, thundercastoverlayoper) and the falling strike; 9: sorclight plan subs (Chain Lightning / Static Field impact overlay, thunderstorm1 strike, Thunder Storm state programs): an entry packed before them lacks their bundles; 8: hitend hit-effect host profile in the pack simulation (fireexplode bursts); 7: collide ExplosionMissile programs of basic missiles; 2: axial_quads on; 3: sub-missile programs (Frozen Orb), one bundle per program; 4: axial_quads admits BillboardingMode 1 (camp mode1pack); 5: caster overlay programs; 6: missiles packed in flight (EffectFlight, ribbons), casters under EffectOverlay, ribbons outside axial_quads; 20: enchant HOOK CorrectDeformation ribbon records carry the UV_MODE 1 ribbon pair (ribbon-deform-source.d12; D2R_RIBBON_DEFORM=0 = former quads on the same pack); 19: enchant HOOK ribbon records carry the original ribbon pair (ribbon-source.d12, per-node strip; D2R_RIBBON_NODES=0 = former path on the same pack)
    }
    fn label(&self) -> String {
        "Sorceress skill missiles".into()
    }
    fn params(&self) -> Vec<u8> {
        let packed = if packed() { " cpack" } else { "" };
        let variants = match variant_seeds() {
            0 => String::new(),
            n => format!(" variants{n}"),
        };
        let typed = format!("{}{}", if d2r_particles::pvm::typed_integer_events::on() { "" } else { " typedint-off" }, if super::atlasribbon::atlas_on() { "" } else { " atlas-off" });
        let icesa = super::castapi::state::atlas_sa_params();
        let indicator = if super::castapi::meteor_indicator::indicator_on() { "" } else { " meteor-indicator-off" };
        let indicator = format!("{indicator}{}{}{}", crate::prepared::packaging::wrist_capacity_params(), crate::prepared::packaging::wrist_tracks_params(), planswitch::params(&self.0)); // prep HOOK wristcap; wristtrans-int: wrist pose-track generation (only entries with the wrist plans); planswitch: plan families left out (empty by default)
        let hammer_body = if cfg!(feature = "map-viewer") && crate::classfx::on() { " blessed-hammer-standard-body112" } else { "" };
        let hammer_body = format!("{hammer_body}{}", if cfg!(feature = "map-viewer") { super::standard_body::params() } else { "" });
        let hammer_body = format!("{hammer_body}{}{}", super::castapi::druid::armageddon_fall_params(), super::castapi::druid::soft_billboard_params());
        let meditation = if crate::classfx::on() { " meditation-original-lit-atlas" } else { "" };
        let shape = d2r_particles::pvm::bind::shape_frame_tag(); // shape_frame (empty in the default frame)
        let shape = format!("{shape}{}{}", crate::prepared::packaging::flight_host_tag(), crate::prepared::packaging::pvm_params()) + &crate::prepared::packaging::pack_rev_tag() + super::liquid::pack_params() + crate::map_particle_lights::pack_params(); // liquid HOOK (token) // paladin packrev HOOK
        let shape = shape + super::castapi::andariel::params() + super::castapi::boss_deaths::params(); // Boss death control & missile pack programs
        #[cfg(feature = "map-viewer")]
        let shape = format!("{shape}{}{}", crate::footprint::params(), crate::itemstate::params()); // clientgrass HOOK (footprint); clientgrass HOOK (itemstate) // prep HOOK host_flight (empty when on); packkey: shape-v29 / update-context (empty by default)
        #[cfg(feature = "map-viewer")]
        // item 8: the held shrine overlay plans (rows 59..68) + move Amazon/Necromancer/Druid/Assassin/Paladin holds & overlays + connected monster/boss VFX, state overlays, level-up horadric_light, hireling auras/combat procs, summon/boss death FX, cross-class oskills/auras, boss/CC overlays, full states.txt/sounds.txt sweep & ord25 openwounds/morph overlays + Immolation/Fury hit subs + Safe_arrow mask-19 + poisonhit Default_Billboard fix
        let shape = format!("{shape} unit-overlay11-v1{} ama-hitfx1204 necro-holds1204b ama-safe-arrow1204b asn-holds1204 pal-fx1204 monfx-states1204 bossfx-lvl1204c hire-procs1204 summons-boss1204 oskills-auras1204 boss-cc1204 sounds-states1204 ord25-openwounds-morph1204 warlock-apocalypse-overlay-v1 warlock-engorge-overlay-v1{}",
            if crate::world_frame::unit_overlay::holds_on() { " shrine-holds1204 ama-holds1204 chronicle-backlight-v1 warlock-holds-v1" } else { "" },
            // Overlay.txt row 70 (FX_itemGleam) is packed only in an entry with this tag
            if crate::world_frame::unit_overlay::item_gleam_on() { " item-gleam" } else { "" });
        #[cfg(feature = "map-viewer")]
        let revealed = crate::host_kind::cast_catalogue()
            .then(super::castapi::revealed_missiles::fire_params);
        #[cfg(not(feature = "map-viewer"))]
        let revealed = None;
        // Whole-catalogue hits would retain refused programs that shared a filename.
        // Leave the per-effect environment unchanged for reuse of unaffected packs.
        let shape = shape + " unique-bundle-names-v1" + &cast_plan_params(&self.0, crate::classfx::on(), revealed);
        let shape = if d2r_assets::gamefiles::active().is_some_and(|game| game.has_overlays()) {
            format!("{shape} entity-programs-v1{OVERLAY_ATLAS_SA_PARAMS}")
        } else {
            shape
        };
        let shape = format!("{shape}{}", super::castapi::state::barb_state::params());
        let shape = format!("{shape}{}", super::castapi::state::dust::params());
        let shape = format!("{shape} bare-generate-inf{} fb-ground{}", crate::classfx::assassin::fireblast_sa_params(), super::castapi::amazon::params()); // Bare Generate filters a +Inf offset (Frenzy row 163; an older entry holds its packaging refusal) + move Fire Blast screen-aligned explosion & ground bomb Standard body
        format!("{:?} level {SKILL_LEVEL}{packed}{variants}{typed}{icesa}{indicator}{}{}{hammer_body}{meditation}{shape}{}{}{}", self.0, crate::map_monster_missile::params(), crate::classfx::params(), crate::classfx::corpse_explosion::liquid_params74(), super::castapi::fireball47::sparks_params47(), super::shrinepair::params()).into_bytes() // sorclight HOOK {typed}; sorccold HOOK {icesa}; meteor_indicator HOOK {indicator}; path HOOK (Seam B): monster missiles (empty when off)
    }
    fn prepare(&self, input: &d2r_assets::prepared::Inputs, out: &mut d2r_assets::prepared::Outputs) -> d2r_assets::Result<()> {
        let packed = packed();
        // first C1: one read (and input hash) per table instead of one per skill; same bytes.
        let (memo_on, memo) = (plan_memo(), std::sync::Mutex::new(BTreeMap::<String, Vec<u8>>::new()));
        let read = |rel: &str| -> std::result::Result<Vec<u8>, String> {
            if memo_on {
                if let Some(b) = crate::prepared::packaging::lock(&memo).get(rel) {
                    return Ok(b.clone());
                }
            }
            let b = input.game(rel).map(|b| b.to_vec()).map_err(|e| e.0)?;
            if memo_on {
                crate::prepared::packaging::lock(&memo).insert(rel.to_string(), b.clone());
            }
            Ok(b)
        };
        let mut report = Vec::new();
        let mut plans = Vec::new();
        let t_plans = std::time::Instant::now(); // times
        let pack_plans = PackPlans::set(plan_actors_off()); // first C4
        let _tsv = super::shared_tsv::Load::enter(); // One parse per table in the conversion
        for &skill in &self.0 {
            let t = std::time::Instant::now(); // times
            match catalogue_plan(&read, skill) {
                Ok(p) => plans.push(p),
                Err(e) => report.push(json!({"skill": skill, "refused": e})),
            }
            if crate::prepared::packaging::times() {
                eprintln!("pack times plan of skill {skill}: {:.2} s", t.elapsed().as_secs_f64());
            }
        }
        #[cfg(feature = "map-viewer")]
        if crate::host_kind::cast_catalogue() {
            for (key, plan) in super::castapi::revealed_missiles::plans(&read) {
                match plan {
                    Ok(plan) => plans.push(plan),
                    Err(e) => report.push(json!({"skill": key, "refused": e})),
                }
            }
        }
        // The monster missile programs (missiles.txt row -> HD entity program) packed with the casts.
        for (key, p) in crate::map_monster_missile::plans(&read) {
            match p {
                Ok(p) => plans.push(p),
                Err(e) => report.push(json!({"skill": key, "refused": e})),
            }
        }
        // The monster clip effect programs (combined.timelines SpawnVFX) packed with the casts.
        for (key, p) in super::castapi::monfx::clip_plans(&read, false) {
            match p {
                Ok(p) => plans.push(p),
                Err(e) => report.push(json!({"skill": key, "refused": e})),
            }
        }
        // The footprint programs (footprintdecals.json) packed with the casts.
        #[cfg(feature = "map-viewer")]
        for (key, p) in crate::footprint::plans(&read, false) {
            match p {
                Ok(p) => plans.push(p),
                Err(e) => report.push(json!({"skill": key, "refused": e})),
            }
        }
        // The item state overlay programs packed with the casts.
        #[cfg(feature = "map-viewer")]
        for (key, p) in crate::itemstate::plans(&read, false) {
            match p {
                Ok(p) => plans.push(p),
                Err(e) => report.push(json!({"skill": key, "refused": e})),
            }
        }
        // The unique-monster enchant missiles.
        for (key, p) in super::castapi::enchant::enchant_plans(&read, false) {
            match p {
                Ok(p) => plans.push(p),
                Err(e) => report.push(json!({"skill": key, "refused": e})),
            }
        }
        // The non-Sorceress class skills (skill-test mode only; none otherwise).
        for (key, p) in crate::classfx::class_plans(&read, false) {
            merge_prepared_plan(&mut plans, &mut report, key, p, crate::classfx::port(key));
        }
        // Amazon castapi skill plans (replace any prior refusal or class plan for those IDs).
        for (key, p) in super::castapi::amazon::plans(&read, false) {
            merge_prepared_plan(&mut plans, &mut report, key, p, true);
        }
        // The monster skill cast overlays; programs of player caster overlays stay
        // the player's caster bundles (root 10:27 blocker fix: pack_plans leaves them out).
        for (key, p) in super::castapi::castoverlay::pack_plans(&read, &plans, false) {
            match p {
                Ok(p) => plans.push(p),
                Err(e) => report.push(json!({"skill": key, "refused": e})),
            }
        }
        // The icebreak programs packed with the casts (empty with D2R_SHATTER=0).
        for (key, p) in super::castapi::state::shatter::plans(&read) {
            match p {
                Ok(p) => plans.push(p),
                Err(e) => report.push(json!({"skill": key, "refused": e})),
            }
        }
        #[cfg(feature = "map-viewer")]
        for (key, plan) in overlay_effects::plans(&read) {
            match plan {
                Ok(plan) => plans.push(plan),
                Err(e) => report.push(json!({"skill": key, "refused": e})),
            }
        }
        drop(pack_plans);
        let t_session = std::time::Instant::now(); // times
        let s = crate::prepared::packaging::Session::new(input, "cast")?;
        if crate::prepared::packaging::times() {
            eprintln!("pack times plans {:.2} s, session {:.2} s", t_session.duration_since(t_plans).as_secs_f64(), t_session.elapsed().as_secs_f64());
        }
        // axial_quads (prep axial_pack 7a1235c1): BillboardingMode 2/3 quads
        // (Fire Bolt / Fire Ball trails) get the per-frame axis-camera and billboard-mode records (camp native
        // billboarder port).
        let opt = crate::prepared::packaging::PackOptions { soft_all_records: true, painted_meshes: true, axial_quads: true, default_mesh_adapter: true, variant_seeds: variant_seeds(), soft_billboards: super::castapi::druid::soft_billboard_on(), omit_liquid: super::liquid::on(), liquid_receiver: super::liquid::on(), light_receiver: true, ..Default::default() }; // The cast receiver draws every Diablo_Liquid renderer from the live instance // sorccold HOOK (default_mesh_adapter); druid HOOK
        let unique: Vec<MissilePlan> = unique_bindings(&plans);
        let steps = unique.len() + 2; // castbg: progress by program, then the overlays, then the textures
        super::castbg::conversion_step(0, steps);
        input.stopped()?; // exit: the window closed during the background conversion
        // first C2: the missile programs, then the caster overlays, as jobs (the order of before).
        let mut jobs: Vec<Job> = Vec::new();
        let mut rows = Vec::new();
        for (spec, p) in pack_specs(&unique).iter().zip(&unique) {
            // prep ribbon (castrib b6663be8): the pack simulation flies like the cast (`step_at`): Vel
            // along +Z (identity heading) up to the Range, one 60 Hz tick per frame. Ribbon points span the emission
            // point to the moving effect, and some layers spawn only in flight (wiki/Skills/Sorceress/055-Glacial
            // Spike: source layers 22/27/30 absent when stationary, alive with motion; source capture host identity
            // owner moving along +Z). Caster overlays below stay stationary (speed 0).
            let opt = missile_pack_options(spec, p, opt.clone());
            #[cfg(feature = "map-viewer")] // map_cows::companions is a map-viewer module
            let opt = if crate::prepared::packaging::wrist_capacity_on() { crate::prepared::packaging::PackOptions { capacity_hosts: crate::map_cows::companions::wrist_capacity_hosts(&read, p, spec), ..opt } } else { opt };
            // The Armageddon rock also reserves
            // slots on its fall, ribbon included, and packs the source 0/1 Fresnel Booleans.
            let opt = super::castapi::druid::armageddon_pack_options(p, spec, opt);
            let opt = super::castapi::boss_deaths::catapult_pack_options(p, spec, opt);
            #[cfg(feature = "map-viewer")]
            let opt = super::castapi::revealed_missiles::fire_options(p, opt);
            rows.push(json!({"skill": p.skill, "key": spec.key, "source": spec.source}));
            jobs.push((spec.clone(), opt));
        }
        // Caster overlays: one bundle per overlay program (ice_cast_1 serves Ice Bolt and Ice Blast).
        let missiles = jobs.len();
        let mut seen = BTreeSet::new();
        for p in &plans {
            let Some(c) = p.caster.as_ref() else { continue };
            if !seen.insert(c.program.to_ascii_lowercase()) || unique.iter().any(|u| u.program.eq_ignore_ascii_case(&c.program)) {
                continue;
            }
            let spec = caster_spec(c);
            let host = EffectOverlay { sim: spec.sim.clone() };
            let opt = crate::prepared::packaging::PackOptions { host: Some(crate::prepared::packaging::SimulationHost(Arc::new(host))), ..opt.clone() };
            rows.push(json!({"skill": p.skill, "caster": c.overlay, "key": spec.key, "source": spec.source}));
            jobs.push((spec, opt));
        }
        bundle_names::assign(&mut jobs, &mut rows);
        // The bundles an unfinished conversion of this entry wrote are taken, the
        // rest checked against prior published entries (`Reuse`, D2R_CAST_REUSE=0 off), then packed;
        // the report rows stay in job order.
        let step = |i: usize| super::castbg::conversion_step(if i + 1 < missiles { i + 1 } else { steps - 2 }, steps);
        let bundle = |i: usize| format!("bundles/fx-{}.pack", jobs[i].0.key);
        let pack_env = cast_pack_env(self.version());
        let mut resume_state = super::resume::Resume::begin(input, out, packed);
        let mut reuse = super::resume::Reuse::begin(input, out, ENTRY, packed, &pack_env);
        let sigs: Vec<Option<String>> = jobs.iter().map(|(sp, op)| crate::prepared::packaging::job_sig(sp, op)).collect();
        let mut manifest_rows: Vec<Option<Value>> = vec![None; jobs.len()];
        let mut slots: Vec<Option<Value>> = vec![None; jobs.len()];
        let mut todo = Vec::new();
        for i in 0..jobs.len() {
            if let Some((n, mut v)) = resume_state.take(input, out, &s, &bundle(i)) {
                if let Some(sig) = &sigs[i] {
                    v["sig"] = json!(sig);
                    manifest_rows[i] = Some(v);
                }
                let mut row = rows[i].clone();
                row["records"] = json!(n);
                slots[i] = Some(row);
                step(i);
            } else if let Some((n, v)) = sigs[i].as_deref().and_then(|sig| reuse.take(input, out, &s, &bundle(i), sig)) {
                resume_state.journal_row(out, &v);
                manifest_rows[i] = Some(v);
                let mut row = rows[i].clone();
                row["records"] = json!(n);
                slots[i] = Some(row);
                step(i);
            } else {
                todo.push(i);
            }
        }
        let rest: Vec<Job> = todo.iter().map(|&i| jobs[i].clone()).collect();
        input.watch_jobs(resume_state.journaling() || packed);
        let packed_jobs = pack_jobs(packed, &s, &rest, out, |j, r, rec, out| {
            let i = todo[j];
            let mut row = rows[i].clone();
            match r {
                Ok(n) => {
                    row["records"] = json!(n);
                    resume_state.record(input, out, &bundle(i), n, rec);
                    if packed {
                        manifest_rows[i] = reuse.make_row(input, out, &bundle(i), sigs[i].as_deref(), n, rec);
                    }
                }
                Err(e) => row["refused"] = json!(format!("pack: {}", e.0)),
            }
            slots[i] = Some(row);
            // castbg progress: a step per missile program, the overlays as one step
            step(i);
        });
        input.watch_jobs(false);
        println!("{}", resume_state.line(jobs.len()));
        packed_jobs?;
        report.extend(slots.into_iter().flatten());
        super::castbg::conversion_step(steps - 1, steps);
        input.stopped()?; // exit
        let pack_start = std::time::Instant::now(); // times
        let (tex_linked, tex_decoded) = if packed {
            // The textures stay single files (read by path), streamed like the packs.
            if out.streaming() {
                s.write_textures_reuse(out, reuse.tex_donors())?
            } else {
                let mut t = d2r_assets::prepared::Outputs::default();
                s.write_textures(&mut t)?;
                let files = t.into_files();
                let n = files.len();
                for (name, bytes) in files {
                    out.put_streamed(&name, bytes)?;
                }
                (0, n)
            }
        } else {
            s.write_textures(out)?;
            (0, 0)
        };
        if packed {
            println!("{}", reuse.line(jobs.len(), tex_linked, tex_decoded));
            if input.unscoped().is_none() {
                out.put(super::resume::MANIFEST, reuse.encode_manifest(&manifest_rows))?;
            }
        }
        if crate::prepared::packaging::times() {
            eprintln!("pack times textures: {:.2} s", pack_start.elapsed().as_secs_f64());
        }
        out.put("cast-report.json", serde_json::to_vec_pretty(&report).map_err(|e| d2r_assets::Error(e.to_string()))?)
    }
}

/// Global pack environment hash for cross-entry `cast-sorc` bundle reuse.
/// Changes whenever `CastSorc::version()` or any global `packaging`/PVM switch changes, so a
/// global converter change repacks cleanly while skill-list/tag additions reuse unchanged bundles.
fn cast_pack_env(version: u32) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"cast1137-pack-env1204/v1\n");
    h.update(format!(
        "v={version}\nlevel={SKILL_LEVEL}\npacked={}\nvariants={}\npack={}\nshape={}\ndmesh_colors={}\ndmesh_srgb={}\nmana_shrine_ctx={}\nbare-generate-inf\n",
        packed(),
        variant_seeds(),
        crate::prepared::packaging::pack_params(),
        d2r_particles::pvm::bind::shape_frame_tag(),
        std::env::var("D2R_DMESH_COLORS").map_or(true, |v| v != "0"),
        std::env::var("D2R_DMESH_SRGB").map_or(true, |v| v != "0"),
        std::env::var("D2R_MANA_SHRINE_CONTEXT").map_or(true, |v| v.trim() != "0"),
    ).as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Viewer start (before the catalogue is shared): plans from the installed tables, the prepared
/// programs into `cat`. Every failure withholds only its skill (one console line each).
pub fn extend_catalogue(cat: &mut Catalogue, repo: &Path) {
    if let Some(s) = build_cast_state(cat, repo) {
        install_cast_state(s);
    }
}

/// Same as [`extend_catalogue`], using lazy on-demand direct PVM binding when [`lazy_bind_on`] is set.
pub fn extend_catalogue_lazy(cat: &mut Catalogue, repo: &Path) {
    if let Some(s) = build_phased_mode(cat, repo, None, lazy_bind_on()) {
        install_cast_state(s);
    }
}

/// castbg (root 12:42, P2): the cast state built off the frame thread, installed later by the frame
/// thread ([`Pending::install`]) once the programs are in the streamer's catalogue and on the GPU.
pub struct Pending(State);
impl Pending {
    /// [`extend_catalogue`] without the install: `cat` gets the programs, the state waits.
    pub fn build(cat: &mut Catalogue, repo: &Path) -> Option<Self> {
        build_cast_state(cat, repo).map(Self)
    }
    /// Runtime background build using lazy on-demand direct PVM binding when [`lazy_bind_on`] is set.
    pub fn build_lazy(cat: &mut Catalogue, repo: &Path) -> Option<Self> {
        build_phased_mode(cat, repo, None, lazy_bind_on()).map(Self)
    }
    /// clientload castclasses host check: (plan key -> castable) and the bound program keys.
    #[cfg(test)]
    pub(crate) fn contents_by_key(&self) -> (BTreeMap<u32, bool>, Vec<String>) {
        (self.0.plans.iter().map(|(k, p)| (*k, p.is_ok())).collect(), self.0.effects.keys().cloned().collect())
    }
    /// clientsorc first: [`Self::build`] with the `own` plans delivered first ([`build_phased`]); the
    /// returned state holds every plan, `cat` gets the other plans' programs only.
    pub fn build_first(cat: &mut Catalogue, repo: &Path, own: &BTreeSet<u32>, deliver: Deliver<'_>) -> Option<Self> {
        build_phased(cat, repo, Some((own, deliver))).map(Self)
    }
    /// The skills this state can cast (`Ok` plans).
    pub fn castable(&self) -> usize {
        self.0.plans.values().filter(|p| p.is_ok()).count()
    }
    /// first tests: (plan key, castable) and the bound program keys.
    #[cfg(test)]
    pub(crate) fn ordered_contents(&self) -> (Vec<(u32, bool)>, Vec<String>) {
        (self.0.plans.iter().map(|(k, p)| (*k, p.is_ok())).collect(), self.0.effects.keys().cloned().collect())
    }
    pub fn install(self) {
        install_cast_state(self.0);
    }
    /// A copy for the next world open of this process (`castspawn`).
    pub(super) fn keep(&self) -> Self {
        Self(self.0.clone())
    }
}
mod warlock_consume;
pub mod warlock_hex;
use crate::classfx::psychic_ward;
use warlock_hex::Hex;
mod holy_bolt_overlay;
/// prep planswitch: key tokens of the plan switches read on every call (empty by default).
pub mod planswitch;
/// The installed plans' program keys.
pub mod census;
/// The first use of a deferred program.
pub(crate) mod late_bind;
pub use late_bind::{
    absorb_lazy_catalogue, enqueue_lazy_effect, enqueue_lazy_effect_of, first_use_waiting, has_lazy_gpu, pause_first_use,
    prebind_hero_class_if_loaded, prewarm_epoch, prewarm_skills, world,
};

fn install_cast_state(s: State) {
    if let Ok(mut g) = STATE.lock() {
        holy_bolt_overlay::clear();
        *g = Some(s);
        late_bind::installed();
    }
}

/// Share prepared immutable programs; waits for a deferred one, so never on the frame thread ([`bound_now`]).
pub fn bound_effect(key: &str) -> Option<Arc<NativeEffect>> {
    let ticket = {
        let mut g = STATE.lock().ok()?;
        let state = g.as_mut()?;
        if let Some(e) = state.bound(key) {
            return Some(e);
        }
        late_bind::request(state.lazy.as_ref().filter(|l| l.has_spec(key))?, key, true)
    };
    ticket.wait().ok()
}

/// The program `key` if it is bound; a deferred one is requested and arrives in a later frame.
pub fn bound_now(key: &str) -> Option<Arc<NativeEffect>> {
    let mut g = STATE.lock().ok()?;
    let state = g.as_mut()?;
    let bound = state.bound(key);
    if bound.is_none() && let Some(lazy) = state.lazy.as_ref().filter(|l| l.has_spec(key)) {
        late_bind::request(lazy, key, true);
    }
    bound
}

/// Whether an effect of the program `key` can start: it is bound, or arrives shortly.
pub fn effect_available(key: &str) -> bool {
    STATE.lock().is_ok_and(|g| g.as_ref().is_some_and(|s| s.has_effect_or_lazy(key)))
}

/// The cast state's own binding of `key`, without requesting it.
pub(super) fn shared_effect(key: &str) -> Option<Arc<NativeEffect>> {
    STATE.lock().ok()?.as_ref()?.effects.get(key).cloned()
}

/// The prepare pass records the actual key of the bundle shared by every plan for this source program.
fn prepared_program_key<'a>(report: &'a [Value], program: &str) -> Option<&'a str> {
    report.iter().find_map(|row| {
        let source = row["source"].as_str()?;
        if source.eq_ignore_ascii_case(program) && row["refused"].is_null() { row["key"].as_str() } else { None }
    })
}

fn reuse_bind_demon_overlay(report: &[Value], plan: &MissilePlan) -> bool {
    // Older reports refused 382 as a standalone cast while packing the same caster program
    // for another Warlock skill. A verified new overlay-only plan can use that bundle.
    plan.skill == crate::classes::BIND_DEMON && plan.program.is_empty()
        && plan.caster.as_ref().is_some_and(|caster| prepared_program_key(report, &caster.program).is_some())
}

fn build_cast_state(cat: &mut Catalogue, repo: &Path) -> Option<State> {
    build_phased(cat, repo, None)
}

/// clientsorc first (root 2026-11-29, the load phase that refuses casts): the plans `own` selects (the local
/// hero's class skills, [`own_class`]) are loaded, bound and handed to `deliver` first (their programs in a
/// catalogue of their own and a cast state with only those plans), then the rest is loaded and bound and returned in
/// a full state (every plan; the first part's bound programs are the same `Arc`s, nothing is bound twice) with a
/// catalogue of the rest's programs only. Same plans, programs, bundles and binds as one pass; only the order and
/// the delivery change.
pub type Deliver<'a> = &'a mut dyn FnMut(Catalogue, Pending);
pub fn own_class(repo: &Path, class: &str) -> BTreeSet<u32> {
    let legacy = repo.join(EXTRACTED);
    let Ok(bytes) = d2r_assets::gamefiles::read_under(&legacy, SKILLS_TXT) else { return BTreeSet::new() };
    let admitted: BTreeSet<u32> = admitted().into_iter().collect();
    tsv_rows(&bytes)
        .iter()
        .filter(|r| r.get("charclass").is_some_and(|c| c.eq_ignore_ascii_case(class)))
        .filter_map(|r| int(r, "*Id").and_then(|i| u32::try_from(i).ok()))
        .filter(|id| admitted.contains(id))
        .collect()
}

/// loadperf build 57: zero-extra-thread read + JSON memoization across `build_phased`
/// (caches both `Ok` and `Err` reads so tables, `missiles.json`, and missing optional files are not
/// re-read or re-parsed hundreds of times). `D2R_CAST_PLAN_MEMO=0` disables it.
pub const CAST_PLAN_MEMO_ENV: &str = "D2R_CAST_PLAN_MEMO";
fn cast_plan_memo_on() -> bool {
    std::env::var(CAST_PLAN_MEMO_ENV).map_or(true, |v| v.trim() != "0")
}

fn merge_plans(
    plans: &mut BTreeMap<u32, std::result::Result<MissilePlan, String>>,
    incoming: impl IntoIterator<Item = (u32, std::result::Result<MissilePlan, String>)>,
) {
    for (key, plan) in incoming {
        if plan.is_err() && plans.get(&key).is_some_and(std::result::Result::is_ok) {
            continue;
        }
        plans.insert(key, plan);
    }
}

fn merge_prepared_plan(
    plans: &mut Vec<MissilePlan>,
    report: &mut Vec<Value>,
    key: u32,
    plan: std::result::Result<MissilePlan, String>,
    clear_refusal: bool,
) {
    match plan {
        Ok(p) => {
            if clear_refusal {
                report.retain(|r| !(r["skill"] == key && r["source"].is_null()));
            }
            plans.retain(|existing| existing.skill != key);
            plans.push(p);
        }
        Err(e) => {
            if !plans.iter().any(|existing| existing.skill == key) {
                report.push(json!({"skill": key, "refused": e}));
            }
        }
    }
}

fn build_phased(cat: &mut Catalogue, repo: &Path, first: Option<(&BTreeSet<u32>, Deliver<'_>)>) -> Option<State> {
    build_phased_mode(cat, repo, first, false)
}

#[cfg(test)]
pub(crate) mod preload_probe {
    use super::*;
    use d2r_game::skills::Tsv;
    use std::cell::{Cell, RefCell};

    thread_local! {
        static MODE: Cell<Option<bool>> = const { Cell::new(None) };
        static FAIL_NEXT: Cell<bool> = const { Cell::new(false) };
        static WITNESS: RefCell<Option<(Tsv, crate::map_particles::shared_tsv::Rows)>> = const { RefCell::new(None) };
    }

    pub(super) fn arm() {
        FAIL_NEXT.with(|f| f.set(MODE.with(|m| m.get() == Some(true))));
    }

    pub(super) fn fail(path: &str) -> bool {
        path == "data/global/excel/monstats.txt" && FAIL_NEXT.with(|f| f.replace(false))
    }

    pub(super) fn observe(read: Read) {
        if MODE.with(|m| m.get().is_none()) {
            return;
        }
        assert!(!FAIL_NEXT.with(|f| f.replace(false)), "preload skipped monstats");
        let bytes = read(MISSILES_TXT).unwrap();
        let rows = tsv_rows(&bytes);
        assert!(crate::map_particles::shared_tsv::Rows::ptr_eq(&rows, &tsv_rows(&bytes)));
        WITNESS.with(|w| w.replace(Some((Tsv::parse(&bytes), rows))));
    }

    pub(crate) fn build(repo: &Path, fail: bool) -> Arc<Tsv> {
        assert!(cast_plan_memo_on());
        assert!(crate::prepared::packaging::direct::direct_pvm_on());
        MODE.with(|m| assert!(m.replace(Some(fail)).is_none()));
        let mut cat = Catalogue { effects: BTreeMap::new() };
        let pending = Pending::build(&mut cat, repo).expect("installed cast setup");
        MODE.with(|m| m.set(None));
        assert!(pending.castable() > 0);
        let retained = pending.0.missiles.as_ref().expect("cast missile table").clone();
        let (shared, rows) = WITNESS.with(|w| w.take()).expect("cast preload boundary");
        assert!(Tsv::ptr_eq(&shared, &retained), "cast did not retain the shared parse");
        let bytes = d2r_assets::gamefiles::read_under(&repo.join(EXTRACTED), MISSILES_TXT).unwrap();
        let fresh = Tsv::parse(&bytes);
        let parsed = tsv_rows(&bytes);
        assert!(!Tsv::ptr_eq(&fresh, &retained), "game TSV scope still active");
        assert!(!crate::map_particles::shared_tsv::Rows::ptr_eq(&rows, &parsed), "particle TSV scope still active");
        assert!(!rows.is_empty() && rows == parsed);
        assert!(!retained.rows.is_empty());
        assert_eq!(retained.rows, fresh.rows);
        retained
    }
}

fn build_phased_mode(cat: &mut Catalogue, repo: &Path, mut first: Option<(&BTreeSet<u32>, Deliver<'_>)>, lazy_direct: bool) -> Option<State> {
    let legacy = repo.join(EXTRACTED);
    let memo_on = cast_plan_memo_on();
    let read_memo = std::sync::RwLock::new(std::collections::HashMap::<String, std::result::Result<Vec<u8>, String>>::new());
    let read = |rel: &str| -> std::result::Result<Vec<u8>, String> {
        #[cfg(test)]
        if preload_probe::fail(rel) {
            return Err("cast preload monstats fault".into());
        }
        if memo_on {
            if let Ok(g) = read_memo.read() {
                if let Some(res) = g.get(rel) {
                    return res.clone();
                }
            }
        }
        let res = d2r_assets::gamefiles::read_under(&legacy, rel).map_err(|e| format!("{rel}: {e}"));
        if memo_on {
            if let Ok(mut g) = read_memo.write() {
                g.entry(rel.to_string()).or_insert_with(|| res.clone());
            }
        }
        res
    };
    // first C4: plans without the runtime-only loads; Hydra's actors load below, next to the conversion.
    let actors_later = plan_actors_off();
    let pack_plans = PackPlans::set(actors_later);
    let shared_tsv = super::shared_tsv::Load::enter(); // One parse per table in this build
    // The time of each build phase, one line at the end.
    let t_build = std::time::Instant::now();
    let mut build_timings: Vec<(&str, f64)> = Vec::new();
    let lap = |name: &'static str, laps: &mut Vec<(&str, f64)>| laps.push((name, t_build.elapsed().as_secs_f64() * 1e3));
    // D2R_CAST_CLASSES leaves the other classes' plans out of this runtime build.
    let classes = super::castclasses::Scope::set();
    let skills = if super::castclasses::classes().is_some() { read(SKILLS_TXT).map(|b| tsv_rows(&b)).unwrap_or_default() } else { Default::default() };
    let class_of = super::castclasses::charclass_of(&skills);
    let plan_for_class = |s: u32| match class_of.get(&s).and_then(|c| super::castclasses::skip(c)) {
        Some(reason) => Err(reason),
        None => catalogue_plan(&read, s),
    };
    let mut plans: BTreeMap<u32, std::result::Result<MissilePlan, String>> = admitted().into_iter().map(|s| (s, plan_for_class(s))).collect();
    lap("skill plans", &mut build_timings);
    if d2r_assets::gamefiles::active().is_some_and(|game| game.has_overlays()) {
        for id in read(SKILLS_TXT).map(|b| tsv_rows(&b)).unwrap_or_default().iter().filter_map(|r| int(r, "*Id").and_then(|i| u32::try_from(i).ok())) {
            if retail(id) { continue; }
            // Resolved here for the casts and server events too: a presenter first asked for in play parses both tables on the frame thread.
            let plan = super::castapi::generic_pack_plan(id);
            if let Some(p) = plan.filter(|_| !plans.contains_key(&id)) { plans.insert(id, Ok(p)); }
        }
    }
    lap("generic plans", &mut build_timings);
    #[cfg(feature = "map-viewer")]
    if crate::host_kind::cast_catalogue() {
        plans.extend(super::castapi::revealed_missiles::plans(&read));
    }
    plans.extend(crate::map_monster_missile::start_plans(&read)); // Monster missile plans + launch tables
    lap("monster missiles", &mut build_timings);
    plans.extend(super::castapi::monfx::clip_plans(&read, true)); // Monster clip effect plans
    lap("monster clips", &mut build_timings);
    plans.extend(super::castapi::enchant::enchant_plans(&read, true)); // Enchant missile plans
    lap("enchants", &mut build_timings);
    #[cfg(feature = "map-viewer")]
    plans.extend(crate::footprint::plans(&read, true)); // Footprint programs
    lap("footprints", &mut build_timings);
    #[cfg(feature = "map-viewer")]
    plans.extend(crate::itemstate::plans(&read, true)); // Item state overlay programs
    // Monster cast overlay plans; the root 10:27 fix filters them like the pack does.
    merge_plans(&mut plans, crate::classfx::class_plans(&read, true)); // Non-Sorceress class skills (skill-test mode only)
    merge_plans(&mut plans, super::castapi::amazon::plans(&read, true));
    lap("class plans", &mut build_timings);
    #[cfg(feature = "map-viewer")] if crate::footprint::only() { plans.retain(|k, _| crate::footprint::is_key(*k) || super::castapi::monfx::is_clip_key(*k) || crate::itemstate::is_key(*k)); }
    if let Some(l) = classes.report() {
        println!("{l}");
    }
    drop(classes);
    holy_bolt_overlay::load_all(&read, plans.values().filter_map(|plan| plan.as_ref().ok()?.caster.as_ref()));
    lap("cast overlay clocks", &mut build_timings);
    let player: Vec<MissilePlan> = plans.values().filter_map(|p| p.as_ref().ok().cloned()).collect();
    // The skipped skills' caster programs stay out of the monster overlays too.
    let casters = super::castclasses::skipped_casters(&read, &skills);
    plans.extend(super::castapi::castoverlay::pack_plans(&read, &player, true).into_iter().filter(|(k, p)| !casters.1.contains(k) && !p.as_ref().is_ok_and(|p| casters.0.contains(&p.program.to_ascii_lowercase()))));
    lap("cast overlays", &mut build_timings);
    super::castapi::modelmissile::start_rows(&read); // Model missile rows
    lap("model missiles", &mut build_timings);
    plans.extend(super::castapi::state::shatter::start_plans(&read)); // Icebreak plans + tables
    lap("shatter", &mut build_timings);
    #[cfg(feature = "map-viewer")]
    if !crate::footprint::only() { plans.extend(overlay_effects::plans(&read)); }
    drop(pack_plans);
    #[cfg(test)]
    preload_probe::arm();
    super::castapi::trap::prepare_monster_tables(&read);
    if !super::defenders::sizes_loaded() {
        super::defenders::note_sizes(&read);
    }
    #[cfg(test)]
    preload_probe::observe(&read);
    lap("monster attack tables", &mut build_timings);
    // loadperf build 58: grab shared missiles Tsv while shared_tsv/TsvScope is still active.
    let missiles = read(MISSILES_TXT).ok().map(|b| Arc::new(d2r_game::skills::Tsv::parse(&b)));
    drop(shared_tsv); // The plans are built
    let timelines = json_of(&read, SORC_TIMELINES).map_err(|e| println!("906 cast release points WITHHELD ({e})")).ok();
    if timelines.is_none() {
        for p in plans.values_mut() {
            *p = Err(format!("{SORC_TIMELINES} unreadable (release point)"));
        }
    }
    if crate::prepared::packaging::direct::direct_pvm_on() {
        return build_phased_direct(cat, repo, &legacy, plans, timelines, missiles, &read, actors_later, first, lazy_direct, t_build, build_timings);
    }
    let (entry, actors) = std::thread::scope(|sc| {
        let actors = actors_later.then(|| sc.spawn(|| super::castapi::hydra::preload_actors(&read)));
        // The DiabPrison prison actors next to the conversion (an error withholds the units only).
        if actors_later {
            sc.spawn(|| super::castapi::diabprison::preload_prisons(&read).unwrap_or_else(|e| println!("906 skill DiabPrison prison units WITHHELD ({e})")));
        }
        let entry = (|| -> std::result::Result<d2r_assets::prepared::Entry, String> {
            let cache = d2r_assets::prepared::Cache::from_env().map_err(|e| e.0)?.ok_or("preparation off (D2R_PREPARED=0)")?;
            let source = d2r_assets::prepared::source_or(vec![legacy.clone()]);
            cache.ensure(&CastSorc(admitted()), source.as_ref()).map_err(|e| e.0)
        })();
        (entry, actors.map(|h| h.join().unwrap_or_else(|_| { crate::host_jobs::record_panic("hydra actor load"); Err("hydra actor load panicked".into()) })))
    });
    lap("prepared entry and actors", &mut build_timings);
    // first C4: an actor load error withholds Hydra as the plan's own load did.
    if let (Some(Err(e)), Some(p @ Ok(_))) = (actors, plans.get_mut(&super::castapi::hydra::HYDRA_SKILL)) {
        *p = Err(e);
    }
    super::castbg::conversion_step(1, 1); // castbg: converted (90 %), loads and binds next
    let report: std::result::Result<Vec<Value>, String> = entry.as_ref().map_err(|e| e.clone()).and_then(|e| std::fs::read(e.dir.join("cast-report.json")).map_err(|x| x.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|x| x.to_string())));
    // arrow review (2026-11-19): bind every admitted program here, at start, so the first cast of a
    // program does not load its NativeEffect on the frame thread. One bound program per key (memory rule).
    let mut effects: BTreeMap<String, Arc<NativeEffect>> = BTreeMap::new();
    // Bundle key of every program: the first plan (with sub-missiles) that names it (`unique_programs`).
    let ok_plans: Vec<MissilePlan> = plans.values().filter_map(|p| p.as_ref().ok().cloned()).collect();
    let mut keys: BTreeMap<String, String> = unique_bindings(&ok_plans).into_iter().map(|p| (p.program.clone(), p.bundle_key())).collect();
    // The key a program was packed under, as the report wrote it (the caster
    // overlays below already read it). Preparation picks the first plan of its own list; `plans.values()` is in
    // skill-key order, so two missiles sharing one program (andypoisonbolt, skmage1: fx_poison_nova_SkMage) got the
    // key of the other row, its pack is missing and both were withheld (os error 3).
    if let Ok(report) = &report {
        report_keys(report, &mut keys);
    }
    // start: every bundle the two loops below load (missiles, then caster overlays), loaded ahead in parallel.
    // clientsorc first: of the plans `which` selects; programs already `bound` are not loaded again.
    let ahead_of = |which: &dyn Fn(u32) -> bool, bound: &BTreeMap<String, Arc<NativeEffect>>| -> super::Ahead { match (&entry, &report) {
        (Ok(entry), Ok(report)) => {
            let refused = |program: &str| report.iter().any(|r| r["source"] == program && r["refused"].as_str().is_some());
            let mut seen: BTreeSet<String> = bound.keys().cloned().collect();
            let mut jobs = Vec::new();
            for top in ok_plans.iter().filter(|p| which(p.skill)) {
                if report.iter().any(|r| r["skill"] == top.skill && r["source"].is_null() && r["refused"].as_str().is_some())
                    && !reuse_bind_demon_overlay(report, top)
                {
                    continue;
                }
                for (_, p) in top.bindings() {
                    if !p.program.is_empty() && !refused(&p.program) && seen.insert(p.program.clone()) {
                        let Some(key) = bundle_names::resolve(report, &p.program, || {
                            keys.get(&p.program).cloned().unwrap_or_else(|| p.bundle_key())
                        }) else { continue };
                        jobs.push((p.program.clone(), entry.dir.join("bundles").join(format!("fx-{key}")), entry.dir.clone()));
                    }
                }
                if let Some(c) = top.caster.as_ref().filter(|c| !refused(&c.program) && seen.insert(c.program.clone())) {
                    let Some(key) = bundle_names::resolve(report, &c.program, || c.bundle_key()) else { continue };
                    jobs.push((c.program.clone(), entry.dir.join("bundles").join(format!("fx-{key}")), entry.dir.clone()));
                }
            }
            super::load_ahead("cast", &legacy, &jobs)
        }
        _ => BTreeMap::new(),
    } };
    // clientsorc first: one bind pass over the plans `which` selects (`false` = stop request).
    let pass = |which: &dyn Fn(u32) -> bool, ahead: &mut super::Ahead, plans: &mut BTreeMap<u32, std::result::Result<MissilePlan, String>>, effects: &mut BTreeMap<String, Arc<NativeEffect>>, cat: &mut Catalogue| -> bool {
    for (_, plan) in plans.iter_mut().filter(|(k, _)| which(**k)) {
        if d2r_assets::stop::requested() {
            return false; // start: stop request (the process is leaving)
        }
        let Ok(top) = plan.clone() else { continue };
        // Holy Shield's installed gameplay plan needs no prepared particle resources.
        // An old skill-level particle refusal cannot withhold the equipped self-cast.
        if top.skill == crate::classfx::holy_shield::ID && top.program.is_empty()
            && top.caster.is_none() && top.subs.is_empty() {
            continue;
        }
        let (entry, report) = match (&entry, &report) {
            (Ok(e), Ok(r)) => (e, r),
            (Err(e), _) | (_, Err(e)) => {
                *plan = Err(format!("prepared entry {ENTRY}: {e}"));
                continue;
            }
        };
        if let Some(why) = report.iter().find(|r| r["skill"] == top.skill && r["source"].is_null())
            .and_then(|r| r["refused"].as_str()).filter(|_| !reuse_bind_demon_overlay(report, &top))
        {
            *plan = Err(why.to_string());
            continue;
        }
        let mut dropped: Vec<String> = Vec::new();
        for (source, p) in top.bindings() {
            if p.program.is_empty() || effects.contains_key(&p.program) {
                continue;
            }
            // The wall-hit explosion is optional; its failure drops only the explosion.
            // melee (ZIP 47d Throw potion): a direct sub of the packed Throw plan (one potion's flight or hit) is
            // optional the same way: its failure withholds only that missile.
            let potion = top.skill == crate::classfx::throw::ID && top.subs.iter().any(|sp| std::ptr::eq(&sp.plan, source));
            let what = if potion { "potion program" } else { "wall-hit explosion" };
            let wall = potion || top.subs.iter().any(|sp| sp.role == SubRole::WallHit && std::ptr::eq(&sp.plan, source));
            let key = bundle_names::resolve(report, &p.program, || {
                keys.get(&p.program).cloned().unwrap_or_else(|| p.bundle_key())
            });
            let Some(key) = key else {
                let why = report.iter().find(|r| r["source"] == p.program.as_str())
                    .and_then(|r| r["refused"].as_str()).unwrap_or("no matching prepared bundle");
                if wall {
                    println!("906 cast {} {what} WITHHELD ({})", top.skill_name, format!("{}: {why}", p.missile));
                    dropped.push(p.missile.clone());
                    continue;
                }
                *plan = Err(format!("{}: {why}", p.missile));
                break;
            };
            let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
            let (e, bound) = match super::take_ahead(ahead, &p.program, &bundle, &entry.dir) {
                Ok(e) => e,
                Err(e) => {
                    if wall {
                        println!("906 cast {} {what} WITHHELD ({})", top.skill_name, format!("{} bundle load: {e}", p.missile));
                        dropped.push(p.missile.clone());
                        continue;
                    }
                    *plan = Err(format!("{} bundle load: {e}", p.missile));
                    break;
                }
            };
            // sorccold HOOK; start: a bind made ahead holds only while the withhold left the effect as loaded.
            let w = super::castapi::state::withhold_default_mesh(e.clone(), &p.skill_name);
            let bound = if Arc::ptr_eq(&w, &e) { bound } else { None };
            let e = w;
            let (bind, bind_ms) = super::bind(bound, &legacy, &e); // start: bound ahead, else now
            match bind {
                Ok(n) => {
                    println!("906 cast {} program {} loaded ({} records, prepared {ENTRY}; bound at start in {:.1} ms); missile {} speed {} world/s, Range {} frames; Light {:?} not drawn (no moving point light yet)", p.skill_name, p.program, e.records.len(), bind_ms, p.missile, p.speed_world_per_s, p.range_frames, p.light);
                    effects.insert(p.program.clone(), Arc::new(n));
                    cat.effects.entry(p.program.clone()).or_insert(e);
                }
                Err(x) => {
                    if wall {
                        println!("906 cast {} {what} WITHHELD ({})", top.skill_name, format!("{} program bind: {x}", p.missile));
                        dropped.push(p.missile.clone());
                        continue;
                    }
                    *plan = Err(format!("{} program bind: {x}", p.missile));
                    break;
                }
            }
        }
        if let Ok(pl) = plan.as_mut() {
            let throw = pl.skill == crate::classfx::throw::ID;
            pl.subs.retain(|sp| !((throw || sp.role == SubRole::WallHit) && dropped.contains(&sp.plan.missile)));
        }
    }
    // Caster overlays: bound at start like the missiles; a failure withholds only the overlay (one line).
    for (_, plan) in plans.iter_mut().filter(|(k, _)| which(**k)) {
        if d2r_assets::stop::requested() {
            return false; // start
        }
        let Ok(p) = plan.as_mut() else { continue };
        let Some(c) = p.caster.clone() else { continue };
        let why = (|| -> std::result::Result<(), String> {
            if effects.contains_key(&c.program) {
                return Ok(());
            }
            let (entry, report) = match (&entry, &report) {
                (Ok(e), Ok(r)) => (e, r),
                (Err(e), _) | (_, Err(e)) => return Err(format!("prepared entry {ENTRY}: {e}")),
            };
            if let Some(why) = report.iter().find(|r| r["source"] == c.program.as_str()).and_then(|r| r["refused"].as_str()) {
                return Err(why.to_string());
            }
            let key = bundle_names::resolve(report, &c.program, || c.bundle_key())
                .ok_or_else(|| format!("no prepared bundle for {}", c.program))?;
            let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
            let (e, bound) = super::take_ahead(ahead, &c.program, &bundle, &entry.dir).map_err(|e| format!("bundle load: {e}"))?;
            // sorccold HOOK; start: a bind made ahead holds only while the withhold left the effect as loaded.
            let w = super::castapi::state::withhold_default_mesh(e.clone(), &p.skill_name);
            let bound = if Arc::ptr_eq(&w, &e) { bound } else { None };
            let e = w;
            let (bind, bind_ms) = super::bind(bound, &legacy, &e); // start: bound ahead, else now
            let n = bind.map_err(|x| format!("program bind: {x}"))?;
            println!("906 cast {} caster overlay {} program {} loaded ({} records, prepared {ENTRY}; bound at start in {:.1} ms)", p.skill_name, c.overlay, c.program, e.records.len(), bind_ms);
            effects.insert(c.program.clone(), Arc::new(n));
            cat.effects.entry(c.program.clone()).or_insert(e);
            Ok(())
        })();
        if let Err(e) = why {
            p.caster = None;
            p.caster_withheld = Some(format!("{}: {e}", c.overlay));
        }
    }
    for (skill, plan) in plans.iter().filter(|(k, _)| which(**k)) {
        match plan {
            Err(e) => println!("906 cast skill {skill} WITHHELD ({e})"),
            Ok(p) => {
                if let Some(w) = &p.caster_withheld {
                    println!("906 cast {} caster overlay WITHHELD ({w})", p.skill_name);
                }
            }
        }
    }
    true
    };
    lap("bind preparation", &mut build_timings);
    let all = |_: u32| true;
    if let Some((own_set, deliver)) = first.as_mut() {
        // clientsorc first: the own class's plans first, delivered on their own; then the rest.
        let t = std::time::Instant::now();
        let own = |k: u32| own_set.contains(&k);
        let mut ahead = ahead_of(&own, &effects);
        if !pass(&own, &mut ahead, &mut plans, &mut effects, cat) {
            return None;
        }
        let part: BTreeMap<u32, std::result::Result<MissilePlan, String>> = plans.iter().filter(|(k, _)| own(**k)).map(|(k, p)| (*k, p.clone())).collect();
        let ok = part.values().filter(|p| p.is_ok()).count();
        let programs = std::mem::take(&mut cat.effects);
        println!("906 cast first: the own class's {ok} of {} plans ({} programs) loaded and bound first in {:.1} s; the other {} plans follow", part.len(), programs.len(), t.elapsed().as_secs_f64(), plans.len() - part.len());
        (*deliver)(Catalogue { effects: programs }, Pending(State { plans: part, timelines: timelines.clone(), effects: effects.clone(), announced: BTreeSet::new(), missiles: missiles.clone(), lazy: None }));
        let rest = |k: u32| !own(k);
        let mut ahead = ahead_of(&rest, &effects);
        if !pass(&rest, &mut ahead, &mut plans, &mut effects, cat) {
            return None;
        }
    } else {
        let mut ahead = ahead_of(&all, &effects);
        if !pass(&all, &mut ahead, &mut plans, &mut effects, cat) {
            return None;
        }
    }
    lap("bundles and binds", &mut build_timings);
    let mut prev = 0.0;
    let line: Vec<String> = build_timings.iter().map(|(n, ms)| {
        let d = ms - prev;
        prev = *ms;
        format!("{n} {d:.0}")
    }).collect();
    println!("906 cast build phases (ms, each after the one before): {}; total {prev:.0}", line.join(", "));
    Some(State { plans, timelines, effects, announced: BTreeSet::new(), missiles, lazy: None })
}

fn direct_base_options() -> crate::prepared::packaging::PackOptions {
    crate::prepared::packaging::PackOptions {
        soft_all_records: true,
        painted_meshes: true,
        axial_quads: true,
        default_mesh_adapter: true,
        soft_billboards: super::castapi::druid::soft_billboard_on(),
        light_receiver: true,
        ..Default::default()
    }
}

fn direct_options(p: &MissilePlan, spec: &crate::prepared::packaging::EffectSpec, opt: crate::prepared::packaging::PackOptions) -> crate::prepared::packaging::PackOptions {
    let opt = missile_pack_options(spec, p, opt);
    let opt = super::castapi::druid::armageddon_pack_options(p, spec, opt);
    let opt = super::castapi::boss_deaths::catapult_pack_options(p, spec, opt);
    #[cfg(feature = "map-viewer")]
    let opt = super::castapi::revealed_missiles::fire_options(p, opt);
    opt
}

/// The programs of `plan` that do not bind, each with the reason a cast would get.
#[cfg(test)]
pub(crate) fn unbound_programs(repo: &Path, plan: &MissilePlan) -> Vec<(String, String)> {
    use crate::prepared::packaging::direct::{DirectSession, bind_direct_effect};
    let legacy = repo.join(EXTRACTED);
    let session = DirectSession::shared(&legacy).unwrap_or_else(|e| panic!("{}", e.0));
    unique_bindings(std::slice::from_ref(plan)).into_iter().filter_map(|p| {
        let spec = missile_pack_spec(&p);
        let opt = direct_options(&p, &spec, direct_base_options());
        let bound = bind_direct_effect(&session, &spec, &opt).map_err(|e| e.0).and_then(|e| NativeEffect::load(&legacy, e).map_err(|e| e.to_string()));
        Some((p.program, bound.err()?))
    }).collect()
}

/// Build cast plans directly in memory from `.particles`
/// via `DirectSession` + `bind_direct_effect` + `NativeEffect::load` — zero 600-frame `.pack`
/// bake, zero `<prepared>/cast-sorc*` disk writes, zero PNG conversions.
#[allow(clippy::too_many_arguments)]
fn build_phased_direct(
    cat: &mut Catalogue,
    repo: &Path,
    legacy: &Path,
    mut plans: BTreeMap<u32, std::result::Result<MissilePlan, String>>,
    timelines: Option<Value>,
    missiles: Option<Arc<d2r_game::skills::Tsv>>,
    read: &(dyn Fn(&str) -> std::result::Result<Vec<u8>, String> + Sync),
    actors_later: bool,
    mut first: Option<(&BTreeSet<u32>, Deliver<'_>)>,
    lazy_direct: bool,
    t_build: std::time::Instant,
    mut build_timings: Vec<(&'static str, f64)>,
) -> Option<State> {
    use crate::prepared::packaging::direct::{DIRECT_PVM_ENV, DirectSession, bind_direct_effect};

    let lap = |name: &'static str, laps: &mut Vec<(&'static str, f64)>| {
        laps.push((name, t_build.elapsed().as_secs_f64() * 1e3));
    };
    let (session, actors) = std::thread::scope(|sc| {
        let actors = actors_later.then(|| sc.spawn(|| super::castapi::hydra::preload_actors(read)));
        if actors_later {
            sc.spawn(|| {
                super::castapi::diabprison::preload_prisons(read)
                    .unwrap_or_else(|e| println!("906 skill DiabPrison prison units WITHHELD ({e})"))
            });
        }
        let session = DirectSession::shared(legacy).map_err(|e| e.0);
        (
            session,
            actors.map(|h| {
                h.join().unwrap_or_else(|_| {
                    crate::host_jobs::record_panic("hydra actor load");
                    Err("hydra actor load panicked".into())
                })
            }),
        )
    });
    lap("direct session and actors", &mut build_timings);
    if let (Some(Err(e)), Some(p @ Ok(_))) = (actors, plans.get_mut(&super::castapi::hydra::HYDRA_SKILL)) {
        *p = Err(e);
    }
    super::castbg::conversion_step(1, 1);

    let ok_plans: Vec<MissilePlan> = plans.values().filter_map(|p| p.as_ref().ok().cloned()).collect();
    let base_opt = direct_base_options();
    let unique: Vec<MissilePlan> = unique_bindings(&ok_plans);
    let mut job_specs: std::collections::HashMap<String, (crate::prepared::packaging::EffectSpec, crate::prepared::packaging::PackOptions, String)> =
        std::collections::HashMap::new();
    for (spec, p) in pack_specs(&unique).into_iter().zip(&unique) {
        let opt = direct_options(p, &spec, base_opt.clone());
        job_specs.entry(p.program.to_ascii_lowercase()).or_insert((spec, opt, p.skill_name.clone()));
    }
    for p in &ok_plans {
        let Some(c) = p.caster.as_ref() else { continue };
        let key = c.program.to_ascii_lowercase();
        job_specs.entry(key).or_insert_with(|| (caster_spec(c), base_opt.clone(), p.skill_name.clone()));
    }
    lap("direct specs", &mut build_timings);

    let mut effects: BTreeMap<String, Arc<NativeEffect>> = BTreeMap::new();
    let mut total_templates = 0usize;
    let t_direct = std::time::Instant::now();

    let bind_batch = |which: &dyn Fn(u32) -> bool,
                      plans: &BTreeMap<u32, std::result::Result<MissilePlan, String>>,
                      effects: &BTreeMap<String, Arc<NativeEffect>>|
     -> std::collections::HashMap<String, std::result::Result<(Arc<ParticleEffect>, Arc<NativeEffect>), String>> {
        let Ok(session) = &session else {
            return std::collections::HashMap::new();
        };
        let mut seen: BTreeSet<String> = effects.keys().map(|k| k.to_ascii_lowercase()).collect();
        let mut jobs: Vec<(String, crate::prepared::packaging::EffectSpec, crate::prepared::packaging::PackOptions, String)> = Vec::new();
        for (_, plan) in plans.iter().filter(|(k, _)| which(**k)) {
            let Ok(top) = plan else { continue };
            for (_, p) in top.bindings() {
                if !p.program.is_empty() && seen.insert(p.program.to_ascii_lowercase()) {
                    if let Some((spec, opt, skill_name)) = job_specs.get(&p.program.to_ascii_lowercase()) {
                        jobs.push((p.program.clone(), spec.clone(), opt.clone(), skill_name.clone()));
                    }
                }
            }
            if let Some(c) = top.caster.as_ref() {
                if !c.program.is_empty() && seen.insert(c.program.to_ascii_lowercase()) {
                    if let Some((spec, opt, skill_name)) = job_specs.get(&c.program.to_ascii_lowercase()) {
                        jobs.push((c.program.clone(), spec.clone(), opt.clone(), skill_name.clone()));
                    }
                }
            }
        }
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .min(8)
            .min(jobs.len())
            .max(1);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done = std::sync::Mutex::new(std::collections::HashMap::with_capacity(jobs.len()));
        std::thread::scope(|sc| {
            for _ in 0..threads {
                sc.spawn(|| loop {
                    if d2r_assets::stop::requested() {
                        break;
                    }
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((program, spec, opt, skill_name)) = jobs.get(i) else { break };
                    let res = bind_direct_effect(session, spec, opt)
                        .map_err(|e| format!("direct bind: {}", e.0))
                        .and_then(|e| {
                            let e = super::castapi::state::withhold_default_mesh(e, skill_name);
                            NativeEffect::load(legacy, e.clone())
                                .map(|n| (e, Arc::new(n)))
                                .map_err(|x| format!("program bind: {x}"))
                        });
                    done.lock().unwrap_or_else(|p| p.into_inner()).insert(program.clone(), res);
                });
            }
        });
        done.into_inner().unwrap_or_else(|p| p.into_inner())
    };

    let mut pass_direct = |which: &dyn Fn(u32) -> bool,
                           plans: &mut BTreeMap<u32, std::result::Result<MissilePlan, String>>,
                           effects: &mut BTreeMap<String, Arc<NativeEffect>>,
                           cat: &mut Catalogue|
     -> bool {
        let mut bound = bind_batch(which, plans, effects);
        for (_, plan) in plans.iter_mut().filter(|(k, _)| which(**k)) {
            if d2r_assets::stop::requested() {
                return false;
            }
            let Ok(top) = plan.clone() else { continue };
            if top.skill == crate::classfx::holy_shield::ID
                && top.program.is_empty()
                && top.caster.is_none()
                && top.subs.is_empty()
            {
                continue;
            }
            if let Err(e) = &session {
                *plan = Err(format!("direct PVM session: {e}"));
                continue;
            }
            let mut dropped: Vec<String> = Vec::new();
            for (source, p) in top.bindings() {
                if p.program.is_empty() || effects.contains_key(&p.program) {
                    continue;
                }
                let wall = top.subs.iter().any(|sp| sp.role == SubRole::WallHit && std::ptr::eq(&sp.plan, source));
                // melee (ZIP 47d Throw potion): the packed Throw plan holds every potion's flight and hit programs as
                // direct subs; one program the renderer cannot bind withholds only that missile (the other potions draw;
                // its HitSound still sounds, `throw::units`), not the whole plan.
                let potion = top.skill == crate::classfx::throw::ID && top.subs.iter().any(|sp| std::ptr::eq(&sp.plan, source));
                let res = bound.remove(&p.program).unwrap_or_else(|| Err("direct bind skipped".into()));
                match res {
                    Ok((e, n)) => {
                        total_templates += e.records.len();
                        effects.insert(p.program.clone(), n);
                        cat.effects.entry(p.program.clone()).or_insert(e);
                    }
                    Err(x) => {
                        if wall {
                            println!("906 cast {} wall-hit explosion WITHHELD ({}: {x})", top.skill_name, p.missile);
                            dropped.push(p.missile.clone());
                            continue;
                        }
                        if potion {
                            println!("906 throw: {} program {} WITHHELD ({x}); the other potions draw", p.missile, p.program);
                            dropped.push(p.missile.clone());
                            continue;
                        }
                        *plan = Err(format!("{}: {x}", p.missile));
                        break;
                    }
                }
            }
            if let Ok(pl) = plan.as_mut() {
                let throw = pl.skill == crate::classfx::throw::ID;
                pl.subs.retain(|sp| !((throw || sp.role == SubRole::WallHit) && dropped.contains(&sp.plan.missile)));
            }
        }
        for (_, plan) in plans.iter_mut().filter(|(k, _)| which(**k)) {
            if d2r_assets::stop::requested() {
                return false;
            }
            let Ok(p) = plan.as_mut() else { continue };
            let Some(c) = p.caster.clone() else { continue };
            if effects.contains_key(&c.program) {
                continue;
            }
            let why = if let Err(e) = &session {
                Err(format!("direct PVM session: {e}"))
            } else {
                match bound.remove(&c.program).unwrap_or_else(|| Err("direct bind skipped".into())) {
                    Ok((e, n)) => {
                        total_templates += e.records.len();
                        effects.insert(c.program.clone(), n);
                        cat.effects.entry(c.program.clone()).or_insert(e);
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            };
            if let Err(e) = why {
                p.caster = None;
                p.caster_withheld = Some(format!("{}: {e}", c.overlay));
            }
        }
        for (skill, plan) in plans.iter().filter(|(k, _)| which(**k)) {
            match plan {
                Err(e) => println!("906 cast skill {skill} WITHHELD ({e})"),
                Ok(p) => {
                    if let Some(w) = &p.caster_withheld {
                        println!("906 cast {} caster overlay WITHHELD ({w})", p.skill_name);
                    }
                }
            }
        }
        true
    };

    let all = |_: u32| true;
    let mut lazy_out: Option<Arc<LazyDirect>> = None;
    if let Some((own_set, deliver)) = first.as_mut() {
        let t = std::time::Instant::now();
        let own = |k: u32| own_set.contains(&k);
        if !pass_direct(&own, &mut plans, &mut effects, cat) {
            return None;
        }
        let part: BTreeMap<u32, std::result::Result<MissilePlan, String>> =
            plans.iter().filter(|(k, _)| own(**k)).map(|(k, p)| (*k, p.clone())).collect();
        let ok = part.values().filter(|p| p.is_ok()).count();
        let programs = std::mem::take(&mut cat.effects);
        println!(
            "906 cast first (direct_pvm): the own class's {ok} of {} plans ({} programs) bound directly in {:.2} s; the other {} plans follow",
            part.len(),
            programs.len(),
            t.elapsed().as_secs_f64(),
            plans.len() - part.len()
        );
        (*deliver)(
            Catalogue { effects: programs },
            Pending(State {
                plans: part,
                timelines: timelines.clone(),
                effects: effects.clone(),
                announced: BTreeSet::new(),
                missiles: missiles.clone(),
                lazy: None,
            }),
        );
        let rest = |k: u32| !own(k);
        if !pass_direct(&rest, &mut plans, &mut effects, cat) {
            return None;
        }
    } else if lazy_direct {
        let mut eager_skills: BTreeSet<u32> = BTreeSet::new();
        {
            if let Some(id) = super::castspawn::hero_class_raw() {
                if let Ok(code) = super::particle_gpu::classpre::hero_code(repo, id) {
                    eager_skills.extend(own_class(repo, &code));
                }
            }
        }
        // Keep vine-death programs eagerly bound so Druid liquid_ahead preloading stays intact.
        let is_vine_death = |prog: &str| {
            let lower = prog.to_ascii_lowercase();
            lower.ends_with("vfx_vine_beast_death.particles")
                || lower.ends_with("vfx_expansion_vines_death.particles")
        };
        for (&skill, plan) in &plans {
            let Ok(top) = plan else { continue };
            if crate::footprint::is_key(skill)
                || top.bindings().any(|(_, p)| is_vine_death(&p.program))
                || top.caster.as_ref().is_some_and(|c| is_vine_death(&c.program))
            {
                eager_skills.insert(skill);
            }
        }
        let eager = |k: u32| eager_skills.contains(&k);
        if !pass_direct(&eager, &mut plans, &mut effects, cat) {
            return None;
        }
        let total_specs = job_specs.len();
        let deferred = total_specs.saturating_sub(effects.len());
        lazy_out = Some(Arc::new(LazyDirect {
            repo: repo.to_path_buf(),
            legacy: legacy.to_path_buf(),
            specs: job_specs,
            failed: Mutex::new(std::collections::HashMap::new()),
            bound: Mutex::new(std::collections::HashMap::new()),
        }));
        lap("direct binds", &mut build_timings);
        println!(
            "906 cast direct_pvm (lazy): prebound {} of {total_specs} programs ({total_templates} template records) in {:.2} s ({deferred} deferred on-demand; {LAZY_BIND_ENV}=0: eager)",
            effects.len(),
            t_direct.elapsed().as_secs_f64()
        );
        let mut prev = 0.0;
        let line: Vec<String> = build_timings
            .iter()
            .map(|(n, ms)| {
                let d = ms - prev;
                prev = *ms;
                format!("{n} {d:.0}")
            })
            .collect();
        println!("906 cast build phases (ms, each after the one before): {}; total {prev:.0}", line.join(", "));
        return Some(State { plans, timelines, effects, announced: BTreeSet::new(), missiles, lazy: lazy_out });
    } else if !pass_direct(&all, &mut plans, &mut effects, cat) {
        return None;
    }

    lap("direct binds", &mut build_timings);
    println!(
        "906 cast direct_pvm: bound {} programs ({total_templates} template records) directly in memory in {:.2} s (zero .pack cache; {DIRECT_PVM_ENV}=0: legacy .pack)",
        effects.len(),
        t_direct.elapsed().as_secs_f64()
    );
    let mut prev = 0.0;
    let line: Vec<String> = build_timings
        .iter()
        .map(|(n, ms)| {
            let d = ms - prev;
            prev = *ms;
            format!("{n} {d:.0}")
        })
        .collect();
    println!("906 cast build phases (ms, each after the one before): {}; total {prev:.0}", line.join(", "));
    Some(State { plans, timelines, effects, announced: BTreeSet::new(), missiles, lazy: lazy_out })
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct CastReport {
    /// Repeated ambient missiles share the first bolt's finish diagnostic.
    #[serde(skip)]
    pub(crate) suppress_finish_log: bool,
    /// Skill-test ownership and first visible draw receipt. World/monster effects leave the owner empty.
    #[serde(skip)]
    pub class_skill: Option<u32>,
    #[serde(skip)]
    pub war_cry_trace_cast: u64,
    #[serde(skip)]
    pub visible: bool,
    /// Simulated but not drawn (the classic aura turn, `world_host::client::confirmed_auras`).
    #[serde(skip)]
    pub hidden: bool,
    #[serde(skip)]
    pub culled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "aura")]
    pub aura: Option<u32>,
    /// missiles.txt row of this instance (empty for caster overlays): sound lifecycle events. Same field
    /// and meaning as sound's `missile_row` (branch sound_orb): keep ONE definition when merging.
    pub missile_row: String,
    /// sound lifecycle: Spawn sent (first tick ran) / End sent (moving life over or finished).
    pub spawned: bool,
    pub life_ended: bool,
    /// Frames in which the catch-up cap ([`MAX_TICKS_PER_FRAME`]) clipped the due ticks.
    pub clipped_frames: usize,
    pub skill: String,
    pub program: String,
    pub origin: [f32; 3],
    pub dir: [f32; 3],
    pub release: Option<Release>,
    /// Release bone world position at the release time, relative to the unit start.
    pub release_rel: Option<[f32; 3]>,
    pub live_ticks: usize,
    pub drawn_max: usize,
    pub degenerate_plane5_withheld: usize,
    pub simulate_ms: f64,
    /// Cost breakdown of `simulate_ms` (root 02:11): PVM program ticks, frame packaging (`frames`: captureFrame
    /// rows -> 862 samples, ribbons), and the per-frame draw build in `select` (instance + record list).
    pub tick_ms: f64,
    pub frames_ms: f64,
    pub draw_ms: f64,
    pub finished: bool,
    pub errors: Vec<String>,
    pub policies: Vec<String>,
    /// First cast of its program this run (the console line carries every policy).
    pub first: bool,
    /// Missile index and count of the cast (ring: 64).
    pub missile: (usize, usize),
    /// A later cast (recast / states.txt group) ended this instance with the soft stop
    /// (`state::end_mode`): effect.isRunning false from its next tick, born particles run out.
    #[serde(rename = "ended_by_cast")]
    pub ended_by_cast: bool,
    /// Wall time of this instance's last step that ran ticks (ns; 0 = none yet): the claim order of [`sched`].
    #[serde(skip)]
    pub(crate) step_ns: u64,
}

/// One played cast: the missile unit's original program, live from the release.
pub struct CastFx {
    effect: Arc<NativeEffect>,
    key: String,
    inst: EffectInstance,
    curse_area: Option<CurseAreaFx>,
    /// The other places this simulation is drawn at: instance serial, offset from the anchor.
    copies: Vec<(u64, [f32; 3])>,
    bone_spear: Option<Box<crate::classfx::bone_spear::FlightSource>>,
    /// Unit start (cast origin floor); simulation space origin.
    anchor: [f32; 3],
    dir: [f32; 3],
    table_motion: Option<Arc<dyn EffectMotion>>,
    secondary_of: Option<u64>,
    range_s: f32,
    offset: [f32; 3],
    track: Option<(f32, [f32; 3])>,
    release_delay_s: f32,
    start: Option<f64>,
    position: [f32; 3],
    frames: Vec<(usize, ParticleFrame)>,
    serial: u64,
    /// Caster overlay (no motion; effect.isRunning false after the cast clip, `range_s` = clip duration).
    overlay: bool,
    /// An equipment effect of a monster unit ([`Self::equipment_fx`]): the overlay
    /// lifecycle, but its place is the item entity's world through its own motion, never the caster root
    /// (runcast follow); previously the Fallen torch flame was drawn at the Sorceress's feet.
    equipment: bool,
    #[cfg(feature = "map-viewer")]
    revealed_missile: Option<super::castapi::revealed_missiles::Reveal>,
    standard_stage_at: Option<f64>,
    /// castapi unit motion (`CastSkill::spawn`); None = the table chain fields above.
    motion: Option<Arc<dyn super::castapi::EffectMotion>>,
    /// castapi: effect.isRunning false after `range_s` (as `overlay`, for skill units).
    running_for_life: bool,
    /// castapi: hidden at the end of its life (as the Frozen Orb records).
    hide_at_end: bool,
    /// castapi: offered to light1124 while shown.
    light: bool,
    /// castapi: int host attributes over the unit age (`EffectUnit::host_ints`).
    host_ints: Vec<(String, f32, i32)>,
    /// Missile vs unit (monster registry); None = no unit test (overlays, wall-hit effects).
    unit_flight: Option<Box<super::hitend::UnitFlight>>,
    /// Age (s) at which a unit hit removed the missile: it rests there, whatever its motion says.
    hit_end_s: Option<f32>,
    /// A monster's missile vs the players and their minions.
    hostile: Option<Box<super::defenders::HostileFlight>>,
    /// Frost Nova / Nova ring missile that follows the moving caster (None = SOURCE placement).
    nova_follow: Option<(crate::runcast::NovaFollow, f32, crate::map_avatar::AvatarId)>,
    /// The fire cast overlay split (spiral follows, glowing ground stays).
    fire_cast: Option<crate::runcast::FireCast>,
    /// Some(unit id) for an effect of another player's cast: placed at
    /// that unit's cast start, never on the local caster root (follow, warp), ended only by that unit's own recasts.
    pub(crate) other: Option<u32>,
    local_trail: LocalTrail,
    culled: bool,
    needs_repack: bool,
    active_light_range: f32,
    /// The program is still on its way: `effect` and `inst` are placeholders.
    late: Option<Box<late_bind::Late>>,
    /// Since when the first tick waits for the program or its GPU records.
    held_since: Option<f64>,
    /// Its program arrived late: it runs ahead to its place on its path, unseen.
    catch_up: bool,
    pub report: CastReport,
}

enum CurseAreaFx {
    Pending(Arc<super::castapi::curse_area::AreaProfile>),
    Live(Box<super::castapi::curse_area::AreaOwner>),
}

static CAST_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn track_class_fx(effects: &mut [CastFx], skill: u32) {
    if crate::classfx::on() {
        for effect in effects {
            effect.report.class_skill = Some(skill);
        }
    }
}

pub fn class_casts_live(streamer: &ParticleStreamer) -> usize {
    streamer.casts.iter().filter(|fx| fx.report.class_skill.is_some() && !fx.report.finished).count()
}

/// Returns `(serial, skill_id, live_world_pos)` for every currently active travelling vortex
/// missile (`245` Tornado, `240` Twister) so client presentation ragdoll physics tracks each
/// funnel's exact curving world trajectory frame-for-frame.
pub fn active_vortex_missiles(streamer: &ParticleStreamer) -> Vec<(u64, u32, [f32; 3])> {
    active_vortex_missiles_with_caster(streamer, 0)
        .into_iter()
        .map(|(serial, _caster, skill, pos)| (serial, skill, pos))
        .collect()
}

/// Returns `(serial, caster_id, skill_id, live_world_pos)` for every currently active travelling
/// vortex missile (`245` Tornado, `240` Twister), attributing local missiles to `local_caster_id`
/// and peer missiles to their owning unit ID so each missile carries an exclusive `GrabOwner`.
pub fn active_vortex_missiles_with_caster(
    streamer: &ParticleStreamer,
    local_caster_id: u32,
) -> Vec<(u64, u32, u32, [f32; 3])> {
    let mut out = Vec::new();
    for fx in &streamer.casts {
        if fx.overlay || fx.report.finished || fx.report.life_ended || fx.report.live_ticks == 0 {
            continue;
        }
        let skill = match fx.report.class_skill {
            Some(245) => Some(245),
            Some(240) => Some(240),
            _ => {
                if fx.report.missile_row.eq_ignore_ascii_case("tornado")
                    || fx.report.program.to_ascii_lowercase().contains("tornado")
                {
                    Some(245)
                } else if fx.report.missile_row.eq_ignore_ascii_case("twister")
                    || fx.report.program.to_ascii_lowercase().contains("twister")
                {
                    Some(240)
                } else {
                    None
                }
            }
        };
        if let Some(skill_id) = skill
            && fx.position.iter().all(|v| v.is_finite())
        {
            let caster_id = fx.other.unwrap_or(local_caster_id);
            out.push((fx.serial, caster_id, skill_id, fx.position));
        }
    }
    out
}

/// End the previous player's casts when the test changes hero. Map and monster effects have no player owner.
pub fn clear_class_casts(streamer: &mut ParticleStreamer) {
    holy_bolt_overlay::clear();
    crate::classfx::take_bind_demon_opening();
    for fx in streamer.casts.iter_mut().filter(|fx| fx.report.class_skill.is_some() && !fx.report.finished) {
        fx.hard_kill();
    }
    clear_tickers();
    super::castapi::casteronly::reset_run();
    super::castapi::state::reset_groups();
    super::castapi::reset::drain_queues();
    crate::runcast::clear_waits();
}

/// ord26 addendum: clear active per-actor cast-overlay unlink tracking on harness/world reset.
pub(crate) fn clear_cast_overlays() {
    holy_bolt_overlay::clear();
}

/// ord26 addendum: expose authored HD release marker time (s) for non-Sorceress `ClassicSpellPose`.
pub(crate) fn release_time_of(timelines: &Value, clip: &str) -> Option<f32> {
    clip_release(timelines, clip).ok().map(|r| r.time)
}

/// Schedule connected SC actions across ALL caster skills. The authored HD marker still samples the release bone.
fn release_schedule(c: &PendingCast, hd_marker_s: f32) -> f32 {
    if c.release_delay_s > 0.0 {
        c.release_delay_s
    } else {
        hd_marker_s.max(0.0)
    }
}

fn unit_schedule(
    c: &PendingCast, part: &crate::runcast::Part, owner: super::castapi::CastOwner,
    aim_join: Option<f32>, marker_s: f32, clip_s: f32,
) -> Option<(f32, f32)> {
    let delay = crate::runcast::delay(release_schedule(c, marker_s), part);
    // The bone has already been sampled at the authored marker. Only the
    // remaining wait and overlay lifetime depend on when the aim arrived.
    if let Some(t) = aim_join
        && matches!(owner, super::castapi::CastOwner::Peer(..))
        && crate::classfx::warlock_peer_needs_aim(c.skill)
        && matches!(part, crate::runcast::Part::All)
    {
        if !clip_s.is_finite() || !(0.0..clip_s).contains(&t) {
            return None;
        }
        return Some(((delay - t).max(0.), clip_s - t));
    }
    Some((delay, clip_s))
}

/// A deferred ticker starts at the same release as its units. Subtracting elapsed
/// time from the HD marker instead can make Chain Lightning wait a second time.
/// Press-time tickers retain their own timeline, and the bone still uses the HD marker.
fn ticker_release(c: &PendingCast, hd_marker_s: f32, part: &crate::runcast::Part) -> f32 {
    if part.release() {
        crate::runcast::delay(release_schedule(c, hd_marker_s), part)
    } else {
        hd_marker_s
    }
}

/// A redraw may have no simulation tick, or several ticks for the same pose.
/// Keep a jump on each affected instance until its first destination tick.
#[derive(Default)]
struct LocalTrail {
    pending: bool,
}

impl LocalTrail {
    fn mark(&mut self, started: bool, remote: bool, follows: bool) {
        self.pending |= started && !remote && follows;
    }

    fn take_jump(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }
}

#[test]
fn local_trail_break_is_per_effect_and_consumed_by_one_tick() {
    let mut armor = LocalTrail::default();
    let mut shield = LocalTrail::default();
    for trail in [&mut armor, &mut shield] {
        trail.mark(true, false, true);
        trail.mark(true, false, true);
    }
    assert!(armor.take_jump());
    assert!(!armor.take_jump());
    assert!(shield.take_jump());
    for (started, remote, follows) in [(false, false, true), (true, true, true), (true, false, false)] {
        armor.mark(started, remote, follows);
        assert!(!armor.take_jump());
    }
}

impl CastFx {
    /// A connected reassign affects only existing attachments of the local hero.
    pub fn break_local_trail(&mut self) {
        self.local_trail.mark(
            self.report.live_ticks != 0,
            self.other.is_some(),
            self.motion.as_ref().is_some_and(|m| m.warps_with_player()),
        );
    }

    /// A cast taken from the actor side this frame (`avatars` = the caster's set, clip already started):
    /// one missile per created unit (single: 1, ring: 64), sharing the bound program.
    pub fn start(repo: &Path, catalogue: &Catalogue, avatars: &Avatars, c: &PendingCast) -> Result<Vec<Self>> {
        Self::start_part(repo, catalogue, &Caster::avatar(avatars, c), c, &mut crate::runcast::Part::All) // runcast HOOK; clientsorc HOOK (player_caster)
    }

    // `part` picks the whole cast (`All`, today's path), a run + cast press (`Press`: the caster overlay
    /// only, `part` becomes `Deferred` when the table chain applies) or its release-tick build (`Release`: the main
    /// missile plan only, from the caster root of that tick; the ticker started at the press).
    // `caster` = the local avatar (`Caster::avatar`) or another player's unit.
    pub fn start_part(repo: &Path, catalogue: &Catalogue, caster: &Caster, c: &PendingCast, part: &mut crate::runcast::Part) -> Result<Vec<Self>> {
        Self::start_part_inner(repo, catalogue, caster, c, part, &mut false)
    }

    fn start_part_inner(
        repo: &Path, catalogue: &Catalogue, caster: &Caster, c: &PendingCast,
        part: &mut crate::runcast::Part, armageddon_pending: &mut bool,
    ) -> Result<Vec<Self>> {
        // The press of a Chain Lightning cast remembers the connected targets
        // published now; the cast's ticker keeps those the server kills during the cast as drawn candidates.
        if retail(c.skill) && c.skill == super::castapi::chainlightning::SKILL_CHAIN && !part.release() {
            super::castapi::units::note_press();
        }
        if retail(c.skill) && c.skill == crate::classfx::amazon::ATTACK && caster.clip()?.is_some_and(|clip| !crate::classfx::amazon::shooting_clip(&clip)) {
            *part = crate::runcast::Part::All;
            return Ok(Vec::new());
        }
        let mut out = Self::start_fx(repo, catalogue, caster, c, part)?;
        track_class_fx(&mut out, c.skill);
        // The ticker at the press, or at the release tick for a deferred own-unit skill.
        let start = crate::runcast::ticker_now(part, crate::runcast::units_at_release(c.skill)
            || crate::classfx::action_projectile_ticker(c.skill));
        if start || !part.release() {
            start_ticker(caster, c, part, start, armageddon_pending);
        }
        Ok(out)
    }

    fn start_fx(repo: &Path, catalogue: &Catalogue, caster: &Caster, c: &PendingCast, part: &mut crate::runcast::Part) -> Result<Vec<Self>> {
        let mut guard = STATE.lock().map_err(|_| bad("cast state poisoned"))?;
        let state = Option::as_mut(&mut *guard).ok_or_else(|| bad("cast effects not loaded"))?;
        Self::start_fx_with_state(state, repo, catalogue, caster, c, part)
    }

    fn start_fx_with_state(state: &mut State, repo: &Path, catalogue: &Catalogue, caster: &Caster, c: &PendingCast, part: &mut crate::runcast::Part) -> Result<Vec<Self>> {
        let plan = match state.plans.get(&c.skill) {
            Some(Ok(p)) => p.clone(),
            Some(Err(e)) => return Err(bad(e)),
            None if !retail(c.skill) => return Ok(Vec::new()), // other_casts::dispatch already started the generic FX or said WITHHELD
            None => return Err(bad(pending_reason(c.skill).unwrap_or("cast not implemented"))),
        };
        late_bind::prefetch(state, c.skill, &plan);
        if retail(c.skill) && crate::classfx::uses_delayed_release(c.skill)
            && (caster.other.is_none() || crate::classfx::connected_server_only(c.skill))
        {
            // Its admitted game release adds the moving and attached units (standalone viewer),
            // or the connected server state / summon owns its visual directly.
            *part = crate::runcast::Part::All;
            return Ok(Vec::new());
        }
        // castapi: a skill with its own units (CastSkill::spawn); the table chain below otherwise.
        let miasma = super::castapi::miasma::policy(c.skill);
        let caster_only = retail(c.skill) && (miasma.caster_only(&plan)
            || super::castapi::warlock_opening_only(c.skill, super::castapi::warlock_flights_enabled));
        if !caster_only && let Some(k) = super::castapi::lookup_skill(c.skill) {
            let mut cast = cast_context(state, caster, c, &plan)?;
            let action_projectile = crate::classfx::action_projectile_class(c.skill).is_some();
            // A run + cast press of an own-unit skill starts only its caster overlay; the units and the
            // ticker are built at the release tick from the CastInput of that tick (origin = the caster root then).
            if *part == crate::runcast::Part::Press && (action_projectile || crate::runcast::units_at_release(c.skill)) {
                *part = crate::runcast::Part::Deferred {
                    release_s: release_schedule(c, cast.release.time),
                };
                // The unit count is known at the release only; 1 keeps the overlay out of the missile-0 finish line.
                return caster_fx(state, &plan, c, caster.other, cast.clip_s, &cast.clip, 1);
            }
            (cast.release.time, cast.clip_s) = unit_schedule(
                c, part, caster.owner(), caster.aim_join, cast.release.time, cast.clip_s,
            ).ok_or_else(|| bad("peer cast clip expired before aim"))?;
            // Another player's cast charges nothing locally.
            let cost = if caster.other.is_none() && action_projectile && (part.release() || crate::classfx::action_projectile_ticker(c.skill)) {
                // With server-owned resources the local charge changes nothing, so
                // a cost the local tables cannot give (no viewer skill rank in the connected client: live run 18 withheld
                // Fire Bolt, Charged Bolt, Ice Bolt and Fire Ball) is 0 instead of withholding the effect.
                let cost = crate::classfx::action_projectile_cost(c.skill).or_else(server_cost).map_err(bad)?;
                if !crate::classfx::table_release_affordable(c.skill, cost) { // Sweep receipt
                    return Err(bad(format!("{} release requires mana", plan.skill_name)));
                }
                Some(cost)
            } else {
                None
            };
            if let Some(units) = k.spawn_for(&plan, &cast, caster.owner()) {
                if !part.release() {
                    *part = crate::runcast::Part::All; // Other castapi units are built at the press
                }
                let effects = Self::start_units(state, caster, c, &plan, &cast, units.map_err(bad)?, part.overlay())?;
                if let Some(cost) = cost {
                    if !crate::classfx::table_release_pay(c.skill, cost) { // Sweep receipt
                        return Err(bad(format!("{} release requires mana", plan.skill_name)));
                    }
                }
                return Ok(effects);
            }
        }
        // A class skill whose only effect is its caster overlay (program-less plan).
        if caster_only || (plan.program.is_empty() && plan.caster.is_some()) {
            let clip = caster.clip()?.ok_or_else(|| bad("cast clip UNRESOLVED (caster overlay length)"))?;
            *part = crate::runcast::Part::All;
            return caster_fx(state, &plan, c, caster.other, caster.clip_duration(&clip)?, &clip, 1);
        }
        if plan.program.is_empty() {
            *part = crate::runcast::Part::All;
            return Ok(Vec::new());
        }
        for program in std::iter::once(&plan.program).chain(plan.entries().iter().skip(1).map(|v| &v.program)) {
            if !state.has_effect_or_lazy(program) {
                let e = catalogue.effects.get(program).ok_or_else(|| bad(format!("{program} not in the catalogue")))?;
                state.effects.insert(program.clone(), Arc::new(NativeEffect::load(&repo.join(EXTRACTED), e.clone())?));
            }
        }
        let dirs: Vec<[f32; 3]> = match plan.creation {
            Creation::Single => {
                let (dx, dz) = (c.target[0] - c.origin[0], c.target[2] - c.origin[2]);
                let l = (dx * dx + dz * dz).sqrt();
                if !(l > 1e-6) {
                    return Err(bad("target at the caster (no direction)"));
                }
                vec![[dx / l, 0.0, dz / l]]
            }
            Creation::Ring => (0..super::diablo::RING_X.len()).map(super::diablo::ring_dir).collect(),
        };
        // Release: the cast clip's AnimationReleasePoint (time; bone position at that time).
        let clip = caster.clip()?.ok_or_else(|| bad("cast clip UNRESOLVED (release point)"))?;
        let clip_s = caster.clip_duration(&clip)?;
        let (release, release_source) = if let Some(release) = caster.item_release() {
            (release, Some("confirmed item effect".to_owned()))
        } else {
            let class = crate::classfx::timelines(c.skill);
            let timelines = class.as_deref().or(state.timelines.as_ref()).ok_or_else(|| bad("release points WITHHELD"))?;
            match clip_release(timelines, &clip) {
                Ok(release) => (release, None),
                Err(error) if retail(c.skill) && c.skill == crate::classfx::holy_bolt::ID && error.ends_with(": no AnimationReleasePoint") => {
                    let (release, source) = crate::classfx::holy_bolt::release(&clip, clip_s).ok_or_else(|| bad(error))?;
                    (release, Some(source))
                }
                Err(error) if plan.creation == Creation::Ring && plan.track_transition.is_none() && plan.entries().iter().all(|p| p.track.is_none()) && error.ends_with(": no AnimationReleasePoint") => {
                    let (release, source) = crate::classfx::ring_action(c.skill, &clip, clip_s).ok_or_else(|| bad(error))?;
                    (release, Some(source))
                }
                Err(error) if super::castapi::druid::registry_skill(c.skill).is_some() && error.ends_with(": no AnimationReleasePoint") => {
                    let (release, source) = crate::classfx::state_action(c.skill, &clip, clip_s).ok_or_else(|| bad(error))?;
                    (release, Some(source))
                }
                Err(error) => return Err(bad(error)),
            }
        };
        // The connected Fire Bolt carries its classic SC action time. Keep the HD
        // AnimationReleasePoint for the authored bone sample below.
        let release_s = release_schedule(c, release.time);
        // A run + cast press of the table chain starts only its caster overlay; the plan waits for the release.
        if *part == crate::runcast::Part::Press {
            *part = crate::runcast::Part::Deferred { release_s };
            let mut press_fx = caster_fx(state, &plan, c, caster.other, clip_s, &clip, dirs.len())?;
            if retail(c.skill) && c.skill == crate::classfx::bone_spear::ID
                && let Some(u) = crate::classfx::bone_spear::cast_unit(&plan, c.origin, dirs.first().copied().unwrap_or([0.0, 0.0, 1.0]))
            {
                let mut fx = Self::fx_of_unit(state, u, &release, None, press_fx.len(), press_fx.len() + 1)?;
                fx.report.missile_row = crate::classfx::bone_spear::CAST_MISSILE.into();
                press_fx.push(fx);
            }
            return Ok(press_fx);
        }
        // A table-chain action projectile pays its installed charge once at its release build.
        let action_cost = if part.release() && caster.other.is_none() { crate::classfx::table_release_cost(c.skill).or_else(|e| server_cost(e).map(Some)).map_err(bad)? } else { None };
        if action_cost.is_some_and(|cost| !crate::classfx::table_release_affordable(c.skill, cost)) {
            return Err(bad(format!("{} release requires mana", plan.skill_name)));
        }
        let mut policies = vec![
            match plan.creation {
                Creation::Single => format!("creation: classic default missile (Skills.cpp:2557 SKILLS_CreateMissileAtOffset), one {} from the caster toward the target; D2R equivalence UNVERIFIED", plan.missile),
                Creation::Ring => format!("creation: srvdofunc 22 SKILLS_SrvDo022_NovaAttack -> SKILLS_CreateMissileRing (D2MOO SkillSor.cpp:595, Skills.cpp:3267), {} {} missiles from the caster along the offset tables (velocity calc1 + Vel); D2R equivalence UNVERIFIED", dirs.len(), plan.missile),
            },
            format!("motion: Vel {} -> {} subtiles per 25 Hz frame, x 2 world units -> {} world/s; Range {} frames = {} s (skill level {SKILL_LEVEL} AUTHORED){}", plan.vel, plan.subtiles_per_frame, plan.speed_world_per_s, plan.range_frames, plan.range_s(), if plan.accel != 0 { format!("; Accel {}: stored velocity + Accel on every 5th update (PathMisc.cpp:1164), end distance {} world (reference Frost Nova trace rule)", plan.accel, tick_distances(&plan).last().copied().unwrap_or(0.0)) } else { String::new() }),
            release_source.map_or_else(|| format!("release: {clip} AnimationReleasePoint {} s, bone {:?} (combined.timelines SOURCE)", release.time, release.bone), |source| format!("release: {source}")),
            "orientation: unit heading about +Y (diablo heading_quat, UnitRoot doNotInheritRotation false)".into(),
            "axes: native selector 0 (effect.axisUp = owner +Y, effect.axisForward = owner -Z; probe D2R_ICE_NATIVE_AXIS_SELECTOR=0 rule, SOURCE on identity owners, applied to the rotated missile owner HYPOTHESIS); scene.orientation_fu_norm = basis Z forward, Y up (fits the three selector-0 captures)".into(),
            "height: cast origin floor + entity offset (HD missile height rule UNRESOLVED)".into(),
            if miasma.server_contacts(&plan.missile) {
                "end: Range stops travel without a predicted impact".to_string()
            } else if plan.always_explode {
                match &plan.explosion {
                    Some(x) => format!("end: monster hits by the missiles.txt rules (hitend HOOK: missile vs unit on the monster registry, 1 damage AUTHORED, D2R_CAST_UNITS=0 off); walls: see collision; AlwaysExplode: ExplosionMissile {x} not created at the Range (not ported)"),
                    None => "end: monster hits by the missiles.txt rules (hitend HOOK: missile vs unit on the monster registry, 1 damage AUTHORED, D2R_CAST_UNITS=0 off); walls: see collision; AlwaysExplode with no ExplosionMissile in the row (the hit function runs at the Range)".to_string(),
                }
            } else {
                format!("end: monster hits by the missiles.txt rules (hitend HOOK: missile vs unit on the monster registry, 1 damage AUTHORED, D2R_CAST_UNITS=0 off); walls: see collision; basic missile ends at Range without {:?} (AlwaysExplode {})", plan.explosion, plan.always_explode)
            },
            if missile_hard_kill_end(&plan.program) { "after Range: hidden with the unit (HD entity hardKillOnDestroy true, SOURCE; ancients-fx 1211)".to_string() } else { format!("after Range: program ticks at the end point until it draws nothing, at most {AFTER_RANGE_CAP_S} s (AUTHORED)") },
            format!("Light {:?}: missiles.txt legacy light, not an HD unit light for missiles; the moving light is the program's GeometryLight layers (light1124 cast lights); sound: sound", plan.light), // classes (CL1.skill-36): print-only correction
            "seed: native rule, root word FNV-1a32(program#cast) HOST POLICY (as diablo)".into(),
        ];
        let mut release_rel = None;
        if release.offset != [0.; 3] {
            policies.push(format!("release offset {:?} not applied (bone space UNRESOLVED)", release.offset));
        }
        let transition = plan.track_transition.filter(|&t| t > 0.0)
            .or_else(|| plan.entries().iter().find_map(|v| v.track.filter(|&t| t > 0.0)));
        let track = match (transition, std::env::var("D2R_CAST_TRACK").map_or(true, |v| v != "0")) {
            (Some(t), true) if t > 0.0 => {
                if let Some(set) = caster.actor.map(|a| a.set()) {
                    let bone = set.bone_index(&release.bone).ok_or_else(|| bad(format!("release bone {} not in the skeleton", release.bone)))?;
                    let time = release.time.min(clip_s);
                    let p = caster.release_point(&clip, time, bone)?; // The caster transform
                    let rel = [p[0] - c.origin[0], p[1] - c.origin[1], p[2] - c.origin[2]];
                    release_rel = Some(rel);
                    policies.push(format!("TrackReleasePoint transition {t}: HYPOTHESIS emitter offset = w * entity offset + (1 - w) * release bone offset, w = min(t / {t}, 1) (native blend arithmetic; spaces UNRESOLVED)"));
                    Some((t, rel))
                } else {
                    None
                }
            }
            (Some(t), false) => {
                policies.push(format!("TrackReleasePoint transition {t}: off (D2R_CAST_TRACK=0)"));
                None
            }
            _ => None,
        };
        // Sub-missiles (Frozen Orb), created now with their spawn time as extra delay (deterministic schedule).
        let orb = plan.subs.iter().any(|sp| matches!(sp.role, SubRole::Spiral { .. } | SubRole::EndRing { .. }));
        let tracks = if !orb { Vec::new() } else { orb_tracks(&plan, dirs.first().copied().unwrap_or([0.0, 0.0, 1.0])) };
        let track = if tracks.is_empty() { track } else { None };
        if orb {
            policies.push(sub_policy(&plan, &tracks));
        }
        // Each straight missile traced on the plan collision grid (the Frozen Orb keeps its reference path).
        // Look up `MissileRow` even when there is no offline plan
        // collision grid (`collision() == None` in connected client), so straight player missiles can still
        // run visual-only `UnitFlight::path` against live hostile `ExternalUnits`.
        let grid = if orb { None } else { super::castapi::collision() };
        let row = miasma.contact_row(state.missiles.as_deref(), &plan.missile);
        // `unsupported_hit` guards offline generic test damage;
        // in connected mode (`server_owned_resources()`), `ExternalVisualUnits::damage()` always returns false
        // so server-owned damage is never simulated locally while client hit explosions (Immolation Arrow 27,
        // Freezing Arrow 31, Exploding Arrow 16, Lightning Fury 35) still trigger on enemy contact.
        let hit_withheld = !((crate::map_player_hit::server_owned_resources()
            && std::env::var("D2R_CLIENT_MISSILE_HIT_FX").map_or(true, |v| v.trim() != "0"))
            || super::castapi::amazon::allows_visual_hit_fx(c.skill))
            && row.as_ref().is_some_and(|row| crate::classfx::unsupported_hit(c.skill, row.srv_hit_func));
        if let Some(row) = row.as_ref().filter(|_| hit_withheld) {
            println!("906 classes unit hit skill {} WITHHELD (missiles.txt pSrvHitFunc {} has no runtime handler)", c.skill, row.srv_hit_func);
        }
        let contacts: Vec<Option<Contact>> = match (&grid, &row) {
            (Some(g), Some(r)) => trace_dirs(g, r, c.origin, &dirs).into_iter().map(Some).collect(),
            _ => vec![None; dirs.len()],
        };
        if miasma.server_contacts(&plan.missile) {
            policies.push("collision: native Warlock contacts belong to the server".into());
        } else if let (Some(_), Some(r)) = (&grid, &row) {
            let walls = contacts.iter().flatten().filter(|k| k.end.kind() == EndKind::Barrier).count();
            policies.push(format!("collision: collide trace on the plan grid (CollideType {} move-test mask 0x{:x}, unknown cells block AUTHORED; classic step SOURCE, D2R HYPOTHESIS); {walls} of {} missile(s) stop at a wall, the missile entity stops there (isRunning false, end events; reference owner stop rule); wall hit dispatch ClientCol {} (HYPOTHESIS, no wall capture): ExplosionMissile {:?} and HitSound {:?} at the contact, unverified HYPOTHESIS; client hit {:?} sub-missiles {:?} (Fire Ball disc of cHitPar1 radius and Glacial Spike centre piece placed; Glacial Spike ejecta not); Town flag {} ignored in camp (host deviation); D2R_CAST_COLLIDE=0 turns it off", r.collide_type, r.move_test_mask(), contacts.len(), r.client_col, r.explosion_missile, r.hit_sound, r.clt_hit_func, r.clt_hit_sub_missiles, r.town));
        } else if !orb {
            policies.push(format!("collision: off ({})", if super::castapi::collision_on() { "no plan grid or no missiles.txt row" } else { "D2R_CAST_COLLIDE=0" }));
        }
        let subs: Vec<OrbTrack> = tracks.iter().skip(1).cloned().collect();
        let primary_dir = dirs.first().copied().unwrap_or([0.0, 0.0, 1.0]);
        let count = dirs.len() + subs.len();
        let mut out: Vec<Self> = Vec::with_capacity(count);
        for (i, dir) in dirs.into_iter().enumerate() {
            let units = plan.table_units(c.origin, dir, tracks.first().map(|t| t.ticks.clone()).unwrap_or_default(),
                crate::runcast::delay(release_s, part), wall_range_s(contacts[i].as_ref(), plan.range_s()), track);
            let start = out.len();
            for (layer, unit) in units.into_iter().enumerate() {
                let mut fx = Self::table_fx(state, &plan, unit, dir, &release, release_rel, i, count)?;
                if layer != 0 { fx.secondary_of = Some(out[start].serial); }
                if layer == 0 && i == 0 { fx.report.policies.clone_from(&policies); }
                fx.running_for_life = contacts[i].as_ref().is_some_and(|k| k.end.kind() == EndKind::Barrier);
                fx.unit_flight = match (&grid, &row) {
                    _ if layer != 0 => None,
                    (Some(g), Some(r)) if !hit_withheld && super::hitend::units_on(c.skill) => Some(Box::new(super::hitend::UnitFlight::straight(Arc::new(r.clone()), g.clone(), c.origin, dir, &plan.skill_name, c.skill))),
                    (None, Some(r))
                        if !hit_withheld
                            && r.collide_type != 0
                            && crate::map_player_hit::server_owned_resources()
                            && std::env::var("D2R_CLIENT_MISSILE_HIT_FX").map_or(true, |v| v.trim() != "0")
                            && super::hitend::units_on(c.skill) =>
                    {
                        Some(Box::new(super::hitend::UnitFlight::path(
                            Arc::new(r.clone()),
                            plan.range_frames.round().max(1.0) as i32,
                            &plan.skill_name,
                            c.skill,
                        )))
                    }
                    _ => None,
                };
                if let Some(flight) = &mut fx.unit_flight {
                    flight.set_caster_pierce(caster.other);
                }
                fx.bind_flight_outcome(player_owner(caster.other), None);
                fx.nova_follow = crate::runcast::nova_follow(c.skill, c.origin, c.avatar)
                    .filter(|_| caster.other.is_none()).map(|n| (n, plan.range_s(), c.avatar));
                out.push(fx);
            }
        }
        if retail(c.skill) && c.skill == crate::classfx::bone_spear::ID && part.overlay()
            && let Some(u) = crate::classfx::bone_spear::cast_unit(&plan, c.origin, primary_dir)
        {
            let mut fx = Self::fx_of_unit(state, u, &release, release_rel, out.len(), count + 1)?;
            fx.report.missile_row = crate::classfx::bone_spear::CAST_MISSILE.into();
            out.push(fx);
        }
        let base = out.len();
        for (j, sub) in subs.into_iter().enumerate() {
            let sp = &plan.subs[sub.sub.unwrap_or(0)];
            let anchor: [f32; 3] = {
                let w = q16_world(sub.ticks[0].before, [ORB_ROOT_Q16; 2]);
                std::array::from_fn(|j| c.origin[j] + w[j])
            };
            let sdir = q12_world(sub.ticks[0].initial);
            let delay = crate::runcast::delay(release_s + sub.birth_tick as f32 / CLASSIC_HZ, part);
            let start = out.len();
            for (layer, unit) in sp.plan.table_units(anchor, sdir, sub.ticks, delay, sp.plan.range_s(), None).into_iter().enumerate() {
                let mut fx = Self::table_fx(state, &sp.plan, unit, sdir, &release, release_rel, base + j, count)?;
                if layer != 0 { fx.secondary_of = Some(out[start].serial); } else {
                    fx.unit_flight = path_flight(state, &sp.plan.missile, sp.plan.range_frames.round() as i32, &plan.skill_name, c.skill);
                    fx.bind_flight_outcome(player_owner(caster.other), None);
                }
                out.push(fx);
            }
        }
        // The orb itself (no wall trace) tests units along its reference track.
        if orb {
            if let Some(fx) = out.first_mut() {
                fx.unit_flight = path_flight(state, &plan.missile, plan.range_frames.round() as i32, &plan.skill_name, c.skill);
                fx.bind_flight_outcome(player_owner(caster.other), None);
            }
        }
        // collide wall hits: client hit sub-missiles, then the explosion at the contact; the hit event for sound.
        if let Some(r) = &row {
            let mut k_out = 0;
            for k in contacts.iter().flatten() {
                let kind = k.end.kind();
                if kind != EndKind::Barrier {
                    continue;
                }
                let h = hit_result(r, kind);
                if !h.client_dispatch {
                    continue;
                }
                let w = k.world();
                let at = [w[0], c.origin[1], w[1]];
                let after_cast_s = crate::runcast::delay(release_s + k.time_s() as f32, part);
                super::castapi::push_hit(super::castapi::HitEvent { skill: plan.skill_name.clone(), missile: plan.missile.clone(), after_cast_s, world: at, hit_sound: h.hit_sound.clone(), wall: true });
                let cell = cell_of(k.pos_q16);
                let label = format!("wall hit (collide, unverified HYPOTHESIS: wall dispatch by ClientCol, no wall capture)");
                let v = Self::hit_effects(state, &plan, &h, at, cell, after_cast_s, facing_of(c), &release, release_rel, count + k_out, count, &label, k.tick)?;
                k_out += v.len();
                out.extend(v);
            }
        }
        // The overlay already started at the press for deferred casts.
        if part.overlay() {
            out.extend(caster_fx(state, &plan, c, caster.other, clip_s, &clip, count)?);
        }
        if let Some(cost) = action_cost {
            if !crate::classfx::table_release_pay(c.skill, cost) {
                return Err(bad(format!("{} release requires mana", plan.skill_name)));
            }
        }
        Ok(out)
    }

    /// collide / hitend: the client hit effects of one contact (wall or unit) at `at` (cell `cell`):
    /// client hit sub-missiles (Fire Ball disc, Glacial Spike centre piece), then the ExplosionMissile, each a
    /// standing unit of its WallHit plan, `delay_s` after its host's start.
    #[allow(clippy::too_many_arguments)]
    fn hit_effects(state: &mut State, plan: &MissilePlan, h: &d2r_game::missile_collision::HitResult, at: [f32; 3], cell: [i64; 2], delay_s: f32, facing: [f32; 3], release: &Release, release_rel: Option<[f32; 3]>, base: usize, count: usize, label: &str, tick: u32) -> Result<Vec<Self>> {
        let mut out: Vec<Self> = Vec::new();
        let at_cell = |d: [i64; 2]| [(2 * (cell[0] + d[0]) + 1) as f32, at[1], (2 * (cell[1] + d[1]) + 1) as f32];
        // (missile row, places, rule)
        let mut spawns: Vec<(String, Vec<[f32; 3]>, String)> = Vec::new();
        if let Some(first) = h.client_hit_sub_missiles.first() {
            match h.client_hit_func {
                Some(1) => {
                    let disc = hit_disc(h.client_hit_par[0].max(0) as i64);
                    let n = disc.len();
                    spawns.push((first.name.clone(), disc.into_iter().map(at_cell).collect(), format!("client hit 1 disc: {n} {} at the cell centres within radius cHitPar1 {} of the contact cell, all at the contact time (PORT of the verified Fire Ball placement: world 2 x cell + 1; RandStart is not a particle phase)", first.name, h.client_hit_par[0])));
                }
                Some(9) if retail(plan.skill) && matches!(plan.skill, crate::classfx::holy_bolt::ID | crate::classfx::fist_of_heavens::ID)
                    && crate::classfx::holy_bolt::hostile_impact(h) => {
                    spawns.push((first.name.clone(), vec![at], format!("client hit 9: one {} at the Holy Bolt unit contact", first.name)));
                }
                Some(14) => spawns.push((first.name.clone(), vec![at], format!("client hit 14: the one {} centre piece at the contact (PORT); the 3 or 4 {:?} ejecta are not placed (direction patterns UNRESOLVED on the public wiki)", first.name, h.client_hit_sub_missiles.get(1).map(|x| x.name.clone())))),
                Some(25) if retail(plan.skill) && retail(35) && first.name == "furylightning" => {
                    // Split into up to calc1 = ln12
                    // (2 + (lvl - 1)) straight furylightning bolts aimed at nearby hostile external monsters within
                    // aurarangecalc = 15 subtiles (30 HD), skipping the hit position itself.
                    if let Some(xp) = plan.subs.iter().find(|sp| sp.role == SubRole::WallHit && sp.plan.missile == "furylightning").map(|sp| sp.plan.clone()) {
                        let lvl = crate::classfx::war_cry_presentation::local_level(35).map(i32::from).unwrap_or(1).max(1);
                        let cap = (2 + (lvl - 1)).clamp(1, 32) as usize;
                        let mut targets: Vec<(f32, [f32; 3])> = Vec::new();
                        crate::map_external_units::with_external_units(|store| {
                            for (_, u) in store.iter() {
                                if matches!(u.mode, crate::map_units::UnitMode::Death | crate::map_units::UnitMode::Dead)
                                    || u.life <= 0.0
                                    || crate::classfx::amazon::is_friendly_or_trap(&u.monstats)
                                {
                                    continue;
                                }
                                let d = (u.pos[0] - at[0]).hypot(u.pos[2] - at[2]);
                                if d > 1.0 && d <= 30.0 {
                                    targets.push((d, u.pos));
                                }
                            }
                        });
                        crate::map_units::with_units(|reg| {
                            for u in reg.units().iter().filter(|u| u.targetable() && !crate::corpse::in_town(reg, u.pos)) {
                                let d = (u.pos[0] - at[0]).hypot(u.pos[2] - at[2]);
                                if d > 1.0 && d <= 30.0 {
                                    targets.push((d, u.pos));
                                }
                            }
                        });
                        targets.sort_by(|a, b| a.0.total_cmp(&b.0));
                        targets.truncate(cap);
                        let n_bolts = targets.len();
                        for (bi, (_, tgt)) in targets.into_iter().enumerate() {
                            let dx = tgt[0] - at[0];
                            let dz = tgt[2] - at[2];
                            let norm = dx.hypot(dz);
                            if norm <= 1e-4 { continue; }
                            let dir = [dx / norm, 0.0, dz / norm];
                            let u = super::castapi::EffectUnit {
                                missile: None,
                                program: xp.program.clone(),
                                anchor: at,
                                delay_s,
                                life_s: xp.range_s(),
                                offset: xp.offset,
                                track: None,
                                missile_frames: Some((xp.range_frames, CLASSIC_HZ)),
                                motion: Arc::new(super::castapi::Straight { dir, speed: xp.speed_world_per_s, range_s: xp.range_s() }),
                                running_for_life: false,
                                hide_at_end: false,
                                light: bi == 0,
                                host_ints: Vec::new(),
                                seed: Some(bi as u32 + 1),
                                label: format!("{} split {bi}", plan.skill_name),
                                policies: if bi == 0 { vec![format!("{label}: Lightning Fury client hit 25 -> furylightning x{n_bolts} (cap {cap} at level {lvl}) within 15 subtiles")] } else { Vec::new() },
                                model_missile: false,
                            };
                            let start = out.len();
                            for layer in xp.effect_units(u, release_rel) {
                                let mut fx = Self::fx_of_unit(state, layer, release, release_rel, base + out.len(), count)?;
                                if out.len() > start { fx.secondary_of = Some(out[start].serial); }
                                fx.report.missile_row = xp.missile.clone();
                                out.push(fx);
                            }
                            if let Some(lp) = plan.subs.iter().find(|sp| sp.role == SubRole::WallHit && sp.plan.missile == "lightning").map(|sp| sp.plan.clone()) {
                                let travel_s = (norm / xp.speed_world_per_s.max(1.0)).min(xp.range_s());
                                let hit_u = super::castapi::EffectUnit {
                                    missile: None,
                                    program: lp.program.clone(),
                                    anchor: tgt,
                                    delay_s: delay_s + travel_s,
                                    life_s: lp.range_s(),
                                    offset: lp.offset,
                                    track: None,
                                    missile_frames: Some((lp.range_frames, CLASSIC_HZ)),
                                    motion: Arc::new(super::castapi::Fixed { dir }),
                                    running_for_life: false,
                                    hide_at_end: false,
                                    light: false,
                                    host_ints: Vec::new(),
                                    seed: Some((bi as u32) + 101),
                                    label: format!("{} split hit {bi}", plan.skill_name),
                                    policies: Vec::new(),
                                    model_missile: false,
                                };
                                let hit_start = out.len();
                                for layer in lp.effect_units(hit_u, release_rel) {
                                    let mut hfx = Self::fx_of_unit(state, layer, release, release_rel, base + out.len(), count)?;
                                    if out.len() > hit_start { hfx.secondary_of = Some(out[hit_start].serial); }
                                    hfx.report.missile_row = lp.missile.clone();
                                    out.push(hfx);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if retail(plan.skill) && matches!(plan.skill, 20 | 35) {
            spawns.push(("lightning".into(), vec![at], "Amazon lightning javelin EType ltng hit overlay (ShockhitSm_overlay.particles) at contact".into()));
        }
        if retail(plan.skill) && plan.skill == 27 {
            // Burning ground fire disc
            // of radius Param1 = 3 subtiles (29 cells, Range 100 frames = 4.0 s) on wall or monster contact.
            let disc = hit_disc(3);
            let n = disc.len();
            spawns.push(("immolationfire".into(), disc.into_iter().map(at_cell).collect(), format!("Immolation Arrow SrvHit09 disc: {n} immolationfire cells within radius 3 subtiles (wall or unit contact)")));
        }
        if let Some(x) = h.explosion.as_ref() {
            spawns.push((x.name.clone(), vec![at], format!("ExplosionMissile {} ({}) at the contact", x.name, x.hd_key)));
        }
        for (name, places, rule) in spawns {
            let Some(xp) = plan.subs.iter().find(|sp| sp.role == SubRole::WallHit && sp.plan.missile == name).map(|sp| sp.plan.clone()) else { continue };
            let n_places = places.len();
            for (pi, anchor) in places.into_iter().enumerate() {
                let u = super::castapi::EffectUnit {
                    missile: None,
                    program: xp.program.clone(),
                    anchor,
                    delay_s,
                    life_s: xp.range_s(),
                    offset: xp.offset,
                    track: None,
                    missile_frames: Some((xp.range_frames, CLASSIC_HZ)),
                    motion: Arc::new(super::castapi::Fixed { dir: facing }),
                    running_for_life: false,
                    hide_at_end: false,
                    light: pi == 0,
                    host_ints: Vec::new(),
                    seed: None,
                    label: format!("{} {}", plan.skill_name, if label.starts_with("unit") { "unit hit" } else { "wall hit" }),
                    policies: if pi == 0 { vec![format!("{label}: {rule} -> {} x{n_places}, {:.3} s after the host start (contact tick {tick}, cell {cell:?}); HitSound {:?} -> sound via castapi::take_hit_events; light only on the first instance (AUTHORED){}", xp.program, delay_s, h.hit_sound, super::hitend::impact_policy(&xp.program))] } else { Vec::new() },
                    model_missile: false,
                };
                let start = out.len();
                for layer in xp.effect_units(u, release_rel) {
                    let mut fx = Self::fx_of_unit(state, layer, release, release_rel, base + out.len(), count)?;
                    if out.len() > start { fx.secondary_of = Some(out[start].serial); }
                    fx.report.missile_row = xp.missile.clone();
                    out.push(fx);
                }
            }
        }
        Ok(out)
    }

    #[cfg(feature = "map-viewer")]
    pub fn is_revealed_missile(&self) -> bool {
        self.revealed_missile.is_some()
    }

    #[cfg(feature = "map-viewer")]
    pub fn revealed_missile(
        missile: u16, anchor: [f32; 3], life_s: f32, owner: (u8, u32), light: bool,
    ) -> Result<Option<Self>> {
        let reveal = super::castapi::revealed_missiles::Reveal::new(missile, life_s, std::time::Instant::now())
            .map_err(bad)?;
        let mut guard = STATE.lock().map_err(|_| bad("cast state poisoned"))?;
        let Some(state) = guard.as_mut() else { return Ok(None) };
        let plan = match state.plans.get(&crate::map_monster_missile::plan_key(i32::from(missile))) {
            Some(Ok(plan)) => plan,
            Some(Err(err)) => return Err(bad(err.clone())),
            None => return Ok(None),
        };
        if !state.has_effect_or_lazy(&plan.program) {
            return Ok(None);
        }
        let unit = super::castapi::revealed_missiles::unit(missile, plan, anchor, life_s, owner, light)
            .map_err(bad)?;
        let release = Release { time: 0.0, bone: String::new(), offset: [0.0; 3] };
        let mut fx = Self::fx_of_unit(state, unit, &release, None, 0, 1)?;
        // Late Abyss arrivals advance their original stationary program in
        // isolation. Do not hold the catalogue lock across those silent ticks.
        drop(guard);
        fx.then(move |fx| super::castapi::warlock_fire::prime_reveal(missile, life_s, &mut fx.inst).map_err(bad))?;
        fx.revealed_missile = Some(reveal);
        Ok(Some(fx))
    }

    /// A monster-owned missile: the missiles.txt row's plan (its HD entity program, bound at start),
    /// origin = the monster position at its shoot frame, direction to the target, owner = the monster (the flight and
    /// its unit contacts are map_monster_missile's; the drawn missile stops where the flight ended).
    pub fn monster_missile(l: &crate::map_monster_missile::Launch) -> Result<Vec<Self>> {
        let mut guard = STATE.lock().map_err(|_| bad("cast state poisoned"))?;
        let state = Option::as_mut(&mut *guard).ok_or_else(|| bad("cast effects not loaded"))?;
        Self::monster_missile_with_state(state, l)
    }

    fn monster_missile_with_state(state: &mut State, l: &crate::map_monster_missile::Launch) -> Result<Vec<Self>> {
        let plan = match state.plans.get(&l.plan_key) {
            Some(Ok(p)) => p.clone(),
            Some(Err(e)) => return Err(bad(e.clone())),
            None => return Err(bad(format!("no plan {:#x} (missile not in the packed list)", l.plan_key))),
        };
        if plan.program.is_empty() {
            return Ok(Vec::new());
        }
        late_bind::prefetch(state, l.plan_key, &plan);
        let u = super::castapi::EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: l.origin,
            delay_s: 0.0,
            life_s: l.life_s,
            offset: plan.offset,
            track: None,
            missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            motion: crate::map_monster_missile::motion(l),
            running_for_life: l.shared.root_rotation.is_some(),
            hide_at_end: false,
            light: plan.light.is_some(),
            label: format!("{} {} (monster missile)", l.monstats, l.missile),
            host_ints: Vec::new(),
            seed: None,
            policies: l.policies.clone(),
            model_missile: false,
        };
        let release = Release { time: 0.0, bone: String::new(), offset: [0.0; 3] };
        Self::missile_layers(state, &plan, u, &release, &l.missile)
    }

    /// One thrown item (`classfx::throw`): its
    /// flight and range-end hit units, instances of the packed Throw plan (key 2), started `t.delay_s` from now.
    pub(crate) fn throw(t: &crate::classfx::throw::ThrowLaunch, now: f64) -> Result<Vec<Self>> {
        let mut guard = STATE.lock().map_err(|_| bad("cast state poisoned"))?;
        let state = Option::as_mut(&mut *guard).ok_or_else(|| bad("cast effects not loaded"))?;
        let plan = match state.plans.get(&crate::classfx::throw::ID) {
            Some(Ok(p)) => p.clone(),
            Some(Err(e)) => return Err(bad(e.clone())),
            None => return Err(bad("no Throw plan (not in the packed list)")),
        };
        let units = crate::classfx::throw::units(&plan, t, now).map_err(bad)?;
        let release = Release { time: t.delay_s, bone: String::new(), offset: [0.0; 3] };
        let count = units.len();
        let mut out: Vec<Self> = Vec::with_capacity(count);
        for (i, u) in units.into_iter().enumerate() {
            let start = out.len();
            let missile = plan.all().into_iter().find(|p| p.program == u.program).map_or_else(String::new, |p| p.missile.clone());
            for layer in plan.units_for_program(u, t.release_rel) {
                let mut fx = Self::fx_of_unit(state, layer, &release, t.release_rel, i, count)?;
                if out.len() > start { fx.secondary_of = Some(out[start].serial); }
                fx.report.missile_row.clone_from(&missile);
                if t.weapon && out.len() == start {
                    fx.unit_flight = path_flight(state, &t.missile, (fx.range_s * CLASSIC_HZ).round() as i32, "Throw", crate::classfx::throw::ID);
                    if let Some(flight) = &mut fx.unit_flight { flight.set_pierce(t.pierce); }
                    fx.bind_flight_outcome(player_owner(t.caster), Some(now));
                }
                out.push(fx);
            }
        }
        Ok(out)
    }

    /// The missile of a hireling or summon ends at the monster it hits.
    pub(crate) fn end_at_monsters(&mut self, missile: &str, skill: u32, owner_id: u32) {
        self.unit_flight = missile_row(missile).filter(|row| row.collide_kill).and_then(|row| super::hitend::UnitFlight::weapon(&row, self.range_s, "", skill, 0));
        self.bind_flight_outcome(Some(super::outcomes::OwnerRef { kind: super::outcomes::OWNER_MONSTER, id: owner_id }), None);
    }

    fn bind_flight_outcome(&mut self, owner: Option<super::outcomes::OwnerRef>, born_base_s: Option<f64>) {
        if !super::outcomes::is_active() {
            return;
        }
        let Some(owner) = owner else { return };
        let Some(flight) = self.unit_flight.as_mut() else { return };
        if flight.has_outcome() {
            return;
        }
        let motion = self.table_motion.as_deref().or(self.motion.as_deref());
        let (dir_hd, speed_hd_per_s) = motion_dir_speed(motion, self.dir, self.range_s);
        let base_s = born_base_s
            .or(self.start)
            .or_else(super::outcomes::current_clock)
            .unwrap_or_else(|| clock(0.0));
        flight.bind_outcome(super::outcomes::FlightMeta {
            owner,
            skill_id: u16::try_from(flight.skill_id).unwrap_or(0),
            missile_id: u16::try_from(flight.row.id).unwrap_or(0),
            origin_hd: [self.anchor[0], self.anchor[2]],
            dir_hd,
            speed_hd_per_s,
            born_s: base_s + f64::from(self.release_delay_s),
            life_s: self.range_s.max(0.0),
        });
    }

    /// Whether each instance of `program` runs as a source owner of its own.
    pub fn strict_owner(program: &str) -> bool {
        crate::classfx::necro_curse::area_profile(program).is_ok_and(|profile| profile.is_some())
    }

    /// Draws this simulation at each of `offsets` from its anchor as well.
    pub fn set_copies(&mut self, offsets: &[[f32; 3]]) {
        let first = CAST_COUNTER.fetch_add(offsets.len() as u64, std::sync::atomic::Ordering::Relaxed);
        self.copies = (first..).map(|n| CAST_SERIAL_BASE + n % (CAST_SERIAL_BASE - 1)).zip(offsets.iter().copied()).collect();
    }

    /// The monster contact of a mod missile.
    pub fn set_contact(&mut self, contact: Option<Box<super::hitend::UnitFlight>>) {
        self.unit_flight = contact;
        self.bind_flight_outcome(player_owner(crate::classfx::double_throw::context_caster()), None);
    }

    /// A missile that a wall ends before its range stays at the wall.
    pub(crate) fn rest_at_end(&mut self) {
        (self.hit_end_s, self.running_for_life) = (Some(self.range_s), true);
    }

    /// The missile of a monster on a straight `course` (direction, speed) ends at the player or minion it touches.
    pub(crate) fn end_at_defenders(&mut self, missile: &str, course: Option<([f32; 3], f32)>) {
        self.hostile = missile_row(missile).zip(course).and_then(|(row, (dir, speed))| super::defenders::HostileFlight::new(&row, self.anchor, dir, speed, self.range_s));
    }

    /// The impact effects of a monster missile end: the end's hit result (client hit
    /// dispatcher) places the ExplosionMissile / client hit sub-missiles of the flight's plan at the flight's end
    /// position (launch height), facing the launch direction; the HitSound goes to sound. Rules:
    /// `castapi::monfx` (IMPACT_POLICY). Nothing when off or when the dispatcher does not run.
    pub fn monster_end_fx(e: &crate::map_monster_missile::EndFx) -> Result<Vec<Self>> {
        use super::castapi::monfx as mf;
        let note = mf::take_launch(e.serial);
        if !mf::impact_on() || !e.hit.client_dispatch {
            return Ok(Vec::new());
        }
        let n = note.ok_or_else(|| bad("no launch note (drawn missile not started)"))?;
        let at = [e.world_xz[0], n.height, e.world_xz[1]];
        super::castapi::push_hit(super::castapi::HitEvent { skill: e.monstats.clone(), missile: e.missile.clone(), after_cast_s: 0.0, world: at, hit_sound: e.hit.hit_sound.clone(), wall: e.hit.kind == EndKind::Barrier });
        let mut guard = STATE.lock().map_err(|_| bad("cast state poisoned"))?;
        let state = Option::as_mut(&mut *guard).ok_or_else(|| bad("cast effects not loaded"))?;
        let plan = match state.plans.get(&n.plan_key) {
            Some(Ok(p)) => p.clone(),
            _ => return Err(bad(format!("no plan {:#x}", n.plan_key))),
        };
        let release = Release { time: 0.0, bone: String::new(), offset: [0.0; 3] };
        let first = mf::first_impact(&e.missile);
        let label = format!("{} {} {} impact ({:?} end, tick {}){}", match e.hit.kind { EndKind::Unit => "unit hit:", EndKind::Barrier => "wall hit:", EndKind::RangeEnd => "range end:" }, e.monstats, e.missile, e.hit.kind, e.tick, if first { format!("; {}", mf::IMPACT_POLICY) } else { String::new() });
        Self::hit_effects(state, &plan, &e.hit, at, e.cell, 0.0, n.dir, &release, None, 0, 1, &label, e.tick)
    }

    /// One icebreak missile of a frozen death, a standing unit of its packed plan
    /// (`shatter::shatter_unit`).
    pub fn shatter(l: &super::castapi::state::shatter::Shatter) -> Result<Vec<Self>> {
        let mut guard = STATE.lock().map_err(|_| bad("cast state poisoned"))?;
        let state = Option::as_mut(&mut *guard).ok_or_else(|| bad("cast effects not loaded"))?;
        let plan = match state.plans.get(&l.plan_key) {
            Some(Ok(p)) => p.clone(),
            Some(Err(e)) => return Err(bad(e.clone())),
            None => return Err(bad(format!("no plan {:#x} (missile not in the packed list)", l.plan_key))),
        };
        let u = super::castapi::state::shatter::shatter_unit(&plan, l);
        let release = Release { time: 0.0, bone: String::new(), offset: [0.0; 3] };
        Self::missile_layers(state, &plan, u, &release, &l.missile)
    }

    /// hitend: the hit effects and the hit event of one unit contact, placed now (frame thread, after the step).
    pub fn unit_hit_fx(e: &super::hitend::UnitHitEvent) -> Result<Vec<Self>> {
        let h = &e.strike.hit;
        if !h.client_dispatch {
            return Ok(Vec::new());
        }
        super::castapi::push_hit(super::castapi::HitEvent { skill: e.skill.clone(), missile: e.missile.clone(), after_cast_s: 0.0, world: e.strike.world, hit_sound: h.hit_sound.clone(), wall: false });
        if e.cast.is_some() {
            super::castapi::push_strike(e.clone());
            return Ok(Vec::new());
        }
        let mut guard = STATE.lock().map_err(|_| bad("cast state poisoned"))?;
        let state = Option::as_mut(&mut *guard).ok_or_else(|| bad("cast effects not loaded"))?;
        let plan = match state.plans.get(&e.skill_id) {
            Some(Ok(p)) => p.clone(),
            _ => return Err(bad("no plan")),
        };
        let release = Release { time: 0.0, bone: String::new(), offset: [0.0; 3] };
        let label = format!("unit hit (hitend: classic unit find + SrvDmgHitHandler on the monster registry, client dispatch at a unit hit EMULATED; 1 damage AUTHORED; unverified)");
        let mut effects = Self::hit_effects(state, &plan, h, e.strike.world, e.strike.cell, 0.0, e.dir, &release, None, 0, 1, &label, e.strike.tick)?;
        // notify sound of every hit-spawned sub-missile (e.g. Immolation Arrow `immolationfire`
        // `object_fire_loop_magic`, Lightning Fury `furylightning` `sorceress_lightning_1`) so unit hits play their
        // authentic TravelSound loops with exact life_s stop timers, matching wall hits.
        for fx in effects.iter().filter(|fx| fx.secondary_of.is_none()) {
            if !fx.report.missile_row.is_empty() && fx.report.missile_row != fx.report.skill {
                super::castapi::push_life(super::castapi::LifeEvent {
                    skill: e.skill_id,
                    missile: fx.report.missile_row.clone(),
                    program: fx.key.clone(),
                    after_cast_s: fx.release_delay_s,
                    life_s: fx.range_s,
                    world: fx.anchor,
                    live_end: fx.motion.as_ref().is_some_and(|m| m.live_range_s().is_some()),
                });
            }
        }
        if retail(e.skill_id) && let Some(u) = crate::classfx::charged_bolt_hit::target_overlay(e) { effects.push(Self::fx_of_unit(state, u, &release, None, 0, 1)?); } // ProgOverlay on the struck unit (D2R_CHARGED_BOLT_HIT38=0 off)
        if let Some(u) = sorceress_unit_hit_overlay(e, &plan) {
            for layer in plan.units_for_program(u, None) {
                effects.push(Self::fx_of_unit(state, layer, &release, None, 0, 1)?);
            }
        }
        track_class_fx(&mut effects, e.skill_id);
        Ok(effects)
    }

    /// An equipment effect of a monster unit (an item's `VfxDefinitionComponent`, not a
    /// skill), e.g. the Fallen torch flame: `u.program` is bound from the start catalogue on its first use (one bound
    /// program per key), then stepped and drawn as a castapi unit with the overlay lifecycle (effect.isRunning
    /// while `t < u.life_s`, never a missile event). [`Self::hard_kill`] ends it at once (hardKillOnDestroy).
    pub fn equipment_fx(repo: &Path, catalogue: &Catalogue, u: super::castapi::EffectUnit) -> Result<Self> {
        let mut guard = STATE.lock().map_err(|_| bad("cast state poisoned"))?;
        let state = Option::as_mut(&mut *guard).ok_or_else(|| bad("cast effects not loaded"))?;
        if !state.has_effect_or_lazy(&u.program) {
            let refusal = || state.lazy.as_ref().and_then(|l| l.refusal(&u.program)).unwrap_or_else(|| format!("{} not in the catalogue", u.program));
            let e = catalogue.effects.get(&u.program).ok_or_else(|| bad(refusal()))?;
            let hitch_span = d2r_assets::hitch::span(format!("cast equipment effect load {}", u.program));
            // The program loaded off the frame thread at catalogue time (effect_preload), else inline.
            let n = Arc::new(match crate::effect_preload::take(&u.program) {
                Some(n) => n,
                None => {
                    let mut loaded = NativeEffect::load(&repo.join(EXTRACTED), e.clone())?;
                    if e.direct_pvm.is_none()
                        && crate::world_host::item_fx::needs_context_override(&u.program)
                    {
                        Arc::get_mut(&mut loaded.program)
                            .ok_or_else(|| bad("shared ObjectFX program before binding"))?
                            .bind_object_model()
                            .map_err(|e| bad(e.0))?;
                    }
                    loaded
                }
            });
            drop(hitch_span);
            state.effects.insert(u.program.clone(), n);
        }
        let release = Release { time: 0.0, bone: String::new(), offset: [0.0; 3] };
        let mut fx = Self::fx_of_unit(state, u, &release, None, 0, 1)?;
        fx.overlay = true;
        fx.equipment = true;
        Ok(fx)
    }
    /// The installed aura program on an independently confirmed connected recipient.
    pub fn confirmed_meditation(
        repo: &Path,
        catalogue: &Catalogue,
        anchor: [f32; 3],
        motion: Arc<dyn super::castapi::EffectMotion>,
    ) -> Result<Self> {
        const SKILL: u32 = 120;
        let (program, offset) = {
            let guard = STATE.lock().map_err(|_| bad("cast state poisoned"))?;
            let plan = guard.as_ref().and_then(|state| state.plans.get(&SKILL))
                .and_then(|plan| plan.as_ref().ok())
                .ok_or_else(|| bad("installed Meditation plan is unavailable"))?;
            (plan.program.clone(), plan.offset)
        };
        if !program.eq_ignore_ascii_case(crate::classfx::paladin_aura::MEDITATION)
            || super::castapi::state::hard_kill_of(&program) != Some(true)
        {
            return Err(bad("Meditation program or hardKillOnDestroy differs from the verified installed definition"));
        }
        let mut fx = Self::equipment_fx(repo, catalogue, super::castapi::EffectUnit {
            missile: None,
            program,
            anchor,
            delay_s: 0.0,
            life_s: f32::INFINITY,
            offset,
            track: None,
            missile_frames: None,
            motion,
            running_for_life: true,
            hide_at_end: true,
            light: true,
            label: "connected state 48 Meditation".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        })?;
        // Use the original optical forward and attached layer rules. The scene owns this instance's life.
        fx.report.class_skill = Some(SKILL);
        fx.report.aura = Some(SKILL);
        Ok(fx)
    }

    /// The installed overlays of a server-confirmed Paladin aura state on a
    /// connected owner, one equipment effect per overlay of the aura's plan (states.txt overlay1..4, the first as the
    /// plan's program and the rest as its subs, `classfx::aura`). The scene owns their life.
    pub fn confirmed_aura(
        repo: &Path,
        catalogue: &Catalogue,
        skill: u32,
        anchor: [f32; 3],
        motion: Arc<dyn super::castapi::EffectMotion>,
        lift: &dyn Fn(&str) -> f32,
    ) -> Result<Vec<Self>> {
        let layers: Vec<(String, [f32; 3])> = {
            let guard = STATE.lock().map_err(|_| bad("cast state poisoned"))?;
            let plan = guard.as_ref().and_then(|state| state.plans.get(&skill))
                .and_then(|plan| plan.as_ref().ok())
                .ok_or_else(|| bad(format!("installed aura plan {skill} is unavailable")))?;
            std::iter::once((plan.program.clone(), plan.offset))
                .chain(plan.subs.iter().map(|sub| (sub.plan.program.clone(), sub.plan.offset)))
                .collect()
        };
        let mut out = Vec::new();
        for (program, mut offset) in layers {
            // The overlay.txt height term of the layer's row on this owner (`OverlayHeights`).
            offset[1] += lift(&program);
            let hide_at_end = super::castapi::state::hard_kill_of(&program).unwrap_or(true);
            let mut fx = Self::equipment_fx(repo, catalogue, super::castapi::EffectUnit {
                missile: None,
                program,
                anchor,
                delay_s: 0.0,
                life_s: f32::INFINITY,
                offset,
                track: None,
                missile_frames: None,
                motion: motion.clone(),
                running_for_life: true,
                hide_at_end,
                light: true,
                label: format!("connected aura {skill}"),
                host_ints: Vec::new(),
                seed: None,
                policies: Vec::new(),
                model_missile: false,
            })?;
            fx.report.class_skill = Some(skill);
            fx.report.aura = Some(skill);
            out.push(fx);
        }
        Ok(out)
    }

    /// HardKillOnDestroy: hidden and finished now (removed at the end of this select).
    pub fn hard_kill(&mut self) {
        self.report.finished = true;
        self.frames.clear();
    }
    /// The instance serial (identifies an equipment effect in `ParticleStreamer::casts`).
    pub fn serial(&self) -> u64 {
        self.serial
    }
    /// aura-turn 1212 HOOK: the aura turn tag of this unit's motion (`aura_turn`), None for every other effect.
    pub fn aura_tag(&self) -> Option<super::aura_turn::AuraTag> {
        self.motion.as_ref()?.aura_turn()
    }
    /// aura-turn 1212 HOOK: simulated but not drawn: an owner's hide (`report.hidden`) or the aura turn of a
    /// tagged linked overlay (`super::aura_turn::tag_hidden`).
    /// So is an effect that still catches up with its path.
    pub fn turn_hidden(&self) -> bool {
        self.report.hidden || self.catch_up || super::aura_turn::tag_hidden(self.aura_tag())
    }
    /// ground-item-glitter probe (drharro, `D2R_ITEM_GLEAM_PROBE=1` only): the instance position and, per
    /// record drawn at the last tick, (record, sample position, scale, colour at 112, live word).
    pub fn probe(&self) -> ([f32; 3], Vec<(usize, [f32; 4], [f32; 4], [f32; 4], u32)>) {
        let rows = self.frames.iter().filter(|(_, f)| f.sample[304..308] != [0; 4]).map(|&(r, ref f)| {
            let g = |at: usize| floats::<4>(&f.sample, at).unwrap_or([f32::NAN; 4]);
            (r, g(0), g(16), g(112), u32::from_le_bytes(f.sample[304..308].try_into().unwrap()))
        }).collect();
        (self.position, rows)
    }

    fn missile_layers(state: &mut State, plan: &MissilePlan, unit: EffectUnit, release: &Release, missile: &str) -> Result<Vec<Self>> {
        let mut out: Vec<Self> = Vec::new();
        for layer in plan.effect_units(unit, None) {
            let mut fx = Self::fx_of_unit(state, layer, release, None, 0, 1)?;
            fx.secondary_of = out.first().map(|primary| primary.serial);
            fx.report.missile_row = missile.to_owned();
            out.push(fx);
        }
        Ok(out)
    }

    fn table_fx(state: &mut State, plan: &MissilePlan, unit: EffectUnit, dir: [f32; 3], release: &Release,
        release_rel: Option<[f32; 3]>, i: usize, count: usize) -> Result<Self> {
        let bound = state.ensure_effect(&unit.program)?;
        let first = state.announced.insert(unit.program.clone());
        let n = CAST_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let cfg = cast_instance_config(&unit, n);
        use crate::classfx::bone_spear;
        let bone_spear = (retail(plan.skill) && plan.skill == bone_spear::ID && unit.program == bone_spear::PROGRAM)
            .then(|| Box::new(bone_spear::FlightSource::Pending { config: cfg.clone(), serial: n + 1 }));
        let (effect, inst, late) = late_bind::instance(bound, move |e| new_instance(e.program.clone(), cfg).map_err(|e| bad(e.0)))?;
        let report = CastReport {
            skill: plan.skill_name.clone(), program: unit.program.clone(), missile_row: plan.missile.clone(),
            origin: unit.anchor, dir, release: Some(release.clone()), release_rel,
            first: first && i == 0, missile: (i, count), ..Default::default()
        };
        let active_light_range = effect.static_light_range;
        Ok(Self {
            effect, inst, report, bone_spear, hide_at_end: unit_hides_at_end(&unit),
            key: unit.program, anchor: unit.anchor, dir, table_motion: Some(unit.motion), secondary_of: None,
            range_s: unit.life_s, offset: unit.offset, track: unit.track, release_delay_s: unit.delay_s,
            start: None, position: unit.anchor, frames: Vec::new(), serial: CAST_SERIAL_BASE + n % (CAST_SERIAL_BASE - 1),
            overlay: false, equipment: false,
            #[cfg(feature = "map-viewer")]
            revealed_missile: None,
            standard_stage_at: None, motion: None, running_for_life: unit.running_for_life,
            light: unit.light, host_ints: unit.host_ints, unit_flight: None, nova_follow: None, hit_end_s: None, hostile: None, local_trail: LocalTrail::default(),
            other: None, fire_cast: None, curse_area: None, copies: Vec::new(),
            culled: false, needs_repack: false, active_light_range, late, held_since: None, catch_up: false,
        })
    }

    /// One castapi unit as a live instance of its bound program (index `i` of `count`).
    fn fx_of_unit(state: &mut State, u: super::castapi::EffectUnit, release: &Release, release_rel: Option<[f32; 3]>, i: usize, count: usize) -> Result<Self> {
        let bound = state.ensure_effect(&u.program).map_err(|e| bad(format!("{e} (list it in the skill's plan)")))?;
        let first = !state.announced.contains(&u.program);
        let fx = Self::from_unit(bound, u, release, release_rel, i, count, first)?;
        state.announced.insert(fx.key.clone());
        Ok(fx)
    }

    /// Play one already-bound original effect without enrolling it in map collision, audio or summons.
    pub fn from_bound_unit(effect: Arc<NativeEffect>, u: super::castapi::EffectUnit,
        release: &Release, release_rel: Option<[f32; 3]>, i: usize, count: usize, first: bool) -> Result<Self> {
        Self::from_unit(late_bind::Bound::Ready(effect), u, release, release_rel, i, count, first)
    }

    fn from_unit(bound: late_bind::Bound, u: super::castapi::EffectUnit,
        release: &Release, release_rel: Option<[f32; 3]>, i: usize, count: usize, first: bool) -> Result<Self> {
        let curse_area = crate::classfx::necro_curse::area_profile(&u.program)
            .map_err(bad)?.map(CurseAreaFx::Pending);
        let n = CAST_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut cfg = cast_instance_config(&u, n);
        // Hit-effect host profile of the program (fireexplode: WeaponState 0, no scene hit;
        // ground-contact clip programs: horizontal terrain ground plane in simulation space).
        super::hitend::impact_host(&u.program, &mut cfg);
        super::hitend::apply_ground_contact(&u.program, &mut cfg, u.anchor[1], u.motion.ground_y());
        let (effect, inst, late) = late_bind::instance(bound, move |e| new_instance(e.program.clone(), cfg).map_err(|e| bad(e.0)))?;
        let residence = u.motion.residence_s().zip(u.missile_frames).map(|(r, (_, hz))| r * hz);
        let dir = u.motion.path(0.0).1;
        let report = CastReport {
            skill: u.label.clone(),
            program: u.program.clone(),
            origin: u.anchor,
            dir,
            release: Some(release.clone()),
            release_rel,
            policies: if first { u.policies.clone() } else { Vec::new() },
            first: first && i == 0,
            missile: (i, count),
            ..Default::default()
        };
        let active_light_range = effect.static_light_range;
        let mut fx = Self {
            effect,
            key: u.program.clone(),
            inst,
            anchor: u.anchor,
            dir,
            table_motion: None, secondary_of: None,
            range_s: u.life_s,
            offset: u.offset,
            track: u.track,
            release_delay_s: u.delay_s.max(0.0),
            start: None,
            position: u.anchor,
            frames: Vec::new(),
            serial: CAST_SERIAL_BASE + n % (CAST_SERIAL_BASE - 1),
            overlay: false,
            equipment: false,
            #[cfg(feature = "map-viewer")]
            revealed_missile: None,
            standard_stage_at: None,
            // ancients-fx 1211: a missile unit (missile clock set) of a hard-kill HD entity leaves with its life.
            hide_at_end: unit_hides_at_end(&u),
            motion: Some(u.motion),
            running_for_life: u.running_for_life,
            light: u.light,
            host_ints: u.host_ints,
            unit_flight: None,
                nova_follow: None, hit_end_s: None, hostile: None, local_trail: LocalTrail::default(),
                other: None,
            fire_cast: None,
            curse_area,
            copies: Vec::new(),
            bone_spear: None,
            culled: false,
            needs_repack: false,
            active_light_range,
            late,
            held_since: None,
            catch_up: false,
            report,
        };
        fx.then(move |fx| {
            // ce-pool 1211 HOOK: a missile resident after its Range (Corpse Explosion guts) keeps isRunning to its residence.
            if residence.is_some() {
                fx.inst.set_missile_residence(residence);
            }
            // Pvm update context on the Enchant program (Enchant PORT, D2R_ENCHANT=0 off).
            let enchant = super::enchant::host(&fx.key, &mut fx.inst);
            if first {
                fx.report.policies.extend(enchant);
            }
            // Native19 update context on the lightning hit overlay (D2R_HIT_CONTEXT=0 off).
            super::castapi::units::hit_context(&fx.key, &mut fx.inst);
            // The entity model the object effect is spawned on is its context.
            if fx.motion.as_ref().is_some_and(|m| m.object_context()) {
                fx.inst.set_object_context(true);
            }
            Ok(())
        })?;
        Ok(fx)
    }

    /// castapi: the units a skill's `spawn` returned, each a live instance of its bound program, then the
    /// plan's caster overlay (as the table chain).
    fn start_units(state: &mut State, caster: &Caster, c: &PendingCast, plan: &MissilePlan, cast: &super::castapi::CastInput, units: Vec<super::castapi::EffectUnit>, overlay: bool) -> Result<Vec<Self>> {
        // castapi caster-only skills (no missile without a target: Static Field, Telekinesis) return no unit and
        // play the caster overlay alone.
        if units.is_empty() && plan.caster.is_none() && !crate::classfx::rabies_waits_for_carrier(c.skill) && !super::castapi::lookup_skill(c.skill).is_some_and(|k| k.units_later()) {
            return Err(bad(format!("{}: spawn returned no unit and the plan has no caster overlay{}", plan.skill_name, plan.caster_withheld.as_ref().map(|w| format!(" (withheld: {w})")).unwrap_or_default())));
        }
        let count = units.len();
        let mut out = Vec::with_capacity(count + 1);
        for (i, u) in units.into_iter().enumerate() {
            out.extend(Self::skill_layers(state, c, plan, cast, u, i, count, caster.other, None)?);
        }
        if overlay {
            out.extend(caster_fx(state, plan, c, caster.other, cast.clip_s, &cast.clip, count)?);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn skill_layers(
        state: &mut State,
        c: &PendingCast,
        plan: &MissilePlan,
        cast: &super::castapi::CastInput,
        u: EffectUnit,
        i: usize,
        count: usize,
        caster_other: Option<u32>,
        born_base_s: Option<f64>,
    ) -> Result<Vec<Self>> {
        let mut layers = plan.units_for_program(u, cast.release_rel).into_iter();
        let first = Self::skill_unit_for(state, c, plan, cast, layers.next().expect("one primary unit"), i, count, caster_other, born_base_s)?;
        let mut effects = vec![first];
        for layer in layers {
            let mut fx = Self::fx_of_unit(state, layer, &cast.release, cast.release_rel, i, count)?;
            fx.secondary_of = Some(effects[0].serial);
            fx.report.aura = effects[0].report.aura;
            fx.report.missile_row.clone_from(&effects[0].report.missile_row);
            effects.push(fx);
        }
        Ok(effects)
    }

    #[cfg(test)]
    fn skill_unit(state: &mut State, c: &PendingCast, plan: &MissilePlan, cast: &super::castapi::CastInput, u: super::castapi::EffectUnit, i: usize, count: usize) -> Result<Self> {
        Self::skill_unit_for(state, c, plan, cast, u, i, count, crate::classfx::double_throw::context_caster(), None)
    }

    /// One castapi skill unit (cast start units and ticker units, tick): the instance, its missiles.txt
    /// row and its unit test along the drawn path.
    #[allow(clippy::too_many_arguments)]
    fn skill_unit_for(
        state: &mut State,
        c: &PendingCast,
        plan: &MissilePlan,
        cast: &super::castapi::CastInput,
        u: super::castapi::EffectUnit,
        i: usize,
        count: usize,
        caster_other: Option<u32>,
        born_base_s: Option<f64>,
    ) -> Result<Self> {
        Self::skill_effect_for(state, c.skill, plan, cast, u, i, count, caster_other, born_base_s)
    }

    fn skill_effect(
        state: &mut State,
        skill: u32,
        plan: &MissilePlan,
        cast: &super::castapi::CastInput,
        u: super::castapi::EffectUnit,
        i: usize,
        count: usize,
    ) -> Result<Self> {
        Self::skill_effect_for(state, skill, plan, cast, u, i, count, crate::classfx::double_throw::context_caster(), None)
    }

    #[allow(clippy::too_many_arguments)]
    fn skill_effect_for(
        state: &mut State,
        skill: u32,
        plan: &MissilePlan,
        cast: &super::castapi::CastInput,
        u: super::castapi::EffectUnit,
        i: usize,
        count: usize,
        caster_other: Option<u32>,
        born_base_s: Option<f64>,
    ) -> Result<Self> {
        let mut fx = Self::fx_of_unit(state, u, &cast.release, cast.release_rel, i, count)?;
        if fx.range_s.is_infinite() && crate::classfx::is_aura(skill) {
            fx.report.aura = Some(skill);
            return Ok(fx);
        }
        // sound lifecycle: the missiles.txt row of the unit's program (first plan row that names it).
        fx.report.missile_row = plan.all().into_iter().find(|p| p.program == fx.key).map_or_else(|| fx.report.skill.clone(), |p| p.missile.clone());
        // A skill unit with a missiles.txt row tests units along its drawn path; the row decides
        // (CollideType 0 = no unit test). A stationary unit (Fire Wall, Blaze, Meteor fire: CollideType 3, no Vel)
        // tests its own cells every 25 Hz tick (HYPOTHESIS: the classic collision test of a zero-velocity missile).
        // Guided Arrow (22) performs its own target-locked MissileTracer unit collision inside GuidedArrowMotion.
        fx.unit_flight = if retail(skill) && skill == crate::classfx::amazon::GUIDED_ARROW {
            None
        } else {
            path_flight(state, &fx.report.missile_row, (fx.range_s * CLASSIC_HZ).round() as i32, &plan.skill_name, skill)
        };
        if let Some(flight) = fx.unit_flight.as_mut() {
            flight.set_caster_pierce(caster_other);
        }
        // A motion with committed path updates tests units per update.
        if let (Some(f), Some(steps)) = (fx.unit_flight.as_mut(), fx.motion.as_ref().and_then(|m| m.unit_steps())) {
            f.use_steps(steps);
        }
        fx.bind_flight_outcome(player_owner(caster_other), born_base_s);
        Ok(fx)
    }

    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        if let Some(m) = &self.table_motion {
            return m.path(t.min(self.range_s));
        }
        let t = self.hit_end_s.map_or(t, |end| t.min(end));
        self.motion.as_ref().map_or(([0.0; 3], self.dir), |m| m.path(t))
    }

    /// Tells the missile's other programs and what it would leave later.
    fn end_flight(&self, age_s: f32) {
        self.motion.as_ref().and_then(|m| m.flight()).inspect(|end| end.strike(age_s));
    }

    fn speed_at(&self, t: f32) -> f32 {
        self.table_motion.as_ref().or(self.motion.as_ref()).map_or(0.0, |m| m.speed_at(t))
    }

    /// Emitter offset from the unit at missile age `t` (TrackReleasePoint hypothesis or the entity offset).
    fn emitter(&self, t: f32) -> [f32; 3] {
        match self.track {
            Some((tt, rel)) => {
                let w = (t / tt).min(1.0);
                std::array::from_fn(|j| w * self.offset[j] + (1.0 - w) * rel[j])
            }
            None => self.offset,
        }
    }

    /// Host step at host time `now` (s): one 60 Hz tick per elapsed 1/60 s since the release (at most 8 per frame).
    pub fn step_at(&mut self, view: &M4, now: f64) -> Result<()> {
        self.step_projected(view, None, now)
    }

    /// Sample an equipment effect for its original Standard model before the particle select.
    pub(crate) fn step_for_standard_stage(&mut self, view: &M4, now: f64) -> Result<()> {
        if self.standard_stage_at != Some(now) {
            self.step_at(view, now)?;
            self.standard_stage_at = Some(now);
        }
        Ok(())
    }

    fn particle_view(&self, view: &M4) -> d2r_particles::pvm::runtime::ViewInput {
        let local_view = mat(&translate(self.anchor), view);
        #[allow(unused_mut)]
        let mut particle_view = crate::classfx::paladin_aura::particle_view(self.report.class_skill, &self.key, local_view);
        // The gleam program reads the optical camera too (unit_overlay::gleam_optical).
        #[cfg(feature = "map-viewer")]
        if crate::world_frame::unit_overlay::gleam_optical(&self.key) {
            for row in particle_view.view.chunks_exact_mut(4) {
                row[2] = -row[2];
            }
        }
        // The wereform morph reads the optical camera.
        if super::castapi::druid::optical_view(&self.key) {
            for row in particle_view.view.chunks_exact_mut(4) {
                row[2] = -row[2];
            }
        }
        particle_view
    }

    fn is_persistent(&self) -> bool {
        self.range_s >= 1e30
    }

    pub(crate) fn tick_cull_eligible(&self) -> bool {
        if !self.is_persistent()
            || self.late.is_some()
            || self.held_since.is_some() && self.report.live_ticks == 0
            || self.catch_up
            || self.report.finished
            || self.report.ended_by_cast
            || self.unit_flight.is_some()
            || self.table_motion.is_some()
            || self.secondary_of.is_some()
            || self.curse_area.is_some()
            || self.bone_spear.is_some()
            || self.nova_follow.is_some()
            || self.fire_cast.is_some()
        {
            return false;
        }
        #[cfg(feature = "map-viewer")]
        if self.has_hammer_body112() {
            return false;
        }
        if let Some(m) = &self.motion
            && (!m.tick_cull_safe()
                || m.speed_at(0.0) != 0.0
                || m.end_s().is_some()
                || m.range_end().is_some()
                || m.live_range_s().is_some())
        {
            return false;
        }
        (self.overlay && self.equipment)
            || (self.report.missile_row.is_empty() && self.report.class_skill.is_none())
    }

    pub(crate) fn light_exempt_radius(&self) -> Option<f32> {
        (self.light && self.effect.has_light_renderers()).then(|| {
            self.active_light_range
                .max(self.effect.static_light_range)
                .max(super::native_particles::LIGHT_EXEMPT_RADIUS)
        })
    }

    fn cull_world_pos(&self) -> [f32; 3] {
        if let Some(m) = &self.motion {
            let age = self.report.live_ticks.saturating_sub(1) as f32 / 60.0;
            let (disp, _) = m.path(age);
            return std::array::from_fn(|j| self.anchor[j] + disp[j] + self.offset[j]);
        }
        self.position
    }

    pub(crate) fn should_tick_in_frustum(&self, frustum: &super::Frustum) -> bool {
        if !self.tick_cull_eligible() {
            return true;
        }
        let pos = self.cull_world_pos();
        if frustum.contains_point_radius(pos, CAST_TICK_CULL_MARGIN) {
            return true;
        }
        if let Some(r) = self.light_exempt_radius()
            && frustum.contains_point_radius(pos, r)
        {
            return true;
        }
        false
    }

    fn sync_outcome_born(&self) {
        let Some(start) = self.start else { return };
        let born = start + f64::from(self.release_delay_s);
        if let Some(flight) = self.unit_flight.as_ref() {
            flight.update_outcome_born(born);
        }
        if let Some(motion) = self.motion.as_ref() {
            motion.update_outcome_born(born);
        }
    }

    fn cull_offscreen(&mut self, now: f64) {
        self.culled = true;
        self.frames.clear();
        if self.start.is_none() {
            self.start = Some(now);
            self.sync_outcome_born();
        }
    }

    fn prepare_reentry(&mut self, now: f64) {
        if !self.culled {
            return;
        }
        self.culled = false;
        self.needs_repack = self.report.live_ticks > 0;
        if self.is_persistent() {
            let cap = CAST_REENTRY_CATCH_UP.max(1);
            if let Some(start) = self.start {
                let elapsed = (now - start) as f32 - self.release_delay_s;
                let (last, _) = ticks_due(elapsed, self.report.live_ticks);
                if last.saturating_sub(self.report.live_ticks) > cap {
                    let target_last = self.report.live_ticks + cap;
                    self.start = Some(now - ((target_last - 1) as f64 / 60.0 + f64::from(self.release_delay_s)));
                    self.sync_outcome_born();
                }
            }
        }
    }

    fn step_projected(&mut self, view: &M4, projection: Option<&M4>, now: f64) -> Result<()> {
        self.step_projected_with(view, projection, now, true)
    }

    fn step_projected_with(&mut self, view: &M4, projection: Option<&M4>, now: f64, allow_parallel: bool) -> Result<()> {
        if self.report.finished {
            return Ok(());
        }
        let prev_start = self.start;
        self.prepare_reentry(now);
        // A contact found in the frame in which this one started still takes it back.
        if self.motion.as_ref().is_some_and(|m| m.gone()) {
            self.report.finished = true;
            return Ok(());
        }
        #[cfg(feature = "map-viewer")]
        if self.revealed_missile.as_ref().is_some_and(|reveal| !reveal.in_scope()) {
            self.report.finished = true;
            return Ok(());
        }
        #[cfg(feature = "map-viewer")]
        if let Some(reveal) = &self.revealed_missile
            && let Some(stop) = reveal.stop_age(std::time::Instant::now(), self.report.live_ticks)
        {
            if self.report.live_ticks == 0 {
                self.report.finished = true;
                return Ok(());
            }
            self.range_s = self.range_s.min(stop);
        }
        if self.report.ended_by_cast {
            // Soft stop from the next tick (the after-Range run-out below ends it).
            self.range_s = self.range_s.min(self.report.live_ticks as f32 / 60.0);
            self.running_for_life |= !self.overlay;
        }
        if !self.first_use_ready(now)? {
            if self.start != prev_start {
                self.sync_outcome_born();
            }
            return Ok(());
        }
        let start = *self.start.get_or_insert(now);
        if self.start != prev_start {
            self.sync_outcome_born();
        }
        let elapsed = (now - start) as f32 - self.release_delay_s;
        if elapsed < 0.0 {
            if let Some(flight) = self.unit_flight.as_mut() {
                watch_targets(flight, -elapsed);
            }
            if let Some(hostile) = self.hostile.as_mut() {
                hostile.wait(-elapsed);
            }
            return Ok(());
        }
        let first = self.report.live_ticks;
        let fixed_steps = self.curse_area.is_some() || self.bone_spear.is_some();
        let (last, clipped, stride) = if super::castspawn::slow() && !fixed_steps && !self.catch_up { slow_ticks_due(elapsed, first) } else { let (last, clipped) = ticks_due(elapsed, first); (last, clipped, 1) };
        if clipped {
            self.report.clipped_frames += 1;
            if !self.catch_up && self.report.clipped_frames == 1 && self.report.missile.0 == 0 {
                println!("906 cast {} catch-up cap: more than {MAX_TICKS_PER_FRAME} ticks due in one frame, the effect runs behind the viewer clock (AUTHORED cap)", self.report.skill);
            }
            // Drop unplayed stall time beyond the catch-up cap instead of replaying
            // the backlog at 8 ticks/frame (up to 16x real-time) across subsequent visible frames.
            // An effect whose program arrived late catches up with its path instead.
            if !self.catch_up && super::castspawn::clock_clamp_on() && last > 0 {
                let clamped = now - ((last - 1) as f64 / 60.0 + f64::from(self.release_delay_s));
                self.start = Some(clamped);
                self.sync_outcome_born();
            }
        }
        self.catch_up &= clipped;
        if last <= first {
            let repack_reentry = self.needs_repack && self.frames.is_empty() && first > 0 && !self.turn_hidden();
            let ribbon_check = !repack_reentry
                && !self.frames.is_empty()
                && self.curse_area.is_none()
                && self.effect.has_view_aligned_ribbon();
            if repack_reentry || ribbon_check {
                let pv = self.curse_area.is_none().then(|| self.particle_view(view));
                let needs_pack = repack_reentry || pv.is_some_and(|p| p.camera().0 != self.inst.view_camera());
                if needs_pack {
                    if let Some(p) = pv {
                        self.inst.set_view(p);
                    }
                    let pack_par = allow_parallel
                        && super::native_particles::parallel_pack::indexed_parallel_on()
                        && super::native_particles::parallel_pack::on()
                        && crate::workers::steal_on();
                    self.frames = self.effect.frames_indexed_with(&self.inst, pack_par)?;
                    if let Some(m) = self.motion.as_ref() {
                        let t = first.saturating_sub(1) as f32 / 60.0;
                        m.frames_indexed(t, &mut self.frames);
                    }
                    self.needs_repack = false;
                }
            }
            return Ok(());
        }
        let t0 = std::time::Instant::now();
        if let Some(CurseAreaFx::Pending(profile)) = self.curse_area.as_ref() {
            let projection = projection.ok_or_else(|| bad("curse area needs the current world projection"))?;
            let emit_world = std::array::from_fn(|i| self.anchor[i] + self.offset[i]);
            let instance_id = self.serial - CAST_SERIAL_BASE + 1;
            let (owner, runtime) = super::castapi::curse_area::AreaOwner::new(
                self.effect.program.clone(), profile, 1, instance_id, emit_world,
                self.range_s * CLASSIC_HZ, view, projection,
            ).map_err(|error| bad(error.0))?;
            self.inst = runtime;
            self.curse_area = Some(CurseAreaFx::Live(Box::new(owner)));
        }
        if let Some(motion) = &self.motion {
            motion.advance_to(((last - 1) as f32 / 60.).min(self.range_s));
        }
        // A nova ring missile
        // keeps its centre on the moving caster; the hit tracer moves with it before this frame's tests.
        if let Some((nf, _, avatar)) = self.nova_follow.as_mut() {
            if let Some(root) = crate::runcast::avatar_cast_root(*avatar) {
                let (anchor, shift) = nf.step(root);
                self.anchor = anchor;
                if self.report.missile.0 == 0 {
                    if let Some(line) = nf.trace_due(&self.report.skill, self.report.live_ticks, anchor) {
                        println!("{line}");
                    }
                }
                if let Some(f) = self.unit_flight.as_mut() {
                    f.shift_q16(shift);
                }
            }
        }
        if !self.report.finished && let Some(hostile) = self.hostile.as_mut() {
            let age = ((last - 1) as f32 / 60.0).min(self.range_s);
            if let Some(end) = hostile.advance(age, start + f64::from(self.release_delay_s), now).filter(|end| *end < self.range_s) {
                (self.range_s, self.hit_end_s, self.running_for_life) = (end, Some(end), true);
                self.end_flight(end);
                self.hostile = None;
            }
        }
        // Missile vs unit up to the last tick due now; a removing hit ends the missile at its hit
        // tick exactly like a wall contact (soft stop below; hit effect + hit event through the host queue).
        if let Some(mut f) = self.unit_flight.take() {
            if !f.done && !self.report.finished {
                let spawn_frame = ((start + self.release_delay_s as f64) * CLASSIC_HZ as f64).floor().max(0.0) as u64;
                let age = (last - 1) as f32 / 60.0;
                let pos = |a: f32| {
                    let (s, _) = self.path(a.min(self.range_s));
                    [self.anchor[0] + s[0], self.anchor[1] + s[1], self.anchor[2] + s[2]]
                };
                static CONTACT_TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
                let probe = f.skill_id == crate::classfx::fire_bolt::ID
                    && f.row.name == crate::classfx::fire_bolt::MISSILE
                    && self.other.is_none()
                    && crate::map_player_hit::server_owned_resources()
                    && *CONTACT_TRACE.get_or_init(|| std::env::var("D2R_CLIENT_FIRE_BOLT_CONTACT_TRACE").is_ok_and(|v| v == "1"));
                let previous_tick = f.ticks;
                let mut steps = Vec::new();
                let strikes = if crate::map_player_hit::server_owned_resources()
                    && sched::client_missile_hit_fx()
                {
                    let mut ext = ExternalVisualUnits::snapshot();
                    f.advance_observed(age, spawn_frame, &mut ext, &pos, probe.then_some(&mut steps))
                } else {
                    crate::map_units::with_units(|reg| {
                        f.advance_observed(age, spawn_frame, reg, &pos, probe.then_some(&mut steps))
                    })
                };
                if probe && (previous_tick != f.ticks || first == 0) {
                    if let Some(at) = f.tracer_position() {
                        trace_firebolt_contact(self.serial, f.ticks, at, f.tracer_end(), &steps);
                    }
                }
                for st in strikes {
                    if st.removed && st.age_s <= self.range_s {
                        self.range_s = self.range_s.min(st.age_s);
                        self.hit_end_s = Some(st.age_s);
                        self.running_for_life = true;
                    }
                    if st.removed {
                        self.end_flight(st.age_s);
                    }
                    let outcome = match (f.skill_id, st.dealt) {
                        (crate::classfx::holy_bolt::ID, true) => "magic damage resolved",
                        (_, true) => "took 1 damage",
                        (_, false) => "no damage",
                    };
                    self.report.policies.push(format!("unit hit: tick {} unit {} {outcome} (damage {}, removed {})", st.tick, st.unit, st.damaged, st.removed));
                    if st.hit.client_dispatch {
                        super::hitend::push_unit_hit(super::hitend::UnitHitEvent { skill_id: f.skill_id, skill: f.skill.clone(), missile: f.row.name.clone(), dir: if f.cast.is_some() { self.path(st.age_s).1 } else { self.dir }, strike: st, cast: f.cast.clone() });
                    }
                }
            }
            self.unit_flight = Some(f);
        }
        // Once the caster moved, a following nova's wall end comes from its live tracer.
        if let (Some((nf, full, _)), Some(f)) = (self.nova_follow.as_ref(), self.unit_flight.as_ref()) {
            if nf.moved {
                (self.range_s, self.running_for_life) = crate::runcast::nova_wall_range(f.tracer_end(), *full, CLASSIC_HZ);
            }
        }
        // A motion that traces its missile again every game frame sets the moving life.
        if let Some(r) = self.motion.as_ref().and_then(|m| m.live_range_s()) {
            self.range_s = r;
            self.running_for_life = true;
        }
        // A monster missile ends where its flight ended (character, barrier): soft stop as a unit hit.
        if let Some(end) = self.motion.as_ref().and_then(|m| m.end_s()) {
            if end < self.range_s {
                self.range_s = end;
                self.running_for_life = true;
            }
        }
        // A life that its owner ended early (a Hydra head ended by the server's DEATH) ends its range there.
        if let Some(end) = self.motion.as_ref().and_then(|m| m.range_end()) {
            self.range_s = self.range_s.min(end.max(0.0));
        }
        // The caster overlay is attached to the caster root (D2R_OVERLAY_FOLLOW=0 off);
        // The overlay turns with the unit root (D2R_OVERLAY_TURN=0 off).
        // An equipment effect is placed by its unit's item entity (motion), not the caster root.
        // The fire_cast_2 rule picks the overlay anchor (overlay_anchor = the caster root otherwise).
        // Another player's overlay follows and turns with that unit's root by the same rules.
        let (root, dir) = match self.other {
            Some(id) => player_caster::other_follow(id, self.fire_cast.as_ref(), self.anchor),
            None => (Some(crate::runcast::overlay_anchor(self.fire_cast.as_ref(), self.anchor)), crate::runcast::follow_dir()),
        };
        (self.anchor, self.dir) = caster_follow(self.overlay, self.equipment, (self.anchor, self.dir), root, dir);
        if self.curse_area.is_none() {
            let particle_view = self.particle_view(view);
            self.inst.set_view(particle_view);
        }
        let warp = d2r_game::teleport_rules::teleported();
        let owner_teleporting = super::castapi::casteronly::owner_warp_bit(
            warp && self.other.is_none(),
            self.motion.as_ref().is_some_and(|m| m.warps_with_player()),
            self.overlay,
            self.equipment,
            crate::runcast::follow().is_some(),
            super::castapi::casteronly::tele_overlay_bit_on(),
        );
        let max_pool_w = if allow_parallel && crate::workers::steal_on() {
            crate::workers::cores().saturating_sub(1).clamp(1, STEP_WORKERS).min(crate::workers::capacity() + 1)
        } else {
            1
        };
        let pool_run = |want: usize, work: &(dyn Fn() + Sync)| {
            let n = want.min(max_pool_w).max(1);
            let _ = crate::workers::steal(n, work);
        };
        let mut last_disp = [0.0f32; 3];
        let mut have_last_disp = false;
        for k in (first..last).step_by(stride) {
            let step_s = stride.min(last - k) as f32 / 60.0;
            if let Some(CurseAreaFx::Live(owner)) = self.curse_area.as_mut() {
                let projection = projection.ok_or_else(|| bad("curse area needs the current world projection"))?;
                owner.tick(&mut self.inst, view, projection).map_err(|error| bad(error.0))?;
                continue;
            }
            let t = k as f32 / 60.0;
            let moving = t < self.range_s;
            let (s, d) = self.path(t);
            last_disp = s;
            have_last_disp = true;
            let v = self.speed_at(t);
            let o = self.emitter(t);
            let q = self.motion.as_ref().and_then(|m| m.rotation_at(t)).unwrap_or_else(|| heading_quat(d));
            let velocity = if moving { d.map(|c| c * v) } else { [0.0; 3] };
            let owner_t = std::array::from_fn(|j| s[j] + o[j]);
            if let Some(spear) = self.bone_spear.as_mut() {
                let projection = projection.ok_or_else(|| bad("Bone Spear needs the current world projection"))?;
                let view = mat(&translate(self.anchor), view);
                let pose = d2r_particles::pvm::native_host::Pose { t: owner_t, q };
                let scene_start = start + f64::from(self.release_delay_s);
                spear.tick(&mut self.inst, pose, velocity, self.range_s, scene_start, &view, projection)
                    .map_err(|error| bad(error.0))?;
                continue;
            }
            self.inst.set_owner_velocity(velocity);
            self.inst.set_owner_pose(owner_t, q);
            if self.inst.cfg.scene_collider.is_some()
                && let Some(gy) = self.motion.as_ref().and_then(|m| m.ground_y())
            {
                self.inst.set_scene_collider(Some(
                    d2r_particles::pvm::SceneCollider::GroundPlane {
                        ground_y: gy - self.anchor[1],
                    },
                ));
            }
            let jumped = self.local_trail.take_jump();
            self.inst.set_teleported(warp || jumped);
            self.inst.set_owner_teleporting(owner_teleporting || jumped);
            for (name, at, v) in &self.host_ints {
                if *at <= t {
                    self.inst.set_host_int(name, *v).map_err(|e| bad(format!("{}: {}", self.key, e.0)))?;
                }
            }
            // A host int that the motion sets at this age (a Hydra head's server-mode state).
            if let Some((name, v)) = self.motion.as_ref().and_then(|m| m.host_int_at(t)) {
                self.inst.set_host_int(name, v).map_err(|e| bad(format!("{}: {}", self.key, e.0)))?;
            }
            // A host float that the motion sets at this age (e.g. `__a_WarlockEffectValue`).
            if let Some((name, v)) = self.motion.as_ref().and_then(|m| m.host_float_at(t)) {
                self.inst.set_host_float(name, v).map_err(|e| bad(format!("{}: {}", self.key, e.0)))?;
            }
            // SpawnVFXConnected target bone (`__a_TargetBone`) rewritten every tick.
            if let Some((name, v, ty)) = self.motion.as_ref().and_then(|m| m.host_float3_at(t)) {
                self.inst.set_host_float3(name, v, ty).map_err(|e| bad(format!("{}: {}", self.key, e.0)))?;
            }
            if self.overlay && self.hit_end_s.is_none() {
                self.inst.set_effect_running(t < self.range_s);
            } else if self.running_for_life && t >= self.range_s && !self.inst.is_stopped() {
                // The missile ends at its hit tick (soft stop; wins over the missile clock).
                self.inst.stop_effect();
            }
            let tick_res = if max_pool_w > 1 && self.inst.has_large_parallel_layer() {
                self.inst.tick_frame_with_pool(step_s, &pool_run)
            } else {
                self.inst.tick_frame(step_s)
            };
            tick_res.map_err(|e| bad(format!("{}: {}", self.key, e.0)))?;
        }
        if self.light && self.effect.has_light_renderers() {
            self.active_light_range = self.effect.max_live_light_range(&self.inst);
        }
        let t_ticked = t0.elapsed().as_secs_f64() * 1e3;
        self.report.tick_ms += t_ticked;
        let t = (last - 1) as f32 / 60.0;
        let s = if have_last_disp { last_disp } else { self.path(t).0 };
        let o = self.emitter(t);
        self.position = std::array::from_fn(|j| self.anchor[j] + s[j] + o[j]);
        if self.turn_hidden() && t <= self.range_s {
            self.frames.clear();
        } else {
            let pack_par = allow_parallel
                && super::native_particles::parallel_pack::indexed_parallel_on()
                && super::native_particles::parallel_pack::on()
                && crate::workers::steal_on();
            self.frames = self.effect.frames_indexed_with(&self.inst, pack_par)?;
            if let Some(m) = self.motion.as_ref() {
                m.frames_indexed(t, &mut self.frames);
            }
        }
        self.needs_repack = false;
        if !self.effect.direct_pvm {
            record_guard(&self.effect, &self.inst, &self.key);
        }
        self.report.frames_ms += t0.elapsed().as_secs_f64() * 1e3 - t_ticked;
        let drawn = self.frames.iter().filter(|(_, f)| f.sample[304..308] != [0; 4]).count();
        self.report.drawn_max = self.report.drawn_max.max(drawn);
        self.report.live_ticks = last;
        self.report.simulate_ms += t0.elapsed().as_secs_f64() * 1e3;
        if self.hide_at_end && t + 1e-6 >= self.range_s {
            // Reference Frozen Orb: hidden after its life (fixture sampling rule), no after-Range ticking.
            self.report.finished = true;
            self.frames.clear();
        }
        // The receiver's live liquid particles keep the cast shown (their records are not packed).
        let liquid = drawn == 0 && t > self.range_s && super::liquid::live(&self.key, &self.inst);
        // A live routed decal particle keeps the cast shown (decals are not packed records).
        let decal = drawn == 0 && t > self.range_s && !liquid && super::cast_decals::live(&self.key, &self.effect, &self.inst);
        let light = drawn == 0 && t > self.range_s && !liquid && !decal && self.light && crate::map_particle_lights::live(&self.key, &self.effect, &self.inst);
        if t > self.range_s && ((drawn == 0 && !liquid && !decal && !light) || t > self.range_s + AFTER_RANGE_CAP_S) {
            self.report.finished = true;
            self.frames.clear();
        }
        Ok(())
    }

    /// The live program instance for the particle light path while this missile
    /// is shown: (program key, bound effect, instance, draw world = translate(anchor)). None
    /// before the first step and once finished or hidden (the light goes with the missile).
    pub fn light_input(&self) -> Option<(&str, &NativeEffect, &EffectInstance, M4)> {
        (self.light && !self.report.finished && self.report.live_ticks > 0 && !self.turn_hidden()
            && (!self.frames.is_empty() || self.effect.has_light_renderers())
            && !late_bind::undrawable(&self.key))
            .then(|| (self.key.as_str(), &*self.effect, &self.inst, translate(self.light_anchor())))
    }

    /// The live instance for the cast liquid receiver while this cast is shown:
    /// (program key, instance, draw world = the `draw` world: translate(anchor), the identity for a strict area owner).
    pub fn liquid_input(&self) -> Option<(&str, &EffectInstance, M4)> {
        // A liquid-only program packs zero records, so its frames stay empty: shown = ticked and not finished
        // (aura-turn 1212: and not hidden by its owner or the aura turn).
        (!self.report.finished && !self.culled && self.report.live_ticks > 0 && !self.turn_hidden())
            .then(|| (self.key.as_str(), &self.inst, if self.curse_area.is_some() { translate([0.; 3]) } else { translate(self.anchor) }))
    }

    /// The live instance for the stencil mask mesh receiver while this cast is shown.
    pub fn stencil_input(&self) -> Option<(&str, &EffectInstance, M4)> {
        self.liquid_input()
    }

    /// The live instance for the terrain decal receiver while this cast is shown:
    /// (program key, bound effect, instance, draw world as `liquid_input`, cast serial).
    pub fn decal_input(&self) -> Option<(&str, &NativeEffect, &EffectInstance, M4, u64)> {
        // aura-turn 1212: a hidden cast (owner hide or aura turn) is not shown, so it gives no decal either.
        (!self.report.finished && !self.culled && self.report.live_ticks > 0 && !self.turn_hidden()).then(|| {
            let world = if self.curse_area.is_some() { translate([0.; 3]) } else { translate(self.anchor) };
            (self.key.as_str(), &*self.effect, &self.inst, world, self.serial)
        })
    }

    /// An aura's point lights take the presented-root rebase of its drawn layers
    /// (`aura_draw_position`) when every light layer is owner-attached; else the tick anchor.
    fn light_anchor(&self) -> [f32; 3] {
        let (Some(skill), Some((_, _, delta))) = (self.report.aura, self.aura_draw_position()) else {
            return self.anchor;
        };
        let layers: Vec<usize> = crate::map_particle_lights::cached_renderers(&self.key, &self.effect)
            .map(|r| r.iter().map(|l| l.layer).collect())
            .unwrap_or_default();
        if crate::classfx::paladin_aura::lights_follow_owner(skill, &self.key, &layers) {
            std::array::from_fn(|axis| self.anchor[axis] + delta[axis])
        } else {
            self.anchor
        }
    }

    #[cfg(feature = "map-viewer")]
    pub fn has_hammer_body112(&self) -> bool {
        !self.report.finished && (self.effect.hammer_body112.is_some() || self.effect.standard_bodies.is_some())
    }

    /// The hammer body and every Standard model body of this cast
    /// (`map_particles::standard_body`), each pose relative to the anchor as the hammer body.
    #[cfg(feature = "map-viewer")]
    pub fn standard_bodies(&self) -> Vec<(&'static str, M4)> {
        let mut out: Vec<_> = self.hammer_body112().into_iter().collect();
        if let (false, Some(b)) = (self.report.finished, self.effect.standard_bodies.as_ref()) {
            out.extend(b.poses(&self.inst).into_iter().map(|(path, row)| {
                let local = mat(&mat(&super::scale(row.scale), &super::rotation(row.rot)), &translate(row.pos));
                (path, mat(&local, &translate(self.anchor)))
            }));
        }
        out
    }

    /// The opaque model follows the same live pose and anchor as the particle mesh.
    #[cfg(feature = "map-viewer")]
    pub fn hammer_body112(&self) -> Option<(&'static str, M4)> {
        if self.report.finished {
            return None;
        }
        let row = self.effect.hammer_body112.as_ref()?.row(&self.inst);
        if !row.enabled || !row.pos.iter().chain(&row.rot).chain(&row.scale).all(|x| x.is_finite()) {
            return None;
        }
        let local = mat(&mat(&super::scale(row.scale), &super::rotation(row.rot)), &translate(row.pos));
        Some((crate::classfx::blessed_hammer::BODY_LOD0, mat(&local, &translate(self.anchor))))
    }

    pub(super) fn ground_layer_behind_player(&self, serial: u64, record: usize) -> bool {
        self.serial == serial && self.effect.configs.get(record).is_some_and(|cfg| {
            crate::classfx::paladin_aura::behind_caster(self.report.class_skill, &self.key, cfg.layer)
                || (crate::classfx::paladin_aura::connected_depth_on()
                    && crate::classfx::paladin_aura::behind_any_actor(&self.key, cfg.layer))
        })
    }

    pub fn is_live_ground_aura(&self) -> bool {
        !self.report.finished && crate::classfx::paladin_aura::ground_program(&self.key)
    }

    fn aura_draw_position(&self) -> Option<(&'static [usize], [f32; 3], [f32; 3])> {
        let layers = crate::classfx::paladin_aura::owner_attached_layers(self.report.aura?, &self.key);
        if layers.is_empty() || self.frames.is_empty() {
            return None;
        }
        // The actor advances every render frame. A render frame between particle
        // ticks can still reuse those packets, with the attached Position at the
        // current root. Use the sampled particle age for the original offset.
        let age = self.report.live_ticks.saturating_sub(1) as f32 / 60.0;
        let (motion, _) = self.path(age);
        let offset = self.emitter(age);
        let position = std::array::from_fn(|axis| self.anchor[axis] + motion[axis] + offset[axis]);
        let delta = std::array::from_fn(|axis| position[axis] - self.position[axis]);
        (delta != [0.0; 3]).then_some((layers, position, delta))
    }

    /// This frame's instance and its drawn records.
    pub fn draw(&mut self, catalogue: &Catalogue) -> Option<Vec<(ParticleInstance, Vec<(usize, ParticleFrame)>)>> {
        let Some(effect) = catalogue.effects.get(&self.key) else {
            self.missing();
            return None;
        };
        let anchor_world = translate(self.anchor);
        // A held shrine buff overlay attached to a
        // moving actor (`self.overlay && self.equipment`) advances its actor pose every render frame while its
        // particle sim ticks at 60 Hz. Shift the draw world by the sub-tick residual `(current_position - self.position)`
        // (same formula as `aura_draw_position`) so the overhead shrine icon glides smoothly with the drawn hero at
        // 120+ FPS instead of stalling on alternating frames. Off: `D2R_SHRINE_HOLD_SMOOTH=0`.
        #[cfg(feature = "map-viewer")]
        let hold_rebase = if self.overlay
            && self.equipment
            && self.curse_area.is_none()
            && !self.frames.is_empty()
            && crate::world_frame::unit_overlay::is_shrine_hold_program(&self.key)
            && sched::shrine_hold_smooth()
        {
            let age = self.report.live_ticks.saturating_sub(1) as f32 / 60.0;
            let (motion, _) = self.path(age);
            let offset = self.emitter(age);
            let position = std::array::from_fn(|axis| self.anchor[axis] + motion[axis] + offset[axis]);
            let delta = std::array::from_fn(|axis| position[axis] - self.position[axis]);
            (delta != [0.0; 3]).then_some((position, delta))
        } else {
            None
        };
        #[cfg(not(feature = "map-viewer"))]
        let hold_rebase: Option<([f32; 3], [f32; 3])> = None;
        // The strict area owner's packet positions already include world placement.
        let world = if self.curse_area.is_some() {
            translate([0.; 3])
        } else if let Some((_, delta)) = hold_rebase {
            translate(std::array::from_fn(|axis| self.anchor[axis] + delta[axis]))
        } else {
            anchor_world
        };
        let a = transform_bounds(&effect.bounds, &world);
        let b = transform_bounds(&effect.bounds, &translate(self.position));
        let mut world_bounds = [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2]), a[3].max(b[3]), a[4].max(b[4]), a[5].max(b[5])];
        if let Some((position, _)) = hold_rebase {
            let current = transform_bounds(&effect.bounds, &translate(position));
            for axis in 0..3 {
                world_bounds[axis] = world_bounds[axis].min(current[axis]);
                world_bounds[axis + 3] = world_bounds[axis + 3].max(current[axis + 3]);
            }
        }
        let aura_draw = self.aura_draw_position();
        if let Some((_, position, _)) = aura_draw {
            let current = transform_bounds(&effect.bounds, &translate(position));
            for axis in 0..3 {
                world_bounds[axis] = world_bounds[axis].min(current[axis]);
                world_bounds[axis + 3] = world_bounds[axis + 3].max(current[axis + 3]);
            }
        }
        let inst = ParticleInstance { serial: self.serial, window: (0, 0), key: self.key.clone(), world, spawned: 0.0, entity_id: self.serial - CAST_SERIAL_BASE, source: format!("{} {} (cast)", self.report.skill, if self.overlay { "overlay" } else if self.motion.is_some() { "cast unit" } else { "cast missile" }), owner: None, world_bounds };
        let mut recs: Vec<(usize, ParticleFrame)> = self.frames.iter().filter(|(_, f)| f.sample[304..308] != [0; 4]).cloned().collect();
        let before = recs.len();
        recs.retain(|(_, f)| !super::diablo::degenerate_plane5(f) || super::flare::kept(f)); // The verified zero-Axis0 flash plane is drawn (D2R_FLARE_PLANE=0 off)
        self.report.degenerate_plane5_withheld += before - recs.len();
        super::castapi::state::ice_iso(&self.key, self.serial, &|r| self.effect.configs.get(r).map(|c| c.layer), &mut recs);
        super::castapi::druid::draw_omit(&self.key, &|r| self.effect.configs.get(r).map(|c| (c.layer, c.renderer)), &mut recs);
        if let Some((layers, _, delta)) = aura_draw {
            for (record, frame) in &mut recs {
                if layers.contains(&self.effect.configs[*record].layer) {
                    crate::classfx::paladin_aura::translate_draw_position(frame, delta);
                }
            }
        }
        if let Some(skill) = self.report.aura.filter(|_| crate::classfx::paladin_aura::trace_on()) {
            let age = self.report.live_ticks.saturating_sub(1) as f32 / 60.0;
            let (motion, _) = self.path(age);
            let root: [f32; 3] = std::array::from_fn(|axis| self.anchor[axis] + motion[axis]);
            let attached = crate::classfx::paladin_aura::owner_attached_layers(skill, &self.key);
            let light = self.light.then(|| self.light_anchor());
            let drawn = recs.iter().map(|(r, f)| (self.effect.configs[*r].layer, f));
            println!("{}", crate::classfx::paladin_aura::trace_line(skill, self.report.live_ticks as u64, self.anchor, root, light, attached, drawn));
        }
        // fire_cast_2 while the caster moved: the glowing-ground records are drawn
        // by a second instance at the cast start (D2R_FIRE_CAST_FOLLOW=0 off). Standing: one instance, as before.
        let mut out = Vec::with_capacity(2);
        if let Some(fc) = self.fire_cast.as_mut().filter(|f| f.ground_apart(self.anchor)) {
            let (ground, spiral): (Vec<_>, Vec<_>) = recs.into_iter().partition(|(r, _)| fc.ground.get(*r).copied().unwrap_or(false));
            if let Some(line) = fc.trace_due(&self.report.skill, self.report.live_ticks, self.anchor, spiral.len(), ground.len()) {
                println!("{line}");
            }
            let gworld = translate(fc.anchor0);
            let ginst = ParticleInstance { serial: self.serial + crate::runcast::FIRE_CAST_GROUND_SERIAL, world: gworld, world_bounds: transform_bounds(&effect.bounds, &gworld), source: format!("{} overlay glowing ground (cast, runcast)", self.report.skill), ..inst.clone() };
            out.push((inst, spiral));
            out.push((ginst, ground));
        } else {
            out.extend(self.copies.iter().map(|&(serial, offset)| (copied(&inst, serial, offset), recs.clone())));
            out.push((inst, recs));
        }
        Some(out)
    }
}

/// `inst` drawn once more, `offset` away.
fn copied(inst: &ParticleInstance, serial: u64, offset: [f32; 3]) -> ParticleInstance {
    let world_bounds = std::array::from_fn(|i| inst.world_bounds[i] + offset[i % 3]);
    ParticleInstance { serial, entity_id: serial - CAST_SERIAL_BASE, world: mat(&inst.world, &translate(offset)), world_bounds, ..inst.clone() }
}

/// castapi: what a skill's `spawn` sees of the cast `c` (release point from the cast clip, release bone offset).
/// Unit direction from the caster toward the target in the floor plane (+Z when the target is at the caster).
fn facing_of(c: &PendingCast) -> [f32; 3] {
    let (dx, dz) = (c.target[0] - c.origin[0], c.target[2] - c.origin[2]);
    let l = (dx * dx + dz * dz).sqrt();
    if l > 1e-6 { [dx / l, 0.0, dz / l] } else { [0.0, 0.0, 1.0] }
}

/// The installed missiles.txt row `missile` (loaded with the cast plans), for hosts outside
/// cast (diablo's DiabFire ring).
pub fn missile_row(missile: &str) -> Option<MissileRow> {
    static FOUND: RowCache = RowCache::new();
    let t = Option::as_ref(&*STATE.lock().ok()?)?.missiles.clone()?;
    FOUND.find(&t, missile)
}

/// The rows already searched in one loaded missiles.txt: a cast asks for the same row once per missile.
struct RowCache(std::sync::Mutex<(Option<Arc<d2r_game::skills::Tsv>>, BTreeMap<String, Option<MissileRow>>)>);

impl RowCache {
    const fn new() -> Self {
        Self(std::sync::Mutex::new((None, BTreeMap::new())))
    }

    fn find(&self, table: &Arc<d2r_game::skills::Tsv>, missile: &str) -> Option<MissileRow> {
        let mut cache = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !cache.0.as_ref().is_some_and(|t| Arc::ptr_eq(t, table)) {
            *cache = (Some(table.clone()), BTreeMap::new());
        }
        if let Some(row) = cache.1.get(missile) {
            return row.clone();
        }
        let row = MissileRow::find(table, missile);
        cache.1.insert(missile.to_owned(), row.clone());
        row
    }
}

#[cfg(test)]
mod slow_step_tests {
    use super::*;

    #[test]
    fn slow_frames_run_every_due_tick_in_few_steps() {
        assert_eq!(slow_ticks_due(0.5, 1), (31, false, 8));
        for (elapsed, done) in [(0.1, 0), (0.35, 4), (1.0, 7), (2.0, 200)] {
            let (last, _, stride) = slow_ticks_due(elapsed, done);
            assert!((done..last).step_by(stride).count() <= SLOW_STEPS);
            assert_eq!(last, ticks_due(elapsed, last.max(done)).0.max(done));
        }
    }
}

#[cfg(test)]
mod row_cache_tests {
    use super::*;

    #[test]
    fn a_found_row_is_kept_until_another_table_is_loaded() {
        let table = |vel: i32| Arc::new(d2r_game::skills::Tsv::parse(format!("Missile\tVel\nbolt\t{vel}\n").as_bytes()));
        let (cache, slow, fast) = (RowCache::new(), table(8), table(20));
        for (t, vel) in [(&slow, 8), (&slow, 8), (&fast, 20), (&slow, 8)] {
            assert_eq!(cache.find(t, "bolt").map(|row| row.vel), Some(vel));
            assert!(cache.find(t, "other").is_none());
        }
    }
}

/// hitend: a path unit flight for missile row `missile` (None without the row, the switch or a unit test).
fn path_flight(state: &State, missile: &str, life_frames: i32, skill: &str, skill_id: u32) -> Option<Box<super::hitend::UnitFlight>> {
    if !super::hitend::units_on(skill_id) || missile.is_empty()
        || crate::classfx::skip_generic_contacts(skill_id, missile)
    {
        return None;
    }
    let row = super::castapi::miasma::policy(skill_id).contact_row(state.missiles.as_deref(), missile)?;
    let hit_withheld = !(crate::map_player_hit::server_owned_resources()
        && std::env::var("D2R_CLIENT_MISSILE_HIT_FX").map_or(true, |v| v.trim() != "0"))
        && crate::classfx::unsupported_hit(skill_id, row.srv_hit_func);
    if row.collide_type == 0 || hit_withheld {
        return None;
    }
    Some(Box::new(super::hitend::UnitFlight::path(Arc::new(row), life_frames, skill, skill_id)))
}

/// The contact of each straight missile from `origin` along `dirs` (floor-plane unit vectors).
/// Start = the caster position in Q16; aim = trunc(4096 x dir) per axis (the reference orb aim rounding).
pub fn trace_dirs(grid: &CollisionGrid, row: &MissileRow, origin: [f32; 3], dirs: &[[f32; 3]]) -> Vec<Contact> {
    let start = world_to_q16(origin[0], origin[2]);
    dirs.iter().map(|d| trace(grid, row, start, [(d[0] as f64 * 4096.0).trunc() as i64, (d[2] as f64 * 4096.0).trunc() as i64], UnknownPolicy::Block, None)).collect()
}

/// Moving time of a missile: the contact time at a wall (never past the Range), else the Range.
pub fn wall_range_s(contact: Option<&Contact>, range_s: f32) -> f32 {
    match contact {
        Some(k) if k.end.kind() == EndKind::Barrier => (k.time_s() as f32).min(range_s),
        _ => range_s,
    }
}

// `caster` = the local avatar or another player's unit.
fn cast_context(state: &State, caster: &Caster, c: &PendingCast, plan: &MissilePlan) -> Result<super::castapi::CastInput> {
    crate::classfx::double_throw::set_context_caster(caster.other);
    if let Some(release) = caster.item_release() {
        let yaw = caster.yaw();
        return Ok(super::castapi::CastInput {
            origin: c.origin, target: c.target, facing: [yaw.sin(), 0.0, yaw.cos()],
            release, release_rel: None, clip: String::new(), clip_s: 0.0,
            caster: plan.caster.clone(), grid: super::castapi::collision(),
        });
    }
    let entry_clip = caster.clip()?;
    if entry_clip.is_none() && crate::classfx::is_aura(c.skill) {
        let yaw = caster.yaw();
        return Ok(super::castapi::CastInput {
            origin: c.origin,
            target: c.target,
            facing: [yaw.sin(), 0.0, yaw.cos()],
            release: Release { time: 0.0, bone: String::new(), offset: [0.0; 3] },
            release_rel: None,
            clip: String::new(),
            clip_s: 0.0,
            caster: None,
            grid: super::castapi::collision(),
        });
    }
    let clip = entry_clip.ok_or_else(|| bad("cast clip UNRESOLVED (release point)"))?;
    let clip_s = caster.clip_duration(&clip)?;
    // A Diablo cast takes its release from the skill's AnimData row (diabskills).
    let release = match super::castapi::diabskills::diablo_release(c.avatar, c.skill) {
        Some((r, _)) => r,
        // Throw (2) has no class; its clip's release comes from the class files.
        None if c.skill == crate::classfx::throw::ID => {
            crate::classfx::throw::set_context_caster(caster.other);
            match crate::classfx::throw::release(state.timelines.as_ref(), &clip) {
                Some((release, note)) => {
                    println!("906 throw: {note}");
                    release
                }
                None => {
                    println!("906 throw: {clip} names no AnimationReleasePoint in the class timelines: the throw is created at the clip start (UNRESOLVED)");
                    Release { time: 0.0, bone: String::new(), offset: [0.0; 3] }
                }
            }
        }
        None => {
            let class = crate::classfx::timelines(c.skill);
            let timelines = class.as_deref().or(state.timelines.as_ref()).ok_or_else(|| bad("release points WITHHELD"))?;
            match clip_release(timelines, &clip) {
                Ok(release) => release,
                // A Double Throw clip has one release point per hand; the cast starts at the first.
                Err(_) if crate::classfx::double_throw::first_release(c.skill, timelines, &clip).is_some() => {
                    crate::classfx::double_throw::first_release(c.skill, timelines, &clip).expect("checked by the guard")
                }
                Err(error) if error.ends_with(": no AnimationReleasePoint") => {
                    let (release, source) = crate::classfx::state_action(c.skill, &clip, clip_s).ok_or_else(|| bad(error))?;
                    println!("906 classes state action skill {}: {source}", c.skill);
                    release
                }
                Err(error) => return Err(bad(error)),
            }
        }
    };
    if caster.other.is_none()
        && let Some(actor) = caster.actor
    {
        super::castapi::diabclip::capture(c.avatar, c.skill, actor.set(), actor.yaw(), actor.at(), &clip, actor.sequence(&crate::map_avatar::sequence_name(c.skill))); // Clip fx bone tracks
    }
    // The release bone at its time through the caster transform.
    let release_rel = (|| -> Option<[f32; 3]> {
        let bone = caster.actor?.set().bone_index(&release.bone)?;
        let p = caster.release_point(&clip, release.time.min(clip_s), bone).ok()?;
        Some([p[0] - c.origin[0], p[1] - c.origin[1], p[2] - c.origin[2]])
    })();
    // Double Throw releases one weapon per hand; each hand's release bone at its own release time.
    if c.skill == crate::classfx::double_throw::ID
        && let Some(set) = caster.actor.map(|a| a.set())
    {
        let class = crate::classfx::timelines(c.skill);
        let hands = class.as_deref().or(state.timelines.as_ref()).map(|t| crate::classfx::double_throw::hand_releases(c.skill, t, &clip)).unwrap_or_default();
        let rels = hands.iter().map(|r| {
            let bone = set.bone_index(&r.bone)?;
            let p = caster.release_point(&clip, r.time.min(clip_s), bone).ok()?;
            Some([p[0] - c.origin[0], p[1] - c.origin[1], p[2] - c.origin[2]])
        }).collect();
        crate::classfx::double_throw::set_hand_rels(rels);
    }
    let (dx, dz) = (c.target[0] - c.origin[0], c.target[2] - c.origin[2]);
    let l = (dx * dx + dz * dz).sqrt();
    let facing = if l > 1e-6 { [dx / l, 0.0, dz / l] } else { [0.0, 0.0, 1.0] };
    Ok(super::castapi::CastInput { origin: c.origin, target: c.target, facing, release, release_rel, clip, clip_s, caster: plan.caster.clone(), grid: super::castapi::collision() })
}

/// Holy Bolt spirals [created, retained] by the original overlay admission since start.
pub fn holy_bolt_overlay_counts() -> [u64; 2] {
    holy_bolt_overlay::counts()
}

fn caster_fx(state: &mut State, plan: &MissilePlan, c: &PendingCast, owner: Option<u32>, life_s: f32, clip: &str, count: usize) -> Result<Vec<CastFx>> {
    let Some(caster) = plan.caster.as_ref() else { return Ok(Vec::new()) };
    let started = holy_bolt_overlay::start_for(owner, plan.skill, caster, life_s, |life| {
        let aim = [c.origin, c.target];
        let Some(layers) = plan.subs.iter().find(|sub| sub.role == SubRole::Caster) else {
            return Ok(caster_fx_at(state, plan, aim, life, clip, count)?.map(|fx| vec![fx]));
        };
        let mut out = Vec::new();
        for vfx in &layers.plan.programs {
            let cp = CasterPlan {
                program: vfx.program.clone(), offset: vfx.offset, hard_kill_on_destroy: vfx.hard_kill,
                ..caster.clone()
            };
            let mut fx = caster_layer(state, plan, &cp, vfx.scale, aim, life, clip, count)?;
            fx.hide_at_end = vfx.hard_kill;
            out.push(fx);
        }
        Ok(Some(out))
    })?;
    Ok(started.unwrap_or_default())
}

fn caster_fx_at(state: &mut State, plan: &MissilePlan, aim: [[f32; 3]; 2], life_s: f32, stage: &str, count: usize) -> Result<Option<CastFx>> {
    let Some(cp) = plan.caster.as_ref() else { return Ok(None) };
    caster_layer(state, plan, cp, 1.0, aim, life_s, stage, count).map(Some)
}

fn caster_layer(state: &mut State, plan: &MissilePlan, cp: &CasterPlan, scale: f32,
    [origin, target]: [[f32; 3]; 2], life_s: f32, stage: &str, count: usize) -> Result<CastFx> {
    let bound = state.ensure_effect(&cp.program).map_err(|e| bad(format!("caster {e}")))?;
    let facing = {
        let (dx, dz) = (target[0] - origin[0], target[2] - origin[2]);
        let l = (dx * dx + dz * dz).sqrt();
        if l > 1e-6 { [dx / l, 0.0, dz / l] } else { [0.0, 0.0, 1.0] }
    };
    let n = CAST_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let cfg = InstanceConfig { owner_scale: scale, seed: SeedPolicy::Native { root_word: root_word_policy(&cp.program, n) }, slot_rule: SlotRule::Native, effect_id: 1 + (n % 1_000_000) as i32, native_axes: true, ..Default::default() };
    let (effect, inst, late) = late_bind::instance(bound, move |e| new_instance(e.program.clone(), cfg).map_err(|e| bad(e.0)))?;
    let first = state.announced.insert(cp.program.clone());
    let mut policies = if plan.skill == crate::classes::BIND_DEMON {
        vec![
            format!("caster overlay: skills.txt prgoverlay {} -> {} -> {} (SOURCE)", cp.overlay, cp.definition, cp.program),
            format!("one instance following the caster after the admitted opening; effect.isRunning for {life_s} s (installed overlay frame count on the viewer's classic clock)"),
        ]
    } else {
        vec![
            format!("caster overlay: skills.txt castoverlay {} -> {} -> {} (SOURCE)", cp.overlay, cp.definition, cp.program),
            format!("placement: one instance at the caster root from the cast start, entity offset {:?}, owner rotation = the caster facing toward the target (reference fire projectile cast layer: actor world, identity transform PORT)", cp.offset),
            format!("timing: effect.isRunning true for the cast clip {stage} ({life_s} s, the reference cast stage 0 .. cast end PORT), then false; hardKillOnDestroy {}: born particles finish (reference Ice Blast correction / Frost Nova notes PORT; owner destroy = isRunning false HYPOTHESIS), at most {AFTER_RANGE_CAP_S} s after the clip (AUTHORED)", cp.hard_kill_on_destroy),
        ]
    };
    policies.push(crate::runcast::follow_policy());
    policies.push("light: the program's own Light layers (light1124 hook)".into());
    let report = CastReport { skill: format!("{} caster", plan.skill_name), program: cp.program.clone(), origin, dir: facing, release: None, policies, first, missile: (count, count), ..Default::default() };
    let active_light_range = effect.static_light_range;
    let mut fx = CastFx {
        effect,
        key: cp.program.clone(),
        inst,
        anchor: origin,
        dir: facing,
        table_motion: None, secondary_of: None,
        range_s: life_s,
        offset: cp.offset,
        track: None,
        release_delay_s: 0.0,
        start: None,
        position: origin,
        frames: Vec::new(),
        serial: CAST_SERIAL_BASE + n % (CAST_SERIAL_BASE - 1),
        overlay: true,
        equipment: false,
        #[cfg(feature = "map-viewer")]
        revealed_missile: None,
        standard_stage_at: None,
        motion: None,
        running_for_life: false,
        hide_at_end: false,
        light: true,
        host_ints: Vec::new(),
        unit_flight: None,
                nova_follow: None, hit_end_s: None, hostile: None, local_trail: LocalTrail::default(),
                other: None,
            fire_cast: None,
            curse_area: None,
            copies: Vec::new(),
            bone_spear: None,
            culled: false,
            needs_repack: false,
            active_light_range,
            late,
            held_since: None,
            catch_up: false,
        report,
    };
    // fire_cast_2: the spiral follows, the glowing ground stays at the cast start.
    fx.then(move |fx| {
        fx.fire_cast = crate::runcast::fire_cast(&fx.key, &fx.effect, origin);
        fx.report.policies.extend(fx.fire_cast.as_ref().map(crate::runcast::fire_cast_policy));
        Ok(())
    })?;
    Ok(fx)
}

/// The live gameplay configuration for a missile's particle program.
/// The caller supplies the seed word and instance sequence.
pub fn missile_instance_config(root_word: u32, sequence: u64, range_frames: f32) -> InstanceConfig {
    InstanceConfig {
        seed: SeedPolicy::Native { root_word },
        slot_rule: SlotRule::Native,
        effect_id: 1 + (sequence % 1_000_000) as i32,
        missile_frames: Some((range_frames, CLASSIC_HZ)),
        native_axes: true,
        ..Default::default()
    }
}

/// A live instance of a cast program. Programs that call the probe host functions (`xform_w2l` /
/// `dxformdt_w2l` masked forms; vfx_fire_cast_1) run under a probe host with only the two history flags
/// those functions read (mask 107 history rows built live from the owner poses, equal birth); the skull_capture
/// orientation / identity / scene-hit flags stay off (the skull_capture source-orientation rule refuses the fire
/// caster's input). The reference casters were played from captures, so this live profile is HYPOTHESIS.
pub fn new_instance(program: Arc<d2r_particles::pvm::EffectProgram>, cfg: InstanceConfig) -> std::result::Result<EffectInstance, d2r_particles::pvm::runtime::RuntimeError> {
    let probe = !program.probe_host_functions.is_empty() || crate::world_host::object_state::program_uses_dxformdt_l2w(&program);
    crate::prepared::packaging::render_instance(program, cfg, probe)
}

/// Classic table offset (x, y) as a world direction: x -> world x, y -> world z (diablo `ring_dir`).
#[allow(dead_code)]
fn offset_dir(x: i32, y: i32) -> [f32; 3] {
    let (x, z) = (x as f32, y as f32);
    let l = (x * x + z * z).sqrt();
    [x / l, 0.0, z / l]
}

/// AUTHORED/UNRESOLVED: the spiral's first table index is |target subtile X % 64| of the parent
/// (MISSILE_GetTargetX), an absolute game coordinate the viewer does not have; index 0 is used.
pub const SPIRAL_FIRST_INDEX: usize = 0;

/// One fixed 25 Hz Frozen Orb record from the original client handlers. Q16 subtile positions before
/// and after the tick, Q12 direction before (`initial`) and after the handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrbTick {
    pub before: [i64; 2],
    pub after: [i64; 2],
    pub initial: [i64; 2],
    pub direction: [i64; 2],
}

/// One missile of the reference Frozen Orb: `sub` None = the orb, else the plan's sub index; birth tick after the
/// orb's release; the table vector it was created toward.
#[derive(Clone, Debug, PartialEq)]
pub struct OrbTrack {
    pub sub: Option<usize>,
    pub birth_tick: u32,
    pub vector: Option<[i32; 2]>,
    pub ticks: Vec<OrbTick>,
}

/// Launch cell centre of the reference fixture, (128.5, 128.5) subtiles in Q16: PLACEMENT FIXTURE.
/// The caster stands on a cell centre; the cell grid of the shard aims is relative to it.
pub const ORB_ROOT_Q16: i64 = 128 * 65536 + 32768;

/// Stored velocity ((Vel << 8) * 75 / 100, Missiles.cpp:127): 1920 / 3456 / 4608 for the three rows (Frozen Orb fixture).
pub(crate) fn stored_vel(vel: i32) -> i64 {
    ((vel as i64) << 8) * 75 / 100
}

/// Distance travelled (world units) after each 25 Hz path update 0 ..= Range of a missile with `Accel`
/// (D2MOO PathMisc.cpp:1164 velocity update, Missiles.cpp:281): before each update the counter counts up; on the
/// 5th the stored velocity takes `Accel` (clamped to [0, MaxVel << 8]; MaxVel = Vel here), then the step is
/// stored velocity / 2048 world units (4608 -> 2.25). The internal Frost Nova trace
/// is 2.25 x4, 1.76171875 x5, 1.2734375 x5 = 24.17578125. Empty when `Accel` is 0 (constant speed).
pub fn tick_distances(plan: &MissilePlan) -> Vec<f32> {
    tick_distances_at(plan, plan.vel)
}

/// [`tick_distances`] for a missile created with velocity `vel` (a client do function's velocity
/// override, as Nova-type do func 25 passes `Vel + VelLev * lvl / 8 + cltcalc1`; redivivus D2Client `SkillsSor.cpp`
/// `Skills_CltDoFunc_Nova`, `Unit/Missile.cpp` override `<< 8` then `* 75 / 100`). The creation does not clamp; the
/// `Accel` step clamps to `MaxVel << 8` (= `plan.vel << 8` where callers admit `MaxVel == Vel`).
pub fn tick_distances_at(plan: &MissilePlan, vel: i32) -> Vec<f32> {
    if plan.accel == 0 {
        return Vec::new();
    }
    let max = (plan.vel as i64) << 8;
    let (mut v, mut counter, mut d) = (stored_vel(vel), 0, 0f64);
    let mut out = vec![0f32];
    for _ in 0..plan.range_frames as usize {
        counter += 1;
        if counter >= 5 {
            v = (v + plan.accel as i64).clamp(0, max);
            counter = 0;
        }
        d += v as f64 / 2048.0;
        out.push(d as f32);
    }
    out
}

/// Original path aim (Frozen Orb flight and terminal traces): toward the Q16 centre of (current integer cell + vector) from
/// the fractional position, unit vector x 4096 truncated (all 78 fixture aims).
pub(crate) fn aim_q12(pos: [i64; 2], v: [i32; 2]) -> [i64; 2] {
    let c: [f64; 2] = std::array::from_fn(|k| (((pos[k] >> 16) + v[k] as i64) * 65536 + 32768 - pos[k]) as f64);
    let l = (c[0] * c[0] + c[1] * c[1]).sqrt();
    std::array::from_fn(|k| (c[k] / l * 4096.0).trunc() as i64)
}

/// Native normal step per 25 Hz tick: floor(direction Q12 x stored velocity / 256) in Q16 (all 1180 fixture steps).
pub(crate) fn step_q16(d: [i64; 2], vel: i64) -> [i64; 2] {
    std::array::from_fn(|k| (d[k] * vel).div_euclid(256))
}

pub(crate) fn straight(origin: [i64; 2], d: [i64; 2], vel: i64, n: usize) -> Vec<OrbTick> {
    let mut pos = origin;
    (0..n)
        .map(|_| {
            let s = step_q16(d, vel);
            let after = [pos[0] + s[0], pos[1] + s[1]];
            let r = OrbTick { before: pos, after, initial: d, direction: d };
            pos = after;
            r
        })
        .collect()
}

/// Q16 subtile position relative to `origin` in world units: x -> world x, y -> world z, 2 world units per subtile.
pub fn q16_world(q: [i64; 2], origin: [i64; 2]) -> [f32; 3] {
    [((q[0] - origin[0]) as f64 / 65536.0 * 2.0) as f32, 0.0, ((q[1] - origin[1]) as f64 / 65536.0 * 2.0) as f32]
}

/// Q12 direction as a unit world direction (x -> x, y -> z).
pub fn q12_world(d: [i64; 2]) -> [f32; 3] {
    let (x, z) = (d[0] as f64, d[1] as f64);
    let l = (x * x + z * z).sqrt().max(1e-9);
    [(x / l) as f32, 0.0, (z / l) as f32]
}

/// Frozen Orb ports an internal Python trajectory script based on records produced by the original client handlers.
/// The orb travels straight along the cast (`dir`, Q12 truncated; HOST POLICY: the
/// fixture's [0, 30] target lies on the cast line), one flight shard per orb tick at the tick's start position
/// toward the absolute table entry (index 0, + Param2), and at the orb's end every sHitPar1-th entry as a terminal
/// shard that turns ((x - y) / 2, (x + y) / 2) and re-aims at elapsed e < Param1 with e % Param2 == 0 (0, 2, 4),
/// the first turn before its first step. All positions in Q16 subtiles from the launch cell centre.
pub fn orb_tracks(plan: &MissilePlan, dir: [f32; 3]) -> Vec<OrbTrack> {
    let (rx, ry) = (&super::diablo::RING_X, &super::diablo::RING_Y);
    let root = [ORB_ROOT_Q16; 2];
    let d0 = [(dir[0] as f64 * 4096.0).trunc() as i64, (dir[2] as f64 * 4096.0).trunc() as i64];
    let range = plan.range_frames as i32;
    let main = straight(root, d0, stored_vel(plan.vel), range.max(0) as usize);
    let mut out = vec![OrbTrack { sub: None, birth_tick: 0, vector: None, ticks: main.clone() }];
    for (si, sp) in plan.subs.iter().enumerate() {
        let vel = stored_vel(sp.plan.vel);
        let n = sp.plan.range_frames as usize;
        match sp.role {
            SubRole::Spiral { every, step } => {
                let mut index = SPIRAL_FIRST_INDEX;
                for k in 0..range {
                    if (range - k) % every.max(1) != 0 {
                        continue;
                    }
                    let v = [rx[index], ry[index]];
                    let o = main[k as usize].before;
                    out.push(OrbTrack { sub: Some(si), birth_tick: k as u32, vector: Some(v), ticks: straight(o, aim_q12(o, v), vel, n) });
                    index = (index as i32 + step).rem_euclid(64) as usize;
                }
            }
            SubRole::EndRing { every, turn } => {
                let o = main.last().map_or(root, |r| r.after);
                for i in (0..64).step_by(every.max(1) as usize) {
                    let mut v = [rx[i], ry[i]];
                    let (mut pos, mut d) = (o, aim_q12(o, v));
                    let mut ticks = Vec::with_capacity(n);
                    for e in 0..n as i32 {
                        let initial = d;
                        if let Some((p1, p2)) = turn {
                            if e < p1 && e % p2.max(1) == 0 {
                                v = [(v[0] - v[1]) / 2, (v[0] + v[1]) / 2];
                                d = aim_q12(pos, v);
                            }
                        }
                        let s = step_q16(d, vel);
                        let after = [pos[0] + s[0], pos[1] + s[1]];
                        ticks.push(OrbTick { before: pos, after, initial, direction: d });
                        pos = after;
                    }
                    out.push(OrbTrack { sub: Some(si), birth_tick: range as u32, vector: Some([rx[i], ry[i]]), ticks });
                }
            }
            SubRole::Unit | SubRole::WallHit | SubRole::Caster => {}
        }
    }
    out
}

/// Fixture sample rule at age `a` s after the missile's birth: tick k = floor(a x 25), linear
/// between that tick's before / after; the birth sample (a < 1e-6) faces the creation aim, later samples the tick's
/// direction; None outside the life (hidden). Returns (displacement from the birth position, unit direction).
pub fn orb_sample(ticks: &[OrbTick], age: f32) -> Option<([f32; 3], [f32; 3])> {
    let a = age as f64;
    let dur = ticks.len() as f64 / CLASSIC_HZ as f64;
    if ticks.is_empty() || a < 0.0 || a >= dur {
        return None;
    }
    let k = ((a * CLASSIC_HZ as f64 + 1e-7).floor() as usize).min(ticks.len() - 1);
    let u = (a * CLASSIC_HZ as f64 - k as f64).clamp(0.0, 1.0);
    let r = &ticks[k];
    let o = ticks[0].before;
    let p: [f64; 2] = std::array::from_fn(|j| (r.before[j] as f64 + u * (r.after[j] - r.before[j]) as f64 - o[j] as f64) / 65536.0 * 2.0);
    let d = if a < 1e-6 { ticks[0].initial } else { r.direction };
    Some(([p[0] as f32, 0.0, p[1] as f32], q12_world(d)))
}

fn sub_policy(plan: &MissilePlan, tracks: &[OrbTrack]) -> String {
    let mut parts = vec!["port of the internal Frozen Orb trajectory script (original client handler records): fixed 25 Hz Q16 records, aim at the centre of (cell + vector), native step floor(dir x vel / 256), caster on a cell centre (PLACEMENT FIXTURE), 60 Hz linear interpolation, each missile hidden after its life, orb without TrackReleasePoint (fixture)".to_string()];
    for (si, sp) in plan.subs.iter().enumerate() {
        let n = tracks.iter().filter(|s| s.sub == Some(si)).count();
        parts.push(match sp.role {
            SubRole::Spiral { every, step } => format!("{n} {} while it flies (pSrvDoFunc 15 MISSMODE_SrvDo15_FrozenOrb, MissMode.cpp:1259: every {every} frame(s), table index step {step}; first index {SPIRAL_FIRST_INDEX} as the reference fixture, the original uses |target subtile X % 64| UNRESOLVED; one shard per orb tick 0 .. Range-1 at the tick's start position, as the fixture)", sp.plan.missile),
            SubRole::EndRing { every, turn } => format!("{n} {} at its Range (pSrvHitFunc 29 MISSMODE_SrvHit29_FrozenOrb, MissMode.cpp:3515, AlwaysExplode; every {every}th table entry){}", sp.plan.missile, turn.map_or(String::new(), |(a, b)| format!(", each turning (x, y) -> ((x - y) / 2, (x + y) / 2) and re-aiming at elapsed e < {a} with e % {b} == 0 (pSrvDoFunc 16, MissMode.cpp:1312; the classic getter returns elapsed frames; terminal turn43)"))),
            SubRole::Unit => format!("{} placed by the skill (castapi)", sp.plan.missile),
            SubRole::Caster => format!("{} on the caster", sp.plan.missile),
            SubRole::WallHit => format!("{} at a wall contact (collide)", sp.plan.missile),
        });
    }
    format!("sub-missiles: {}; created with the parent cast, started at their spawn time; TrackReleasePoint not applied to them; D2R equivalence UNVERIFIED", parts.join("; "))
}

/// Host: play a cast taken from the actor side (`take_casts`). One console line either way.
pub fn attach(s: &mut ParticleStreamer, repo: &Path, avatars: &Avatars, c: &PendingCast) {
    attach_press(s, repo, avatars, c, None);
}

pub fn attach_actor_cast(
    s: &mut ParticleStreamer, repo: &Path, avatars: &Avatars, c: &PendingCast, action_stamp: Option<u64>,
) {
    let action_stamp = if crate::classfx::uses_actor_release(c.skill) {
        if avatars.active() != c.avatar || action_stamp.is_none() || avatars.active_actor().action_stamp() != action_stamp
            || !clock(f64::NAN).is_finite()
        {
            return abandoned_actor_release(c, action_stamp);
        }
        action_stamp
    } else {
        None
    };
    attach_press(s, repo, avatars, c, action_stamp);
}

fn abandoned_actor_release(cast: &PendingCast, action_stamp: Option<u64>) {
    if crate::classfx::sweep_on() {
        println!("906 cast skill {} cancelled before its accepted actor action {:?} released", cast.skill, action_stamp);
    }
}

fn attach_press(
    s: &mut ParticleStreamer, repo: &Path, avatars: &Avatars, c: &PendingCast, action_stamp: Option<u64>,
) {
    // A run + cast press builds its caster overlay now and its missile plan at the release tick.
    let now = clock(f64::NAN);
    let part = if now.is_finite() {
        let part = crate::runcast::part_at_press(c);
        if crate::classfx::action_projectile_class(c.skill).is_some() {
            // These projectiles and their one mana payment wait for the source action even from idle.
            crate::runcast::Part::Press
        } else {
            part
        }
    } else {
        crate::runcast::Part::All
    };
    attach_stamped_part(s, repo, &Caster::avatar(avatars, c), c, part, now, action_stamp);
}

// Viewer hook (scene `set_player`, after this tick's `attach` calls): the run + casts whose release
/// tick is due build their main missile plan from the caster root of this tick.
pub fn release_due(s: &mut ParticleStreamer, repo: &Path, avatars: &Avatars) {
    let now = clock(f64::NAN);
    if !now.is_finite() {
        return;
    }
    let action_of = |id| {
        if id != avatars.active() {
            return None;
        }
        let actor = avatars.active_actor();
        actor.action_stamp().zip(actor.action_time())
    };
    let releases = crate::runcast::due_with_actions(
        now, action_of, |id| avatars.actor(id).at(), abandoned_actor_release,
    );
    for (w, c, part) in releases {
        if w.action_stamp.is_some() && !crate::classfx::uses_actor_release(c.skill) {
            abandoned_actor_release(&c, w.action_stamp);
            continue;
        }
        if let Some(class) = crate::classfx::action_projectile_class(c.skill) {
            let clip = avatars.skills(c.avatar).iter().find(|entry| entry.id == c.skill && entry.class == class)
                .and_then(|entry| entry.clip.as_ref().map(|(_, clip)| clip.as_str()));
            if avatars.active() != c.avatar || clip.is_none() || avatars.active_actor().action() != clip {
                continue;
            }
        }
        let caster = Caster::avatar(avatars, &c);
        println!("{}", crate::runcast::release_line(&caster.name, &w, &c, &part));
        attach_part(s, repo, &caster, &c, part, now);
    }
}

// `caster` = the local avatar or another player's unit (`attach_other`).
fn attach_part(s: &mut ParticleStreamer, repo: &Path, caster: &Caster, c: &PendingCast, part: crate::runcast::Part, now: f64) {
    attach_stamped_part(s, repo, caster, c, part, now, None);
}

fn publish_cast_life(owner: super::castapi::CastOwner, life: super::castapi::LifeEvent) {
    if life.skill == crate::classfx::warlock_eldritch::MIASMA_CHAINS
        && life.missile == "miasmachains"
        && !matches!(owner, super::castapi::CastOwner::Avatar)
    {
        crate::classfx::warlock_eldritch::chain_maker_travel(&life);
    }
    super::castapi::push_life(life);
}

fn attach_stamped_part(
    s: &mut ParticleStreamer, repo: &Path, caster: &Caster, c: &PendingCast,
    part: crate::runcast::Part, now: f64, action_stamp: Option<u64>,
) {
    if let Err(e) = try_attach(s, repo, caster, c, part, now, action_stamp) {
        println!("906 skill {} effect WITHHELD ({e})", caster.name);
    }
}

pub fn attach_item(s: &mut ParticleStreamer, repo: &Path, caster: &Caster, c: &PendingCast) -> std::result::Result<(), String> {
    caster.with_item_rank(c.skill, |_| {
        try_attach(s, repo, caster, c, crate::runcast::Part::All, clock(f64::NAN), None)
    }).ok_or_else(|| "item effect requires a matching item caster".to_owned())?
}

fn try_attach(
    s: &mut ParticleStreamer, repo: &Path, caster: &Caster, c: &PendingCast,
    mut part: crate::runcast::Part, now: f64, action_stamp: Option<u64>,
) -> std::result::Result<(), String> {
    let name = caster.name.clone();
    #[cfg(feature = "map-viewer")]
    let pending = &mut s.armageddon_pending;
    #[cfg(not(feature = "map-viewer"))]
    let pending = &mut false;
    match CastFx::start_part_inner(repo, &s.catalogue, caster, c, &mut part, pending) {
        Ok(mut all) => {
            for f in all.iter_mut() {
                f.other = caster.other;
            }
            // A deferred press: the plan waits for the release tick; only the caster overlay is attached now.
            if let crate::runcast::Part::Deferred { release_s } = part {
                match caster.other {
                    // Another player's release tick waits in its own queue (`release_due_other`).
                    // The press time is the clip start: the pose may have joined the clip `joined` s in.
                    Some(id) => player_caster::wait(id, caster.owner().is_local(), c.clone(), now - caster.joined as f64, release_s, caster.clip.clone().ok().flatten().unwrap_or_default()),
                    None => crate::runcast::wait_for_action(c.clone(), now, release_s, action_stamp),
                }
                println!("906 cast {name} run + cast: missile plan at the release tick, {release_s:.3} s after the press");
                for cfx in all.iter().filter(|f| f.overlay) {
                    println!("906 cast {name} caster overlay {} at {:?}{}", cfx.key, cfx.anchor, if cfx.report.first { format!(" facing {:?}; {}", cfx.dir, cfx.report.policies.join("; ")) } else { " (policies as the first cast)".to_string() });
                }
                s.casts.extend(all);
                return Ok(());
            }
            let Some(fx) = all.first() else { return Ok(()) };
            let n = all.len();
            if fx.report.first {
                println!("906 cast {name} effect {} x{n} from {:?} dir {:?}; release {:?}; {}", fx.key, fx.anchor, fx.dir, fx.report.release, fx.report.policies.join("; "));
            } else {
                println!("906 cast {name} effect {} x{n} from {:?} dir {:?} (policies as the first cast)", fx.key, fx.anchor, fx.dir);
            }
            if !part.overlay() {
                // The release-tick build has no caster overlay (started at the press).
            } else if let Some(cfx) = all.iter().find(|f| f.overlay) {
                if cfx.report.first {
                    println!("906 cast {name} caster overlay {} at {:?} facing {:?}; {}", cfx.key, cfx.anchor, cfx.dir, cfx.report.policies.join("; "));
                } else {
                    println!("906 cast {name} caster overlay {} at {:?} (policies as the first cast)", cfx.key, cfx.anchor);
                }
            } else if let Ok(g) = STATE.lock() {
                if let Some(Some(Ok(p))) = Option::as_ref(&*g).map(|st| st.plans.get(&c.skill))
                    && p.caster.is_none()
                {
                    println!("906 cast {name} caster overlay WITHHELD ({})", p.caster_withheld.as_deref().unwrap_or("skills.txt names no castoverlay"));
                }
            }
            // Every missile unit of this cast (start, life, missiles.txt row) for TravelSound.
            // The row comes from the cast report (castpar `row`); a unit whose program names no plan row
            // carries the skill name there, which is not a missile row.
            for f in all.iter().filter(|f| !f.overlay && f.secondary_of.is_none() && f.report.aura.is_none()) {
                let missile = if f.report.missile_row == f.report.skill { String::new() } else { f.report.missile_row.clone() };
                crate::classfx::double_throw::push_travel(c.skill, caster.other, &missile, f.release_delay_s); // The local thrown weapon's TravelSound
                publish_cast_life(caster.owner(), super::castapi::LifeEvent { skill: c.skill, missile, program: f.key.clone(), after_cast_s: f.release_delay_s, life_s: f.range_s, world: f.anchor, live_end: f.motion.as_ref().is_some_and(|m| m.live_range_s().is_some()) });
            }
            // Frozen Armor ends its running state at the paid release, not at the press.
            let ends_now = crate::classfx::ends_running_now(c.skill, &part);
            if let Some(why) = super::castapi::lookup_skill(c.skill).and_then(|k| k.replaces_running()).filter(|_| ends_now) { // At the press only
                let skill = all[0].report.skill.trim_end_matches(" caster").to_string();
                // A Thunder Storm recast while the state is up keeps the running foot ring, its life to the refreshed state's end.
                let keep = super::castapi::casteronly::storm_recast(c.skill, now, all.iter().find_map(|f| f.report.release.as_ref().map(|r| r.time)).unwrap_or(0.0));
                for f in s.casts.iter_mut().filter(|f| f.other == caster.other && !f.report.finished && !f.report.ended_by_cast && keep.as_ref().is_some_and(|k| k.keeps(&f.report.program))) {
                    let k = keep.as_ref().unwrap();
                    f.range_s = k.life_s(f.start.unwrap_or(now), f.release_delay_s);
                    println!("906 cast {name} recast keeps the running foot ring {} (life to {:.2} s of unit age; {})", f.report.program, f.range_s, super::castapi::casteronly::STORM_RING_RULE);
                }
                // At a release build the running caster overlay is this cast's own (started at the press).
                let n = end_running(s.casts.iter_mut().filter(|f| f.other == caster.other && !keep.as_ref().is_some_and(|k| k.keeps(&f.report.program)) && !(part.release() && f.overlay)).map(|f| &mut f.report), &skill);
                if n > 0 {
                    println!("906 cast {name} recast ends {n} running instance(s) ({why})");
                }
            }
            // The cast also ends the running instances of `ends_other_running` skills.
            for (other, n) in end_others(s.casts.iter_mut().filter(|f| f.other == caster.other).map(|f| &mut f.report), &if ends_now { others_named(c.skill) } else { Vec::new() }) { // At the press only
                println!("906 cast {name} ends {n} running instance(s) of {other} (castapi ends_other_running)");
            }
            s.casts.extend(all);
            Ok(())
        }
        Err(e) => Err(format!("skill {name}: {e}")),
    }
}

/// Streamer block (map_particles `select`): step every cast, draw its records, drop finished casts.
/// Most 60 Hz program ticks one cast instance runs in one frame (AUTHORED catch-up cap: below 7.5 fps the
/// effect falls behind the viewer clock instead of stalling the frame; printed once per cast).
pub const MAX_TICKS_PER_FRAME: usize = 8;

/// Ticks to run this frame: every fixed 1/60 s tick due at effect age `elapsed` (tick k at k / 60 s, tick 0 at
/// age 0) after the `done` ticks already run, at most [`MAX_TICKS_PER_FRAME`]. Returns (last tick + 1, clipped).
pub fn ticks_due(elapsed: f32, done: usize) -> (usize, bool) {
    if elapsed < 0.0 {
        return (done, false);
    }
    let target = (elapsed * 60.0 + 1e-4).floor() as usize + 1;
    (target.min(done + MAX_TICKS_PER_FRAME), target > done + MAX_TICKS_PER_FRAME)
}

/// Most steps an effect takes in one frame while frames stay slow (AUTHORED).
const SLOW_STEPS: usize = 4;

/// [`ticks_due`] while frames stay slow: every tick due, in at most [`SLOW_STEPS`] steps of the returned number of ticks.
fn slow_ticks_due(elapsed: f32, done: usize) -> (usize, bool, usize) {
    let target = ((elapsed.max(0.0) * 60.0 + 1e-4).floor() as usize + 1).max(done);
    (target, false, (target - done).div_ceil(SLOW_STEPS).max(1))
}

/// The cast clock (s): the viewer's frame dt summed (wall time interactively; the fixed step under OFFLINE
/// recording and --script-dt). The cast effects step by it, so they play at the same speed at any frame rate.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CastClock {
    pub t: f64,
}
impl CastClock {
    pub fn advance(&mut self, dt: f32) {
        self.t += dt.max(0.0) as f64;
    }
}
/// None until the first [`advance_clock`] (headless proofs without a player keep the scene clock).
static CAST_CLOCK: Mutex<Option<CastClock>> = Mutex::new(None);

/// Advance the cast clock by this frame's dt.
pub fn advance_clock(dt: f32) {
    if let Ok(mut c) = CAST_CLOCK.lock() {
        c.get_or_insert_with(CastClock::default).advance(dt + super::castspawn::take_lost_s());
    }
}

/// The time the cast effects step by: the cast clock once the viewer advances it, else `scene_now` (frame / 60).
pub fn clock(scene_now: f64) -> f64 {
    CAST_CLOCK.lock().ok().and_then(|c| c.map(|c| c.t)).unwrap_or(scene_now)
}

/// Spawn when an instance ran its first tick, End when its
/// moving life (`range_s`: Range or the wall contact) is over or it finished; the live positions of the rest.
/// One running castapi ticker ([`super::castapi::CastSkill::ticker`]).
struct Ticking {
    skill: u32,
    /// The cast as the actor side handed it over (units created later go through `skill_unit`).
    pending: PendingCast,
    /// Skill name (console lines).
    name: String,
    avatar: AvatarId,
    /// Another player's ticker (no local root, no local held button).
    other: Option<u32>,
    plan: MissilePlan,
    cast: super::castapi::CastInput,
    ticker: Box<dyn super::castapi::CastTicker>,
    /// Cast-clock time of the cast frame (frame 0): the first `run_tickers` after the cast.
    start: Option<f64>,
    /// Last game frame run.
    done: u32,
    units: usize,
    caster_pos: [f32; 3],
    caster_active: bool,
    /// held: cast-clock time the button was first seen held (None while released).
    held_since: Option<f64>,
    clipped: bool,
}

/// Running tickers (frame thread only: `attach` adds, `select` runs them).
static TICKERS: Mutex<Vec<Ticking>> = Mutex::new(Vec::new());

/// Every running ticker is dropped now, as a recast
/// drops its skill's tickers. Returns their skill names.
pub fn clear_tickers() -> Vec<String> {
    TICKERS.lock().map(|mut l| l.drain(..).map(|t| t.name).collect()).unwrap_or_default()
}
/// The server ended the state of `skill` (connected client, d2r-client `state_fx`). Its
/// running instances end as a recast ends them ([`end_running`]: soft stop or cut by the program's
/// hardKillOnDestroy), its tickers are dropped, and for Thunder Storm (skill 57) the carried state clock goes down
/// (`casteronly::reset_run`). None when the skill has no plan or nothing of it ran.
pub fn end_state(s: &mut ParticleStreamer, skill: u32) -> Option<String> {
    // The local watcher lacks an assigned recipient. It must not end peer layers or caster overlays.
    if retail(skill) && (skill == 277 || skill == crate::classfx::ELDRITCH_BLAST
        || skill == psychic_ward::ID || Hex::from_skill(skill).is_some()
        || (skill == crate::classfx::bind_oath::CONSUME && crate::host_kind::cast_catalogue()))
    {
        return None;
    }
    use super::castapi::druid_state as ds;
    if retail(skill) && ds::state_skill(skill) {
        // A delayed local end cannot address the current activation. Connected
        // ends already arrived through the complete, owner-scoped state feed.
        if ds::connected() {
            return None;
        }
        return end_druid(s, ds::local()?, skill);
    }
    end_scoped_state(s, skill, None)
}

pub fn end_druid(s: &mut ParticleStreamer, player: u32, skill: u32) -> Option<String> {
    if !super::castapi::druid_state::state_skill(skill) {
        return None;
    }
    end_scoped_state(s, skill, Some(player))
}

fn end_scoped_state(s: &mut ParticleStreamer, skill: u32, owner: Option<u32>) -> Option<String> {
    let name = skill_names(&[skill]).pop();
    if owner.is_none() && name.is_none() {
        return None;
    }
    let matches = |id| owner.is_none() || id == owner;
    let tickers = TICKERS.lock().map_or(0, |mut l| {
        let before = l.len();
        l.retain(|t| t.skill != skill || !matches(t.other));
        before - l.len()
    });
    // The wind belongs to this activation. Already released rocks have their
    // own trajectories and keep flying when the state ends.
    if retail(skill) && skill == super::castapi::druid_state::HURRICANE {
        for fx in s.casts.iter_mut().filter(|f| matches(f.other) && f.report.class_skill == Some(skill) && !f.overlay) {
            fx.hard_kill();
        }
    }
    let name = name?;
    // The launched missiles of a mod's skill are units of their own: a released charge ends its state and still flies.
    let ends = |f: &CastFx| matches(f.other) && (retail(skill) || !f.equipment);
    let instances = end_running(s.casts.iter_mut().filter(|f| ends(f)).map(|f| &mut f.report), &name);
    let storm = retail(skill) && skill == 57 && super::castapi::casteronly::reset_run();
    (instances + tickers > 0 || storm).then(|| {
        format!("906 cast {name}: the server ended its state: {instances} running instance(s) and {tickers} ticker(s) ended{}", if storm { ", Thunder Storm state clock down" } else { "" })
    })
}

/// Running tickers (audit after the reset key).
pub fn tickers() -> usize {
    TICKERS.lock().map_or(0, |l| l.len())
}

/// Whether an Armageddon or Hurricane ticker is active so `ParticleStreamer::select`
/// enters `cast::select` even when `casts` is empty (no caster overlay or between meteors).
pub(super) fn druid_ticker_pending() -> bool {
    TICKERS.lock().is_ok_and(|l| l.iter().any(|t| super::castapi::druid_state::state_skill(t.skill)))
}
/// The plan skill names (cast labels) of `ids` (plans loaded at the viewer start).
pub fn skill_names(ids: &[u32]) -> Vec<String> {
    let Ok(g) = STATE.lock() else { return Vec::new() };
    let Some(st) = Option::as_ref(&*g) else { return Vec::new() };
    ids.iter().filter_map(|id| st.plans.get(id).and_then(|p| p.as_ref().ok()).map(|p| p.skill_name.clone())).collect()
}

/// After a successful cast start: the skill's ticker, if it has one. A recast of a `replaces_running` skill ends
/// that skill's running tickers first. A failure prints one line and leaves the cast as it is.
/// `start` = make the ticker now (see `runcast::ticker_now`); the
/// recast endings run at the press only (`part` not the release-tick build).
/// druid-recast 1212 (default ON; `D2R_DRUID_STATE_REFRESH=0` = the former stacking): a recast of Armageddon
/// (249) or Hurricane (250) ends the caster's running ticker of the same skill, so one state per caster makes units
/// (the new ticker restarts the tick phase, as the server's new active-state event does); the units already spawned
/// keep flying. SOURCE D2MOO 2eef3a65 `SKILLS_SrvDo124_Armageddon_Hurricane` (one stat list per state; a recast moves
/// its end and re-arms the timer) and states.txt (144 hurricane cltactivefunc 90, 145 armageddon srvactivefunc 146);
/// Live capture and module doc: [`super::castapi::druid_state`]. Before (cast-stability holds): every
/// recast added a ticker, about four of each ran at once in the heavy Druid rotation.
fn druid_state_refresh(skill: u32) -> bool {
    super::castapi::druid_state::refresh_on(skill)
}

/// Bind an already active state at the drawn root. There is no action clip
/// or future release marker to replay, including on entry halfway through.
pub fn bind_druid(player: u32, skill: u32) {
    bind_druid_state(player, skill, &mut false);
}

/// Scene owners can request CPU preparation for a newly confirmed state.
/// The state alone never authorizes emitting a rock.
#[cfg(feature = "map-viewer")]
pub fn bind_druid_in_scene(streamer: &mut ParticleStreamer, player: u32, skill: u32) {
    bind_druid_state(player, skill, &mut streamer.armageddon_pending);
}

fn bind_druid_state(player: u32, skill: u32, _pending: &mut bool) {
    use super::castapi::druid_state as ds;
    if !ds::state_skill(skill) || !ds::held(player, skill) {
        return;
    }
    let Ok(mut list) = TICKERS.lock() else { return };
    if list.iter().any(|t| t.skill == skill && t.other == Some(player)) {
        return;
    }
    let Some(origin) = player_caster::other_root_pos(player) else { return };
    let Some(k) = super::castapi::lookup_skill(skill).filter(|k| !k.turned_off() && k.withheld().is_none()) else { return };
    let Ok(guard) = STATE.lock() else { return };
    let Some(Ok(plan)) = guard.as_ref().and_then(|state| state.plans.get(&skill)).cloned() else { return };
    let avatar = AvatarId::Sorceress; // other uses the non-Diablo path
    let pending = PendingCast { avatar, skill, origin, target: origin, release_delay_s: 0.0 };
    let cast = druid_context(origin);
    let Some(ticker) = k.ticker(&plan, &cast) else { return };
    #[cfg(feature = "map-viewer")]
    if skill == super::castapi::druid::ARMAGEDDON && ds::no_pending_rock(player) {
        let bound = guard.as_ref().and_then(|state| state.effects.get(&plan.program));
        *_pending |= super::standard_body::rock_ahead::bound(&plan.program, bound.map(Arc::as_ref));
    }
    ds::trace_active(player, skill, "start", format_args!("root={origin:?}"));
    list.push(Ticking {
        skill, pending, name: plan.skill_name.clone(), avatar, other: Some(player),
        plan, cast, ticker, start: None, done: 0, units: 0, caster_pos: origin,
        caster_active: true, held_since: None, clipped: false,
    });
}

pub(crate) fn druid_context(origin: [f32; 3]) -> super::castapi::CastInput {
    super::castapi::CastInput {
        origin, target: origin, facing: [0.0, 0.0, 1.0],
        release: Release { time: 0.0, bone: String::new(), offset: [0.0; 3] },
        release_rel: None, clip: String::new(), clip_s: 0.0, caster: None, grid: None,
    }
}

pub fn reset_druid() {
    use super::castapi::druid_state as ds;
    if let Ok(mut list) = TICKERS.lock() {
        list.retain(|t| !ds::state_skill(t.skill) || t.other.is_none());
    }
    ds::reset();
}

fn start_ticker(caster: &Caster, c: &PendingCast, part: &crate::runcast::Part, start: bool, _pending: &mut bool) {
    use super::castapi::druid_state as ds;
    // Keep cast poses and overlays. A press or a replay (including a refused
    // recast) must neither start nor reset the confirmed emitter.
    if ds::state_skill(c.skill) && ds::connected() {
        return;
    }
    let Some(k) = super::castapi::lookup_skill(c.skill) else { return };
    #[cfg(feature = "map-viewer")]
    let mut preload = false;
    let made = (|| -> std::result::Result<Option<Ticking>, String> {
        if !start {
            return Ok(None);
        }
        let mut guard = STATE.lock().map_err(|_| "cast state poisoned".to_string())?;
        let state = Option::as_mut(&mut *guard).ok_or("cast effects not loaded")?;
        let Some(Ok(plan)) = state.plans.get(&c.skill).cloned() else { return Ok(None) };
        let mut cast = cast_context(state, caster, c, &plan).map_err(|e| e.to_string())?;
        cast.release.time = ticker_release(c, cast.release.time, part);
        #[cfg(feature = "map-viewer")]
        if c.skill == super::castapi::druid::ARMAGEDDON && !k.turned_off() && k.withheld().is_none()
            && super::standard_body::rock_ahead::local_lead(caster.other, ds::local(), cast.release.time)
        {
            preload = super::standard_body::rock_ahead::bound(
                &plan.program, state.effects.get(&plan.program).map(Arc::as_ref),
            );
        }
        Ok(k.ticker(&plan, &cast).map(|ticker| Ticking { skill: c.skill, pending: c.clone(), name: plan.skill_name.clone(), avatar: c.avatar, other: caster.other, caster_pos: cast.origin, plan, cast, ticker, start: None, done: 0, units: 0, caster_active: false, held_since: None, clipped: false }))
    })();
    let Ok(mut list) = TICKERS.lock() else { return };
    // `!part.release()` except Frozen Armor, which ends them at its paid release.
    let ends_now = crate::classfx::ends_running_now(c.skill, part);
    if !ends_now {
        // The recast endings ran at the press.
    } else if k.replaces_running().is_some() {
        let before = list.len();
        list.retain(|t| t.skill != c.skill || t.other != caster.other); // The same caster only
        if list.len() < before {
            println!("906 cast skill {} recast ends {} running ticker(s)", c.skill, before - list.len());
        }
    } else if druid_state_refresh(c.skill) {
        // druid-recast 1212 HOOK (default on): see `druid_state_refresh`.
        let before = list.len();
        list.retain(|t| t.skill != c.skill || t.other != caster.other);
        if list.len() < before {
            println!("906 cast skill {} recast refreshes the caster's state: ends {} running ticker(s), spawned units keep flying (druid_state; D2R_DRUID_STATE_REFRESH=0 stacks)", c.skill, before - list.len());
        }
    }
    // And the running tickers of its `ends_other_running` skills.
    let others = if ends_now { k.ends_other_running() } else { Vec::new() };
    if !others.is_empty() {
        let before = list.len();
        list.retain(|t| {
            let keep = !others.contains(&t.skill) || t.other != caster.other; // The same caster only
            // The rule that ended it (the hit watch's own group guard line).
            if let Some(line) = (!keep).then(|| super::castapi::state::group_end_line(c.skill, &t.name)).flatten() {
                println!("{line}");
            }
            keep
        });
        if list.len() < before {
            println!("906 cast skill {} ends {} running ticker(s) of {:?} (castapi ends_other_running)", c.skill, before - list.len(), others);
        }
    }
    match made {
        Ok(Some(t)) => {
            println!("906 cast {} ticker started (castapi CastTicker, 25 Hz game frames on the cast clock){}", t.name, if part.release() { format!(" at the run + cast release tick from the caster root {:?}, release time {:.4} s", t.cast.origin, t.cast.release.time) } else { String::new() });
            list.push(t);
            // Publish only after this ticker was actually admitted.
            #[cfg(feature = "map-viewer")]
            { *_pending |= preload; }
        }
        Ok(None) => {}
        Err(e) => println!("906 cast skill {} ticker WITHHELD ({e})", c.skill),
    }
}

/// The caster root for a ticker frame: the avatar root hook while the caster is the active avatar, else for a
/// connected non-Sorceress / other player (`other`) its live drawn root from `set_other_roots` (so Armageddon
/// and Hurricane follow the moving or shape-shifted caster), else the last root seen (`(pos, active)`).
fn caster_root(t: &Ticking, root: Option<super::buff::AvatarRoot>) -> ([f32; 3], bool) {
    if let Some(id) = t.other {
        return match player_caster::other_root_pos(id) {
            Some(pos) => (pos, true),
            None => (t.caster_pos, false),
        };
    }
    match root {
        Some(r) if r.avatar == t.avatar => (r.at, true),
        _ => (t.caster_pos, false),
    }
}

/// One ticker's due frames at cast-clock `now`: the units its frames returned (in order) and whether it is done.
fn tick_one(t: &mut Ticking, now: f64, root: Option<super::buff::AvatarRoot>, held: Option<super::castapi::CastHeld>) -> (Vec<super::castapi::EffectUnit>, bool) {
    use super::castapi::{tick_frames_due, TickCtx};
    let start = *t.start.get_or_insert(now);
    let (pos, active) = caster_root(t, root);
    t.caster_pos = pos;
    t.caster_active = active;
    if !active && super::castapi::druid_state::state_skill(t.skill)
        && super::castapi::druid_state::server_driven(t.other)
    {
        // Never emit on a stale root. The current assignment can bind again.
        return (Vec::new(), true);
    }
    let local_unit = super::castapi::local_held_unit();
    let held = held.filter(|_| t.other.is_none() || (local_unit.is_some() && t.other == local_unit)); // Local button holds local avatar or local other hero (Arctic Blast 230), never another player's cast
    let is_held = held.is_some_and(|h| h.avatar == t.avatar && h.skill == Some(t.skill));
    t.held_since = if is_held { Some(t.held_since.unwrap_or(now)) } else { None };
    let held_s = t.held_since.map_or(0.0, |s| (now - s) as f32);
    let (frames, clipped) = tick_frames_due(now - start, t.done);
    if clipped && !t.clipped {
        t.clipped = true;
        println!("906 cast {} ticker catch-up cap: more than {} game frames due in one viewer frame, the ticker runs behind the cast clock (AUTHORED cap)", t.name, super::castapi::MAX_TICK_FRAMES);
    }
    if clipped && super::castspawn::clock_clamp_on() {
        let last_f = *frames.end();
        t.start = Some(now - f64::from(last_f) / f64::from(CLASSIC_HZ));
    }
    let mut units = Vec::new();
    for f in frames {
        t.done = f;
        super::castapi::set_tick_game_frame(Some((start * CLASSIC_HZ as f64 + 1e-6).floor().max(0.0) as u64 + f as u64));
        super::castapi::druid_state::set_tick_caster(t.other); // druid-recast 1212 HOOK: server meteors / held state of this caster
        let ctx = TickCtx { plan: &t.plan, cast: &t.cast, t_s: f as f32 / CLASSIC_HZ, caster_pos: t.caster_pos, caster_active: t.caster_active, held: is_held, held_s, input_present: held.is_some() };
        let out = t.ticker.frame(f, &ctx);
        units.extend(out.units);
        if out.done {
            return (units, true);
        }
    }
    (units, false)
}

/// Only a local Oak can service an idle body request, on a due 25 Hz frame.
fn idle_oak_unit(t: &mut Ticking, actor: u64, now: f64) -> Option<super::castapi::EffectUnit> {
    if !retail(t.skill) || t.skill != 226 || t.other.is_some() {
        return None;
    }
    let start = *t.start.get_or_insert(now);
    if super::castapi::tick_frames_due(now - start, t.done).0.is_empty() {
        return None;
    }
    // Leave general frames due. The next ordinary pass can service aura recipients.
    t.ticker.idle_oak_body(actor)
}

/// An ordinary pass runs due ticker frames. An idle Oak pass can supply only its requested body.
pub(super) fn run_tickers(casts: &mut Vec<CastFx>, now: f64, idle_oak: Option<u64>) {
    let Ok(mut list) = TICKERS.lock() else { return };
    if list.is_empty() {
        return;
    }
    let Ok(mut guard) = STATE.lock() else { return };
    let Some(state) = Option::as_mut(&mut *guard) else { return };
    let root = super::buff::avatar_root();
    let held = super::castapi::cast_held();
    list.retain_mut(|t| {
        let (units, done) = if let Some(actor) = idle_oak {
            let Some(unit) = idle_oak_unit(t, actor, now) else { return true };
            (vec![unit], false)
        } else {
            tick_one(t, now, root, held)
        };
        let n = units.len();
        for (i, u) in units.into_iter().enumerate() {
            let life = super::castapi::LifeEvent { skill: t.skill, missile: String::new(), program: u.program.clone(), after_cast_s: u.delay_s.max(0.0) /* sound counts from when it takes the event: this frame */, life_s: u.life_s, world: u.anchor, live_end: u.motion.live_range_s().is_some() };
            match CastFx::skill_layers(state, &t.pending, &t.plan, &t.cast, u, i, n, t.other, Some(now)) {
                Ok(mut effects) => {
                    for fx in &mut effects { fx.other = t.other; }
                    track_class_fx(&mut effects, t.skill);
                    let fx = &effects[0];
                    let missile = if fx.report.missile_row == fx.report.skill { String::new() } else { fx.report.missile_row.clone() };
                    super::castapi::push_life(super::castapi::LifeEvent { missile, ..life });
                    t.units += 1;
                    casts.extend(effects);
                }
                Err(e) => println!("906 cast {} ticker unit WITHHELD (frame {}: {e})", t.name, t.done),
            }
        }
        if done {
            println!("906 cast {} ticker ended ({} game frames, {} unit(s))", t.name, t.done, t.units);
        }
        !done
    });
}

/// castapi `replaces_running`: mark every unfinished instance of `skill` (its units and its caster overlay
/// "<skill> caster") finished; the next `select` sends their End event (`lifecycle`) and drops them.
/// Returns how many were ended.
fn end_running<'a>(reports: impl Iterator<Item = &'a mut CastReport>, skill: &str) -> usize {
    use super::castapi::state::{end_mode, EndMode, SOFT_STOP_ENV, SOFT_STOP_RULE};
    let mut n = 0;
    for r in reports.filter(|r| !r.finished && !r.ended_by_cast && (r.skill == skill || r.skill.strip_suffix(" caster") == Some(skill))) {
        // HardKillOnDestroy false = soft stop, else released at once.
        match end_mode(&r.program) {
            EndMode::SoftStop => {
                r.ended_by_cast = true;
                println!("906 cast {} {}: soft stop, born particles run out ({SOFT_STOP_RULE}; off: {SOFT_STOP_ENV}=0)", r.skill, r.program);
            }
            EndMode::Cut => r.finished = true,
        }
        n += 1;
    }
    n
}

/// The skill names of castapi `ends_other_running` of `skill` (plans loaded at the
/// viewer start; a skill without a plan has nothing running).
fn others_named(skill: u32) -> Vec<String> {
    let ids = super::castapi::lookup_skill(skill).map(|k| k.ends_other_running()).unwrap_or_default();
    if ids.is_empty() {
        return Vec::new();
    }
    let Ok(g) = STATE.lock() else { return Vec::new() };
    let Some(st) = Option::as_ref(&*g) else { return Vec::new() };
    ids.iter().filter_map(|id| st.plans.get(id).and_then(|p| p.as_ref().ok()).map(|p| p.skill_name.clone())).collect()
}

/// [`end_running`] for every name in `others`; returns (name, count) of those that
/// had running instances.
fn end_others<'a>(reports: impl Iterator<Item = &'a mut CastReport>, others: &[String]) -> Vec<(String, usize)> {
    if others.is_empty() {
        return Vec::new();
    }
    let mut reports: Vec<&mut CastReport> = reports.collect();
    others
        .iter()
        .filter_map(|o| {
            let n = end_running(reports.iter_mut().map(|r| &mut **r), o);
            (n > 0).then(|| (o.clone(), n))
        })
        .collect()
}

fn released_war_cry(casts: &mut Vec<CastFx>) {
    use crate::classfx::war_cry_presentation;
    if !war_cry_presentation::pending() {
        return;
    }
    let Ok(mut guard) = STATE.lock() else { return };
    let Some(state) = guard.as_mut() else { return };
    let action = Release { time: 0., bone: String::new(), offset: [0.; 3] };
    for mut release in war_cry_presentation::take() {
        let skill = release.skill;
        let missile = release.missile;
        let born = release.born;
        let trace_cast = release.trace_cast;
        let units = std::mem::take(&mut release.units);
        let count = units.len();
        let before = casts.len();
        crate::classfx::war_cry_trace::event(trace_cast, format_args!("bind_begin units={count}"));
        for (i, unit) in units.into_iter().enumerate() {
            match CastFx::fx_of_unit(state, unit, &action, None, i, count) {
                Ok(mut fx) => {
                    fx.report.war_cry_trace_cast = trace_cast;
                    // The server ring already owns movement and contacts.
                    fx.report.missile_row = missile.into();
                    track_class_fx(std::slice::from_mut(&mut fx), skill);
                    casts.push(fx);
                }
                Err(error) => {
                    crate::classfx::war_cry_trace::event(trace_cast, format_args!("bind_refused index={i} reason={error}"));
                    println!("906 cast War Cry travel WITHHELD ({error})");
                    break;
                }
            }
        }
        crate::classfx::war_cry_trace::event(trace_cast, format_args!("bound units={} expected={count}", casts.len() - before));
        if count > 0 && casts.len() - before == count {
            release.publish_travel();
        }
        if crate::classfx::sweep_on() {
            println!("906 classes war cry materialized {}", json!({
                "cast_tick": born, "bound": casts.len() - before, "expected": count,
            }));
        }
    }
}

fn released_class_ring(casts: &mut Vec<CastFx>) {
    use crate::classfx::ring_presentation;
    let has_amazon = super::castapi::amazon::pending_impacts();
    if !ring_presentation::pending() && !has_amazon {
        return;
    }
    let Ok(mut guard) = STATE.lock() else { return };
    let Some(state) = guard.as_mut() else { return };
    let action = Release { time: 0., bone: String::new(), offset: [0.; 3] };
    for presentation in ring_presentation::take().into_iter().chain(super::castapi::amazon::take_pending_impacts()) {
        let count = presentation.units.len();
        let before = casts.len();
        for (i, unit) in presentation.units.into_iter().enumerate() {
            match CastFx::fx_of_unit(state, unit, &action, None, i, count) {
                Ok(mut fx) => {
                    if let Some(missile) = presentation.missile {
                        fx.report.missile_row = missile.into();
                    }
                    track_class_fx(std::slice::from_mut(&mut fx), presentation.skill);
                    casts.push(fx);
                }
                Err(error) => {
                    println!("906 cast {} presentation WITHHELD ({error})", presentation.name);
                    break;
                }
            }
        }
        if crate::classfx::sweep_on() {
            println!("906 classes {} materialized {}", presentation.event, json!({
                "cast_tick": presentation.clock, "target": presentation.target,
                "bound": casts.len() - before, "expected": count,
            }));
        }
    }
}

/// One confirmed edge for a specific player. The connected host checks session, assignment,
/// class and presentation switches and delivers each edge once, after set_other_roots.
/// A sent cast, pose, or snapshot of an existing pet does not establish a Bind Demon opening.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WarlockEvent {
    /// Self state 221, with the owner's confirmed hard points in skill 387 at application.
    EldritchBlastApplied { psychic_ward_blvl: Option<u8> },
    /// Also deliver when the holder leaves, before reusing its player ID.
    EldritchBlastRemoved,
    PsychicWardApplied,
    PsychicWardRemoved,
    /// Player state 208, independent of the sacrificed monster.
    ConsumeApplied,
    ConsumeRemoved,
    HexApplied(Hex),
    HexRemoved(Hex),
    /// Successful skill 382 with the original target's resolved HD position.
    BindDemonOpened { target: [f32; 3] },
    /// Server-confirmed explosion at one summoned demon's current position.
    BloodBoil { target: [f32; 3] },
}

impl WarlockEvent {
    fn start_skill(self) -> std::result::Result<Option<u32>, String> {
        match self {
            Self::EldritchBlastRemoved | Self::PsychicWardRemoved | Self::ConsumeRemoved | Self::HexRemoved(_) => Ok(None),
            Self::ConsumeApplied => Ok(Some(crate::classfx::bind_oath::CONSUME)),
            Self::PsychicWardApplied => Ok(Some(psychic_ward::ID)),
            Self::HexApplied(hex) => Ok(Some(hex.skill())),
            Self::EldritchBlastApplied { .. } => Ok(Some(crate::classfx::ELDRITCH_BLAST)),
            Self::BindDemonOpened { target } if target.iter().all(|v| v.is_finite()) => {
                Ok(Some(crate::classes::BIND_DEMON))
            }
            Self::BindDemonOpened { .. } => Err("Bind Demon target position unavailable".into()),
            Self::BloodBoil { target } if target.iter().all(|v| v.is_finite()) => {
                Ok(Some(crate::classfx::warlock_fire::BLOOD_BOIL))
            }
            Self::BloodBoil { .. } => Err("Blood Boil target position unavailable".into()),
        }
    }
}

/// Frame thread only. No pending slot shared with standalone companions, cast prediction or combat.
pub fn confirmed_warlock(
    s: &mut ParticleStreamer,
    player: u32,
    event: WarlockEvent,
) -> std::result::Result<(), String> {
    use crate::classfx::ELDRITCH_BLAST;
    use WarlockEvent::*;

    // Retire the last application even when the new rank or root is unavailable.
    if matches!(event, EldritchBlastRemoved | EldritchBlastApplied { .. }) {
        let _ = end_scoped_state(s, ELDRITCH_BLAST, Some(player));
    }
    if matches!(event, ConsumeApplied | ConsumeRemoved) {
        warlock_consume::retire(player, &mut s.casts);
    }
    if matches!(event, PsychicWardApplied | PsychicWardRemoved) {
        for fx in &mut s.casts {
            if psychic_ward::retire(player, fx.other, &mut fx.report) {
                fx.overlay = false;
            }
        }
    }
    if let HexApplied(hex) | HexRemoved(hex) = event {
        for fx in &mut s.casts {
            if hex.retire(player, fx.other, &mut fx.report) {
                fx.overlay = false;
            }
        }
    }
    let Some(skill) = event.start_skill()? else { return Ok(()) };
    if !crate::classfx::on() {
        return Err("class effects disabled".into());
    }
    let origin = player_caster::other_root_pos(player).filter(|p| p.iter().all(|v| v.is_finite()))
        .ok_or("Warlock owner has no drawn root")?;
    let mut guard = STATE.lock().map_err(|_| "cast state poisoned")?;
    let state = guard.as_mut().ok_or("cast effects not loaded")?;
    start_confirmed_warlock(s, state, player, origin, event, skill)
}

fn start_confirmed_warlock(
    s: &mut ParticleStreamer,
    state: &mut State,
    player: u32,
    origin: [f32; 3],
    event: WarlockEvent,
    skill: u32,
) -> std::result::Result<(), String> {
    use crate::classfx::applied_eldritch_blast;
    use super::castapi::{Fixed, state::units_of_buff};
    use WarlockEvent::*;

    let plan = state.plans.get(&skill).ok_or("Warlock effect not loaded")?.as_ref().map_err(Clone::clone)?;
    let mut fx = match event {
        BloodBoil { target } => {
            let plan = plan.clone();
            let unit = crate::classfx::warlock_fire::confirmed_blood_boil(&plan, target)?;
            let cast = druid_context(target);
            let fx = CastFx::skill_effect(state, skill, &plan, &cast, unit, 0, 1)
                .map_err(|e| e.to_string())?;
            // The release was already confirmed. Keep the original missile's travel
            // cue on this demon, separate from the cast sound on the player.
            super::castapi::push_life(super::castapi::LifeEvent {
                skill,
                missile: fx.report.missile_row.clone(),
                program: fx.key.clone(),
                after_cast_s: fx.release_delay_s,
                life_s: fx.range_s,
                world: fx.anchor,
                live_end: false,
            });
            fx
        }
        BindDemonOpened { target } => {
            let plan = plan.clone();
            caster_fx_at(state, &plan, [origin, target], plan.range_s(), "Bind Demon opening", 1)
                .map_err(|e| e.to_string())?.ok_or("Bind Demon opening overlay unavailable")?
        }
        EldritchBlastApplied { psychic_ward_blvl } => {
            let buff = applied_eldritch_blast(psychic_ward_blvl)?;
            let cast = druid_context(origin);
            let mut unit = units_of_buff(&buff, &cast, None).pop().ok_or("missing state 221 overlay")?;
            if unit.program != plan.program {
                return Err("Eldritch Blast state program changed".into());
            }
            // Follow only this drawn player's transform via caster_follow. The viewer's
            // Follow reads the active avatar even when no root was supplied.
            unit.motion = Arc::new(Fixed { dir: cast.facing });
            unit.policies = vec![format!("confirmed state 221 on {player}: {} = {} frames", buff.formula, buff.frames)];
            let mut fx = CastFx::fx_of_unit(state, unit, &cast.release, None, 0, 1)
                .map_err(|e| e.to_string())?;
            fx.overlay = true;
            fx.motion = None;
            fx
        }
        PsychicWardApplied => {
            let cast = druid_context(origin);
            let unit = psychic_ward::unit(plan, &cast)?;
            let mut fx = CastFx::fx_of_unit(state, unit, &cast.release, None, 0, 1)
                .map_err(|e| e.to_string())?;
            fx.overlay = true;
            fx.motion = None;
            fx
        }
        ConsumeApplied => warlock_consume::prepare(plan, origin)?.effect(state)?,
        HexApplied(hex) => crate::classfx::confirmed_hex(hex)?.effect(state, player)?,
        EldritchBlastRemoved | PsychicWardRemoved | ConsumeRemoved | HexRemoved(_) => unreachable!(),
    };
    fx.other = Some(player);
    track_class_fx(std::slice::from_mut(&mut fx), skill);
    s.casts.push(fx);
    Ok(())
}

fn released_bind_demon(casts: &mut Vec<CastFx>) {
    use crate::classes::BIND_DEMON;
    if !crate::classfx::bind_demon_overlay_pending() {
        return;
    }
    let Ok(mut guard) = STATE.lock() else { return };
    let Some(state) = guard.as_mut() else { return };
    let Some(aim) = crate::classfx::take_bind_demon_opening() else { return };
    let Some(Ok(plan)) = state.plans.get(&BIND_DEMON).cloned() else { return };
    match caster_fx_at(state, &plan, aim, plan.range_s(), "Bind Demon opening", 1) {
        Ok(Some(mut fx)) => {
            track_class_fx(std::slice::from_mut(&mut fx), BIND_DEMON);
            println!("906 cast Bind Demon opening overlay {} at {:?}", fx.key, fx.anchor);
            casts.push(fx);
        }
        Ok(None) => {}
        Err(error) => println!("906 cast Bind Demon opening overlay WITHHELD ({error})"),
    }
}

fn lifecycle(casts: &mut [CastFx]) {
    use super::castapi::{LiveMissile, MissileEvent, MissileEventKind};
    let mut events = Vec::new();
    let mut live = Vec::new();
    for fx in casts.iter_mut().filter(|f| !f.overlay && f.secondary_of.is_none() && f.report.aura.is_none()) {
        let ticks = fx.report.live_ticks;
        let ev = |kind, fx: &CastFx| MissileEvent { id: fx.serial, kind, skill: fx.report.skill.clone(), missile: fx.report.missile_row.clone(), world: fx.position };
        if !fx.report.spawned && ticks > 0 {
            fx.report.spawned = true;
            events.push(ev(MissileEventKind::Spawn, fx));
        }
        if fx.report.spawned && !fx.report.life_ended {
            let t = ticks.saturating_sub(1) as f32 / 60.0;
            if fx.report.finished || t + 1e-6 >= fx.range_s {
                fx.report.life_ended = true;
                events.push(ev(MissileEventKind::End, fx));
            } else {
                live.push(LiveMissile { id: fx.serial, missile: fx.report.missile_row.clone(), world: fx.position });
            }
        }
    }
    super::castapi::publish_missiles(events, live);
}

/// Resolves a player caster (`None` = local player) into an outcome owner reference.
pub(crate) fn player_owner(caster: Option<u32>) -> Option<super::outcomes::OwnerRef> {
    let id = caster.or_else(super::outcomes::local_player)?;
    Some(super::outcomes::OwnerRef { kind: super::outcomes::OWNER_PLAYER, id })
}

fn motion_dir_speed(motion: Option<&dyn EffectMotion>, fallback_dir: [f32; 3], life_s: f32) -> ([f32; 2], f32) {
    if let Some(m) = motion {
        if let Some((dir, speed)) = super::castapi::trap::straight_course(m, life_s) {
            return ([dir[0], dir[2]], speed);
        }
        let d = m.path(0.0).1;
        if d[0].hypot(d[2]) > 1e-6 {
            return ([d[0], d[2]], 0.0);
        }
    }
    ([fallback_dir[0], fallback_dir[2]], 0.0)
}

/// Drawn missiles end at the units they touch in the connected client.
pub(super) fn connected_hits() -> bool {
    crate::map_player_hit::server_owned_resources() && sched::client_missile_hit_fx()
}

/// Runs a model missile's monster contacts up to `age_s` (connected: visual only).
pub(super) fn advance_contact(flight: &mut super::hitend::UnitFlight, age_s: f32, born: f64, at: &dyn Fn(f32) -> [f32; 3]) -> Vec<super::hitend::Strike> {
    let spawn_frame = (born * CLASSIC_HZ as f64).floor().max(0.0) as u64;
    if connected_hits() {
        return flight.advance(age_s, spawn_frame, &mut ExternalVisualUnits::snapshot(), at);
    }
    crate::map_units::with_units(|reg| flight.advance(age_s, spawn_frame, reg, at))
}

/// Lets a missile that waits for its release watch the living monsters (connected).
pub(super) fn watch_targets(flight: &mut super::hitend::UnitFlight, wait_s: f32) {
    if wait_s <= super::hitend::WATCH_S && connected_hits() {
        flight.watch(&ExternalVisualUnits::snapshot());
    }
}

/// Visual-only `Units`
/// adapter over `ExternalUnits` so straight player missiles (Fire/Cold/Ice/Exploding/Immolation/Freezing Arrow,
/// Lightning Fury, etc.) stop at live hostile monster contact and spawn their original hit VFX without dealing any
/// local damage or mutating server-owned state (`damage()` always returns `false`).
struct ExternalVisualUnits {
    targets: std::sync::Arc<Vec<d2r_game::missile_unit_hit::TargetUnit>>,
}

impl ExternalVisualUnits {
    /// The hostile units, fallen ones with `alive` false; missiles share one list until the unit store changes.
    fn snapshot() -> Self {
        static LAST: sched::ByRevision<Vec<d2r_game::missile_unit_hit::TargetUnit>> = sched::ByRevision::new();
        let targets = crate::map_external_units::with_external_units(|store| {
            if sched::targets_cache_on() {
                LAST.get(store.revision(), || Self::targets_of(store))
            } else {
                std::sync::Arc::new(Self::targets_of(store))
            }
        });
        Self { targets }
    }

    fn targets_of(store: &crate::map_external_units::ExternalUnits) -> Vec<d2r_game::missile_unit_hit::TargetUnit> {
        Self::targets_of_with(store, super::defenders::sizes_loaded(), super::defenders::attackable_size)
    }

    fn targets_of_with(
        store: &crate::map_external_units::ExternalUnits,
        sizes_loaded: bool,
        size_of: impl Fn(&str) -> Option<u8>,
    ) -> Vec<d2r_game::missile_unit_hit::TargetUnit> {
        use d2r_game::missile_collision::{cell_of, world_to_q16};
        use d2r_game::missile_unit_hit::TargetUnit;
        let mut targets = Vec::new();
        for (key, unit) in store.iter() {
            if !unit.pos[0].is_finite()
                || !unit.pos[2].is_finite()
                || unit.color_shift == Some(super::defenders::REVIVED)
                || crate::classfx::amazon::is_friendly_or_trap(&unit.monstats)
            {
                continue;
            }
            let size = if sizes_loaded {
                let Some(s) = size_of(&unit.monstats) else { continue; };
                s
            } else {
                2
            };
            let id = (key & 0xFFFF_FFFF) as u32;
            let cell = cell_of(world_to_q16(unit.pos[0], unit.pos[2]));
            let alive = unit.mode.live() && unit.life > 0.0;
            targets.push(TargetUnit { alive, ..TargetUnit::monster(id, cell, size) });
        }
        targets
    }
}

/// Exercise the connected adapter against a private fixture without installing
/// global world state or sharing the live per-revision cache with other tests.
#[cfg(test)]
pub(super) fn visual_units_for_test(store: &crate::map_external_units::ExternalUnits) -> impl super::hitend::Units {
    ExternalVisualUnits { targets: std::sync::Arc::new(ExternalVisualUnits::targets_of(store)) }
}

impl super::hitend::Units for ExternalVisualUnits {
    fn targets(&self) -> Vec<d2r_game::missile_unit_hit::TargetUnit> {
        self.targets.iter().filter(|u| u.alive).cloned().collect()
    }
    fn fallen(&self) -> Vec<d2r_game::missile_unit_hit::TargetUnit> {
        self.targets.iter().filter(|u| !u.alive).cloned().collect()
    }
    fn damage(&mut self, _id: u32, _skill: &str, _missile: &str) -> bool {
        false
    }
}

fn trace_firebolt_contact(serial: u64, tick: u32, at: [i64; 2], end: Option<(u32, i32)>, steps: &[d2r_game::missile_collision::UnitQuery]) {
    use d2r_game::missile_collision::{cell_of, world_to_q16};
    use d2r_game::missile_unit_hit::footprints_touch;

    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
    eprintln!("firebolt-contact render t={now} bolt={serial} tick={tick} q16={at:?} tracer_end={end:?}");
    // Read the render feed after the offline registry lock was released. Size 3 is the broad-phase
    // maximum only. The paired server line gives the installed size when known.
    crate::map_external_units::with_external_units(|store| {
        for step in steps {
            eprintln!("firebolt-contact render t={now} bolt={serial} tick={} cell={:?}", step.tick, step.cell);
            for (key, unit) in store.iter() {
                let Some((id, spawn)) = crate::world_frame::server_unit(key) else { continue };
                if spawn == 0 || !unit.pos[0].is_finite() || !unit.pos[2].is_finite() {
                    continue;
                }
                let cell = cell_of(world_to_q16(unit.pos[0], unit.pos[2]));
                if footprints_touch(step.size, step.cell, 3, cell) {
                    eprintln!("firebolt-contact render t={now} bolt={serial} tick={} possible id={id} spawn={spawn} ground={:?} cell={cell:?} mode={:?} life={:.3}", step.tick, unit.pos, unit.mode, unit.life);
                }
            }
        }
    });
}

/// One instance's step; an error stops only that instance (one console line).
fn step_one(fx: &mut CastFx, view: &M4, projection: &M4, now: f64, allow_parallel: bool) {
    if fx.standard_stage_at == Some(now) { return; }
    if !fx.equipment && !fx.report.finished && !fx.report.ended_by_cast && fx.report.aura.is_some_and(|id| id != crate::classfx::selected_aura()) {
        let skill = fx.report.skill.clone();
        end_running(std::iter::once(&mut fx.report), &skill);
    }
    if let Err(e) = fx.step_projected_with(view, Some(projection), now, allow_parallel) {
        println!("906 cast {} effect stopped ({e})", fx.report.skill);
        fx.report.errors.push(e.to_string());
        fx.report.finished = true;
        fx.frames.clear();
    }
}

/// Most worker threads that step cast instances in parallel (AUTHORED).
pub const STEP_WORKERS: usize = 8;
/// Fewest live instances worth spreading over workers (AUTHORED; one Fire Bolt stays on the frame thread).
pub const PARALLEL_FROM: usize = 4;

/// fwblaze runtime guard: (program key, layer) pairs already reported by [`record_guard`].
static GUARD: std::sync::Mutex<BTreeSet<(String, usize)>> = std::sync::Mutex::new(BTreeSet::new());
/// fwblaze runtime guard: a live layer with more particles than packed (non-ribbon) records draws only as
/// many as it has records; prints one line per program and layer (first instance seen) instead of drawing
/// fewer silently. Layers without any record are not checked (the pack's static floor records every drawable
/// renderer; withheld / omitted renderers are listed in the bundle).
fn record_guard(effect: &NativeEffect, inst: &EffectInstance, key: &str) {
    let mut slots: BTreeMap<usize, usize> = BTreeMap::new();
    for (c, mode) in effect.configs.iter().zip(&effect.ribbons) {
        if mode.is_none() {
            let e = slots.entry(c.layer).or_default();
            *e = (*e).max(c.particle + 1);
        }
    }
    for (&l, &n) in &slots {
        let live = inst.alive(l);
        if live > n {
            if GUARD.lock().map_or(false, |mut g| g.insert((key.to_string(), l))) {
                println!("906 cast record guard: {key} (effect id {}): layer {l} has {live} live particles, {n} packed records; {} not drawn (fwblaze: pack slot count below the live count)", inst.cfg.effect_id, live - n);
            }
        }
    }
    // wristcap ribbon guard (player-companions donor, lightning mage wrist records):
    // a ribbon (live-segments-v1) record draws one segment by slot, and native_particles::frames drops segments beyond the
    // records silently. The joined live point pairs (points grouped by parentSelfId, consecutive by selfId: the
    // capacity count of live_particles::ribbon_segments, before its unresolved-input and zero-length/degenerate skips)
    // bound the drawn segments from above. One line per program, layer and renderer (first instance seen).
    let mut ribbon: BTreeMap<(usize, u64), usize> = BTreeMap::new();
    for (c, mode) in effect.configs.iter().zip(&effect.ribbons) {
        if mode.is_some() {
            *ribbon.entry((c.layer, c.renderer)).or_default() += 1;
        }
    }
    for (&(l, r), &n) in &ribbon {
        let Some(pool) = inst.pools.get(l) else { continue };
        let mut chains: BTreeMap<u64, usize> = BTreeMap::new();
        for p in pool.particles.iter().filter(|p| !p.is_dead()) {
            *chains.entry(p.parent_self_id).or_default() += 1;
        }
        let pairs: usize = chains.values().map(|k| k.saturating_sub(1)).sum();
        if pairs > n && GUARD.lock().map_or(false, |mut g| g.insert((format!("{key} ribbon renderer {r}"), l))) {
            println!("906 cast record guard: {key} (effect id {}): ribbon layer {l} renderer {r} has {pairs} joined live point pairs, {n} packed segment records; up to {} not drawn (wristcap: ribbon slot count below the live pairs)", inst.cfg.effect_id, pairs - n);
        }
    }
}

/// The (anchor, heading) of an instance for this step. A caster overlay follows the
/// caster root and its facing (runcast: `root`, `root_dir`, None = off or no avatar); every other instance keeps
/// its own, an equipment effect too (overlay lifecycle, placed by its unit's item entity through its motion).
/// Previously the Fallen torch flame took the caster root and
/// drew between the Sorceress's feet.
fn caster_follow(overlay: bool, equipment: bool, own: ([f32; 3], [f32; 3]), root: Option<[f32; 3]>, root_dir: Option<[f32; 3]>) -> ([f32; 3], [f32; 3]) {
    if !overlay || equipment {
        return own;
    }
    (root.unwrap_or(own.0), root_dir.unwrap_or(own.1))
}

/// Steps every cast instance to `now`. Instances are independent (own program state, own seed), so with
/// [`PARALLEL_FROM`] or more live instances they are stepped in parallel on up to [`STEP_WORKERS`] scoped
/// threads (cores - 1). Nova's 64 ring missiles, Frozen Orb's shards and Blizzard then cost the frame thread about
/// one chunk instead of the sum. `D2R_CAST_PARALLEL=0` steps them all on the frame thread.
///
/// Pool-stepped instances are claimed longest-first ([`sched::claim_key`]) and build their draw parts in
/// the same job; the result holds those parts by cast index (`None` = drawn later by [`select`]).
fn step_all(casts: &mut [CastFx], catalogue: &Catalogue, view: &M4, projection: &M4, now: f64) -> Vec<Option<CastDrawn>> {
    let drawn = step_primary(casts, catalogue, view, projection, now);
    // A single collision trace owns the lifetime of every layer of its missile.
    if casts.iter().any(|fx| fx.secondary_of.is_some()) {
        let lifetimes: BTreeMap<_, _> = casts.iter().filter(|fx| fx.secondary_of.is_none())
            .map(|fx| (fx.serial, (fx.range_s, fx.running_for_life))).collect();
        for fx in casts.iter_mut().filter(|fx| fx.secondary_of.is_some() && !fx.report.finished && !fx.culled) {
            if let Some(life) = fx.secondary_of.and_then(|id| lifetimes.get(&id)) {
                (fx.range_s, fx.running_for_life) = *life;
            }
            step_one(fx, view, projection, now, true);
        }
    }
    drawn
}

fn step_primary(casts: &mut [CastFx], catalogue: &Catalogue, view: &M4, projection: &M4, now: f64) -> Vec<Option<CastDrawn>> {
    let workers = crate::workers::cores().saturating_sub(1).clamp(1, STEP_WORKERS);
    // Heavy casts that can fan out their own tick run first only while total live casts cannot saturate the worker pool.
    let total_live = casts.iter().filter(|f| !f.report.finished && f.secondary_of.is_none() && !f.culled).count();
    let fan: Vec<bool> = casts
        .iter()
        .map(|f| !f.report.finished && f.secondary_of.is_none() && !f.culled && fans_out(total_live, f.report.step_ns >= HEAVY_STEP_NS, f.inst.has_large_parallel_layer(), workers, crate::workers::steal_on()))
        .collect();
    for (fx, _) in casts.iter_mut().zip(&fan).filter(|(_, fan)| **fan) {
        let ticks = fx.report.live_ticks;
        let t = std::time::Instant::now();
        step_one(fx, view, projection, now, true);
        if fx.report.live_ticks != ticks {
            fx.report.step_ns = (t.elapsed().as_nanos() as u64).max(1);
        }
    }
    let (mut live, mut has_heavy) = (0usize, false);
    for (f, _) in casts.iter().zip(&fan).filter(|(_, fan)| !**fan) {
        if !f.report.finished && f.secondary_of.is_none() && !f.culled {
            live += 1;
            has_heavy |= f.report.step_ns >= HEAVY_STEP_NS;
        }
    }
    if live == 0 {
        return Vec::new();
    }
    let plan = step_plan(StepLoad { live, workers, has_heavy, parallel_on: sched::cast_parallel(), pooled: crate::workers::steal_on() && sched::cast_steal() });
    if plan == StepPlan::Serial {
        for (fx, _) in casts.iter_mut().zip(&fan).filter(|(_, fan)| !**fan) {
            if fx.report.finished || fx.culled || fx.secondary_of.is_some() {
                continue;
            }
            let ticks = fx.report.live_ticks;
            let t = std::time::Instant::now();
            step_one(fx, view, projection, now, true);
            if fx.report.live_ticks != ticks {
                fx.report.step_ns = (t.elapsed().as_nanos() as u64).max(1);
            }
        }
        return Vec::new();
    }
    if plan == StepPlan::Pooled {
        use crate::frame_trace::Slot as TraceSlot;
        let count = casts.len();
        let mut claims: Vec<(u64, (usize, &mut CastFx))> = casts.iter_mut().enumerate().filter(|(i, f)| !fan[*i] && !f.report.finished && f.secondary_of.is_none() && !f.culled).map(|(i, f)| (f.report.step_ns, (i, f))).collect();
        if sched::longest_first() {
            sched::sort_claims(&mut claims);
        }
        let items: Vec<std::sync::Mutex<Option<(usize, &mut CastFx)>>> = claims.into_iter().map(|(_, c)| std::sync::Mutex::new(Some(c))).collect();
        let draw_here = sched::draw_in_step();
        let drawn: Vec<std::sync::Mutex<Option<CastDrawn>>> = if draw_here { (0..count).map(|_| std::sync::Mutex::new(None)).collect() } else { Vec::new() };
        let next = std::sync::atomic::AtomicUsize::new(0);
        let n = workers.min(crate::workers::capacity() + 1).min(items.len());
        let r = crate::workers::steal(n, &|| loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(item) = items.get(i) else { break };
            let Some((index, fx)) = item.lock().unwrap_or_else(|p| p.into_inner()).take() else { continue };
            let ticks = fx.report.live_ticks;
            let t = std::time::Instant::now();
            step_one(fx, view, projection, now, false);
            if fx.report.live_ticks != ticks {
                fx.report.step_ns = (t.elapsed().as_nanos() as u64).max(1);
            }
            if draw_here && !fx.report.finished && !fx.turn_hidden() {
                let t_draw = std::time::Instant::now();
                let parts = fx.draw(catalogue);
                fx.report.draw_ms += t_draw.elapsed().as_secs_f64() * 1e3;
                *drawn[index].lock().unwrap_or_else(|p| p.into_inner()) = Some(parts);
            }
        });
        crate::frame_trace::max(TraceSlot::CastStepStartNs, r.start_max_ns);
        crate::frame_trace::add(TraceSlot::CastStepRevoked, r.revoked as u64);
        assert!(!r.panicked, "cast step worker panicked");
        return drawn.into_iter().map(|d| d.into_inner().unwrap_or_else(|p| p.into_inner())).collect();
    }
    let n = workers.min(live);
    let mut parts: Vec<Vec<&mut CastFx>> = (0..n).map(|_| Vec::new()).collect();
    for (i, fx) in casts.iter_mut().zip(&fan).filter(|(f, fan)| !**fan && !f.report.finished && f.secondary_of.is_none() && !f.culled).map(|(f, _)| f).enumerate() {
        parts[i % n].push(fx);
    }
    std::thread::scope(|sc| {
        let mut parts = parts.into_iter();
        let mine = parts.next();
        for part in parts {
            sc.spawn(move || {
                for fx in part {
                    step_one(fx, view, projection, now, false);
                }
            });
        }
        for fx in mine.into_iter().flatten() {
            step_one(fx, view, projection, now, false);
        }
    });
    Vec::new()
}

/// How [`step_all`] schedules this frame's live casts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepPlan {
    /// One after another on the frame thread.
    Serial,
    /// Claimed one by one by the pool workers; a cast inside it never opens a second pool batch.
    Pooled,
    /// Scoped threads (the pool is off).
    Threads,
}

/// What [`step_plan`] decides from.
#[derive(Clone, Copy, Debug)]
struct StepLoad {
    live: usize,
    workers: usize,
    has_heavy: bool,
    parallel_on: bool,
    pooled: bool,
}

/// Measured step time (ns) from which a cast counts as heavy.
const HEAVY_STEP_NS: u64 = 150_000;

/// A heavy cast whose tick can use the pool is stepped on its own with every worker when total live casts are fewer than the workers, so a lone long cast uses idle cores without serializing dense combat bursts.
fn fans_out(total_live: usize, heavy: bool, intra_capable: bool, workers: usize, steal_on: bool) -> bool {
    total_live < workers && heavy && intra_capable && workers > 1 && steal_on
}

/// Spreads the remaining casts over the workers once there are enough of them (or a heavy pair) to be worth it.
fn step_plan(l: StepLoad) -> StepPlan {
    let spread = l.workers > 1 && l.parallel_on && (l.live >= PARALLEL_FROM || (l.live >= 2 && l.has_heavy));
    if !spread {
        StepPlan::Serial
    } else if l.pooled {
        StepPlan::Pooled
    } else {
        StepPlan::Threads
    }
}

/// One cast instance's draw parts ([`CastFx::draw`]).
type CastDrawn = Option<Vec<(ParticleInstance, Vec<(usize, ParticleFrame)>)>>;

pub(super) fn select(s: &mut ParticleStreamer, now: f64, view: &M4, projection: &M4, frustum: &super::Frustum, stats: &mut ParticleFrameStats, out: &mut Vec<ParticleDraw>) {
    let cast_keys: Vec<u64> = s.instances.range(CAST_SERIAL_BASE..CAST_SERIAL_BASE << 1).map(|(&k, _)| k).collect();
    for k in cast_keys {
        s.instances.remove(&k);
    }
    let mut casts = std::mem::take(&mut s.casts);
    super::hitend::chill_tick(now, &|id| crate::map_units::with_units(|r| r.units().iter().find(|u| u.id as u32 == id && u.live()).map(|u| u.pos)));
    use crate::frame_trace::{Slot as TraceSlot, add_since as lap};
    let trace_start = std::time::Instant::now();
    run_tickers(&mut casts, now, None);
    released_war_cry(&mut casts);
    released_class_ring(&mut casts);
    released_bind_demon(&mut casts);
    lap(TraceSlot::CastTickNs, trace_start);
    let trace_start = std::time::Instant::now();
    for l in crate::map_monster_missile::take_launches() {
        super::castapi::monfx::note_launch(l.serial, super::castapi::monfx::LaunchNote { plan_key: l.plan_key, height: l.origin[1], dir: l.dir });
        if super::castapi::modelmissile::launch(&l, now) {
            continue;
        }
        match CastFx::monster_missile(&l) {
            Ok(effects) => casts.extend(effects),
            Err(x) => println!("906 path monster missile {} {} {} draw WITHHELD ({x})", l.serial, l.monstats, l.missile),
        }
    }
    for l in crate::classfx::double_throw::take_model_launches() {
        if !super::castapi::modelmissile::launch_weapon(&l.missile, l.origin, l.dir, l.speed, l.life_s, now + f64::from(l.delay_s), l.contact, l.caster) {
            println!("906 double throw: thrown model missile {} not drawn (model missiles off or row not registered)", l.missile);
        }
    }
    for t in crate::classfx::throw::take_throws() {
        match CastFx::throw(&t, now) {
            Ok(v) => casts.extend(v),
            Err(x) => println!("906 throw: thrown {} draw WITHHELD ({x})", t.missile),
        }
    }
    for l in super::castapi::trap::take_monster_model_launches() {
        if !super::castapi::modelmissile::launch_monster_shot(&l, now) {
            println!("906 monster model missile {} not drawn (model missiles off or row not registered)", l.missile);
        }
    }
    super::defenders::tick(now);
    super::outcomes::tick(now);
    super::castapi::modelmissile::tick(now);
    super::generic::flight::tick_unseen(now);
    for e in crate::map_monster_missile::take_ends() {
        match CastFx::monster_end_fx(&e) {
            Ok(v) => casts.extend(v),
            Err(x) => println!("906 monfx monster missile {} {} {} impact WITHHELD ({x})", e.serial, e.monstats, e.missile),
        }
    }
    if sched::cast_tick_cull_on() {
        for fx in &mut casts {
            if fx.report.finished {
                continue;
            }
            if !fx.should_tick_in_frustum(frustum) {
                fx.cull_offscreen(now);
                stats.culled_instances += 1;
            } else if fx.culled {
                fx.prepare_reentry(now);
            }
        }
    }
    let mut cast_draws = step_all(&mut casts, &s.catalogue, view, projection, now);
    lap(TraceSlot::CastStepNs, trace_start);
    let trace_start = std::time::Instant::now();
    for e in super::hitend::take_unit_hits() {
        match CastFx::unit_hit_fx(&e) {
            Ok(v) => casts.extend(v),
            Err(x) => println!("906 cast {} unit hit effect WITHHELD ({x})", e.skill),
        }
    }
    for l in super::castapi::state::shatter::take_shatters() {
        match CastFx::shatter(&l) {
            Ok(effects) => casts.extend(effects),
            Err(x) => println!("906 sorccold shatter {} unit {} draw WITHHELD ({x})", l.missile, l.unit),
        }
    }
    lifecycle(&mut casts);
    lap(TraceSlot::CastLifeNs, trace_start);
    let trace_start = std::time::Instant::now();
    for (index, fx) in casts.iter_mut().enumerate() {
        if fx.report.finished || fx.culled {
            continue;
        }
        if fx.turn_hidden() {
            continue;
        }
        let drawn = match cast_draws.get_mut(index).and_then(Option::take) {
            Some(parts) => parts,
            None => {
                let t_draw = std::time::Instant::now();
                let drawn = fx.draw(&s.catalogue);
                fx.report.draw_ms += t_draw.elapsed().as_secs_f64() * 1e3;
                drawn
            }
        };
        let Some(parts) = drawn else { continue };
        let f = fx.inst.frame as usize;
        for (inst, recs) in parts {
            let serial = inst.serial;
            let bounds = inst.world_bounds;
            let vis = frustum.contains_aabb(&bounds);
            s.instances.insert(serial, inst);
            if !vis {
                if crate::classfx::sweep_on() && !fx.report.culled && !recs.is_empty() {
                    if let Some(skill) = fx.report.class_skill {
                        fx.report.culled = true;
                        println!("906 classes culled skill {skill} records {} world bounds {bounds:?}", recs.len());
                    }
                }
                stats.culled_instances += 1;
                continue;
            }
            if crate::classfx::sweep_on() && !fx.report.visible && !recs.is_empty() {
                if let Some(skill) = fx.report.class_skill {
                    fx.report.visible = true;
                    println!("906 classes visual skill {skill} records {} program {}", recs.len(), fx.key);
                }
            }
            stats.visible_instances += 1;
            for (r, frame) in recs {
                stats.live_draws += 1;
                out.push(ParticleDraw { instance: serial, record: r, frame: f, data: Some(frame) });
            }
        }
    }
    lap(TraceSlot::CastDrawNs, trace_start);
    // One line per cast: printed when its missile 0 finishes (the other ring missiles finish on the same tick).
    for fx in casts.iter().filter(|f| f.report.finished && !f.report.suppress_finish_log && f.report.errors.is_empty() && f.report.missile.0 == 0) {
        let r = &fx.report;
        println!("906 cast {} finished ({} missile(s); missile 0: {} ticks, at most {} records drawn, {} degenerate plane draws withheld, {:.1} ms simulated = {:.1} ms program ticks + {:.1} ms frame packaging; {:.1} ms draw build)", r.skill, r.missile.1, r.live_ticks, r.drawn_max, r.degenerate_plane5_withheld, r.simulate_ms, r.tick_ms, r.frames_ms, r.draw_ms);
    }
    for fx in casts.iter().filter(|f| f.report.finished && f.report.errors.is_empty() && f.overlay) {
        println!("906 cast {} finished ({} ticks, at most {} records drawn, {:.1} ms simulated)", fx.report.skill, fx.report.live_ticks, fx.report.drawn_max, fx.report.simulate_ms);
    }
    let mut retired = BTreeMap::<u64, usize>::new();
    casts.retain(|fx| {
        if fx.report.finished && fx.report.war_cry_trace_cast != 0 {
            *retired.entry(fx.report.war_cry_trace_cast).or_default() += 1;
        }
        !fx.report.finished
    });
    for (cast, units) in retired {
        crate::classfx::war_cry_trace::event(cast, format_args!("units_retired units={units} world_time={now}"));
    }
    s.casts = casts;
}

#[cfg(test)]
#[path = "cast/bone_spear_tests.rs"]
mod bone_spear_tests;

#[cfg(test)]
mod teeth_tests;

#[cfg(test)]
mod molten_boulder_tests;
#[cfg(test)]
mod blessed_hammer_tests;

/// The caster of a cast ([`Caster`]) and another player's cast entry ([`attach_other`]).
pub mod player_caster;
pub use player_caster::{attach_other, release_due_other, set_other_roots, Caster};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_memoizes_inside_load_scope() {
        let _load = super::super::shared_tsv::Load::enter();
        let a = super::super::shared_tsv::json(br#"{"k":1,"arr":[2,3]}"#).unwrap();
        let b = super::super::shared_tsv::json(br#"{"k":1,"arr":[2,3]}"#).unwrap();
        let c = super::super::shared_tsv::json(br#"{"k":2}"#).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a["k"], 1);
    }

    #[test]
    fn classes_shared_program_uses_prepared_bundle_key() {
        let report = [
            json!({"source": "demo/arrow.particles", "key": "bad-alias", "refused": "invalid"}),
            json!({"source": "demo/Arrow.particles", "key": "first-prepared-owner", "records": 12}),
        ];
        assert_eq!(prepared_program_key(&report, "demo/arrow.particles"), Some("first-prepared-owner"));
        assert_eq!(prepared_program_key(&report, "demo/javelin.particles"), None);
    }

    #[test]
    fn confirmed_warlock_state_edges_choose_only_the_matching_layer() {
        use WarlockEvent::*;
        assert_eq!(PsychicWardApplied.start_skill().unwrap(), Some(387));
        assert_eq!(PsychicWardRemoved.start_skill().unwrap(), None);
        assert_eq!(ConsumeApplied.start_skill().unwrap(), Some(381));
        assert_eq!(ConsumeRemoved.start_skill().unwrap(), None);
        assert_eq!(Hex::from_state(208), None);
        for (state, skill) in [(198, 385), (200, 386), (202, 389)] {
            let hex = Hex::from_state(state).unwrap();
            assert_eq!(HexApplied(hex).start_skill().unwrap(), Some(skill));
            assert_eq!(HexRemoved(hex).start_skill().unwrap(), None);
        }
    }

    #[test]
    fn confirmed_warlock_consume_installed_hold_and_retirement_are_owner_scoped() {
        use super::super::castapi::CastSkill;
        use crate::world_frame::warcry_recipients::WarlockAction;
        use WarlockEvent::*;

        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        assert_eq!(WarlockAction::ConsumeApplied.applied_state(), Some(208));
        let skill = ConsumeApplied.start_skill().unwrap().unwrap();
        let plan = crate::classfx::installed_consume_state(&read).plan(&read).unwrap();
        assert_eq!(skill, plan.skill);

        // Bind the installed programs in memory. Keep the scene, catalogue and
        // sampled roots local to this test instead of replacing global actors.
        let mut catalogue = Catalogue { effects: BTreeMap::new() };
        let mut state = build_phased_direct(
            &mut catalogue, game.mirror(), game.mirror(), BTreeMap::from([(skill, Ok(plan.clone()))]),
            None, None, &read, false, None, false, std::time::Instant::now(), Vec::new(),
        ).unwrap();
        let mut scene = ParticleStreamer::new(Arc::new(catalogue), BTreeMap::new()).unwrap();
        let origin = [1., 2., 3.];
        let peer = [7., 8., 9.];
        let timeline = json_of(&read, "data/hd/character/player/warlock/animation/combined.timelines").unwrap();
        let duration = timeline["timelines"]["1hs_cast"]["duration"].as_f64().unwrap() as f32;
        let mut caster = caster_fx_at(&mut state, &plan, [origin, peer], duration, "1hs_cast", 1)
            .unwrap().unwrap();
        caster.other = Some(8);
        track_class_fx(std::slice::from_mut(&mut caster), skill);
        scene.casts.push(caster);

        for (owner, root) in [(8, origin), (9, peer)] {
            start_confirmed_warlock(&mut scene, &mut state, owner, root, ConsumeApplied, skill).unwrap();
            let fx = scene.casts.last().unwrap();
            assert_eq!(fx.other, Some(owner));
            assert_eq!(fx.report.class_skill, Some(skill));
            assert_eq!(fx.report.program, plan.program);
            assert_eq!(fx.anchor, root);
            assert!(fx.overlay && fx.motion.is_none() && fx.running_for_life);
            assert_eq!(fx.range_s, f32::INFINITY);
        }
        let view = glam::Mat4::IDENTITY.to_cols_array();
        let hold = &mut scene.casts[1];
        for frame in 0..60 {
            hold.step_at(&view, f64::from(frame) / 60.).unwrap();
        }
        assert!(hold.inst.spawned_totals.iter().any(|&count| count > 0));
        assert!(!hold.report.finished);

        // No root or pet lookup is possible here. Other state removals must
        // leave this layer intact, even on the same player.
        confirmed_warlock(&mut scene, 8, PsychicWardRemoved).unwrap();
        confirmed_warlock(&mut scene, 8, HexRemoved(Hex::from_state(200).unwrap())).unwrap();
        let active = |fx: &CastFx| fx.overlay && !fx.report.finished && !fx.report.ended_by_cast;
        assert!(scene.casts.iter().all(active));
        for _ in 0..2 {
            confirmed_warlock(&mut scene, 8, ConsumeRemoved).unwrap();
            assert!(active(&scene.casts[0]) && active(&scene.casts[2]));
            let old = &scene.casts[1];
            assert!(!old.overlay && (old.report.finished || old.report.ended_by_cast));
        }
        confirmed_warlock(&mut scene, 9, ConsumeRemoved).unwrap();
        assert!(!scene.casts[2].overlay);
        assert!(active(&scene.casts[0]));
    }

    #[test]
    fn confirmed_warlock_blood_boil_requires_a_resolved_target() {
        let boil = |x| WarlockEvent::BloodBoil { target: [x, 0., 1.] };
        assert_eq!(boil(3.).start_skill().unwrap(), Some(380));
        for x in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(boil(x).start_skill().is_err());
        }
    }

    #[test]
    fn confirmed_warlock_bind_opening_requires_a_resolved_target() {
        use WarlockEvent::*;
        assert_eq!(EldritchBlastRemoved.start_skill().unwrap(), None);
        let state = EldritchBlastApplied { psychic_ward_blvl: Some(0) };
        assert_eq!(state.start_skill().unwrap(), Some(384));
        assert!(crate::classfx::connected_server_only(382));
        let opened = BindDemonOpened { target: [1., 2., 3.] };
        assert_eq!(opened.start_skill().unwrap(), Some(382));
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let missing = BindDemonOpened { target: [1., bad, 3.] };
            assert!(missing.start_skill().is_err());
        }
    }

    #[test]
    fn confirmed_warlock_installed_hit_chain_is_not_a_local_wall_explosion() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|e| e.to_string());
        let rows = tsv_rows(&read(MISSILES_TXT).unwrap());
        let row = |id| rows.iter().find(|r| int(r, "*ID") == Some(id)).unwrap();
        let (bolt, maker, cloud) = (row(697), row(736), row(705));
        assert_eq!(int(bolt, "pSrvHitFunc"), Some(41));
        assert_eq!(int(bolt, "pCltHitFunc"), None);
        assert!(wall_hit_missiles(bolt).is_empty());
        assert_eq!(bolt["CltHitSubMissile1"], maker["Missile"]);
        assert_eq!(maker["CltSubMissile1"], cloud["Missile"]);
        assert_eq!(int(cloud, "ClientSend"), Some(1));
        let map = json_of(&read, MISSILES_JSON).unwrap();
        assert_eq!(hd_missile(&map, &maker["Missile"]).as_deref(), Some("null"));
        assert!(entity_program(&read, &map, &maker["Missile"], "Miasma Bolt").is_err());
        assert_eq!(hd_missile(&map, &cloud["Missile"]).as_deref(), Some("miasma_sparks"));
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let skill = skills.iter().find(|r| int(r, "*Id") == Some(395)).unwrap();
        assert_eq!(skill["srvmissile"], bolt["Missile"]);
        let plan = missile_unit_plan(&read, &map, bolt, 395, &skill["skill"], Creation::Single, 0).unwrap();
        assert_eq!(plan.missile, bolt["Missile"]);
        assert!(plan.subs.is_empty() && plan.explosion.is_none());
    }

    #[test]
    fn confirmed_warlock_installed_mirrored_blades_uses_attachment_events() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|e| e.to_string());
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let row = skills.iter().find(|r| int(r, "*Id") == Some(392)).unwrap();
        assert_eq!(int(row, "cltdofunc"), Some(104));
        assert_eq!(int(row, "cltcalc2"), Some(4));
        assert!(crate::classfx::class_caster(&read, row, &[]).unwrap().is_none());
        assert!(plan(&read, 392).is_err());
        let timelines = json_of(&read, "data/hd/character/player/warlock/animation/combined.timelines").unwrap();
        for clip in ["1hs_MirroredBlades_A1", "1hs_MirroredBlades_A2"] {
            let events = timelines["timelines"][clip]["animationEvents"].as_array().unwrap();
            assert!(events.iter().any(|e| e["type"] == "AnimateMirroredAttachmentProperty"));
        }
    }

    #[test]
    fn bind_demon_warm_cache_reuses_a_successful_shared_overlay() {
        let skill = crate::classes::BIND_DEMON;
        let program = "data/hd/vfx/particles/overlays/warlock/warlock_shadow_cast_1/ShadowCastOverlay_Red.particles";
        let overlay = "warlock_shadow_cast_2";
        let mut plan = super::super::castapi::diabclip::clip_plan(skill, "Bind Demon", "", 0.);
        plan.caster = Some(CasterPlan {
            overlay: overlay.into(),
            definition: "data/hd/overlays/warlock/warlock_shadow_cast_2.json".into(),
            program: program.into(),
            offset: [0.; 3],
            hard_kill_on_destroy: false,
        });
        let mut report = vec![json!({"skill": skill, "refused": "old Bind Demon plan missing"})];
        assert!(!reuse_bind_demon_overlay(&report, &plan));
        report.push(json!({"skill": 376, "source": program, "key": "shared", "refused": "program load failed"}));
        assert!(!reuse_bind_demon_overlay(&report, &plan));
        report[1] = json!({"skill": 376, "source": program, "key": "shared", "records": 10});
        assert!(reuse_bind_demon_overlay(&report, &plan));
        plan.skill = 376;
        assert!(!reuse_bind_demon_overlay(&report, &plan));
    }

    #[test]
    fn merge_plans_preserves_ok_generic_plan_against_err_and_allows_ok_override() {
        let generic = super::super::castapi::diabclip::clip_plan(500, "Generic Skill", "fx/generic.particles", 1.0);
        let retail_generic = super::super::castapi::diabclip::clip_plan(6, "Generic Override", "fx/old.particles", 1.0);
        let specialized = super::super::castapi::diabclip::clip_plan(6, "Specialized Class", "fx/specialized.particles", 1.0);
        let recovered = super::super::castapi::diabclip::clip_plan(7, "Recovered", "fx/recovered.particles", 1.0);
        let mut plans = BTreeMap::from([
            (500, Ok(generic.clone())),
            (6, Ok(retail_generic)),
            (7, Err("prior refusal".to_string())),
        ]);
        merge_plans(
            &mut plans,
            vec![
                (500, Err("class_plans refused".to_string())),
                (6, Ok(specialized.clone())),
                (7, Ok(recovered.clone())),
                (8, Err("fresh refusal".to_string())),
            ],
        );
        assert_eq!(plans[&500].as_ref().unwrap().program, generic.program);
        assert_eq!(plans[&6].as_ref().unwrap().program, specialized.program);
        assert_eq!(plans[&7].as_ref().unwrap().program, recovered.program);
        assert_eq!(plans[&8].as_ref().unwrap_err(), "fresh refusal");
    }

    #[test]
    fn merge_prepared_plan_preserves_ok_plan_against_err_and_overrides_on_ok() {
        let generic = super::super::castapi::diabclip::clip_plan(500, "Generic Skill", "fx/generic.particles", 1.0);
        let specialized = super::super::castapi::diabclip::clip_plan(500, "Specialized Skill", "fx/specialized.particles", 1.0);
        let mut plans = vec![generic.clone()];
        let mut report = vec![json!({"skill": 6, "refused": "table refusal"})];
        merge_prepared_plan(&mut plans, &mut report, 500, Err("class refusal".into()), false);
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].program, generic.program);
        assert!(report.iter().all(|r| r["skill"] != 500));

        merge_prepared_plan(&mut plans, &mut report, 500, Ok(specialized.clone()), false);
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].program, specialized.program);

        let ported = super::super::castapi::diabclip::clip_plan(6, "Ported Skill", "fx/ported.particles", 1.0);
        merge_prepared_plan(&mut plans, &mut report, 6, Ok(ported.clone()), true);
        assert!(report.iter().all(|r| r["skill"] != 6));
        assert!(plans.iter().any(|p| p.skill == 6 && p.program == ported.program));

        merge_prepared_plan(&mut plans, &mut report, 9, Err("unplanned refusal".into()), false);
        assert!(report.iter().any(|r| r["skill"] == 9 && r["refused"] == "unplanned refusal"));
    }

    #[test]
    fn empty_program_plans_start_cleanly_for_monster_missiles_and_carrier_casts() {
        let monster_key = crate::map_monster_missile::plan_key(135);
        let err_key = crate::map_monster_missile::plan_key(139);
        let empty_monster = super::super::castapi::diabclip::clip_plan(monster_key, "raven1", "", 2.0);
        let empty_carrier = super::super::castapi::diabclip::clip_plan(500, "Carrier Cast", "", 1.0);
        let missing_prog = super::super::castapi::diabclip::clip_plan(501, "Missing Program", "fx/missing.particles", 1.0);
        let mut state = State {
            plans: BTreeMap::from([
                (monster_key, Ok(empty_monster)),
                (err_key, Err("refused monster".into())),
                (500, Ok(empty_carrier)),
                (501, Ok(missing_prog)),
            ]),
            timelines: None,
            effects: BTreeMap::new(),
            announced: BTreeSet::new(),
            missiles: None,
            lazy: None,
        };

        let make_launch = |plan_key| crate::map_monster_missile::Launch {
            serial: 1,
            unit: 10,
            monstats: "bloodraven".into(),
            missile: "raven1".into(),
            plan_key,
            origin: [0.0; 3],
            dir: [1.0, 0.0, 0.0],
            speed_world_per_s: 12.0,
            life_s: 2.0,
            shared: Arc::new(crate::map_monster_missile::FlightShared::default()),
            policies: Vec::new(),
        };
        assert!(CastFx::monster_missile_with_state(&mut state, &make_launch(monster_key)).unwrap().is_empty());
        assert!(CastFx::monster_missile_with_state(&mut state, &make_launch(err_key)).is_err());
        assert!(CastFx::monster_missile_with_state(&mut state, &make_launch(crate::map_monster_missile::plan_key(999))).is_err());

        let catalogue = Catalogue { effects: BTreeMap::new() };
        let mut caster = Caster::shaped(1, [0.0; 16], "cast", 0.5, 0.0, 500);
        caster.world = None;
        caster.name = "Carrier Cast".into();
        let cast = PendingCast {
            avatar: AvatarId::Sorceress,
            skill: 500,
            origin: [0.0; 3],
            target: [4.0, 0.0, 0.0],
            release_delay_s: 0.0,
        };
        let mut part = crate::runcast::Part::Press;
        let started = CastFx::start_fx_with_state(&mut state, Path::new("."), &catalogue, &caster, &cast, &mut part).unwrap();
        assert!(started.is_empty());
        assert_eq!(part, crate::runcast::Part::All);

        let missing_cast = PendingCast { skill: 501, ..cast };
        let mut part2 = crate::runcast::Part::All;
        let Err(err) = CastFx::start_fx_with_state(&mut state, Path::new("."), &catalogue, &caster, &missing_cast, &mut part2) else {
            panic!("expected missing-program error");
        };
        assert!(format!("{err}").contains("fx/missing.particles not in the catalogue"), "{err}");
    }

    #[test]
    fn melee_normal_attack_needs_no_release_point() {
        let catalogue = Catalogue { effects: BTreeMap::new() };
        let cast = PendingCast { avatar: AvatarId::Sorceress, skill: crate::classfx::amazon::ATTACK, origin: [0.0; 3], target: [4.0, 0.0, 0.0], release_delay_s: 0.0 };
        for clip in ["stf_attack1", "1hs_attack1", "2ht_attack2", "hth_attack1", "ht1_attack1"] {
            let mut caster = Caster::shaped(1, [0.0; 16], clip, 0.8, 0.0, crate::classfx::amazon::ATTACK);
            caster.world = None;
            caster.name = "Attack".into();
            let mut part = crate::runcast::Part::Press;
            assert!(CastFx::start_part(Path::new("."), &catalogue, &caster, &cast, &mut part).unwrap().is_empty(), "{clip}");
            assert_eq!(part, crate::runcast::Part::All);
        }
        assert!(["bow_attack1", "xbw_attack1"].into_iter().all(crate::classfx::amazon::shooting_clip));
    }

    #[test]
    fn empty_direct_cast_does_not_invent_a_light_without_a_renderer() {
        use d2r_particles::pvm::{EffectProgram, asset::{Model, Object}, bind::LayerProgram};

        let mut program = EffectProgram::from_layers_and_model(
            vec![LayerProgram { id: 0, source_uid: "$00000001".into(), ..LayerProgram::default() }],
            Model {
                version: (2, 9, 5),
                revision: 8000,
                objects: vec![Object { uid: 1, kind: "CLayerCompileCache".into(), fields: Vec::new() }],
            },
        );
        program.child_rsm = Some(1);
        let program = Arc::new(program);
        let key = "data/hd/vfx/particles/test/fx_light_only.particles".to_string();
        let pe = Arc::new(ParticleEffect {
            key: key.clone(),
            bundle: PathBuf::from("direct/cast/bundles/fx-test-light"),
            duration: 10.0,
            bounds: [-5.0, -5.0, -5.0, 5.0, 5.0, 5.0],
            records: Vec::new(),
            geometry: Vec::new(),
            textures: Vec::new(),
            atlas_tiles: Vec::new(),
            direct_pvm: Some(Arc::new(super::DirectEffect {
                legacy: PathBuf::new(),
                program,
                templates: Vec::new(),
            })),
        });
        let native = Arc::new(NativeEffect::load(Path::new("."), pe.clone()).unwrap());
        let unit = super::castapi::EffectUnit {
            missile: None,
            program: key.clone(),
            label: "light_only_test".into(),
            anchor: [2.0, 0.0, 3.0],
            offset: [0.0, 1.0, 0.0],
            motion: Arc::new(super::castapi::Fixed { dir: [0.0, 0.0, 1.0] }),
            life_s: 0.1,
            delay_s: 0.0,
            missile_frames: None,
            track: None,
            running_for_life: true,
            light: true,
            host_ints: Vec::new(),
            hide_at_end: false,
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        };
        let release = Release { time: 0.0, bone: String::new(), offset: [0.0; 3] };
        let mut fx = CastFx::from_bound_unit(native, unit, &release, None, 0, 1, false).unwrap();
        assert!(fx.light_input().is_none(), "no light before first simulation tick");

        let id: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let cat = Catalogue { effects: BTreeMap::from([(key.clone(), pe)]) };
        fx.step_at(&id, 10.0).unwrap();
        assert!(fx.frames.is_empty());
        assert!(fx.report.live_ticks > 0 && !fx.report.finished);
        assert!(fx.light_input().is_none(), "requesting lights cannot add a missing light renderer");
        let parts = fx.draw(&cat).expect("zero-record catalogue entry draws cleanly");
        assert_eq!(parts.len(), 1);
        assert!(parts[0].1.is_empty());

        fx.step_at(&id, 10.12).unwrap();
        assert!(fx.report.finished);
        assert!(fx.light_input().is_none());
    }

    #[test]
    fn geometry_light_only_cast_stays_alive_past_range_until_light_dies_or_cap() {
        use d2r_particles::pvm::{
            EffectProgram,
            asset::{Field, Model, Object},
            bind::{LayerProgram, Renderer, RendererInput},
            vm::Rv,
        };

        fn link_array(ids: &[u32]) -> Vec<u8> {
            let mut out = Vec::with_capacity(4 + ids.len() * 4);
            out.extend_from_slice(&(ids.len() as u32).to_le_bytes());
            for id in ids {
                out.extend_from_slice(&id.to_le_bytes());
            }
            out
        }

        fn const_field(uid: u32, slot: u32, storage_size: u32, field_type: u32) -> Object {
            Object {
                uid,
                kind: "CLayerCompileCacheField".into(),
                fields: vec![
                    Field::new("FieldNameID", "uint", &0u32.to_le_bytes(), "", Vec::new()),
                    Field::new("FieldFlags", "uint", &4u32.to_le_bytes(), "", Vec::new()),
                    Field::new("FieldConstantSlot", "uint", &slot.to_le_bytes(), "", Vec::new()),
                    Field::new("FieldStorageSize", "uint", &storage_size.to_le_bytes(), "", Vec::new()),
                    Field::new("FieldType", "uint", &field_type.to_le_bytes(), "", Vec::new()),
                ],
            }
        }

        let mut const_data = Vec::with_capacity(4 + 4 * 32);
        const_data.extend_from_slice(&((4 * 32) as u32).to_le_bytes());
        for w in [0.0f32, 2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0] {
            const_data.extend_from_slice(&w.to_bits().to_le_bytes());
        }
        for w in [1.0f32, 0.5, 0.25, 1.0, 1.0, 0.5, 0.25, 1.0] {
            const_data.extend_from_slice(&w.to_bits().to_le_bytes());
        }
        for _ in 0..8 {
            const_data.extend_from_slice(&5000.0f32.to_bits().to_le_bytes());
        }
        for _ in 0..8 {
            const_data.extend_from_slice(&20.0f32.to_bits().to_le_bytes());
        }

        let mut program = EffectProgram::from_layers_and_model(
            vec![LayerProgram {
                id: 0,
                source_uid: "$00000001".into(),
                external_count: 1,
                inv_life_slot: Some(0),
                renderers: vec![Renderer {
                    class: 0,
                    inputs: vec![
                        RendererInput { semantic: 0, storage: 0, additional_field_type: None, name: String::new() },
                        RendererInput { semantic: 100, storage: 1, additional_field_type: None, name: "Light.Color".into() },
                        RendererInput { semantic: 101, storage: 2, additional_field_type: None, name: "Light.Power".into() },
                        RendererInput { semantic: 102, storage: 3, additional_field_type: None, name: "LightAttenuation.Range".into() },
                    ],
                    model: None,
                }],
                ..LayerProgram::default()
            }],
            Model {
                version: (2, 9, 5),
                revision: 8000,
                objects: vec![
                    Object {
                        uid: 1,
                        kind: "CLayerCompileCache".into(),
                        fields: vec![
                            Field::new("Renderers", "link[]", &link_array(&[2]), "", Vec::new()),
                            Field::new("Fields", "link[]", &link_array(&[6, 7, 8, 9]), "", Vec::new()),
                            Field::new("ConstantData", "uint[]", &const_data, "", Vec::new()),
                        ],
                    },
                    Object {
                        uid: 2,
                        kind: "CLayerCompileCacheRenderer".into(),
                        fields: vec![
                            Field::new("FeatureSetPath", "string", &[], "vfx/materials/Diablo_Light.pkma", Vec::new()),
                            Field::new("RendererClass", "uint", &0u32.to_le_bytes(), "", Vec::new()),
                            Field::new("Properties", "link[]", &link_array(&[3, 4, 5]), "", Vec::new()),
                        ],
                    },
                    Object {
                        uid: 3,
                        kind: "CLayerCompileCacheRendererProperty".into(),
                        fields: vec![
                            Field::new("PropertyName", "string", &[], "GeometryLight", Vec::new()),
                            Field::new("PropertyValueNumeric", "uint", &1u32.to_le_bytes(), "", Vec::new()),
                        ],
                    },
                    Object {
                        uid: 4,
                        kind: "CLayerCompileCacheRendererProperty".into(),
                        fields: vec![
                            Field::new("PropertyName", "string", &[], "Decal", Vec::new()),
                            Field::new("PropertyValueNumeric", "uint", &0u32.to_le_bytes(), "", Vec::new()),
                        ],
                    },
                    Object {
                        uid: 5,
                        kind: "CLayerCompileCacheRendererProperty".into(),
                        fields: vec![
                            Field::new("PropertyName", "string", &[], "LightAttenuation.AttenuationSteepness", Vec::new()),
                            Field::new("PropertyValueNumeric", "uint", &0.2f32.to_bits().to_le_bytes(), "", Vec::new()),
                        ],
                    },
                    const_field(6, 0, 16, 34),
                    const_field(7, 1, 16, 34),
                    const_field(8, 2, 4, 31),
                    const_field(9, 3, 4, 31),
                ],
            },
        );
        program.child_rsm = Some(1);
        let program = Arc::new(program);
        let key = "data/hd/vfx/particles/test/fx_geometry_light_tail.particles".to_string();
        let pe = Arc::new(ParticleEffect {
            key: key.clone(),
            bundle: PathBuf::from("direct/cast/bundles/fx-test-geom-light"),
            duration: 10.0,
            bounds: [-5.0, -5.0, -5.0, 5.0, 5.0, 5.0],
            records: Vec::new(),
            geometry: Vec::new(),
            textures: Vec::new(),
            atlas_tiles: Vec::new(),
            direct_pvm: Some(Arc::new(super::DirectEffect {
                legacy: PathBuf::new(),
                program,
                templates: Vec::new(),
            })),
        });
        let native = Arc::new(NativeEffect::load(Path::new("."), pe).unwrap());
        let make_fx = |light: bool| {
            let unit = super::castapi::EffectUnit {
                missile: None,
                program: key.clone(),
                label: "geom_light_tail_test".into(),
                anchor: [2.0, 0.0, 3.0],
                offset: [0.0, 1.0, 0.0],
                motion: Arc::new(super::castapi::Fixed { dir: [0.0, 0.0, 1.0] }),
                life_s: 0.1,
                delay_s: 0.0,
                missile_frames: None,
                track: None,
                running_for_life: true,
                light,
                host_ints: Vec::new(),
                hide_at_end: false,
                seed: None,
                policies: Vec::new(),
                model_missile: false,
            };
            let release = Release { time: 0.0, bone: String::new(), offset: [0.0; 3] };
            CastFx::from_bound_unit(native.clone(), unit, &release, None, 0, 1, false).unwrap()
        };
        let id: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let step_to = |fx: &mut CastFx, start: f64, target_age: f64| {
            let mut age = 0.05;
            while age < target_age {
                fx.step_at(&id, start + age).unwrap();
                age += 0.05;
            }
            fx.step_at(&id, start + target_age).unwrap();
        };

        let mut fx = make_fx(true);
        assert!(fx.light_input().is_none(), "no light before the first simulation tick");
        fx.step_at(&id, 10.0).unwrap();
        assert!(fx.frames.is_empty());
        assert!(fx.light_input().is_some(), "a light renderer works without mesh records");
        fx.inst.pools[0].particles[0].life_ratio = 0.0;
        fx.inst.pools[0].ext[0] = Rv::scalar(1.0 / 0.5);
        step_to(&mut fx, 10.0, 0.25);
        assert!(!fx.report.finished, "live GeometryLight particle keeps cast alive past range_s");
        assert!(fx.light_input().is_some());
        step_to(&mut fx, 10.0, 0.65);
        assert!(fx.report.finished, "cast finishes once GeometryLight particle dies");
        assert!(fx.light_input().is_none());

        let mut capped = make_fx(true);
        capped.step_at(&id, 20.0).unwrap();
        capped.inst.pools[0].particles[0].life_ratio = 0.0;
        capped.inst.pools[0].ext[0] = Rv::scalar(0.01);
        step_to(&mut capped, 20.0, 2.0);
        assert!(!capped.report.finished, "long-lived GeometryLight stays alive before AFTER_RANGE_CAP_S");
        step_to(&mut capped, 20.0, f64::from(0.1 + AFTER_RANGE_CAP_S + 0.1));
        assert!(capped.report.finished, "AFTER_RANGE_CAP_S still caps long-lived GeometryLight casts");

        let mut unlit = make_fx(false);
        unlit.step_at(&id, 30.0).unwrap();
        unlit.inst.pools[0].particles[0].life_ratio = 0.0;
        unlit.inst.pools[0].ext[0] = Rv::scalar(0.01);
        step_to(&mut unlit, 30.0, 0.2);
        assert!(unlit.report.finished, "self.light=false does not extend cast lifetime past range_s");

        let params = String::from_utf8(d2r_assets::prepared::Preparer::params(&CastSorc(vec![36]))).unwrap();
        assert!(params.contains(crate::map_particle_lights::pack_params()), "{params}");
    }

    fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::read_under(&repo().join(EXTRACTED), rel).map_err(|e| format!("{rel}: {e}"))
    }
    /// monster torch_fix (flame at the Sorceress's feet): a caster overlay takes the caster
    /// root, an equipment effect (Fallen torch flame) and a missile keep their own anchor and heading.
    #[test]
    fn equipment_effect_never_follows_the_caster_root() {
        let own = ([40.0, 1.5, -12.0], [0.0, 0.0, 1.0]);
        let (root, dir) = (Some([3.0, 0.0, 2.0]), Some([1.0, 0.0, 0.0]));
        assert_eq!(caster_follow(true, true, own, root, dir), own, "equipment effect");
        assert_eq!(caster_follow(false, false, own, root, dir), own, "missile");
        assert_eq!(caster_follow(true, false, own, root, dir), ([3.0, 0.0, 2.0], [1.0, 0.0, 0.0]), "caster overlay");
        assert_eq!(caster_follow(true, false, own, None, None), own, "caster overlay, follow off");
    }
    /// At 34 fps in 4K, casts ran one tick per presented frame. With the cast clock the same cast
    /// at 30, 60 and 144 fps runs the same ticks by the same wall time and ends (Range) within one frame of it.
    #[test]
    fn cast_ticks_follow_wall_time_at_any_frame_rate() {
        let range_ticks = 147usize; // the Fire Bolt caster overlay in the reference log (2.45 s)
        let mut ends = Vec::new();
        for fps in [30.0f32, 60.0, 144.0] {
            let mut clock = CastClock::default();
            let start = clock.t;
            let mut done = 0usize;
            let mut end_t = None;
            let mut at_1s = None;
            for _ in 0..(fps as usize * 4) {
                clock.advance(1.0 / fps);
                let (last, clipped) = ticks_due((clock.t - start) as f32, done);
                assert!(!clipped, "{fps} fps clipped");
                done = done.max(last);
                if at_1s.is_none() && clock.t >= 1.0 - 1e-6 {
                    at_1s = Some(done);
                }
                if end_t.is_none() && done >= range_ticks {
                    end_t = Some(clock.t);
                }
            }
            assert_eq!(at_1s, Some(61), "{fps} fps: ticks 0..=60 by 1 s");
            let e = end_t.unwrap();
            assert!((e - (range_ticks - 1) as f64 / 60.0).abs() <= 1.0 / fps as f64 + 1e-6, "{fps} fps ends at {e}");
            ends.push(e);
        }
        assert!(ends.iter().all(|e| (e - ends[1]).abs() < 1.0 / 29.0), "{ends:?}");
        // The old per-frame stepping (now = frame / 60) ran 34 ticks per wall second at 34 fps.
        let (last, clipped) = ticks_due(0.5, 0);
        assert_eq!((last, clipped), (8, true), "catch-up cap");
        assert_eq!(ticks_due(-0.1, 3), (3, false));
    }
    /// root 02:11 (a)/(b): the Nova missile program (`electric_nova_missile`) for 45 ticks under identical owner
    /// motion. (a) Two root words (the per-missile seeds) give different particle states, so one simulation drawn
    /// 64 times would replace the per-missile random state. (b) PVM tick cost of 64 missiles, serial and split
    /// over scoped threads like `step_all`.
    #[test]
    #[ignore = "reads the installed tables"]
    fn nova_missile_seeds_and_pvm_cost() {
        use d2r_particles::pvm::EffectProgram;
        let p = plan(&read, 48).unwrap();
        let program = Arc::new(EffectProgram::bind(&read(&p.program).unwrap()).unwrap());
        let range_s = p.range_s();
        let speed = p.speed_world_per_s;
        let new = |root_word: u32| {
            let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word }, slot_rule: SlotRule::Native, missile_frames: Some((p.range_frames, CLASSIC_HZ)), native_axes: true, ..Default::default() };
            new_instance(program.clone(), cfg).unwrap()
        };
        let tick = |inst: &mut EffectInstance, k: usize| {
            let t = k as f32 / 60.0;
            let moving = t < range_s;
            inst.set_owner_velocity(if moving { [0.0, 0.0, speed] } else { [0.0; 3] });
            inst.set_owner_pose([0.0, 0.0, speed * t.min(range_s)], heading_quat([0.0, 0.0, 1.0]));
            inst.tick_frame(1.0 / 60.0).unwrap();
        };
        let state = |inst: &EffectInstance| -> (usize, Vec<[u32; 4]>) {
            let live = inst.pools.iter().map(|pl| pl.particles.iter().filter(|q| !q.is_dead()).count()).sum();
            (live, inst.pools.iter().flat_map(|pl| pl.ext.iter().map(|e| e.l)).collect())
        };
        let ticks = 45;
        let (mut a, mut b, mut a2) = (new(root_word_policy(&p.program, 1)), new(root_word_policy(&p.program, 2)), new(root_word_policy(&p.program, 1)));
        let mut first_diff = None;
        for k in 0..ticks {
            tick(&mut a, k);
            tick(&mut b, k);
            tick(&mut a2, k);
            assert_eq!(state(&a), state(&a2), "same seed must repeat (tick {k})");
            if first_diff.is_none() && state(&a) != state(&b) {
                first_diff = Some(k);
            }
        }
        let (la, sa) = state(&a);
        let (lb, sb) = state(&b);
        let differing = sa.iter().zip(&sb).filter(|(x, y)| x != y).count();
        eprintln!("NOVA SEEDS: first state difference at tick {first_diff:?}; at tick {ticks}: live {la} vs {lb}, {differing} of {} ext words differ", sa.len());
        assert!(first_diff.is_some(), "the Nova missile program does not consume its seed");
        // (b) 64 missiles, PVM ticks only (no frame packaging, no draw build).
        let mut serial: Vec<EffectInstance> = (0..64).map(|i| new(root_word_policy(&p.program, i))).collect();
        let t0 = std::time::Instant::now();
        let mut per_tick = Vec::new();
        for k in 0..ticks {
            let tk = std::time::Instant::now();
            for inst in serial.iter_mut() {
                tick(inst, k);
            }
            per_tick.push(tk.elapsed().as_secs_f64() * 1e3);
        }
        let serial_ms = t0.elapsed().as_secs_f64() * 1e3;
        let worst = per_tick.iter().cloned().fold(0.0, f64::max);
        let workers = crate::workers::cores().saturating_sub(1).clamp(1, STEP_WORKERS);
        let mut par: Vec<EffectInstance> = (0..64).map(|i| new(root_word_policy(&p.program, i))).collect();
        let t1 = std::time::Instant::now();
        for k in 0..ticks {
            let mut parts: Vec<Vec<&mut EffectInstance>> = (0..workers).map(|_| Vec::new()).collect();
            for (i, inst) in par.iter_mut().enumerate() {
                parts[i % workers].push(inst);
            }
            std::thread::scope(|sc| {
                for part in parts {
                    sc.spawn(move || {
                        for inst in part {
                            tick(inst, k);
                        }
                    });
                }
            });
        }
        let par_ms = t1.elapsed().as_secs_f64() * 1e3;
        eprintln!("NOVA PVM COST: 64 missiles x {ticks} ticks: serial {serial_ms:.1} ms ({:.3} ms per missile tick, {:.2} ms mean / {worst:.2} ms worst per 60 Hz tick of the ring); split over {workers} scoped threads {par_ms:.1} ms ({:.2} ms per ring tick, x{:.1})", serial_ms / (64.0 * ticks as f64), serial_ms / ticks as f64, par_ms / ticks as f64, serial_ms / par_ms);
        for (x, y) in serial.iter().zip(&par) {
            assert_eq!(state(x), state(y), "parallel stepping changes no state");
        }
    }
    #[test]
    fn idle_oak_admission_waits_for_a_due_local_frame() {
        use super::super::castapi::{CastInput, CastTicker, TickCtx, TickOut, EffectUnit};
        use std::sync::Arc;
        struct Probe(Arc<Mutex<Vec<u64>>>);
        impl CastTicker for Probe {
            fn frame(&mut self, _: u32, _: &TickCtx) -> TickOut {
                panic!("an idle pass advanced the general ticker")
            }
            fn idle_oak_body(&mut self, actor: u64) -> Option<EffectUnit> {
                self.0.lock().unwrap().push(actor);
                None
            }
        }
        let calls = Arc::new(Mutex::new(Vec::new()));
        let plan = super::super::castapi::diabclip::clip_plan(226, "Oak", "body", 1.0);
        let avatar = AvatarId::Sorceress;
        let pending = PendingCast { avatar, skill: 226, origin: [0.0; 3], target: [0.0; 3], release_delay_s: 0.0 };
        let cast = CastInput {
            origin: pending.origin, target: pending.target, facing: [0.0, 0.0, 1.0],
            release: Release { time: 0.0, bone: String::new(), offset: [0.0; 3] },
            release_rel: None, clip: String::new(), clip_s: 1.0, caster: None, grid: None,
        };
        let mut t = Ticking {
            skill: 236, pending, name: String::new(), avatar, other: None, caster_pos: cast.origin,
            plan, cast, ticker: Box::new(Probe(calls.clone())), start: None, done: 0, units: 0,
            caster_active: false, held_since: None, clipped: false,
        };
        let actor = crate::map_cows::companions::FRIENDLY_BIT | 11;
        assert!(idle_oak_unit(&mut t, actor, 0.0).is_none());
        t.skill = 226;
        t.other = Some(7);
        assert!(idle_oak_unit(&mut t, actor, 0.5).is_none());
        assert_eq!(t.start, None);
        t.other = None;
        assert!(idle_oak_unit(&mut t, actor, 1.0).is_none());
        assert!(idle_oak_unit(&mut t, actor, 1.02).is_none());
        assert!(calls.lock().unwrap().is_empty());
        assert!(idle_oak_unit(&mut t, actor, 1.04).is_none());
        assert_eq!(calls.lock().unwrap().as_slice(), &[actor]);
        assert_eq!(t.done, 0);
    }

    #[cfg(feature = "map-viewer")]
    #[test]
    #[ignore = "installed Armageddon direct binding and actor assets"]
    fn installed_armageddon_prebound_standard_body_controls_ahead() {
        use super::super::castapi::{CastSkill, druid::{ARMAGEDDON, ARMAGEDDON_SKILL}};
        use super::super::standard_body::{routed, rock_ahead};
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let plan = ARMAGEDDON_SKILL.plan(&read).unwrap();
        let program = plan.program.clone();
        let mut catalogue = Catalogue { effects: BTreeMap::new() };
        let state = build_phased_direct(
            &mut catalogue, game.mirror(), game.mirror(), BTreeMap::from([(ARMAGEDDON, Ok(plan))]),
            None, None, &read, false, None, false, std::time::Instant::now(), Vec::new(),
        ).unwrap();
        let bound = state.effects.get(&program).map(Arc::as_ref);
        assert!(bound.is_some());
        assert_eq!(rock_ahead::bound(&program, bound), routed(&program));
        assert!(!rock_ahead::bound(&program, None));
        assert!(!rock_ahead::bound("unrelated", bound));
    }

    #[test]
    fn confirmed_hurricane_ticker_wakes_empty_streamer_and_ends_cleanly() {
        use super::super::castapi::chargedbolt::{cell_centre_world, world_cell};
        use super::super::castapi::druid::{HURRICANE, HURRICANE_SKILL};
        use super::super::castapi::{druid_state as ds, CastSkill};
        use crate::world_frame::DruidState;

        let _lock = ds::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        struct Restore {
            state: Option<State>,
            tickers: Vec<Ticking>,
            clock: Option<CastClock>,
        }
        impl Drop for Restore {
            fn drop(&mut self) {
                if let Ok(mut g) = STATE.lock() {
                    *g = self.state.take();
                }
                if let Ok(mut g) = TICKERS.lock() {
                    *g = std::mem::take(&mut self.tickers);
                }
                if let Ok(mut g) = CAST_CLOCK.lock() {
                    *g = self.clock.take();
                }
                player_caster::clear_other();
                ds::reset();
                ds::set_server(false);
            }
        }
        let _restore = Restore {
            state: STATE.lock().unwrap_or_else(|p| p.into_inner()).take(),
            tickers: std::mem::take(&mut *TICKERS.lock().unwrap_or_else(|p| p.into_inner())),
            clock: CAST_CLOCK.lock().unwrap_or_else(|p| p.into_inner()).take(),
        };
        player_caster::clear_other();
        ds::reset();
        ds::set_server(true);

        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let plan = HURRICANE_SKILL.plan(&read).unwrap();
        let mut catalogue = Catalogue { effects: BTreeMap::new() };
        let state = build_phased_direct(
            &mut catalogue,
            game.mirror(),
            game.mirror(),
            BTreeMap::from([(HURRICANE, Ok(plan))]),
            None,
            None,
            &read,
            false,
            None,
            false,
            std::time::Instant::now(),
            Vec::new(),
        )
        .unwrap();
        *STATE.lock().unwrap_or_else(|p| p.into_inner()) = Some(state);

        let mut streamer = ParticleStreamer::new(Arc::new(catalogue), BTreeMap::new()).unwrap();
        let player = 1u32;
        let origin = [0.0f32, 0.0, 0.0];
        let moved = [20.0f32, 0.0, 10.0];
        let identity = glam::Mat4::IDENTITY.to_cols_array();
        let view = identity;
        let projection = glam::Mat4::from_scale(glam::Vec3::splat(1.0 / 256.0)).to_cols_array();

        ds::set_local(Some(player));
        ds::replace(vec![DruidState {
            player,
            skill: HURRICANE,
            activation: 1,
            remote_generation: None,
            meteors_xz: Vec::new(),
        }]);
        set_other_roots([(player, origin, identity)]);
        assert!(!druid_ticker_pending());
        #[cfg(feature = "map-viewer")]
        bind_druid_in_scene(&mut streamer, player, HURRICANE);
        #[cfg(not(feature = "map-viewer"))]
        bind_druid(player, HURRICANE);
        #[cfg(feature = "map-viewer")]
        assert!(!streamer.armageddon_pending);
        assert!(druid_ticker_pending());
        assert!(streamer.casts.is_empty(), "Hurricane starts with no caster overlay");

        let mut total_draws = 0usize;
        for step in 0..8 {
            let mut stats = ParticleFrameStats::default();
            let draws = streamer.select(f64::from(step) / 25.0, &view, &projection, &mut stats);
            total_draws += draws.len();
        }
        assert!(
            !streamer.casts.is_empty(),
            "empty ParticleStreamer::select must wake and run the confirmed Hurricane ticker"
        );
        assert!(
            streamer.casts.iter().all(|fx| fx.other == Some(player) && fx.report.class_skill == Some(HURRICANE)),
            "spawned units must belong to the confirmed Hurricane owner"
        );
        assert!(total_draws > 0, "Hurricane ticker units must emit visible ParticleDraws");

        // Moving the caster root updates the anchor of newly spawned Hurricane units.
        set_other_roots([(player, moved, identity)]);
        let moved_anchor = cell_centre_world(world_cell(moved), moved[1]);
        for step in 8..12 {
            let mut stats = ParticleFrameStats::default();
            let _ = streamer.select(f64::from(step) / 25.0, &view, &projection, &mut stats);
        }
        assert!(
            streamer.casts.iter().any(|fx| fx.anchor == moved_anchor),
            "Hurricane must follow the moving caster root"
        );

        // Ending state 144 removes the ticker and clears all active Hurricane units.
        assert_eq!(ds::replace(Vec::new()), vec![(player, HURRICANE)]);
        let _ = end_druid(&mut streamer, player, HURRICANE);
        assert!(!druid_ticker_pending());
        let mut end_stats = ParticleFrameStats::default();
        let end_draws = streamer.select(12.0 / 25.0, &view, &projection, &mut end_stats);
        assert!(end_draws.is_empty(), "ended Hurricane must emit no draws");
        assert!(streamer.casts.is_empty(), "ended Hurricane must retire all units");
    }

    /// castapi ticker: due 25 Hz game frames on the cast clock, in order, from frame 1; units returned per
    /// frame; done ends it; the caster root falls back to the last root seen when the hook names another avatar.
    #[test]
    fn ticker_runs_due_game_frames_in_order() {
        use super::super::castapi::{CastTicker, CastInput, TickCtx, TickOut, EffectUnit};
        struct Every5 {
            seen: std::sync::Arc<Mutex<Vec<(u32, f32, [f32; 3])>>>,
        }
        impl CastTicker for Every5 {
            fn frame(&mut self, frame: u32, ctx: &TickCtx) -> TickOut {
                self.seen.lock().unwrap().push((frame, ctx.t_s, ctx.caster_pos));
                let units = if frame % 5 == 0 { vec![EffectUnit::ground(ctx.plan, ctx.cast, ctx.caster_pos, 0.0, 1.0)] } else { Vec::new() };
                TickOut { units, done: frame >= 12 }
            }
        }
        let plan = MissilePlan { skill: 57, skill_name: "Thunder Storm".into(), creation: Creation::Single, missile: "m".into(), vel: 0, subtiles_per_frame: 0.0, speed_world_per_s: 0.0, range_frames: 25.0, accel: 0, light: None, explosion: None, always_explode: false, entity: String::new(), programs: Vec::new(), program: "p".into(), offset: [0.0; 3], track_transition: None, subs: Vec::new(), caster: None, caster_withheld: None, model_missile: false };
        let cast = CastInput { origin: [1.0, 0.0, 2.0], target: [1.0, 0.0, 9.0], facing: [0.0, 0.0, 1.0], release: Release { time: 0.25, bone: "x".into(), offset: [0.0; 3] }, release_rel: None, clip: "c".into(), clip_s: 1.0, caster: None, grid: None };
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let mut t = Ticking { skill: 57, pending: PendingCast { avatar: AvatarId::Sorceress, skill: 57, origin: cast.origin, target: cast.target, release_delay_s: 0.25 }, name: "Thunder Storm".into(), avatar: AvatarId::Sorceress, other: None, caster_pos: cast.origin, plan, cast, ticker: Box::new(Every5 { seen: seen.clone() }), start: None, done: 0, units: 0, caster_active: false, held_since: None, clipped: false };
        use super::super::buff::AvatarRoot;
        let sorc = |x: f32| Some(AvatarRoot { avatar: AvatarId::Sorceress, at: [x, 0.0, 2.0], yaw: 0.0 });
        let diablo = Some(AvatarRoot { avatar: AvatarId::Diablo, at: [99.0, 0.0, 99.0], yaw: 0.0 });
        let (u, done) = tick_one(&mut t, 10.0, None, None); // cast frame: nothing runs; no hook: cast.origin
        assert!(u.is_empty() && !done && t.done == 0 && !t.caster_active);
        let (u, done) = tick_one(&mut t, 10.0 + 4.5 / 25.0, sorc(3.0), None); // frames 1..=4, caster moved
        assert!(u.is_empty() && !done && t.done == 4 && t.caster_active);
        let (u, done) = tick_one(&mut t, 10.0 + 10.0 / 25.0, diablo, None); // frames 5..=10: two units; last root kept
        assert_eq!((u.len(), done, t.done), (2, false, 10));
        assert!(!t.caster_active && t.caster_pos == [3.0, 0.0, 2.0]);
        assert!((u[0].delay_s - 0.25).abs() < 1e-6, "ground() adds the release time");
        assert_eq!(u[0].anchor, [3.0, 0.0, 2.0]);
        let (u, done) = tick_one(&mut t, 11.0, sorc(4.0), None); // 25 frames due, 8 run at most; done at 12
        assert_eq!((u.len(), done, t.done), (0, true, 12));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.iter().map(|s| s.0).collect::<Vec<_>>(), (1..=12).collect::<Vec<_>>());
        assert!(seen.iter().all(|s| (s.1 - s.0 as f32 / 25.0).abs() < 1e-6));
        assert_eq!(seen.iter().map(|s| s.2[0]).collect::<Vec<_>>(), vec![3.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0, 4.0, 4.0]);
    }
    /// held: the ticker sees the cast button of its own skill and caster only, held_s on the cast clock from the
    /// first frame that saw it held, input_present once the input side has reported.
    #[test]
    fn ticker_reads_the_held_cast_button() {
        use super::super::castapi::{CastHeld, CastTicker, CastInput, TickCtx, TickOut};
        struct Rec(std::sync::Arc<Mutex<Vec<(u32, bool, f32, bool)>>>);
        impl CastTicker for Rec {
            fn frame(&mut self, frame: u32, ctx: &TickCtx) -> TickOut {
                self.0.lock().unwrap().push((frame, ctx.held, ctx.held_s, ctx.input_present));
                TickOut::default()
            }
        }
        let plan = MissilePlan { skill: 41, skill_name: "Inferno".into(), creation: Creation::Single, missile: "m".into(), vel: 0, subtiles_per_frame: 0.0, speed_world_per_s: 0.0, range_frames: 25.0, accel: 0, light: None, explosion: None, always_explode: false, entity: String::new(), programs: Vec::new(), program: "p".into(), offset: [0.0; 3], track_transition: None, subs: Vec::new(), caster: None, caster_withheld: None, model_missile: false };
        let cast = CastInput { origin: [0.0; 3], target: [0.0, 0.0, 5.0], facing: [0.0, 0.0, 1.0], release: Release { time: 0.0, bone: "x".into(), offset: [0.0; 3] }, release_rel: None, clip: "c".into(), clip_s: 1.0, caster: None, grid: None };
        let rec = std::sync::Arc::new(Mutex::new(Vec::new()));
        let pending = PendingCast { avatar: AvatarId::Sorceress, skill: 41, origin: cast.origin, target: cast.target, release_delay_s: 0.0 };
        let mut t = Ticking { skill: 41, pending, name: "Inferno".into(), avatar: AvatarId::Sorceress, other: None, caster_pos: cast.origin, plan, cast, ticker: Box::new(Rec(rec.clone())), start: None, done: 0, units: 0, caster_active: false, held_since: None, clipped: false };
        let h = |avatar, skill| Some(CastHeld { avatar, skill });
        let at = |f: f64| 10.0 + f / 25.0;
        tick_one(&mut t, 10.0, None, None);
        tick_one(&mut t, at(1.0), None, None); // no input side
        tick_one(&mut t, at(2.0), None, h(AvatarId::Sorceress, Some(41))); // pressed
        tick_one(&mut t, at(12.0), None, h(AvatarId::Sorceress, Some(41))); // frames 3..=10 (cap 8), held 0.4 s
        tick_one(&mut t, at(13.0), None, h(AvatarId::Diablo, Some(41))); // another avatar
        tick_one(&mut t, at(14.0), None, h(AvatarId::Sorceress, Some(47))); // another skill
        tick_one(&mut t, at(15.0), None, h(AvatarId::Sorceress, None)); // released
        tick_one(&mut t, at(16.0), None, h(AvatarId::Sorceress, Some(41))); // pressed again: from 0
        let r = rec.lock().unwrap();
        let by = |f: u32| *r.iter().find(|x| x.0 == f).unwrap();
        assert_eq!(by(1), (1, false, 0.0, false));
        assert_eq!(by(2), (2, true, 0.0, true));
        let f10 = by(10);
        assert!(f10.1 && (f10.2 - 0.4).abs() < 1e-5 && f10.3, "{f10:?}");
        assert_eq!(by(3).2, f10.2, "catch-up frames of one viewer frame share its input");
        if super::castspawn::clock_clamp_on() {
            // Clip rebases t.start so the 2 unplayed stall frames are
            // dropped rather than replayed on the next tick; subsequent ticks advance 11..=14.
            assert!(r.iter().filter(|x| x.0 >= 11 && x.0 <= 13).all(|x| !x.1 && x.2 == 0.0 && x.3));
            assert_eq!(by(14), (14, true, 0.0, true));
            assert!(r.iter().all(|x| x.0 <= 14), "dropped stall backlog is not replayed");
        } else {
            assert!(r.iter().filter(|x| x.0 >= 13 && x.0 <= 15).all(|x| !x.1 && x.2 == 0.0 && x.3));
            assert_eq!(by(16), (16, true, 0.0, true));
        }
    }
    /// castapi `replaces_running`: a recast ends the running units and caster overlay of the same skill only.
    #[test]
    fn recast_ends_only_the_same_skill() {
        let r = |skill: &str, finished: bool| CastReport { skill: skill.into(), finished, ..Default::default() };
        let mut v = vec![r("Frozen Armor", false), r("Frozen Armor caster", false), r("Frozen Armor", true), r("Fire Bolt", false), r("Frozen Armor x", false)];
        assert_eq!(end_running(v.iter_mut(), "Frozen Armor"), 2);
        assert_eq!(v.iter().map(|r| r.finished).collect::<Vec<_>>(), vec![true, true, true, false, false]);
        assert_eq!(end_running(v.iter_mut(), "Frozen Armor"), 0);
    }
    /// A Shiver Armor cast ends the running Frozen Armor overlay units and caster overlay
    /// (castapi `ends_other_running`), nothing else.
    #[test]
    fn group_cast_ends_the_other_armour_overlay() {
        let r = |skill: &str| CastReport { skill: skill.into(), ..Default::default() };
        let mut v = vec![r("Frozen Armor"), r("Frozen Armor caster"), r("Energy Shield"), r("Shiver Armor caster")];
        let others = vec!["Frozen Armor".to_string(), "Chilling Armor".to_string()];
        assert_eq!(end_others(v.iter_mut(), &others), vec![("Frozen Armor".to_string(), 2)]);
        assert_eq!(v.iter().map(|r| r.finished).collect::<Vec<_>>(), vec![true, true, false, false]);
        assert!(end_others(v.iter_mut(), &[]).is_empty());
    }
    /// A recast or group cast soft-stops an instance whose overlay definition has
    /// hardKillOnDestroy false (not finished, effect ends later), cuts a hardKill true one and one without a known
    /// definition; a soft-stopping instance is not ended twice.
    #[test]
    fn ended_overlay_soft_stops_unless_hard_kill() {
        use super::super::castapi::state::{note_hard_kill, soft_stop_on};
        if !soft_stop_on() {
            return;
        }
        note_hard_kill("t1153/armor_overlay.particles", false);
        note_hard_kill("t1153/es_overlay.particles", true);
        let r = |skill: &str, program: &str| CastReport { skill: skill.into(), program: program.into(), ..Default::default() };
        let mut v = vec![r("Frozen Armor", "t1153/armor_overlay.particles"), r("Frozen Armor caster", "t1153/unknown.particles"), r("Energy Shield", "t1153/es_overlay.particles")];
        assert_eq!(end_others(v.iter_mut(), &["Frozen Armor".to_string()]), vec![("Frozen Armor".to_string(), 2)]);
        assert_eq!(v.iter().map(|r| (r.finished, r.ended_by_cast)).collect::<Vec<_>>(), vec![(false, true), (true, false), (false, false)]);
        assert_eq!(end_running(v.iter_mut(), "Frozen Armor"), 0, "already ending");
        assert_eq!(end_running(v.iter_mut(), "Energy Shield"), 1);
        assert!(v[2].finished && !v[2].ended_by_cast, "hardKillOnDestroy true is released at once");
    }
    #[test]
    fn fire_ball_hit_disc_has_29_cells() {
        let d = hit_disc(3);
        assert_eq!(d.len(), 29);
        assert!(d.contains(&[0, 0]) && d.contains(&[3, 0]) && d.contains(&[2, 2]) && !d.contains(&[3, 1]));
    }
    #[test]
    fn layered_missile_and_explosion_share_motion_and_preserve_defaults() {
        let def = json!({"entities": [
            {"components": [{"type":"VfxDefinitionComponent","filename":"fixture/base"}]},
            {"components": [
                {"type":"UnitSourceSkillFilterComponent","sourceSkill":"Alpha"},
                {"type":"TransformDefinitionComponent","scale":{"x":2,"y":2,"z":2},"position":{"x":3}},
                {"type":"TrackReleasePointDefinitionComponent","transitionTime":0.25},
                {"type":"VfxDefinitionComponent","filename":"fixture/trail","hardKillOnDestroy":true}
            ]},
            {"components": [
                {"type":"UnitSourceSkillFilterComponent","sourceSkill":"Ignored"},
                {"type":"TransformDefinitionComponent","scale":{"x":2}},
                {"type":"VfxDefinitionComponent","filename":"fixture/ignored"}
            ]}
        ]});
        let read = |_: &str| Ok(def.to_string().into_bytes());
        let map = json!({"bolt":"fixture"});
        let row = BTreeMap::from([("Missile".into(), "bolt".into()), ("Range".into(), "25".into()), ("Vel".into(), "16".into())]);
        let build = |name| missile_unit_plan(&read, &map, &row, 36, name, Creation::Single, 0);
        let flight = build("Alpha").unwrap();
        let explosion = explosion_plan(&read, &map, std::slice::from_ref(&row), "bolt", 36, "Alpha").unwrap();
        let rel = [1., 2., 3.];
        let units = |plan: &MissilePlan| plan.table_units([0.; 3], [0., 0., 1.], vec![], 0.2, 1., Some((0.25, rel)));
        for plan in [&flight, &explosion] {
            let layers = units(plan);
            assert_eq!(layers.len(), 2);
            assert_eq!(layers[0].program, "fixture/base");
            assert_eq!(layers[0].track, None);
            assert_eq!(layers[1].program, "fixture/trail");
            assert_eq!(layers[1].offset, [3., 0., 0.]);
            assert_eq!(layers[1].track, Some((0.25, rel)));
            assert!(layers[1].hide_at_end);
            assert_eq!(layers[0].motion.path(0.4), layers[1].motion.path(0.4));
            assert_eq!(cast_instance_config(&layers[0], 1).owner_scale.to_bits(), 1.0f32.to_bits());
            assert_eq!(cast_instance_config(&layers[1], 1).owner_scale, 2.0);
            let packed = unique_bindings(std::slice::from_ref(plan));
            assert_eq!(packed.len(), 2);
            assert_ne!(packed[0].bundle_key(), packed[1].bundle_key());
        }
        let plain = build("Other").unwrap();
        assert_eq!(plain.bundle_key(), "1137bolt");
        assert_eq!(plain.programs.len(), 1);
        assert_eq!(plain.offset, [0.; 3]);
        let single = plain.table_units([0.; 3], [0., 0., 1.], vec![], 0., 1., None);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].motion.path(0.5).0, [0., 0., plain.speed_world_per_s * 0.5]);
        assert!(build("Ignored").unwrap_err().contains("scale"));
    }

    #[test]
    fn hd_missile_names() {
        let m = json!({
            "firebolt": "firebolt", "blizzard_1": "icestorm",
            "volcano explosion": "literal", "volcano_explosion": "fallback",
            "volcano debris _2": "existing numeric alias", "volcano_debris_2": "fallback",
            "volcano_overlay_fire": "expansion_volcano_fire", "unrelated_test": "unknown",
            "frozenhorror_arcticblast_1": "expansion_arctic_blast_ice",
        });
        assert_eq!(hd_missile(&m, "firebolt").as_deref(), Some("firebolt"));
        assert_eq!(hd_missile(&m, "blizzard1").as_deref(), Some("icestorm"));
        assert_eq!(hd_missile(&m, "nothing2"), None);
        assert_eq!(hd_missile(&m, "Volcano Explosion").as_deref(), Some("literal"));
        assert_eq!(hd_missile(&m, "volcano debris 2").as_deref(), Some("existing numeric alias"));
        assert_eq!(hd_missile(&m, "volcano overlay fire").as_deref(), Some("expansion_volcano_fire"));
        // Every installed space / hyphen row of missiles.txt (138 of 742) has its `_` key in
        // missiles.json, so the separator rule is general, not limited to the alias list (int check 2026-12-06).
        assert_eq!(hd_missile(&m, "unrelated test").as_deref(), Some("unknown"));
        assert_eq!(hd_missile(&m, "unrelated other"), None);
        assert_eq!(hd_missile(&m, "frozenhorror arcticblast1").as_deref(), Some("expansion_arctic_blast_ice"));
    }
    #[test]
    fn every_sorceress_and_diablo_skill_has_a_reason_or_is_admitted() {
        for id in (36..=65).filter(|i| ![37, 61, 63, 65].contains(i)).chain([188, 193, 194, 197, 198, 199]) {
            // A registry skill (castapi) has its own reason or casts; its pending line is deleted when ported.
            assert!(ADMITTED.contains(&id) || super::super::castapi::lookup_skill(id).is_some() || pending_reason(id).is_some(), "{id}");
        }
    }
    #[test]
    fn release_point_of_a_timeline() {
        let t = json!({"timelines": {"hth_cast": {"animationEvents": [{"type": "PlaySoundByCategory"}, {"type": "AnimationReleasePoint", "eventTimestamp": 0.333333343, "eventParams": [{"parameterName": "boneName", "value": "L_weapon_attach"}, {"parameterName": "offset", "value": {"x": 0.0, "y": 0.0, "z": 0.0}}]}]}}});
        assert_eq!(clip_release(&t, "hth_cast").unwrap(), Release { time: 0.333333343, bone: "L_weapon_attach".into(), offset: [0.; 3] });
        assert!(clip_release(&t, "hth_skill1").is_err());
    }
    /// Fire Ball 47's and Glacial Spike 55's plans note their area radius from the installed tables
    /// (sHitPar1 0; calc1 `par1` / aurarangecalc `ln12`, Param1 4).
    #[test]
    #[ignore = "reads the installed tables"]
    fn fire_ball_area_radius_from_the_tables() {
        let p = plan(&read, 47).unwrap();
        assert_eq!(p.missile, "fireball");
        assert_eq!(super::super::hitend::area_radius(47), Ok(4));
        let g = plan(&read, 55).unwrap();
        assert_eq!(g.missile, "glacialspike");
        assert_eq!(super::super::hitend::area_radius(55), Ok(4));
        // SrvHit13's freeze length (glacialspike EType frze, sHitPar2 0, auralencalc at level 1, Blizzard blvl 1).
        assert_eq!(super::super::hitend::area_length(55), Some(super::super::hitend::AreaLength { freeze: true, length: Ok(51) }));
    }
    #[test]
    #[ignore = "installed Warlock programs and isolated cast audio queues"]
    fn installed_connected_chain_audio_uses_maker_release() {
        use super::super::castapi::{self, CastInput, CastOwner, LifeEvent};
        use crate::classfx::warlock_eldritch::{self as fx, ABYSS, MIASMA_CHAINS};
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|e| e.to_string());
        castapi::register_warlock_flights(|| true);
        let rows = tsv_rows(&read(MISSILES_TXT).unwrap());
        let row = |id| rows.iter().find(|r| int(r, "*ID") == Some(id)).unwrap();
        let maker = row(711);
        assert_eq!(maker["SubMissile1"], row(712)["Missile"]);
        assert_eq!(row(712)["HitSubMissile1"], row(713)["Missile"]);
        assert_eq!(row(713)["SubMissile1"], row(696)["Missile"]);
        assert_eq!(int(maker, "Vel"), Some(0));
        assert_eq!(int(maker, "Range"), Some(1));
        assert!(!maker["TravelSound"].is_empty() && row(713)["TravelSound"].is_empty());
        for id in [711, 712, 713, 696, 709, 715] {
            assert!(row(id)["HitSound"].is_empty(), "{id}");
        }
        let timelines = json_of(&read, "data/hd/character/player/warlock/animation/combined.timelines").unwrap();
        let clip = "hth_cast";
        let mut input = CastInput {
            origin: [4., 1., 6.], target: [4., 2., 14.], facing: [0., 0., 1.],
            clip: clip.into(), clip_s: 0.6, release: clip_release(&timelines, clip).unwrap(),
            release_rel: None, caster: None, grid: None,
        };
        assert!(castapi::take_hit_events().is_empty() && castapi::take_life_events().is_empty());
        for id in [ABYSS, MIASMA_CHAINS] {
            let skill = fx::skill(id).unwrap();
            let plan = skill.plan(&read).unwrap();
            input.caster = plan.caster.clone();
            for owner in [CastOwner::Avatar, CastOwner::Local(8), CastOwner::Peer(9, None)] {
                let units = skill.spawn_for(&plan, &input, owner).unwrap().unwrap();
                let [main, child] = units.as_slice() else { panic!("expected two authored programs") };
                assert_eq!(main.delay_s, input.release.time);
                assert!(child.delay_s > main.delay_s);
                let hits = castapi::take_hit_events();
                if id == MIASMA_CHAINS && owner == CastOwner::Avatar {
                    let [hit] = hits.as_slice() else { panic!("missing standalone cue") };
                    assert_eq!(hit.hit_sound.as_ref(), Some(&maker["TravelSound"]));
                    assert_eq!(hit.after_cast_s, child.delay_s);
                } else {
                    assert!(hits.is_empty(), "{id} {owner:?} claimed contact {hits:?}");
                }
                // A failed build never reaches the attached unit's travel queue.
                assert!(castapi::take_life_events().is_empty());
                for unit in &units {
                    let p = plan.all().into_iter().find(|p| p.program == unit.program).unwrap();
                    publish_cast_life(owner, LifeEvent {
                        skill: id, missile: p.missile.clone(), program: unit.program.clone(),
                        world: unit.anchor, after_cast_s: unit.delay_s, life_s: unit.life_s, live_end: false,
                    });
                }
                let notes = castapi::take_life_events();
                let ids: &[i32] = match (id, owner) {
                    (ABYSS, _) => &[709, 715],
                    (_, CastOwner::Avatar) => &[712, 696],
                    _ => &[711, 712, 696],
                };
                assert_eq!(notes.len(), ids.len());
                for (note, &row_id) in notes.iter().zip(ids) {
                    assert_eq!(note.missile, row(row_id)["Missile"]);
                    assert_eq!(note.skill, id);
                    if row_id == 711 {
                        assert_eq!(note.world, input.origin);
                        assert_eq!(note.after_cast_s, main.delay_s);
                        assert_eq!(note.life_s, 1. / CLASSIC_HZ);
                        assert!(note.program.is_empty() && !note.live_end);
                    } else {
                        let unit = if matches!(row_id, 709 | 712) { main } else { child };
                        assert_eq!((note.after_cast_s, note.life_s), (unit.delay_s, unit.life_s));
                        assert_eq!(note.program, unit.program);
                    }
                }
                assert!(castapi::take_hit_events().is_empty());
            }
        }
    }

    #[test]
    fn mirrored_peer_aim_uses_the_remaining_strike_delay() {
        use super::super::castapi::CastOwner::{Local, Peer};
        use crate::classfx::warlock_blades::MIRRORED_BLADES;
        use crate::runcast::Part;
        let cast = PendingCast {
            avatar: AvatarId::Sorceress, skill: MIRRORED_BLADES,
            origin: [20., 3., 24.], target: [28., 3., 24.], release_delay_s: 0.,
        };
        assert!(crate::classfx::action_projectile_class(cast.skill).is_none());
        let marker = 10. / 30.; // bow_skill3_A1 release in clip seconds
        let schedule = |owner, joined| unit_schedule(&cast, &Part::All, owner, joined, marker, 0.625);
        let peer = Peer(9, Some(15));
        assert_eq!(schedule(peer, None), Some((marker, 0.625)));
        assert_eq!(schedule(Local(8), Some(0.125)), Some((marker, 0.625)));
        assert_eq!(schedule(peer, Some(0.125)), Some((marker - 0.125, 0.5)));
        assert_eq!(schedule(peer, Some(0.5)), Some((0., 0.125)));
        assert_eq!(schedule(peer, Some(0.625)), None);
    }

    #[test]
    fn delayed_peer_aim_preserves_the_drawn_release_and_clip_end() {
        use super::super::castapi::CastOwner::{Avatar, Local, Peer};
        use crate::classfx::{warlock_blades::{BLADE_WARP, CLEAVE}, warlock_eldritch::{ABYSS, MIASMA_CHAINS}};
        use crate::runcast::Part;
        let schedule = |skill, owner, joined, part, action| {
            let cast = PendingCast {
                avatar: AvatarId::Sorceress, skill, origin: [0.; 3], target: [2.; 3], release_delay_s: action,
            };
            unit_schedule(&cast, &part, owner, joined, 0.375, 0.625)
        };
        let peer = Peer(9, None);
        let full = Some((0.375, 0.625));
        for skill in [BLADE_WARP, MIASMA_CHAINS, ABYSS] {
            assert!(crate::classfx::action_projectile_class(skill).is_none());
            assert_eq!(schedule(skill, peer, None, Part::All, 0.), full);
            assert_eq!(schedule(skill, peer, Some(0.), Part::All, 0.), full);
            assert_eq!(schedule(skill, Local(8), Some(0.25), Part::All, 0.125), Some((0.125, 0.625)));
            assert_eq!(schedule(skill, Avatar, Some(0.25), Part::All, 0.), full);
            assert_eq!(schedule(skill, peer, Some(0.25), Part::All, 0.), Some((0.125, 0.375)));
            assert_eq!(schedule(skill, peer, Some(0.375), Part::All, 0.), Some((0., 0.25)));
            assert_eq!(schedule(skill, peer, Some(0.5), Part::All, 0.), Some((0., 0.125)));
            for t in [0.625, 0.75, f32::NAN, f32::INFINITY, -0.25] {
                assert!(schedule(skill, peer, Some(t), Part::All, 0.).is_none());
            }
        }
        assert_eq!(schedule(CLEAVE, peer, Some(0.25), Part::All, 0.), full);
    }

    #[test]
    fn fire_bolt_deferred_schedule_uses_classic_action_with_the_hd_marker_as_fallback() {
        let hd = 0.333333343;
        let mut cast = PendingCast {
            avatar: AvatarId::Sorceress,
            skill: crate::classfx::fire_bolt::ID,
            origin: [0.0; 3],
            target: [0.0; 3],
            release_delay_s: 0.0,
        };
        assert_eq!(release_schedule(&cast, hd), hd);
        for (action, recovery) in [(0.28, 0.52), (0.20, 0.36), (0.20, 0.32), (0.16, 0.28)] {
            cast.release_delay_s = action;
            let scheduled = release_schedule(&cast, hd);
            assert_eq!(scheduled, action);
            assert!(!crate::runcast::is_due(f64::from(action) - 0.001, 0.0, scheduled));
            assert!(crate::runcast::is_due(f64::from(action), 0.0, scheduled));
            assert!(scheduled < recovery);
        }
        cast.skill = crate::classfx::fire_ball::ID;
        assert_eq!(release_schedule(&cast, hd), cast.release_delay_s);
        cast.release_delay_s = 0.0;
        assert_eq!(release_schedule(&cast, hd), hd);
        // 122f732a7 schedules the connected classic action for every caster skill, not only Fire Bolt
        // and Fire Ball; the HD marker stays the fallback when no action arrived (asserted above).
        cast.skill = 41;
        cast.release_delay_s = 0.2;
        assert_eq!(release_schedule(&cast, hd), 0.2);
    }

    #[test]
    fn deferred_ticker_uses_the_action_once_and_preserves_the_hd_fallback() {
        use crate::runcast::Part;
        let hd = 1.0 / 3.0;
        let mut cast = PendingCast {
            avatar: AvatarId::Sorceress,
            skill: crate::classfx::chain_lightning::ID,
            origin: [0.0; 3],
            target: [0.0; 3],
            release_delay_s: 5.0 / 25.0,
        };
        let due = Part::Release { shift_s: 12.0 / 60.0 };
        assert_eq!(ticker_release(&cast, hd, &due), 0.0);
        assert_eq!(ticker_release(&cast, hd, &Part::All), hd);
        cast.release_delay_s = 0.0;
        let late = Part::Release { shift_s: 21.0 / 60.0 };
        assert_eq!(ticker_release(&cast, hd, &late), hd - 21.0 / 60.0);
    }

    /// ancients-fx 1211: a missile program's hard kill comes from its HD entity; disagreeing entities keep the old
    /// rule; only missile units (missile clock, finite life) take it; the off switch name is fixed.
    #[test]
    fn hard_kill_missile_units_hide_at_their_end() {
        use super::super::castapi::{Fixed, EffectUnit};
        note_missile_hard_kill("t1211/axe.particles", true);
        note_missile_hard_kill("t1211/bolt.particles", false);
        note_missile_hard_kill("t1211/mixed.particles", true);
        note_missile_hard_kill("t1211/mixed.particles", false);
        note_missile_hard_kill("t1211/mixed.particles", true);
        assert!(missile_hard_kill_end("t1211/axe.particles"));
        assert!(!missile_hard_kill_end("t1211/bolt.particles"));
        assert!(!missile_hard_kill_end("t1211/mixed.particles"), "a disagreement stays None");
        assert!(!missile_hard_kill_end("t1211/unknown.particles"));
        let unit = |program: &str, frames: bool, life_s: f32| EffectUnit {
            missile: None,
            program: program.into(), anchor: [0.0; 3], delay_s: 0.0, life_s, offset: [0.0; 3], track: None,
            missile_frames: frames.then_some((20.0, CLASSIC_HZ)), motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
            running_for_life: false, hide_at_end: false, light: false, label: String::new(), host_ints: Vec::new(),
            seed: None, policies: Vec::new(), model_missile: false,
        };
        assert!(unit_hides_at_end(&unit("t1211/axe.particles", true, 0.8)));
        assert!(!unit_hides_at_end(&unit("t1211/axe.particles", false, 0.8)), "not a missile unit");
        assert!(!unit_hides_at_end(&unit("t1211/axe.particles", true, f32::INFINITY)), "no end");
        assert!(!unit_hides_at_end(&unit("t1211/bolt.particles", true, 0.8)));
        let mut asked = unit("t1211/bolt.particles", true, 0.8);
        asked.hide_at_end = true;
        assert!(unit_hides_at_end(&asked));
        assert_eq!(MISSILE_HARD_KILL_END_ENV, "D2R_MISSILE_HARD_KILL_END");
    }

    /// ancients-fx 1211, installed: Madawc's `ancient throwing axe` and the hero's `throwaxe` take the hard-kill
    /// program `missile_hand_axe` and leave at their Range end; Fire Bolt (hardKillOnDestroy false) keeps the
    /// after-Range ticking.
    #[test]
    #[ignore = "reads the installed tables"]
    fn installed_thrown_axes_leave_at_their_range_end() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read(rel).map_err(|e| format!("{rel}: {e}"));
        let rows = tsv_rows(&read(MISSILES_TXT).unwrap());
        let map = json_of(&read, MISSILES_JSON).unwrap();
        let row = |name: &str| rows.iter().find(|r| r.get("Missile").map(String::as_str) == Some(name)).unwrap_or_else(|| panic!("no row {name}")).clone();
        for (name, program, hard) in [
            ("ancient throwing axe", "data/hd/vfx/particles/missiles/missile_hand_axe/vfx_misslehandaxe.particles", true),
            ("throwaxe", "data/hd/vfx/particles/missiles/missile_hand_axe/vfx_misslehandaxe.particles", true),
            ("firebolt", "data/hd/vfx/particles/missiles/firebolt/vfx_firebolt_trail.particles", false),
        ] {
            let p = missile_unit_plan(&read, &map, &row(name), 0, "", Creation::Single, 0).unwrap();
            assert_eq!(p.program, program, "{name}");
            assert_eq!(missile_hard_kill_end(&p.program), hard, "{name}");
            if name == "ancient throwing axe" {
                assert_eq!((p.vel, p.range_frames), (24, 20.0));
            }
        }
    }

    /// Fire Bolt chain from the installed tables (CPU: reads the extraction root or GameFiles).
    #[test]
    #[ignore = "reads the installed tables"]
    fn fire_bolt_plan_from_the_tables() {
        let p = plan(&read, 36).unwrap();
        assert_eq!((p.missile.as_str(), p.vel, p.range_frames, p.light), ("firebolt", 20, 50.0, Some(7)));
        assert_eq!(p.subtiles_per_frame, 0.9375);
        assert_eq!(p.speed_world_per_s, 46.875);
        assert_eq!(p.program, "data/hd/vfx/particles/missiles/firebolt/vfx_firebolt_trail.particles");
        assert_eq!(p.offset, [0.0, 4.0, 0.0]);
        assert_eq!(p.track_transition, Some(0.5));
        assert_eq!(p.explosion.as_deref(), Some("fireexplode"));
        assert!(!p.always_explode);
        let t: Value = serde_json::from_slice(&read(SORC_TIMELINES).unwrap()).unwrap();
        let r = clip_release(&t, "hth_cast").unwrap();
        assert_eq!(r.bone, "L_weapon_attach");
        assert!((r.time - 1.0 / 3.0).abs() < 1e-5);
        // Not admitted chains name their missing link from the tables too.
        assert!(plan(&read, 38).unwrap_err().contains("srvdofunc 17"));
        assert!(plan(&read, 51).unwrap_err().contains("srvdofunc 24"));
    }
    /// collide wall hit: Fire Bolt lists its ExplosionMissile `fireexplode` as a Unit sub; a synthetic wall
    /// column stops the traced bolt before its Range (barrier, explosion + hit sound), open ground keeps the Range.
    #[test]
    #[ignore = "reads the installed tables"]
    fn fire_bolt_stops_at_a_synthetic_wall() {
        let p = plan(&read, 36).unwrap();
        let x = p.subs.iter().find(|sp| sp.role == SubRole::WallHit).expect("explosion sub");
        assert_eq!((x.plan.missile.as_str(), x.plan.range_frames, x.plan.speed_world_per_s), ("fireexplode", 12.0, 0.0));
        assert!(p.subs.iter().all(|sp| sp.role == SubRole::WallHit), "no orb subs on a basic missile");
        let t = d2r_game::skills::Tsv::parse(&read(MISSILES_TXT).unwrap());
        let row = MissileRow::find(&t, "firebolt").unwrap();
        let (w, h) = (128u32, 128u32);
        let mut flags = vec![0u16; (w * h) as usize];
        for y in 0..h {
            flags[(y * w + 40) as usize] = 0x4 | 0x1; // MISSILE_BARRIER + WALL column at cell x 40 (CollideType 3 stops at 0x4)
        }
        let grid = CollisionGrid { width: w, height: h, flags, known: vec![1; (w * h) as usize], sha256: String::new() };
        let origin = [21.0, 0.0, 41.0]; // cell (10, 20)
        let k = trace_dirs(&grid, &row, origin, &[[1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]);
        assert_eq!(k[0].end.kind(), EndKind::Barrier);
        let r = wall_range_s(Some(&k[0]), p.range_s());
        assert!(r > 0.0 && r < p.range_s(), "{r}");
        assert!(k[0].world()[0] > 70.0 && k[0].world()[0] < 80.0, "{:?}", k[0].world());
        let hit = hit_result(&row, EndKind::Barrier);
        assert!(hit.client_dispatch && hit.removed);
        assert_eq!(hit.explosion.map(|e| e.name).as_deref(), Some("fireexplode"));
        assert_eq!(hit.hit_sound.as_deref(), Some("sorceress_firebolt_impact_1"));
        assert_eq!(k[1].end.kind(), EndKind::RangeEnd);
        assert_eq!(wall_range_s(Some(&k[1]), p.range_s()), p.range_s());
        assert_eq!(wall_range_s(None, p.range_s()), p.range_s());
    }
    /// Frozen Orb (64) from the installed tables: `frozenorb` (pSrvDoFunc 15, Param1 1, Param2 19, Vel 10, Range 30,
    /// AlwaysExplode, pSrvHitFunc 29) with `frozenorbbolt` while it flies and `frozenorbnova` (pSrvDoFunc 16,
    /// Param1 6, Param2 2) at its end, every sHitPar1 (4)-th entry; the tracks: 1 orb, 30 bolts stepping the table by 19, 16 novas.
    /// runcast (root 11:42 row 3): a program shared by two missile rows loads the pack the report names, whatever
    /// the load-side plan order; caster rows and refused rows do not change a missile key.
    #[test]
    fn shared_program_loads_the_reported_pack_key() {
        let prog = "data/hd/vfx/particles/missiles/poison_nova/fx_poison_nova_SkMage.particles";
        let mut keys: BTreeMap<String, String> = [(prog.to_string(), "1137skmage1".to_string()), ("other".to_string(), "1137other".to_string())].into_iter().collect();
        let report = vec![
            json!({"skill": 291569867u32, "key": "1137andypoisonbolt", "source": prog}),
            json!({"skill": 1, "caster": "x", "key": "1137castx", "source": "other"}),
            json!({"skill": 2, "key": "1137refused", "source": "other", "refused": "no"}),
        ];
        report_keys(&report, &mut keys);
        assert_eq!(keys[prog], "1137andypoisonbolt");
        assert_eq!(keys["other"], "1137other");
    }

    #[test]
    #[ignore = "reads the installed tables"]
    fn frozen_orb_plan_from_the_tables() {
        let p = plan(&read, 64).unwrap();
        assert_eq!(p.creation, Creation::Single);
        assert_eq!((p.missile.as_str(), p.vel, p.range_frames, p.light), ("frozenorb", 10, 30.0, Some(6)));
        assert_eq!(p.speed_world_per_s, 23.4375);
        assert_eq!(p.program, "data/hd/vfx/particles/missiles/ice_IceFrozenOrb/fx_ice_frozen_orb.particles");
        assert!(p.always_explode);
        assert_eq!(p.subs.len(), 2);
        assert_eq!(p.subs[0].role, SubRole::Spiral { every: 1, step: 19 });
        assert_eq!((p.subs[0].plan.missile.as_str(), p.subs[0].plan.vel, p.subs[0].plan.range_frames), ("frozenorbbolt", 18, 25.0));
        assert_eq!(p.subs[0].plan.speed_world_per_s, 42.1875);
        assert_eq!(p.subs[0].plan.program, "data/hd/vfx/particles/missiles/ice_bolt/fx_ice_projectile_bolt_fr_a.particles");
        assert_eq!(p.subs[1].role, SubRole::EndRing { every: 4, turn: Some((6, 2)) });
        assert_eq!((p.subs[1].plan.missile.as_str(), p.subs[1].plan.vel, p.subs[1].plan.range_frames), ("frozenorbnova", 24, 25.0));
        // One bound program for the bolts and the nova (same entity program): two programs in all.
        assert_eq!(unique_programs(std::slice::from_ref(&p)).len(), 2);
        let t = orb_tracks(&p, [0.0, 0.0, 1.0]);
        let bolts: Vec<_> = t.iter().filter(|x| x.sub == Some(0)).collect();
        let novas: Vec<_> = t.iter().filter(|x| x.sub == Some(1)).collect();
        assert_eq!((t.len(), bolts.len(), novas.len()), (47, 30, 16));
        assert_eq!(bolts[1].vector, Some([super::super::diablo::RING_X[19], super::super::diablo::RING_Y[19]]));
        assert!(novas.iter().all(|n| n.birth_tick == 30 && n.ticks[0].before == t[0].ticks[29].after));
    }
    /// Upright ice bolt question (root after orb-j1): the shard mesh (layer 1, `fx_mesh_icebolt.model`) takes
    /// its `Orientation` from `scene.orientation_fu_norm(effect.axisForward, effect.axisUp)` (program strings).
    /// Reference axes (Z up: Forward = owner +Y) give the same orientation for every heading; native selector 0
    /// (Forward = owner -Z, Up = owner +Y) turns the shard with the unit heading. Prints the mesh local axes in world.
    #[test]
    #[ignore = "reads the installed ice bolt program"]
    fn ice_bolt_mesh_orientation_follows_the_heading() {
        use d2r_particles::pvm::EffectProgram;
        let bytes = read("data/hd/vfx/particles/missiles/ice_bolt/fx_ice_projectile_bolt_fr_a.particles").unwrap();
        let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
        let plans = d2r_particles::pvm::capture::plan(&program).unwrap();
        let rot = |q: [f32; 4], v: [f32; 3]| -> [f32; 3] {
            let [x, y, z, w] = q;
            let t = [2.0 * (y * v[2] - z * v[1]), 2.0 * (z * v[0] - x * v[2]), 2.0 * (x * v[1] - y * v[0])];
            [v[0] + w * t[0] + (y * t[2] - z * t[1]), v[1] + w * t[1] + (z * t[0] - x * t[2]), v[2] + w * t[2] + (x * t[1] - y * t[0])]
        };
        let mut seen = Vec::new();
        for native in [false, true] {
            for d in [[0.0f32, 0.0, 1.0], [1.0, 0.0, 0.0]] {
                let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, missile_frames: Some((50.0, CLASSIC_HZ)), native_axes: native, ..Default::default() };
                let mut inst = EffectInstance::new(program.clone(), cfg).unwrap();
                for k in 0..20 {
                    inst.set_owner_velocity(d.map(|c| c * 28.125));
                    inst.set_owner_pose(d.map(|c| c * 28.125 * k as f32 / 60.0), heading_quat(d));
                    inst.tick_frame(1.0 / 60.0).unwrap();
                }
                // The mesh renderer's semantic inputs carry no names in the program; the orientation is the one
                // unit quaternion among the live mesh layer's unnamed float4 inputs (semantic printed).
                let mut found = None;
                for l in 0..plans.len() {
                    if inst.alive(l) == 0 {
                        continue;
                    }
                    let pool = &inst.pools[l];
                    let Some(pi) = pool.particles.iter().position(|p| !p.is_dead()) else { continue };
                    for i in plans[l].inputs.iter().filter(|i| i.name.is_empty() && i.slot.is_some()) {
                        let w = pool.ext[pi * pool.ext_count + i.slot.unwrap() as usize].l.map(f32::from_bits);
                        let n = w.iter().map(|c| c * c).sum::<f32>();
                        eprintln!("  layer {l} semantic {} type {} field {} -> {w:?}", i.semantic, i.native_type, i.field);
                        if found.is_none() && (n - 1.0).abs() < 1e-3 && w.iter().all(|c| c.is_finite()) {
                            found = Some((l, i.semantic, w));
                        }
                    }
                }
                let (layer, semantic, w) = found.expect("a unit-quaternion input on a live layer");
                eprintln!("  orientation: layer {layer} semantic {semantic}");
                let (ax, ay, az) = (rot(w, [1.0, 0.0, 0.0]), rot(w, [0.0, 1.0, 0.0]), rot(w, [0.0, 0.0, 1.0]));
                eprintln!("native_axes {native} heading {d:?}: layer {layer} q {w:?}; mesh +X -> {ax:?}, +Y -> {ay:?}, +Z -> {az:?}");
                seen.push((native, d, az, ay));
            }
        }
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 2e-3);
        // Reference axes: one orientation whatever the heading (the upright shard of orb-j1).
        assert!(close(seen[0].2, seen[1].2), "{seen:?}");
        // Native selector 0: the whole pose turns with the heading by its yaw. Heading +X is heading +Z turned 90 degrees
        // about +Y ((x, y, z) -> (z, y, -x)). This is the same heading rule as the reference Frozen Orb renderer (mesh
        // turned by the travel tangent's yaw, with the reference identity-owner Ice Bolt pose at +Z, which is the
        // selector-0 pose of the captures). The mesh Y axis lies along the flight line: -Y points forward.
        let yaw90 = |v: [f32; 3]| [v[2], v[1], -v[0]];
        assert!(close(yaw90(seen[2].2), seen[3].2) && close(yaw90(seen[2].3), seen[3].3), "{seen:?}");
        assert!(close(seen[2].3, [0.0, 0.0, -1.0]) && close(seen[3].3, [-1.0, 0.0, 0.0]), "mesh +Y against the flight: {seen:?}");
    }
    /// SrvDo16 turns on a synthetic plan: (x, y) -> ((x - y) / 2, (x + y) / 2) and re-aim at elapsed 0, 2 and 4
    /// (e < Param1 6, e % Param2 2 == 0), the first before the first step; no change after (terminal trace43).
    #[test]
    fn frozen_orb_nova_turns() {
        let unit = |m: &str| MissilePlan { skill: 64, skill_name: "x".into(), creation: Creation::Single, missile: m.into(), vel: 24, subtiles_per_frame: 1.125, speed_world_per_s: 56.25, range_frames: 25.0, accel: 0, light: None, explosion: None, always_explode: true, entity: String::new(), programs: Vec::new(), program: m.into(), offset: [0.0; 3], track_transition: None, subs: Vec::new(), caster: None, caster_withheld: None, model_missile: false };
        let mut p = unit("orb");
        p.subs.push(SubPlan { role: SubRole::EndRing { every: 16, turn: Some((6, 2)) }, plan: unit("nova") });
        let t = orb_tracks(&p, [0.0, 0.0, 1.0]);
        assert_eq!(t.len(), 5);
        let n = &t[1].ticks;
        let changed: Vec<usize> = (0..n.len()).filter(|&k| n[k].direction != n[k].initial).collect();
        assert_eq!(changed, vec![0, 2, 4]);
        // (30, 0) -> (15, 15) -> (0, 15) -> (-7, 7): the last heading is about 135 degrees from the first.
        let (a, b) = (n[0].initial, n[24].direction);
        let cos = (a[0] * b[0] + a[1] * b[1]) as f64 / 4096.0 / 4096.0;
        assert!((cos - (135f64).to_radians().cos()).abs() < 0.02, "{cos}");
    }
    /// The port reproduces the Frozen Orb trajectory fixture (47 tracks from original client handlers) for a cast
    /// toward +Z: every 25 Hz record exactly (Q16 positions, Q12 directions, tolerance 0), the births and vectors, and
    /// the 60 Hz samples of its 180 frames within 1e-3 world units and 1e-4 rad heading.
    #[test]
    #[ignore = "requires installed tables and D2R_FROZEN_ORB_TRACKS pointing to the recorded JSON"]
    fn frozen_orb_matches_the_approved_trajectory_fixture() {
        let p = plan(&read, 64).unwrap();
        let tracks = orb_tracks(&p, [0.0, 0.0, 1.0]);
        let path = std::env::var_os("D2R_FROZEN_ORB_TRACKS").expect("set D2R_FROZEN_ORB_TRACKS");
        let text = std::fs::read_to_string(path).unwrap();
        let fx: Value = serde_json::from_str(&text).unwrap();
        let ft = fx["tracks"].as_array().unwrap();
        assert_eq!((tracks.len(), ft.len()), (47, 47));
        let v2 = |v: &Value| [v[0].as_i64().unwrap(), v[1].as_i64().unwrap()];
        let mut records = 0;
        for (i, (a, f)) in tracks.iter().zip(ft).enumerate() {
            let mid = match a.sub {
                None => 260,
                Some(0) => 261,
                _ => 262,
            };
            assert_eq!(mid, f["mid"].as_i64().unwrap(), "track {i}");
            assert!((a.birth_tick as f64 / 25.0 - f["birth"].as_f64().unwrap()).abs() < 1e-9, "track {i} birth");
            if let Some(v) = a.vector {
                assert_eq!([v[0] as i64, v[1] as i64], v2(&f["vector"]), "track {i} vector");
            }
            let rec = f["records"].as_array().unwrap();
            assert_eq!(rec.len(), a.ticks.len(), "track {i}");
            for (k, (r, x)) in a.ticks.iter().zip(rec).enumerate() {
                assert_eq!((r.before, r.after, r.initial, r.direction), (v2(&x["before"]), v2(&x["after"]), v2(&x["initialDirection"]), v2(&x["direction"])), "track {i} tick {k}");
                records += 1;
            }
        }
        assert_eq!(records, 1180);
        // 60 Hz samples: fixture sampling rule (position relative to the launch cell, heading atan2(dx, dy)).
        let release = fx["release"].as_f64().unwrap();
        let r0 = ORB_ROOT_Q16 as f64;
        let mut compared = 0;
        for frame in 0..fx["frames"].as_u64().unwrap() {
            let t = frame as f64 / 60.0;
            for (a, f) in tracks.iter().zip(ft) {
                let age = t - release - f["birth"].as_f64().unwrap();
                let rows = f["records"].as_array().unwrap();
                let dur = rows.len() as f64 / 25.0;
                let mine = orb_sample(&a.ticks, age as f32);
                if age < 0.0 || age >= dur {
                    assert!(mine.is_none() || (age - dur).abs() < 1e-5, "hidden outside the life");
                    continue;
                }
                let k = ((age * 25.0 + 1e-7).floor() as usize).min(rows.len() - 1);
                let u = (age * 25.0 - k as f64).clamp(0.0, 1.0);
                let (b, e) = (v2(&rows[k]["before"]), v2(&rows[k]["after"]));
                let want: [f64; 2] = std::array::from_fn(|j| (b[j] as f64 + u * (e[j] - b[j]) as f64 - r0) / 65536.0 * 2.0);
                let d = if age < 1e-6 { v2(&rows[k]["initialDirection"]) } else { v2(&rows[k]["direction"]) };
                let want_heading = (d[0] as f64).atan2(d[1] as f64);
                // The viewer's age is f32: within 1e-5 s of the life's end it may round onto the end (hidden).
                let Some((disp, dir)) = mine else {
                    assert!((age - dur).abs() < 1e-5, "frame {frame}: hidden inside the life (age {age})");
                    continue;
                };
                let birth = q16_world(a.ticks[0].before, [ORB_ROOT_Q16; 2]);
                assert!((birth[0] as f64 + disp[0] as f64 - want[0]).abs() < 1e-3 && (birth[2] as f64 + disp[2] as f64 - want[1]).abs() < 1e-3, "frame {frame}");
                let h = (dir[0] as f64).atan2(dir[2] as f64);
                assert!((h - want_heading).abs() < 1e-4, "frame {frame} heading {h} {want_heading}");
                compared += 1;
            }
        }
        assert!(compared > 2000, "{compared}");
        eprintln!("Frozen Orb fixture: 47 tracks, {records} records exact, {compared} 60 Hz samples within 1e-3 world / 1e-4 rad");
    }
    /// Ice Bolt chain from the installed tables: no TrackReleasePoint on its entity.
    #[test]
    #[ignore = "reads the installed tables"]
    fn ice_bolt_plan_from_the_tables() {
        let p = plan(&read, 39).unwrap();
        assert_eq!((p.missile.as_str(), p.vel, p.range_frames, p.light), ("icebolt", 12, 50.0, Some(7)));
        assert_eq!(p.subtiles_per_frame, 0.5625);
        assert_eq!(p.speed_world_per_s, 28.125);
        assert_eq!(p.program, "data/hd/vfx/particles/missiles/ice_bolt/fx_ice_projectile_bolt_fr_a.particles");
        assert_eq!(p.offset, [0.0, 4.0, 0.0]);
        assert_eq!(p.track_transition, None);
        assert_eq!(p.explosion.as_deref(), Some("iceexplode"));
        assert!(!p.always_explode);
    }
    /// Fire Ball chain from the installed tables (its ExplosionMissile row is `explodingarrowexp` there).
    #[test]
    #[ignore = "reads the installed tables"]
    fn fire_ball_plan_from_the_tables() {
        let p = plan(&read, 47).unwrap();
        assert_eq!((p.missile.as_str(), p.vel, p.range_frames, p.light), ("fireball", 20, 50.0, Some(7)));
        assert_eq!(p.speed_world_per_s, 46.875);
        assert_eq!(p.program, "data/hd/vfx/particles/missiles/fireball/vfx_fireball_trail.particles");
        assert_eq!(p.offset, [0.0, 4.0, 2.3]);
        assert_eq!(p.track_transition, Some(0.5));
        assert_eq!(p.explosion.as_deref(), Some("explodingarrowexp"));
        assert!(!p.always_explode);
    }
    /// Nova chain from the installed tables: srvdofunc 22 ring of `nova` (calc1 0 + Vel 24, Range 13).
    #[test]
    #[ignore = "reads the installed tables"]
    fn nova_plan_from_the_tables() {
        let p = plan(&read, 48).unwrap();
        assert_eq!(p.creation, Creation::Ring);
        assert_eq!((p.missile.as_str(), p.vel, p.range_frames, p.light), ("nova", 24, 13.0, None));
        assert_eq!(p.subtiles_per_frame, 1.125);
        assert_eq!(p.program, "data/hd/vfx/particles/missiles/electric_nova/electric_nova_missile.particles");
        assert_eq!(p.offset, [0.0, 1.0, 0.0]);
        assert_eq!(p.track_transition, None);
    }
    /// fwblaze merge gate (root 21:00): the viewer's cast entry (admitted) packed with the seed-variant slots
    /// OFF and ON; every bundle of both entries loads as the viewer loads it (ParticleEffect::load: an atlas record of a
    /// static-floor slot has no enabled frame, which failed with "record never enabled" before 0576fb0b), and the ON
    /// entry withholds no program that the OFF entry packs (same bundle list, same refusals). Sets the variants
    /// env, so run it alone (`--ignored --exact`).
    #[test]
    #[ignore = "packs installed programs twice (D2R_ROOT); sets D2R_PACK_VARIANTS"]
    fn variant_slots_withhold_no_cast_bundle() {
        let mut seen: Vec<(Vec<String>, Vec<String>)> = Vec::new();
        for v in ["0", "32"] {
            // SAFETY: an ignored test run alone; no other thread reads the environment meanwhile.
            unsafe { std::env::set_var(VARIANTS_ENV, v) };
            let dir = std::env::temp_dir().join(format!("cast-var{v}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
            let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(EXTRACTED)]);
            let e = cache.ensure(&CastSorc(admitted()), &src).unwrap();
            let report: Vec<Value> = serde_json::from_slice(&e.read("cast-report.json").unwrap()).unwrap();
            let mut refused: Vec<String> = report.iter().filter(|r| !r["refused"].is_null()).map(|r| format!("{} {}", r["skill"], r["key"])).collect();
            refused.sort();
            let (mut bundles, mut failed) = (Vec::new(), Vec::new());
            for f in std::fs::read_dir(e.dir.join("bundles")).unwrap() {
                let name = f.unwrap().file_name().to_string_lossy().trim_end_matches(".pack").to_string();
                if let Err(x) = super::super::ParticleEffect::load(&name, &e.dir.join("bundles").join(&name), &e.dir) {
                    failed.push(format!("{name}: {x:?}"));
                }
                bundles.push(name);
            }
            bundles.sort();
            eprintln!("VARIANT GATE variants {v}: {} bundles, {} fail to load {failed:?}, {} refused {refused:?}", bundles.len(), failed.len(), refused.len());
            assert!(failed.is_empty(), "variants {v}: {failed:?}");
            seen.push((bundles, refused));
            let _ = std::fs::remove_dir_all(&dir);
        }
        unsafe { std::env::remove_var(VARIANTS_ENV) };
        assert_eq!(seen[0].0, seen[1].0, "bundle list OFF vs ON");
        assert_eq!(seen[0].1, seen[1].1, "refusals OFF vs ON");
    }
    /// first: the viewer's cast entry converted on the CPU into the prepared dir of the environment
    /// (`D2R_PREPARED_DIR`, `D2R_GAME_FILES` like the viewer), so that a GPU hold starts without the background
    /// conversion. A tool, not a check.
    #[test]
    #[ignore = "converts into D2R_PREPARED_DIR with the installed game files (D2R_GAME_FILES)"]
    fn prewarm_the_viewer_entry() {
        let Some(_) = d2r_assets::gamefiles::init_from_env().expect("GameFiles") else { panic!("D2R_GAME_FILES not set") };
        let cache = d2r_assets::prepared::Cache::from_env().unwrap().expect("D2R_PREPARED_DIR");
        let source = d2r_assets::prepared::source_or(vec![repo().join(EXTRACTED)]);
        let t = std::time::Instant::now();
        let e = cache.ensure(&CastSorc(admitted()), source.as_ref()).unwrap();
        eprintln!("first prewarm: {} in {:.1} s ({} files)", e.dir.display(), t.elapsed().as_secs_f64(), e.files.len());
    }

    /// prep b13 (skillpick finding): what the conversion thread's priority
    /// costs. The viewer's entry is converted on one thread per mode of `D2R_PRIO_MODES` (default
    /// `normal,background,lowest`; the thread sets the mode as the viewer's background conversion does,
    /// [`super::super::castbg::background_thread`]), each into its own temporary cache, optionally next
    /// to a synthetic load (`D2R_LOAD=<n>`: n spinning threads at normal priority and one writer of
    /// 16 MiB files, at most 64 MiB/s, into the temporary folder): a CPU stand-in for a busy PC. Prints each time; asserts the
    /// entries are byte-equal. A measurement tool, not a check of the frame time (that needs a viewer run).
    #[test]
    #[ignore = "packs installed programs once per mode (D2R_ROOT); run alone (--test-threads 1, sets the environment)"]
    fn conversion_priority_cost() {
        use super::super::castbg::{PRIORITY_ENV, background_thread, priority};
        use std::sync::atomic::{AtomicBool, Ordering};
        let modes = std::env::var("D2R_PRIO_MODES").unwrap_or_else(|_| "normal,background,lowest".into());
        let load: usize = std::env::var("D2R_LOAD").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        let stop = Arc::new(AtomicBool::new(false));
        let mut loaders = Vec::new();
        for i in 0..load + usize::from(load > 0) {
            let stop = stop.clone();
            loaders.push(std::thread::spawn(move || {
                if i == load {
                    // the writer: one file rewritten until the end
                    let p = std::env::temp_dir().join(format!("prio-load-{}.bin", std::process::id()));
                    // at most 16 MiB per 250 ms (64 MiB/s), so the other disk users keep a share
                    let block = vec![0x5au8; 16 << 20];
                    while !stop.load(Ordering::Relaxed) {
                        let t = std::time::Instant::now();
                        let _ = std::fs::write(&p, &block);
                        std::thread::sleep(std::time::Duration::from_millis(250).saturating_sub(t.elapsed()));
                    }
                    let _ = std::fs::remove_file(&p);
                } else {
                    let mut x = 1u64;
                    while !stop.load(Ordering::Relaxed) {
                        for _ in 0..100_000 {
                            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                        }
                        std::hint::black_box(x);
                    }
                }
            }));
        }
        let mut entries = Vec::new();
        for mode in modes.split(',').map(str::trim).filter(|m| !m.is_empty()) {
            // SAFETY: an ignored test run alone (`--test-threads 1`); nothing else reads the environment meanwhile.
            unsafe { std::env::set_var(PRIORITY_ENV, mode) };
            let dir = std::env::temp_dir().join(format!("cast-prio-{}-{mode}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let d = dir.clone();
            let (secs, files, report) = std::thread::spawn(move || {
                background_thread();
                let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(EXTRACTED)]);
                let cache = d2r_assets::prepared::Cache::open(&d, d2r_assets::prepared::Mode::On).unwrap();
                let t = std::time::Instant::now();
                let e = cache.ensure(&CastSorc(admitted()), &src).unwrap();
                (t.elapsed().as_secs_f64(), e.files.clone(), e.read("cast-report.json").unwrap())
            })
            .join()
            .unwrap();
            let bytes: u64 = files.values().map(|f| f.0).sum();
            eprintln!("prio {mode} ({:?}, load {load}): {} files, {bytes} bytes in {secs:.1} s", priority(), files.len());
            entries.push((mode.to_string(), files, report, dir));
        }
        stop.store(true, Ordering::Relaxed);
        for l in loaders {
            let _ = l.join();
        }
        // SAFETY: as above.
        unsafe { std::env::remove_var(PRIORITY_ENV) };
        for w in entries.windows(2) {
            assert_eq!(w[0].1, w[1].1, "files differ between {} and {}", w[0].0, w[1].0);
            assert_eq!(w[0].2, w[1].2, "report differs between {} and {}", w[0].0, w[1].0);
        }
        for (_, _, _, dir) in &entries {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// link (prep b13): a change that alters some bundles links the others
    /// to the earlier entry's files. The viewer's entry is converted (A), then with 33 seed variants instead
    /// of 32 (`D2R_PACK_VARIANTS=33`: another identity; the bundles of seed-sampled programs change, the
    /// others and the textures do not) into the same cache (B, links on), then the same into an empty cache
    /// with the links off (C). B equals C: every name, size, SHA-256 and the report. Prints the three times;
    /// the cache prints the linked share.
    #[test]
    #[ignore = "packs installed programs three times (D2R_ROOT); run alone (--test-threads 1, sets the environment)"]
    fn changed_bundles_only_are_written() {
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(EXTRACTED)]);
        let base = std::env::temp_dir().join(format!("cast-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let run = |label: &str, dir: &Path, changed: bool, link: bool| {
            // SAFETY: an ignored test run alone (`--test-threads 1`); nothing else reads the environment meanwhile.
            unsafe {
                if changed {
                    std::env::set_var(VARIANTS_ENV, "33")
                } else {
                    std::env::remove_var(VARIANTS_ENV)
                }
                if link {
                    std::env::remove_var(d2r_assets::prepared::LINK_ENV)
                } else {
                    std::env::set_var(d2r_assets::prepared::LINK_ENV, "0")
                }
            }
            let cache = d2r_assets::prepared::Cache::open(dir, d2r_assets::prepared::Mode::On).unwrap();
            let t = std::time::Instant::now();
            let e = cache.ensure(&CastSorc(admitted()), &src).unwrap();
            let bytes: u64 = e.files.values().map(|f| f.0).sum();
            eprintln!("link {label}: {} files, {bytes} bytes in {:.1} s", e.files.len(), t.elapsed().as_secs_f64());
            (e.files.clone(), e.read("cast-report.json").unwrap())
        };
        let a = run("A 32 variants, empty cache", &base.join("shared"), false, true);
        let b = run("B 33 variants, same cache, links on", &base.join("shared"), true, true);
        let c = run("C 33 variants, empty cache, links off", &base.join("fresh"), true, false);
        // SAFETY: as above.
        unsafe {
            std::env::remove_var(VARIANTS_ENV);
            std::env::remove_var(d2r_assets::prepared::LINK_ENV);
        }
        let differ: Vec<&String> = b.0.keys().chain(c.0.keys()).filter(|n| b.0.get(*n) != c.0.get(*n)).collect();
        assert!(differ.is_empty(), "linked entry differs from the fresh one: {differ:?}");
        assert_eq!(b.1, c.1, "report differs");
        let changed: Vec<&String> = b.0.keys().filter(|n| a.0.get(*n) != b.0.get(*n)).collect();
        eprintln!("link: {} of {} files changed between A and B: {changed:?}", changed.len(), b.0.len());
        assert!(!changed.is_empty() && changed.len() < b.0.len(), "the change touches some files, not all");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// first (root 00:12): the conversion cuts C1-C4 keep the entry. The viewer's skill list converted
    /// with every cut on (plan memo, bundle workers, texture workers, no actor load in the plans), then with
    /// every cut off (the former one-after-another path): the same files, sizes and SHA-256, and the same
    /// report. Prints both times.
    #[test]
    #[ignore = "packs installed programs twice (D2R_ROOT); run alone (--test-threads 1, sets the environment)"]
    fn conversion_cuts_keep_the_entry_bytes() {
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(EXTRACTED)]);
        const CUTS: [(&str, &str); 4] = [(CAST_WORKERS_ENV, "1"), (crate::prepared::packaging::TEXTURE_WORKERS_ENV, "1"), ("D2R_PLAN_MEMO", "0"), ("D2R_PLAN_ACTORS", "1")];
        let mut entries = Vec::new();
        for (label, on) in [("cuts on", true), ("cuts off", false)] {
            for (k, v) in CUTS {
                // SAFETY: an ignored test run alone (`--test-threads 1`); nothing else reads the environment meanwhile.
                unsafe {
                    if on {
                        std::env::remove_var(k)
                    } else {
                        std::env::set_var(k, v)
                    }
                }
            }
            let dir = std::env::temp_dir().join(format!("cast-cuts-{}-{}", std::process::id(), on as u8));
            let _ = std::fs::remove_dir_all(&dir);
            let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
            let t = std::time::Instant::now();
            let e = cache.ensure(&CastSorc(admitted()), &src).unwrap();
            let bytes: u64 = e.files.values().map(|f| f.0).sum();
            eprintln!("first {label}: {} files, {bytes} bytes in {:.1} s (bundle workers {}, texture workers {})", e.files.len(), t.elapsed().as_secs_f64(), cast_workers(64), crate::prepared::packaging::texture_workers(256));
            entries.push((e.files.clone(), e.read("cast-report.json").unwrap(), dir));
        }
        for (k, _) in CUTS {
            // SAFETY: as above.
            unsafe { std::env::remove_var(k) };
        }
        let (on, off) = (&entries[0], &entries[1]);
        let differ: Vec<&String> = on.0.keys().chain(off.0.keys()).filter(|n| on.0.get(*n) != off.0.get(*n)).collect();
        assert!(differ.is_empty(), "files differ with the cuts on / off: {differ:?}");
        assert_eq!(on.1, off.1, "the report differs with the cuts on / off");
        for (_, _, dir) in &entries {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// packaging on the host install (CPU, no device): the prepared entry for candidate skills, printed with
    /// every refusal. Asserts that the ready chains pack.
    #[test]
    #[ignore = "packs installed programs (D2R_ROOT)"]
    fn pack_candidates_on_the_host() {
        let dir = std::env::temp_dir().join(format!("cast-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(EXTRACTED)]);
        // pack test covers admitted and ready chains
        // The viewer's list (castapi registry, 26 skills), not only the 8 table chains.
        let mut skills: Vec<u32> = admitted().into_iter().chain(READY.iter().copied()).collect();
        skills.dedup();
        skills.extend(std::env::var("D2R_CAST_CANDIDATES").unwrap_or_default().split(',').filter_map(|v| v.trim().parse::<u32>().ok()));
        let t = std::time::Instant::now();
        let e = cache.ensure(&CastSorc(skills), &src).unwrap();
        // Pack time and entry bytes (variant slots on / off by D2R_PACK_VARIANTS).
        let bytes: u64 = e.files.values().map(|f| f.0).sum();
        eprintln!("cast entry: variants {} packed in {:.1} s, {bytes} bytes", variant_seeds(), t.elapsed().as_secs_f64());
        let report: Vec<Value> = serde_json::from_slice(&e.read("cast-report.json").unwrap()).unwrap();
        for r in &report {
            eprintln!("{r}");
            // The bundle's seed-variant note (sampled slots vs static floor slots).
            if let Some(key) = r["key"].as_str().filter(|_| r["refused"].is_null()) {
                if let Ok(b) = super::super::pack::read_file(&e.path(&format!("bundles/fx-{key}/effect.json"))) {
                    let meta: Value = serde_json::from_slice(&b).unwrap();
                    for n in meta["notes"].as_array().into_iter().flatten().filter_map(|n| n.as_str()).filter(|n| n.starts_with("Seed-variant")) {
                        eprintln!("VARIANT {key}: {n}");
                    }
                }
            }
        }
        for id in ADMITTED.iter().chain(READY.iter()).copied() {
            let r = report.iter().find(|r| r["skill"] == id).unwrap();
            assert!(r["refused"].is_null(), "{r}");
        }
        // caster_plan: every caster overlay program packs (5 of 6 were refused before ribbons left axial_quads and
        // fire_cast_1 got its probe_host instance).
        let casters: Vec<&Value> = report.iter().filter(|r| !r["caster"].is_null()).collect();
        assert!(casters.len() >= 6, "{casters:?}"); // 6 admitted; D2R_CAST_CANDIDATES may add more
        for r in casters {
            assert!(r["refused"].is_null() && r["records"].as_u64().unwrap_or(0) > 0, "{r}");
        }
        // With the sorcfire capsule flip no program is lost to a capsule atlas (packaging
        // withholds only the atlas capsule record): Meteor's and Fire Ball's wall-hit explosion keep their records.
        for r in &report {
            assert!(!r["refused"].as_str().unwrap_or("").contains("atlas on a BillboardingMode 4 capsule"), "{r}");
        }
        // Every bundle of the entry loads as the viewer loads it (ParticleEffect::load, root = the entry):
        // seed-variant slots on atlas renderers carry no enabled capture frame.
        let mut loaded = 0;
        for f in std::fs::read_dir(e.dir.join("bundles")).unwrap() {
            let name = f.unwrap().file_name().to_string_lossy().trim_end_matches(".pack").to_string();
            super::super::ParticleEffect::load(&name, &e.dir.join("bundles").join(&name), &e.dir).unwrap_or_else(|x| panic!("{name}: {x:?}"));
            loaded += 1;
        }
        eprintln!("cast entry: {loaded} bundles load");
        for r in report.iter().filter(|r| r["source"].as_str().unwrap_or("").contains("vfx_exp_arrow_explode")) {
            eprintln!("CAPSULE atlas: {r}");
            assert!(r["records"].as_u64().unwrap_or(0) > 0, "{r}");
        }
        assert!(report.iter().any(|r| r["key"] == "1137explodingarrowexp"), "Fire Ball explode packed");
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// Renderer inventory of an installed program (D2R_CAST_RENDERERS=path, default fx_ice_frost_nova): per
    /// layer and renderer the class, every string property (feature set, textures) and the geometry / blend /
    /// distortion switches. Root 22:18 question: does Frost Nova carry a screen distortion layer?
    #[test]
    #[ignore = "reads an installed program"]
    fn program_renderer_inventory() {
        let src = std::env::var("D2R_CAST_RENDERERS").unwrap_or_else(|_| "data/hd/vfx/particles/missiles/frost_nova/fx_ice_frost_nova.particles".into());
        let program = d2r_particles::pvm::EffectProgram::bind(&read(&src).unwrap()).unwrap();
        let model = program.model();
        println!("== {src}: {} layers", program.layers.len());
        for (li, lp) in program.layers.iter().enumerate() {
            let Some(cache) = model.objects.iter().find(|o| o.uid_is(&lp.source_uid)) else { continue };
            for (ri, rid) in cache.links("Renderers").into_iter().enumerate() {
                let Some(rr) = model.object(rid) else { continue };
                let mut kv = Vec::new();
                for u in rr.links("Properties") {
                    let Some(o) = model.object(u) else { continue };
                    let name = o.string("PropertyName");
                    let st = o.string("PropertyValueStr");
                    let num = o.bytes("PropertyValueNumeric");
                    let w0 = num.get(..4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).unwrap_or(0);
                    if !st.is_empty() {
                        kv.push(format!("{name}={st}"));
                    } else if name.contains("Distort") || name.starts_with("Geometry") || name.starts_with("Transparen") || name.starts_with("General.Billboarding") || name.starts_with("SoftParticles") || name == "Opaque" || name == "VertexDisplacement" {
                        kv.push(format!("{name}={w0}/{}", f32::from_bits(w0)));
                    }
                }
                println!("layer {li} r{ri} rid {rid} | {}", kv.join(" | "));
            }
        }
    }
    /// Frost Nova ring sheet (layer 2, BillboardingMode 5) in the map viewer against the reference
    /// capture (lane 0: pos (0, 0, z), axis0 (0, 0, 1), axis1 (0, 1.574, 0), so an
    /// upright sheet, drawn at the missiles.json offset y 1 with a per-lane Y rotation). Prints position and both
    /// axes of the first live ring particle for heading +Z.
    #[test]
    #[ignore = "reads an installed program"]
    fn frost_nova_ring_sheet_axes() {
        use d2r_particles::pvm::EffectProgram;
        let p = plan(&read, 44).unwrap();
        let program = Arc::new(EffectProgram::bind(&read(&p.program).unwrap()).unwrap());
        let lp = d2r_particles::pvm::capture::plan(&program).unwrap();
        let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, missile_frames: Some((p.range_frames, CLASSIC_HZ)), native_axes: true, ..Default::default() };
        let mut inst = new_instance(program.clone(), cfg).unwrap();
        for k in 0..31 {
            let z = 24.17578125 * (k as f32 / 60.0 / 0.56).min(1.0);
            inst.set_owner_pose([0.0, 0.0, z], heading_quat([0.0, 0.0, 1.0]));
            inst.tick_frame(1.0 / 60.0).unwrap();
            if k % 10 != 0 {
                continue;
            }
            let li = 2;
            let pool = &inst.pools[li];
            let Some(pi) = pool.particles.iter().position(|q| !q.is_dead()) else { eprintln!("RING frame {k}: no live particle"); continue };
            let get = |sem: u32| -> String {
                match lp[li].inputs.iter().find(|i| i.renderer == 0 && i.semantic == sem) {
                    Some(i) => match (i.slot, i.constant) {
                        (Some(sl), _) => format!("{:?}", pool.ext[pi * pool.ext_count + sl as usize].l.map(f32::from_bits)),
                        (None, Some(c)) => format!("const {:?}", c.map(f32::from_bits)),
                        _ => "unresolved".into(),
                    },
                    None => "absent".into(),
                }
            };
            eprintln!("RING frame {k} owner z {z:.3}: pos {} axis0 {} axis1 {}", get(0), get(4), get(5));
        }
    }
    /// Frost Nova: ring 22 of `frostnova` (Vel 24, Range 14); the program reads effect.velocity (pvmfn).
    #[test]
    #[ignore = "reads the installed tables"]
    fn frost_nova_plan_from_the_tables() {
        let p = plan(&read, 44).unwrap();
        assert_eq!(p.accel, -1000);
        assert_eq!(p.creation, Creation::Ring);
        assert_eq!((p.missile.as_str(), p.vel, p.range_frames, p.light), ("frostnova", 24, 14.0, None));
        assert_eq!(p.program, "data/hd/vfx/particles/missiles/frost_nova/fx_ice_frost_nova.particles");
        assert_eq!(p.offset, [0.0, 1.0, 0.0]);
        assert_eq!(p.track_transition, None);
    }
    /// Frost Nova reference radius: the Accel distances of `frostnova`
    /// equal the fixed-tick trace exactly (14 updates, 24.17578125); Nova (Range 13) by the
    /// same rule ends at 22.90234375. Missiles without Accel keep the constant speed.
    #[test]
    #[ignore = "requires installed tables and D2R_FROST_NOVA_TRACE pointing to the recorded JSON"]
    fn accel_distances_match_the_approved_frost_nova_trace() {
        let path = std::env::var_os("D2R_FROST_NOVA_TRACE").expect("set D2R_FROST_NOVA_TRACE");
        let text = std::fs::read_to_string(path).unwrap();
        let fx: Value = serde_json::from_str(&text).unwrap();
        let rows = fx["traces"][0]["rows"].as_array().unwrap();
        let want: Vec<f32> = std::iter::once(0.0).chain(rows.iter().take(14).map(|r| r["conditionalDistanceHD"].as_f64().unwrap() as f32)).collect();
        let frost = plan(&read, 44).unwrap();
        assert_eq!(tick_distances(&frost), want);
        let nova = plan(&read, 48).unwrap();
        let d = tick_distances(&nova);
        assert_eq!((d.len(), *d.last().unwrap()), (14, 22.90234375));
        assert_eq!(&d[..], &want[..14]);
        assert!(tick_distances(&plan(&read, 39).unwrap()).is_empty());
    }
    /// light1124 facts (CPU): every GeometryLight renderer of the programs cast plays (skills 36 39 44 45 47 48
    /// 55 64, missiles and sub-missiles): layer, renderer, Light.Color / Light.Power / LightAttenuation.Range as plan
    /// constant or particle slot (with the live value of the first particle after 10 ticks), the steepness property
    /// and Light.IncludeInLightGrid. Printed; asserts only that the reader runs.
    #[test]
    #[ignore = "reads the installed programs"]
    fn cast_program_light_renderers() {
        use d2r_particles::pvm::EffectProgram;
        let plans: Vec<MissilePlan> = [36, 39, 44, 45, 47, 48, 55, 64].iter().filter_map(|k| plan(&read, *k).ok()).collect();
        let mut keys: Vec<String> = Vec::new();
        for p in &plans {
            for m in std::iter::once(p).chain(p.subs.iter().map(|s| &s.plan)) {
                if !keys.contains(&m.program) {
                    keys.push(m.program.clone());
                }
            }
            if let Some(c) = &p.caster {
                if !keys.contains(&c.program) {
                    keys.push(c.program.clone());
                }
            }
        }
        for key in &keys {
            let bytes = read(key).unwrap();
            let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
            let lp = d2r_particles::pvm::capture::plan(&program).unwrap();
            let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, missile_frames: Some((50.0, CLASSIC_HZ)), native_axes: true, ..Default::default() };
            let mut inst = new_instance(program.clone(), cfg).unwrap();
            if !program.probe_host_functions.is_empty() {
                eprintln!("HOST {:?}", program.probe_host_functions);
            }
            for k in 0..10 {
                inst.set_owner_velocity([0.0, 0.0, 20.0]);
                inst.set_owner_pose([0.0, 0.0, 20.0 * k as f32 / 60.0], heading_quat([0.0, 0.0, 1.0]));
                if let Err(e) = inst.tick_frame(1.0 / 60.0) {
                    eprintln!("LIGHT {key}: REFUSED at tick {k}: {}", e.0);
                    break;
                }
            }
            let mut n = 0;
            for li in 0..program.layers.len() {
                for ri in 0..program.layers[li].renderers.len() {
                    let props = super::super::native_particles::renderer_properties(&program, li, ri as u64).unwrap();
                    if props.get("GeometryLight").copied().unwrap_or(0) == 0 {
                        continue;
                    }
                    n += 1;
                    let steep = props.get("LightAttenuation.AttenuationSteepness").map(|b| f32::from_bits(*b));
                    let grid = props.get("Light.IncludeInLightGrid").copied();
                    let pool = &inst.pools[li];
                    let live = pool.particles.iter().position(|p| !p.is_dead());
                    let desc = |name: &str| -> String {
                        let Some(i) = lp[li].inputs.iter().find(|i| i.renderer == ri && (i.name == name || (name == "pos" && i.semantic == 0 && i.name.is_empty()))) else { return format!("{name}: absent") };
                        match (i.slot, i.constant) {
                            (Some(sl), _) => {
                                let v = live.map(|pi| pool.ext[pi * pool.ext_count + sl as usize].l.map(f32::from_bits));
                                format!("{name}: slot {sl} (field {}), first live particle {v:?}", i.field)
                            }
                            (None, Some(c)) => format!("{name}: constant {:?}", c.map(f32::from_bits)),
                            _ => format!("{name}: unresolved"),
                        }
                    };
                    eprintln!("LIGHT {key} layer {li} renderer {ri}: alive {}; {}; {}; {}; {}; steepness {steep:?}; IncludeInLightGrid {grid:?}", inst.alive(li), desc("pos"), desc("Light.Color"), desc("Light.Power"), desc("LightAttenuation.Range"));
                }
            }
            eprintln!("LIGHT {key}: {n} GeometryLight renderer(s)");
        }
    }
    /// Caster overlays named by the reference versions (wiki/Skills/Sorceress pages: Fire Bolt fire_cast_1,
    /// Ice Bolt / Ice Blast ice_cast_1, Frost Nova / Glacial Spike ice_cast_2, Fire Ball fire_cast_2 (integration108),
    /// Nova light_cast_1, Frozen Orb ice_cast_3) from skills.txt castoverlay and the HD
    /// OverlayDefinitions; every one declares hardKillOnDestroy=false.
    #[test]
    #[ignore = "reads the installed tables"]
    fn caster_overlays_from_the_tables() {
        let want = [
            (36, "fire_cast_1", "data/hd/vfx/particles/overlays/sorceress/fire_cast_1/vfx_fire_cast_1.particles"),
            (39, "ice_cast_1", "data/hd/vfx/particles/overlays/sorceress/ice_icecastnew01/fx_ice_cast_1.particles"),
            (44, "ice_cast_2", "data/hd/vfx/particles/overlays/sorceress/ice_icecastnew02/fx_ice_cast_2.particles"),
            (45, "ice_cast_1", "data/hd/vfx/particles/overlays/sorceress/ice_icecastnew01/fx_ice_cast_1.particles"),
            (47, "fire_cast_2", ""),
            (48, "light_cast_1", "data/hd/vfx/particles/overlays/sorceress/light_cast_1/lightningcastoverlay.particles"),
            (55, "ice_cast_2", "data/hd/vfx/particles/overlays/sorceress/ice_icecastnew02/fx_ice_cast_2.particles"),
            (64, "ice_cast_3", "data/hd/vfx/particles/overlays/sorceress/ice_icecastnew03/fx_ice_cast_3.particles"),
        ];
        for (skill, overlay, program) in want {
            let p = plan(&read, skill).unwrap();
            let c = p.caster.clone().unwrap_or_else(|| panic!("{skill}: {:?}", p.caster_withheld));
            eprintln!("{skill} {}: {:?}", p.skill_name, c);
            assert_eq!(c.overlay, overlay);
            if !program.is_empty() {
                assert_eq!(c.program.to_ascii_lowercase(), program);
            }
            assert!(!c.hard_kill_on_destroy);
            assert_eq!(c.offset, [0.0; 3]);
        }
    }
    /// The caster stream outlives the cast clip: ice_cast_1 with effect.isRunning for the hth_cast clip
    /// (0.96666676 s), then false. Prints alive/spawned per layer; asserts that particles live past the clip
    /// end and that no layer spawns more than a frame after isRunning turns false.
    #[test]
    #[ignore = "reads the installed programs"]
    fn caster_overlay_stream_outlives_the_clip() {
        use d2r_particles::pvm::EffectProgram;
        for skill in [36, 39, 44, 47, 48, 64] {
            let c = plan(&read, skill).unwrap().caster.unwrap();
            let program = Arc::new(EffectProgram::bind(&read(&c.program).unwrap()).unwrap());
            let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, native_axes: true, ..Default::default() };
            let mut inst = new_instance(program.clone(), cfg).unwrap();
            if !program.probe_host_functions.is_empty() {
                eprintln!("HOST {:?}", program.probe_host_functions);
            }
            let clip = 0.96666676f32;
            let (mut at_end, mut spawned_end, mut last_alive) = (0usize, Vec::new(), 0f32);
            let mut grew_after = Vec::new();
            for k in 0..(5 * 60) {
                let t = k as f32 / 60.0;
                inst.set_owner_pose([0.0; 3], heading_quat([0.0, 0.0, 1.0]));
                inst.set_effect_running(t < clip);
                if let Err(e) = inst.tick_frame(1.0 / 60.0) {
                    panic!("CASTER {skill} {}: REFUSED at tick {k}: {}", c.overlay, e.0);
                }
                let alive: usize = (0..inst.layer_count()).map(|l| inst.alive(l)).sum();
                if alive > 0 {
                    last_alive = t;
                }
                if k == (clip * 60.0).ceil() as usize {
                    at_end = alive;
                    spawned_end = inst.spawned_totals.clone();
                }
                if k > (clip * 60.0).ceil() as usize + 1 && inst.spawned_totals != spawned_end && grew_after.is_empty() {
                    grew_after = (0..inst.spawned_totals.len()).filter(|&l| inst.spawned_totals[l] != spawned_end[l]).collect();
                }
            }
            eprintln!("CASTER {skill} {}: alive at clip end {at_end}, last alive at {last_alive:.3} s, spawned at end {spawned_end:?}, final {:?}, layers spawning after isRunning false {grew_after:?}", c.overlay, inst.spawned_totals);
            assert!(at_end > 0, "{skill}: nothing alive at the clip end");
        }
    }
    /// Ice Blast: single `iceblast` (Vel 12, Range 50, Light 7); the program reads _pksi_vvHasTeleported (pvmfn).
    #[test]
    #[ignore = "reads the installed tables"]
    fn ice_blast_plan_from_the_tables() {
        let p = plan(&read, 45).unwrap();
        assert_eq!(p.creation, Creation::Single);
        assert_eq!((p.missile.as_str(), p.vel, p.range_frames, p.light), ("iceblast", 12, 50.0, Some(7)));
        assert_eq!(p.program, "data/hd/vfx/particles/missiles/ice_blast/fx_ice_projectile_blast.particles");
        assert_eq!(p.offset, [0.0, 4.0, 0.0]);
        assert_eq!(p.explosion.as_deref(), Some("freezingarrowexp1"));
    }
    /// Frozen Orb, Nova and Glacial Spike cast by default; only D2R_CAST_ORB=0 turns the orb off.
    #[test]
    fn ported_skills_on_by_default() {
        if std::env::var("D2R_CAST_ORB").is_err() {
            for id in [36, 39, 44, 45, 47, 48, 55, 64] {
                assert!(admitted().contains(&id), "{id}");
            }
        }
        assert_eq!(pending_reason(64), Some(ORB_OFF));
        assert!(READY.is_empty());
    }
    #[test]
    fn ready_chains_are_withheld_with_their_reason() {
        for id in READY {
            assert!(!ADMITTED.contains(&id), "{id}");
            assert_eq!(pending_reason(id), Some(READY_REASON));
        }
    }
    /// Facing after a cast (root 2026-11-19 after 17:58): the Sorceress idle, run and `hth_cast` clips all face
    /// the model forward +Z within 25 degrees (foot -> ball forward and the shoulder-line normal), and
    /// `facing_yaw` maps model +Z onto a cast toward +Z exactly (identity root rotation). So the idle after a
    /// cast faces the missile direction up to the idle clip's own turn of about 18 degrees (clip data); no
    /// clip is turned away. Host 2026-11-19: idle foot 108.4, run 92.8, cast 110.7 degrees (atan2(z, x)).
    #[test]
    #[ignore = "reads the installed Sorceress actor (D2R_EXTRACTED)"]
    fn sorceress_clips_face_the_cast_direction() {
        use crate::map_actor::{MODEL_FORWARD, actor_world, facing_yaw, model_forward};
        let mut src = d2r_assets::source::ExtractedFolder::new(repo().join(EXTRACTED)).unwrap();
        let a = crate::map_avatar::Avatars::load(&mut src).unwrap();
        let actor = a.active_actor();
        let (idle, run) = { let (i, r) = actor.clips(); (i.to_string(), r.to_string()) };
        let set = actor.set();
        let names = set.bone_names();
        let find = |n: &str| names.iter().position(|b| b.eq_ignore_ascii_case(n));
        let interesting: Vec<&str> = names.iter().copied().filter(|n| { let l = n.to_ascii_lowercase(); ["clav", "shoulder", "upperarm", "head", "pelvis", "root", "spine", "weapon", "hips"].iter().any(|k| l.contains(k)) }).collect();
        eprintln!("bones: {interesting:?}");
        let h = |v: [f32; 3]| { let n = (v[0] * v[0] + v[2] * v[2]).sqrt(); [v[0] / n, 0., v[2] / n] };
        let deg = |v: [f32; 3]| v[2].atan2(v[0]).to_degrees();
        let yaw = facing_yaw(set.root_rotation, MODEL_FORWARD, [0., 0., 1.]).unwrap();
        let w = actor_world(set.root_rotation, yaw, [0.; 3]).unwrap();
        let to_world = |v: [f32; 3]| h([w[0] * v[0] + w[4] * v[1] + w[8] * v[2], w[1] * v[0] + w[5] * v[1] + w[9] * v[2], w[2] * v[0] + w[6] * v[1] + w[10] * v[2]]);
        assert!(yaw.abs() < 1e-4 && (to_world(MODEL_FORWARD)[2] - 1.).abs() < 1e-4, "facing_yaw turns model +Z onto +Z");
        eprintln!("root_rotation {:?}; yaw for +Z {:.1} deg; MODEL_FORWARD -> world {:?}", set.root_rotation, yaw.to_degrees(), to_world(MODEL_FORWARD));
        let (ls, rs) = (["L_clavicle", "L_Clavicle", "L_shoulder", "L_UpperArm", "L_upperarm"].iter().find_map(|n| find(n)), ["R_clavicle", "R_Clavicle", "R_shoulder", "R_UpperArm", "R_upperarm"].iter().find_map(|n| find(n)));
        let hand = find("L_weapon_attach");
        for (clip, t) in [(idle.as_str(), 0.0f32), (run.as_str(), 0.0), ("hth_cast", 0.0), ("hth_cast", 1.0 / 3.0)] {
            let foot = model_forward(set, clip).map(|f| (f, deg(f), deg(to_world(f))));
            let pose = set.pose_matrices(clip, t).unwrap();
            let pos = |i: usize| [pose.world[i][12], pose.world[i][13], pose.world[i][14]];
            let chest = match (ls, rs) {
                (Some(l), Some(r)) => { let (a, b) = (pos(l), pos(r)); let side = [a[0] - b[0], 0., a[2] - b[2]]; let f = h([-side[2], 0., side[0]]); Some((deg(f), deg(to_world(f)))) }
                _ => None,
            };
            let hand_dir = hand.map(|i| { let v = h(pos(i)); (deg(v), deg(to_world(v))) });
            let f = foot.as_ref().unwrap().2;
            assert!((f - 90.).abs() < 25., "{clip}: foot forward {f} deg, not within 25 deg of the cast direction +Z");
            if let Some((_, c)) = chest {
                assert!((c - 90.).abs() < 60., "{clip} t {t}: shoulder normal {c} deg");
            }
            eprintln!("{clip} t {t:.3}: foot forward (model, deg, world deg) {foot:?}; shoulder normal L->R left-hand rule (model deg, world deg) {chest:?}; L_weapon_attach from root (model deg, world deg) {hand_dir:?}; duration {:?}", set.duration(clip).ok());
        }
    }
    /// Pack probe of programs whose skill chain is not ported yet (D2R_CAST_PROGRAMS=missile:program,...;
    /// the Ice Bolt plan as template, its Range): which renderers packaging refuses, before any sourcing work.
    struct Probe(Vec<(String, String)>);
    impl d2r_assets::prepared::Preparer for Probe {
        fn kind(&self) -> String {
            "cast-probe".into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn label(&self) -> String {
            "cast pack probe".into()
        }
        fn params(&self) -> Vec<u8> {
            format!("{:?}", self.0).into_bytes()
        }
        fn prepare(&self, input: &d2r_assets::prepared::Inputs, out: &mut d2r_assets::prepared::Outputs) -> d2r_assets::Result<()> {
            let read = |rel: &str| input.game(rel).map(|b| b.to_vec()).map_err(|e| e.0);
            let template = plan(&read, 39).map_err(d2r_assets::Error)?;
            let plans: Vec<MissilePlan> = self.0.iter().map(|(m, prog)| MissilePlan { missile: m.clone(), program: prog.clone(), ..template.clone() }).collect();
            let s = crate::prepared::packaging::Session::new(input, "cast_probe")?;
            let opt = crate::prepared::packaging::PackOptions { soft_all_records: true, painted_meshes: true, axial_quads: true, ..Default::default() };
            let mut report = Vec::new();
            for (spec, p) in pack_specs(&plans).iter().zip(&plans) {
                match crate::prepared::packaging::pack_with(&s, spec, &opt, out) {
                    Ok(n) => report.push(json!({"missile": p.missile, "source": spec.source, "records": n})),
                    Err(e) => report.push(json!({"missile": p.missile, "source": spec.source, "refused": format!("pack: {}", e.0)})),
                }
            }
            out.put("probe-report.json", serde_json::to_vec_pretty(&report).map_err(|e| d2r_assets::Error(e.to_string()))?)
        }
    }
    #[test]
    #[ignore = "packs installed programs (D2R_ROOT, D2R_CAST_PROGRAMS)"]
    fn pack_probe_programs_on_the_host() {
        let list: Vec<(String, String)> = std::env::var("D2R_CAST_PROGRAMS").unwrap_or_default().split(',').filter_map(|v| v.split_once(':').map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))).collect();
        if list.is_empty() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("cast-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(EXTRACTED)]);
        let e = cache.ensure(&Probe(list), &src).unwrap();
        for r in serde_json::from_slice::<Vec<Value>>(&e.read("probe-report.json").unwrap()).unwrap() {
            eprintln!("PROBE {r}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// fwblaze test entry: the programs of skill `.1` packed exactly as [`CastSorc`] packs them
    /// (pack_specs, EffectFlight host, cast options) with `variant_seeds` `.0`; `fwb-key.txt` = "bundle range_frames"
    /// of the plan running vfx_ground_fire_firewall.
    struct Fwb(u32, u32);
    const FWB_PROGRAM: &str = "data/hd/vfx/particles/missiles/ground_fire_big/vfx_ground_fire_firewall.particles";
    impl d2r_assets::prepared::Preparer for Fwb {
        fn kind(&self) -> String {
            "cast-fwb-test".into()
        }
        fn version(&self) -> u32 {
            2
        }
        fn label(&self) -> String {
            "fwblaze flame pack".into()
        }
        fn params(&self) -> Vec<u8> {
            format!("variants {} skill {}", self.0, self.1).into_bytes()
        }
        fn prepare(&self, input: &d2r_assets::prepared::Inputs, out: &mut d2r_assets::prepared::Outputs) -> d2r_assets::Result<()> {
            let read = |rel: &str| input.game(rel).map(|b| b.to_vec()).map_err(|e| e.0);
            let plan = super::castapi::plan_of(&read, self.1).map_err(d2r_assets::Error)?;
            let unique: Vec<MissilePlan> = unique_programs(std::slice::from_ref(&plan)).into_iter().filter(|p| p.program == FWB_PROGRAM).cloned().collect();
            let p = unique.first().ok_or_else(|| d2r_assets::Error(format!("skill {}: no {FWB_PROGRAM} plan", self.1)))?;
            let s = crate::prepared::packaging::Session::new(input, "cast_fwb")?;
            let spec = &pack_specs(std::slice::from_ref(p))[0];
            let flight = crate::prepared::packaging::EffectFlight { sim: spec.sim.clone(), velocity: [0.0, 0.0, p.speed_world_per_s], q: [0.0, 0.0, 0.0, 1.0], range_s: Some(p.range_s()) };
            let host = pack_host(p, flight);
            let opt = crate::prepared::packaging::PackOptions { soft_all_records: true, painted_meshes: true, axial_quads: true, default_mesh_adapter: true, variant_seeds: self.0, host: Some(host), ..Default::default() };
            crate::prepared::packaging::pack_with(&s, spec, &opt, out)?;
            out.put("fwb-key.txt", format!("{} {}", p.bundle_key(), p.range_frames).into_bytes())
        }
    }
    /// GATE varcov (root 21:53, item 1): every missile program of the viewer's cast entry, under its pack host
    /// (the skill's `pack_host`, else the flight host), runs under the cast seed rule (40 root words FNV(program#n)
    /// and the 4 impact seeds, through `EffectSimulation::reseeded`); its most live particles per layer are compared with
    /// the records of its packed bundle (per layer: the fewest records of its non-ribbon renderers; ribbon and
    /// withheld layers skipped). Prints the programs whose live layer set changes with the seed (a random layer
    /// choice). Fails when a live layer with renderers has no record at all, or a host has no seed rule (the pack
    /// then records the static floor only). Prints the layers whose most live particles exceed their records
    /// (slot counts are sampled; a seed outside the sample can exceed them by a slot or two, which
    /// record_guard reports at run time). Before varcov the Blizzard / state overlay (Still), impact
    /// overlay (HitStill), Hydra (Standing) and Thunder Storm strike (StrikeFall) hosts had no seed
    /// rule: 15 programs on the static floor, 7 of them 1 to 3 slots short (Frozen Armor overlay, Static Field
    /// ShockhitSm, Enchant cast overlay, Blizzard 1 / 3 / explode, Hydra decal); after: 2 programs 1 slot short.
    #[test]
    #[ignore = "packs the viewer's cast entry (D2R_ROOT) and simulates every missile program under the cast seeds"]
    fn cast_programs_have_records_under_every_cast_seed() {
        let dir = std::env::temp_dir().join(format!("cast-varcov-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(EXTRACTED)]);
        let skills = admitted();
        let e = cache.ensure(&CastSorc(skills.clone()), &src).unwrap();
        let plans: Vec<MissilePlan> = skills.iter().filter_map(|&k| super::castapi::plan_of(&read, k).ok()).collect();
        let unique: Vec<MissilePlan> = unique_programs(&plans).into_iter().cloned().collect();
        let (mut gaps, mut short, mut checked, mut random, mut noprobe) = (Vec::new(), Vec::new(), 0, Vec::new(), Vec::new());
        for (spec, p) in pack_specs(&unique).iter().zip(&unique) {
            let flight = crate::prepared::packaging::EffectFlight { sim: spec.sim.clone(), velocity: [0.0, 0.0, p.speed_world_per_s], q: [0.0, 0.0, 0.0, 1.0], range_s: Some(p.range_s()) };
            let host = pack_host(p, flight);
            let Ok(b) = super::super::pack::read_file(&e.path(&format!("bundles/fx-{}/effect.json", spec.key))) else {
                eprintln!("VARCOV {}: no bundle (refused)", spec.key);
                continue;
            };
            let meta: Value = serde_json::from_slice(&b).unwrap();
            let withheld: BTreeSet<usize> = meta["withheld1121"].as_array().map_or_else(BTreeSet::new, |w| w.iter().map(|r| r["layer"].as_u64().unwrap() as usize).collect());
            let mut per: BTreeMap<(usize, usize), usize> = BTreeMap::new();
            for r in meta["records"].as_array().unwrap().iter().filter(|r| !r["ribbon"].as_bool().unwrap_or(false)) {
                *per.entry((r["layer"].as_u64().unwrap() as usize, r["renderer"].as_u64().unwrap() as usize)).or_default() += 1;
            }
            let mut capacity: BTreeMap<usize, usize> = BTreeMap::new();
            for ((l, _), n) in &per {
                let c = capacity.entry(*l).or_insert(usize::MAX);
                *c = (*c).min(*n);
            }
            let program = Arc::new(d2r_particles::pvm::EffectProgram::bind(&read(&spec.source).unwrap()).unwrap());
            let mut words: Vec<u32> = (0..40u64).map(|n| d2r_particles::pvm::set::root_word_policy(&spec.source, n)).collect();
            words.extend((0..4).map(super::castapi::units::impact_seed));
            if host.0.reseeded(words[0]).is_none() {
                eprintln!("VARCOV {} ({}): host has no seed rule (static floor only)", spec.key, host.0.label());
                noprobe.push(format!("{} ({})", spec.key, host.0.label().split(',').next().unwrap_or("")));
                continue;
            }
            let runs: Vec<Vec<usize>> = std::thread::scope(|sc| {
                let hs: Vec<_> = words.iter().map(|&w| {
                    let (host, program) = (host.clone(), program.clone());
                    sc.spawn(move || {
                        let h = host.0.reseeded(w).expect("seed rule");
                        let mut inst = h.0.instance(program).unwrap();
                        let mut most = vec![0usize; inst.layer_count()];
                        for f in 0..spec.frames {
                            h.0.before_frame(&mut inst, f);
                            inst.tick_frame(1.0 / 60.0).unwrap();
                            for (l, m) in most.iter_mut().enumerate() {
                                *m = (*m).max(inst.alive(l));
                            }
                        }
                        most
                    })
                }).collect();
                hs.into_iter().map(|h| h.join().unwrap()).collect()
            });
            // The pack's own seed (what the records were captured from), for comparison.
            let reference = {
                let mut inst = host.0.instance(program.clone()).unwrap();
                let mut most = vec![0usize; inst.layer_count()];
                for f in 0..spec.frames {
                    host.0.before_frame(&mut inst, f);
                    inst.tick_frame(1.0 / 60.0).unwrap();
                    for (l, m) in most.iter_mut().enumerate() {
                        *m = (*m).max(inst.alive(l));
                    }
                }
                most
            };
            eprintln!("VARCOV {} pack seed most live {reference:?}", spec.key);
            checked += 1;
            let layers = runs[0].len();
            let varying: Vec<usize> = (0..layers).filter(|&l| runs.iter().any(|m| m[l] == 0) && runs.iter().any(|m| m[l] > 0)).collect();
            let live_most: Vec<usize> = (0..layers).map(|l| runs.iter().map(|m| m[l]).max().unwrap_or(0)).collect();
            // Live layers with a drawing renderer and no record of any kind (records incl. ribbons, withheld):
            // (layer, renderer classes). GeometryLight renderers draw nothing (lights admits their light).
            let any: BTreeSet<usize> = meta["records"].as_array().unwrap().iter().chain(meta["withheld1121"].as_array().into_iter().flatten()).filter_map(|r| r["layer"].as_u64()).map(|l| l as usize).collect();
            let light = |l: usize, r: usize| super::native_particles::renderer_properties(&program, l, r as u64).map_or(false, |p| p.get("GeometryLight").copied().unwrap_or(0) != 0);
            let bare: Vec<(usize, Vec<i32>)> = (0..layers)
                .filter(|&l| live_most[l] > 0 && !any.contains(&l) && (0..program.layers[l].renderers.len()).any(|r| !light(l, r)))
                .map(|l| (l, program.layers[l].renderers.iter().map(|r| r.class).collect()))
                .collect();
            let lost: Vec<(usize, usize, usize)> = capacity.iter().filter(|(l, _)| !withheld.contains(l)).filter_map(|(&l, &c)| (live_most[l] > c).then_some((l, live_most[l], c))).collect();
            eprintln!("VARCOV {} ({}): {} seeds, {} frames, records per layer {capacity:?}, most live {live_most:?}, layers live under some seeds only {varying:?}, layer (live, records) over capacity {lost:?}, live layers without any record (layer, renderer classes) {bare:?}", spec.key, host.0.label().split(',').next().unwrap_or(""), words.len(), spec.frames);
            if !varying.is_empty() {
                random.push(format!("{} {varying:?}", spec.key));
            }
            if !lost.is_empty() {
                short.push(format!("{}: {lost:?}", spec.key));
            }
            if !bare.is_empty() {
                gaps.push(format!("{}: {bare:?}", spec.key));
            }
        }
        eprintln!("VARCOV {checked} programs; random layer choice: {random:?}; live layers without a record: {gaps:?}; no seed rule: {noprobe:?}; slots short at peak (sampling limit, record_guard reports it at run time): {short:?}");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(checked > 0);
        assert!(gaps.is_empty() && noprobe.is_empty(), "live layers without a record {gaps:?}, no seed rule {noprobe:?}");
    }
    /// Regression check for missing tall flames. Every live Fire Wall and Blaze flame instance
    /// (40 cast serials each) has a record for each layer it draws, and every one has a recorded tall flame (layer 4 or 5). The live instances run the cast
    /// seed rule (fx_of_unit: native seed FNV(program#serial)); the program picks its tall flame per instance
    /// (layer 4 or layer 5). Before the fix the pack ran one seed and recorded only layer 4: 6 of 40 instances
    /// drew no tall flame. `D2R_PACK_VARIANTS=0` reproduces that (the test fails).
    #[test]
    #[ignore = "packs the installed Fire Wall flame program (D2R_ROOT)"]
    fn fire_wall_flames_have_records_under_every_cast_seed() {
        let variants = variant_seeds();
        let program = Arc::new(d2r_particles::pvm::EffectProgram::bind(&read(FWB_PROGRAM).unwrap()).unwrap());
        let mut failures = Vec::new();
        // (pack seconds, range frames, record count, recorded layers, withheld layers) of one pack.
        let pack = |v: u32, skill: u32| {
            let dir = std::env::temp_dir().join(format!("cast-fwb-{}-{v}-{skill}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
            let src = d2r_assets::prepared::ExtractedRoots(vec![repo().join(EXTRACTED)]);
            let t = std::time::Instant::now();
            let e = cache.ensure(&Fwb(v, skill), &src).unwrap();
            let pack_s = t.elapsed().as_secs_f64();
            let kr = String::from_utf8(e.read("fwb-key.txt").unwrap()).unwrap();
            let (key, range) = kr.split_once(' ').unwrap();
            let range: f32 = range.parse().unwrap();
            let meta: Value = serde_json::from_slice(&e.read(&format!("bundles/fx-{key}/effect.json")).unwrap()).unwrap();
            let records = meta["records"].as_array().unwrap();
            let recorded: BTreeSet<usize> = records.iter().map(|r| r["layer"].as_u64().unwrap() as usize).collect();
            let withheld: BTreeSet<usize> = meta["withheld1121"].as_array().map_or_else(BTreeSet::new, |w| w.iter().map(|r| r["layer"].as_u64().unwrap() as usize).collect());
            let _ = std::fs::remove_dir_all(&dir);
            (pack_s, range, records.len(), recorded, withheld)
        };
        for (skill, name) in [(51u32, "Fire Wall"), (46, "Blaze")] {
            // Drawable layers = the layers the pack's static renderer floor records (every billboard / mesh
            // renderer; light-only layers such as layer 1 have none).
            let (_, _, _, drawable, _) = pack(VARIANT_SEEDS, skill);
            let (pack_s, range, n_records, recorded, withheld) = pack(variants, skill);
            let records = vec![(); n_records];
            let (mut missing, mut tall) = (Vec::new(), 0);
            for n in 0..40u64 {
                let root_word = d2r_particles::pvm::set::root_word_policy(FWB_PROGRAM, n);
                let mut cfg = InstanceConfig { seed: SeedPolicy::Native { root_word }, slot_rule: SlotRule::Native, effect_id: 1 + n as i32, missile_frames: Some((range, CLASSIC_HZ)), native_axes: true, ..Default::default() };
                super::super::hitend::impact_host(FWB_PROGRAM, &mut cfg);
                let mut inst = new_instance(program.clone(), cfg).unwrap();
                let mut live = BTreeSet::new();
                for k in 0..240usize {
                    inst.set_owner_velocity([0.0; 3]);
                    inst.set_owner_pose([0.0; 3], heading_quat([0.0, 0.0, 1.0]));
                    if k as f32 / 60.0 >= range / CLASSIC_HZ && !inst.is_stopped() {
                        inst.stop_effect();
                    }
                    inst.tick_frame(1.0 / 60.0).unwrap();
                    live.extend((0..inst.layer_count()).filter(|&l| inst.alive(l) > 0 && drawable.contains(&l)));
                }
                if live.iter().any(|l| (*l == 4 || *l == 5) && recorded.contains(l)) {
                    tall += 1;
                }
                let lost: Vec<usize> = live.iter().copied().filter(|l| !recorded.contains(l) && !withheld.contains(l)).collect();
                if !lost.is_empty() {
                    missing.push((n, lost));
                }
            }
            eprintln!("fwblaze {name} variants {variants}: pack {pack_s:.2} s, {} records, layers {recorded:?}, withheld {withheld:?}; tall flame recorded in {tall} of 40; serials with a live layer without record: {} {missing:?}", records.len(), missing.len());
            if tall != 40 || !missing.is_empty() {
                failures.push(format!("{name}: tall flame {tall} of 40, {} serials with an unrecorded live layer {missing:?}", missing.len()));
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
    }
}

#[cfg(all(test, feature = "map-viewer"))]
#[path = "cast/paladin_might_test.rs"]
mod paladin_might_test;

#[cfg(test)]
mod shape_frame_tests {
    use super::CastSorc;
    use crate::prepared::shape_frame;

    /// shape_frame: the Sorceress missile entry (Fire Ball hit, Meteor target indicator: Shape samplers) moves to
    /// generation 31 with an own off-switch key.
    #[test]
    #[ignore = "installed game files (D2R_GAME_FILES): prepares the package under both Shape frames in a scratch cache; run alone with --test-threads=1"]
    fn shape_frame_sorceress_missile_identity() {
        let source = shape_frame::installed();
        let audit = shape_frame::audit(&CastSorc(vec![47, 56]), Some(30), &*source, &shape_frame::scratch("cast")).unwrap();
        assert!(audit.frame_dependent(), "Fire Ball / Meteor: no frame-dependent bytes");

        // The shared audit accepts a single insertion anywhere. Cast keys place it
        // after the skill options and immediately before the packing switches.
        use crate::prepared::packaging;
        let tag = " shapeframe-off";
        let block = format!("{}{}{}{}", packaging::flight_host_tag(), packaging::pvm_params(),
            packaging::pack_rev_tag(), crate::map_particles::liquid::pack_params());
        let on = std::str::from_utf8(&audit.on_params).unwrap();
        let off = std::str::from_utf8(&audit.off_params).unwrap();
        let (prefix, suffix) = off.split_once(tag).expect("missing CastSorc frame tag");
        assert!(prefix.starts_with("[47, 56] level "), "tag precedes the skill options");
        if !block.is_empty() {
            let boundary = on.find(block.as_str()).expect("missing packing switches");
            assert_eq!(prefix.len(), boundary, "frame tag moved within the cast key");
            assert!(suffix.starts_with(block.as_str()));
        }
    }

    #[test]
    fn lazy_bind_mode_defaults_on_and_disables_on_zero() {
        assert!(super::lazy_bind_mode(None));
        assert!(super::lazy_bind_mode(Some("")));
        assert!(super::lazy_bind_mode(Some("1")));
        assert!(!super::lazy_bind_mode(Some("0")));
        assert!(!super::lazy_bind_mode(Some(" 0 ")));
    }

    #[test]
    fn heavy_casts_that_can_fan_out_step_alone_and_the_rest_keep_the_pool() {
        use super::{StepLoad, StepPlan, fans_out, step_plan};
        let load = |live, has_heavy, pooled| StepLoad { live, workers: 8, has_heavy, parallel_on: true, pooled };
        // Only a heavy cast with a large parallel layer fans out, and only when total live casts cannot saturate the workers.
        assert!(fans_out(2, true, true, 8, true));
        assert!(fans_out(7, true, true, 8, true));
        assert!(!fans_out(8, true, true, 8, true), "once live casts saturate workers, keep all casts in the outer pool");
        assert!(!fans_out(20, true, true, 8, true), "dense combat bursts must not serialize heavy casts one by one");
        assert!(!fans_out(2, false, true, 8, true), "a light intra-capable cast stays with the others");
        assert!(!fans_out(2, true, false, 8, true), "a heavy cast that cannot fan out stays with the others");
        assert!(!fans_out(1, true, true, 1, true) && !fans_out(2, true, true, 8, false));
        // A light intra-capable cast beside five ordinary ones leaves all six pooled.
        assert_eq!(step_plan(load(6, false, true)), StepPlan::Pooled);
        // One heavy fanning cast beside one heavy non-fanning cast: the second is the only one left, on the frame thread.
        assert_eq!(step_plan(load(1, true, true)), StepPlan::Serial);
        // Few light casts stay on the frame thread; a heavy pair is spread; the pool-off path uses threads.
        assert_eq!(step_plan(load(3, false, true)), StepPlan::Serial);
        assert_eq!(step_plan(load(2, true, true)), StepPlan::Pooled);
        assert_eq!(step_plan(load(5, true, false)), StepPlan::Threads);
        assert_eq!(step_plan(load(20, false, true)), StepPlan::Pooled);
        // One worker or the parallel switch off: serial.
        assert_eq!(step_plan(StepLoad { workers: 1, ..load(6, true, true) }), StepPlan::Serial);
        assert_eq!(step_plan(StepLoad { parallel_on: false, ..load(6, true, true) }), StepPlan::Serial);
    }

    #[test]
    fn smithhole_missile_pack_routes_to_standard_body_with_albedo_fallback() {
        for prog in [
            "data/hd/vfx/particles/missiles/smithholebirth/vfx_smithholebirth.particles",
            "data/hd/vfx/particles/missiles/smithholeneutral/vfx_smithholeneutral.particles",
            "data/hd/vfx/particles/missiles/smithholedeath/vfx_smithholedeath.particles",
            "data/hd/vfx/particles/missiles/smithholedead/vfx_smithholedead.particles",
        ] {
            assert!(super::is_smithhole_program(prog), "{prog}");
            assert!(crate::map_particles::standard_body::routed(prog), "{prog} routes through PBR standard_body");
        }
        assert!(!super::is_smithhole_program("data/hd/vfx/particles/missiles/fire_ball/fire_ball.particles"));
    }

    #[test]
    fn idle_cast_tick_cull_light_exemption_reentry_and_active_preservation() {
        use super::{CAST_REENTRY_CATCH_UP, CAST_SERIAL_BASE, CastFx, CastReport, sched, select};
        use crate::map_particles::{
            Catalogue, Frustum, M4, ParticleFrame, ParticleFrameStats, ParticleStreamer,
            castapi::{EffectMotion, Fixed, Straight},
            native_particles::NativeEffect,
        };
        use d2r_particles::pvm::{EffectInstance, InstanceConfig};
        use std::collections::BTreeMap;
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        };

        struct MovableFollow {
            anchor: [f32; 3],
            pos: Mutex<[f32; 3]>,
            repacks: Arc<AtomicUsize>,
            safe: bool,
        }
        impl EffectMotion for MovableFollow {
            fn path(&self, _: f32) -> ([f32; 3], [f32; 3]) {
                let p = *self.pos.lock().unwrap();
                (std::array::from_fn(|j| p[j] - self.anchor[j]), [0.0, 0.0, 1.0])
            }
            fn speed_at(&self, _: f32) -> f32 {
                0.0
            }
            fn frames_indexed(&self, _: f32, _: &mut [(usize, ParticleFrame)]) {
                self.repacks.fetch_add(1, Ordering::Relaxed);
            }
            fn tick_cull_safe(&self) -> bool {
                self.safe
            }
        }

        assert!(sched::cast_tick_cull_for(None));
        assert!(sched::cast_tick_cull_for(Some("1")));
        assert!(!sched::cast_tick_cull_for(Some("0")));
        assert!(!sched::cast_tick_cull_for(Some(" 0 ")));

        let ortho_vp: M4 = [
            1.0 / 50.0, 0.0, 0.0, 0.0,
            0.0, 1.0 / 50.0, 0.0, 0.0,
            0.0, 0.0, 1.0 / 100.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ];
        let frustum = Frustum::from_vp(&ortho_vp);
        let id: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

        let mk_fx = |serial: u64,
                     pos: [f32; 3],
                     offset: [f32; 3],
                     overlay: bool,
                     equipment: bool,
                     range_s: f32,
                     hide_at_end: bool,
                     light_range: f32,
                     motion: Option<Arc<dyn EffectMotion>>|
         -> CastFx {
            let effect = NativeEffect::synthetic(light_range);
            let inst = EffectInstance::new(effect.program.clone(), InstanceConfig::default()).unwrap();
            CastFx {
                effect,
                key: "synthetic/test.particles".into(),
                inst,
                anchor: pos,
                dir: [0.0, 0.0, 1.0],
                table_motion: None,
                secondary_of: None,
                range_s,
                offset,
                track: None,
                release_delay_s: 0.0,
                start: None,
                position: std::array::from_fn(|j| pos[j] + offset[j]),
                frames: Vec::new(),
                serial,
                overlay,
                equipment,
                #[cfg(feature = "map-viewer")]
                revealed_missile: None,
                standard_stage_at: None,
                motion,
                running_for_life: false,
                hide_at_end,
                light: light_range > 0.0,
                host_ints: Vec::new(),
                unit_flight: None,
                nova_follow: None, hit_end_s: None, hostile: None, local_trail: Default::default(),
                other: None,
                fire_cast: None,
                curse_area: None,
                copies: Vec::new(),
                bone_spear: None,
                culled: false,
                needs_repack: false,
                active_light_range: light_range,
                late: None,
                held_since: None,
                catch_up: false,
                report: CastReport::default(),
            }
        };

        let ambient_offscreen = mk_fx(CAST_SERIAL_BASE + 1, [200.0, 0.0, 50.0], [0.0; 3], true, true, f32::MAX, false, 0.0, None);
        let ambient_light_near = mk_fx(CAST_SERIAL_BASE + 2, [100.0, 0.0, 50.0], [0.0; 3], true, true, f32::MAX, false, 64.0, None);
        let ambient_light_far = mk_fx(CAST_SERIAL_BASE + 3, [250.0, 0.0, 50.0], [0.0; 3], true, true, f32::MAX, false, 64.0, None);
        let active_missile_offscreen = mk_fx(CAST_SERIAL_BASE + 4, [200.0, 0.0, 50.0], [0.0; 3], false, false, 2.0, false, 0.0, None);
        let moving_equip_projectile = mk_fx(
            CAST_SERIAL_BASE + 5,
            [200.0, 0.0, 50.0],
            [0.0; 3],
            true,
            true,
            0.5,
            true,
            0.0,
            Some(Arc::new(Straight { dir: [1.0, 0.0, 0.0], speed: 15.0, range_s: 0.5 })),
        );
        let stateful_equip_overlay = mk_fx(
            CAST_SERIAL_BASE + 6,
            [200.0, 0.0, 50.0],
            [0.0; 3],
            true,
            true,
            f32::INFINITY,
            true,
            0.0,
            Some(Arc::new(MovableFollow {
                anchor: [200.0, 0.0, 50.0],
                pos: Mutex::new([200.0, 0.0, 50.0]),
                repacks: Arc::new(AtomicUsize::new(0)),
                safe: false,
            })),
        );
        let offset_no_motion = mk_fx(CAST_SERIAL_BASE + 7, [10.0, 0.0, 20.0], [5.0, 2.0, -3.0], true, true, f32::MAX, false, 0.0, None);
        let offset_fixed_motion = mk_fx(
            CAST_SERIAL_BASE + 8,
            [10.0, 0.0, 20.0],
            [5.0, 2.0, -3.0],
            true,
            true,
            f32::MAX,
            false,
            0.0,
            Some(Arc::new(Fixed { dir: [0.0, 0.0, 1.0] })),
        );

        assert!(!ambient_offscreen.should_tick_in_frustum(&frustum));
        assert!(ambient_light_near.should_tick_in_frustum(&frustum));
        assert!(!ambient_light_far.should_tick_in_frustum(&frustum));
        assert!(active_missile_offscreen.should_tick_in_frustum(&frustum));
        assert!(!moving_equip_projectile.tick_cull_eligible());
        assert!(moving_equip_projectile.should_tick_in_frustum(&frustum));
        assert!(!stateful_equip_overlay.tick_cull_eligible());
        assert!(stateful_equip_overlay.should_tick_in_frustum(&frustum));
        assert_eq!(offset_no_motion.cull_world_pos(), [15.0, 2.0, 17.0]);
        assert_eq!(offset_fixed_motion.cull_world_pos(), [15.0, 2.0, 17.0]);

        // A unit hit after 0.2 s of a 0.5 s flight: the missile rests at the hit.
        let mut hit = mk_fx(CAST_SERIAL_BASE + 11, [200.0, 0.0, 50.0], [0.0; 3], true, true, 0.2, false, 0.0,
            Some(Arc::new(Straight { dir: [1.0, 0.0, 0.0], speed: 15.0, range_s: 0.5 })));
        (hit.hit_end_s, hit.running_for_life) = (Some(0.2), true);
        for k in 0..=24 {
            hit.step_projected(&id, None, f64::from(k) / 60.0).unwrap();
        }
        assert!((hit.position[0] - 203.0).abs() < 1e-3 && hit.inst.is_stopped(), "{:?}", hit.position);

        let repacks = Arc::new(AtomicUsize::new(0));
        let follow = Arc::new(MovableFollow {
            anchor: [0.0, 0.0, 50.0],
            pos: Mutex::new([0.0, 0.0, 50.0]),
            repacks: repacks.clone(),
            safe: true,
        });
        let ambient_serial = CAST_SERIAL_BASE + 9;
        let proj_serial = CAST_SERIAL_BASE + 10;
        let fx_reentry = mk_fx(ambient_serial, [0.0, 0.0, 50.0], [0.0; 3], true, true, f32::MAX, false, 0.0, Some(follow.clone()));
        let fx_proj = mk_fx(
            proj_serial,
            [200.0, 0.0, 50.0],
            [0.0; 3],
            true,
            true,
            0.5,
            true,
            0.0,
            Some(Arc::new(Straight { dir: [1.0, 0.0, 0.0], speed: 15.0, range_s: 0.5 })),
        );

        let mut effects = BTreeMap::new();
        effects.insert(fx_reentry.key.clone(), fx_reentry.effect.effect.clone());
        let mut streamer = ParticleStreamer::new(Arc::new(Catalogue { effects }), BTreeMap::new()).unwrap();
        streamer.casts.push(fx_reentry);
        streamer.casts.push(fx_proj);

        // Initial on-screen tick via cast::select / step_all.
        let _mm_lock = crate::map_particles::castapi::modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _outcomes_lock = crate::map_particles::outcomes::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut stats = ParticleFrameStats::default();
        let mut out = Vec::new();
        select(&mut streamer, 0.0, &id, &ortho_vp, &frustum, &mut stats, &mut out);
        assert_eq!(stats.culled_instances, 1);
        assert!(!streamer.casts[0].culled);
        assert_eq!(streamer.casts[0].inst.frame, 1);
        assert_eq!(streamer.casts[0].report.live_ticks, 1);
        assert!(streamer.instances.contains_key(&ambient_serial));
        assert!(streamer.instances.contains_key(&proj_serial));
        assert_eq!(repacks.load(Ordering::Relaxed), 1);
        assert!(!streamer.casts[1].culled);
        assert!(!streamer.casts[1].report.finished);
        assert_eq!(streamer.casts[1].inst.frame, 1);

        // Move persistent ambient cast off-screen and cull it; moving finite projectile stays live.
        *follow.pos.lock().unwrap() = [200.0, 0.0, 50.0];
        let mut stats = ParticleFrameStats::default();
        select(&mut streamer, 0.1, &id, &ortho_vp, &frustum, &mut stats, &mut out);
        assert_eq!(stats.culled_instances, 2);
        assert!(streamer.casts[0].culled);
        assert!(!streamer.casts[0].report.finished);
        assert_eq!(streamer.casts[0].inst.frame, 1);
        assert!(!streamer.instances.contains_key(&ambient_serial));
        assert!(!streamer.casts[1].culled);
        assert!(!streamer.casts[1].report.finished);
        assert!(streamer.casts[1].inst.frame > 1);

        // Re-enter view after 10 seconds off-screen via cast::select / step_all: catch-up is bounded and draws resume.
        *follow.pos.lock().unwrap() = [0.0, 0.0, 50.0];
        let mut stats = ParticleFrameStats::default();
        select(&mut streamer, 10.0, &id, &ortho_vp, &frustum, &mut stats, &mut out);
        assert!(!streamer.casts[0].culled);
        assert_eq!(streamer.casts[0].inst.frame, (1 + CAST_REENTRY_CATCH_UP) as u64);
        assert_eq!(streamer.casts[0].report.live_ticks, 1 + CAST_REENTRY_CATCH_UP);
        assert!(streamer.instances.contains_key(&ambient_serial));
        assert_eq!(repacks.load(Ordering::Relaxed), 2);

        // Same-tick cull and re-entry at > 60 FPS: repacks immediately without waiting for the next 60 Hz tick.
        *follow.pos.lock().unwrap() = [200.0, 0.0, 50.0];
        let mut stats = ParticleFrameStats::default();
        select(&mut streamer, 10.004, &id, &ortho_vp, &frustum, &mut stats, &mut out);
        assert!(streamer.casts[0].culled);
        assert!(streamer.casts[0].frames.is_empty());

        *follow.pos.lock().unwrap() = [0.0, 0.0, 50.0];
        let mut stats = ParticleFrameStats::default();
        select(&mut streamer, 10.008, &id, &ortho_vp, &frustum, &mut stats, &mut out);
        assert!(!streamer.casts[0].culled);
        assert!(!streamer.casts[0].needs_repack);
        assert_eq!(streamer.casts[0].report.live_ticks, 1 + CAST_REENTRY_CATCH_UP);
        assert!(streamer.instances.contains_key(&ambient_serial));
        assert_eq!(repacks.load(Ordering::Relaxed), 3);

        // Another same-tick frame does not redundantly repack once needs_repack is cleared.
        let mut stats = ParticleFrameStats::default();
        select(&mut streamer, 10.010, &id, &ortho_vp, &frustum, &mut stats, &mut out);
        assert_eq!(repacks.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn external_visual_units_respects_sizes_skips_unattackable_and_revived() {
        use super::ExternalVisualUnits;
        use crate::map_external_units::{ExternalUnit, ExternalUnits};
        use crate::map_units::UnitMode;
        use crate::world_frame::server_key;
        use std::collections::BTreeMap;

        let mut store = ExternalUnits::default();
        let add = |store: &mut ExternalUnits, id: u32, monstats: &str, x: f32, color_shift: Option<u32>| {
            assert!(store.set(
                server_key(9, id).unwrap(),
                ExternalUnit {
                    monstats: monstats.into(),
                    pos: [x, 0.0, 10.0],
                    facing: Some(0.0),
                    mode: UnitMode::Neutral,
                    clip_t: 0.0,
                    life: 1.0,
                    rh: None,
                    sh: None,
                    ghostly_mode: None,
                    parts: None,
                    color_shift,
                },
            ));
        };
        add(&mut store, 101, "smallmon", 10.0, None);
        add(&mut store, 102, "bigboss", 20.0, None);
        add(&mut store, 103, "townnpc", 30.0, None);
        add(&mut store, 104, "smallmon", 40.0, Some(crate::map_particles::defenders::REVIVED));
        add(&mut store, 105, "roguehire", 50.0, None);

        let with_sizes = ExternalVisualUnits::targets_of_with(&store, true, |m| match m {
            "smallmon" => Some(1),
            "bigboss" => Some(3),
            _ => None,
        });
        let by_id: BTreeMap<u32, u8> = with_sizes.iter().map(|t| (t.id, t.size)).collect();
        assert_eq!(by_id, BTreeMap::from([(101, 1), (102, 3)]));

        let fallback = ExternalVisualUnits::targets_of_with(&store, false, |_| None);
        let fallback_ids: BTreeMap<u32, u8> = fallback.iter().map(|t| (t.id, t.size)).collect();
        assert_eq!(fallback_ids, BTreeMap::from([(101, 2), (102, 2), (103, 2)]));
    }

    #[test]
    fn cast_fx_bound_to_outcomes_handles_landed_silent_stop_and_pierce() {
        use super::{CAST_SERIAL_BASE, CastFx, CastReport, player_owner};
        use crate::map_particles::castapi::Straight;
        use crate::map_particles::hitend::{UnitFlight, take_unit_hits};
        use crate::map_particles::native_particles::NativeEffect;
        use crate::map_particles::outcomes::{
            self, ClientOutcomeEvent, FLAG_LANDED, FLAG_PIERCED, FLAG_STOPPED, OWNER_MONSTER, OWNER_PLAYER, OwnerRef,
        };
        use d2r_particles::pvm::{EffectInstance, InstanceConfig};
        use std::sync::Arc;

        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                outcomes::set_active(false);
            }
        }
        let _mm_lock = crate::map_particles::castapi::modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lock = outcomes::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _reset = Reset;
        outcomes::set_active(true);
        outcomes::set_local_player(Some(77));
        let owner = OwnerRef { kind: OWNER_PLAYER, id: 77 };
        let target = OwnerRef { kind: OWNER_MONSTER, id: 500 };

        let row = d2r_game::missile_collision::MissileRow {
            name: "outcome_cast_arrow".into(),
            id: 6,
            vel: 20,
            max_vel: 20,
            range: 50,
            collide_type: 3,
            collide_kill: true,
            pierce: true,
            explosion_missile: "fireexplode".into(),
            hit_sound: "arrow_hit".into(),
            ..Default::default()
        };
        let id = glam::Mat4::IDENTITY.to_cols_array();

        let make_fx = |serial: u64| -> CastFx {
            let effect = NativeEffect::synthetic(0.0);
            let inst = EffectInstance::new(effect.program.clone(), InstanceConfig::default()).unwrap();
            let mut fx = CastFx {
                effect,
                key: "synthetic/outcome_cast.particles".into(),
                inst,
                anchor: [10.0, 0.0, 10.0],
                dir: [1.0, 0.0, 0.0],
                table_motion: None,
                secondary_of: None,
                range_s: 2.0,
                offset: [0.0; 3],
                track: None,
                release_delay_s: 0.0,
                start: Some(100.0),
                position: [10.0, 0.0, 10.0],
                frames: Vec::new(),
                serial,
                overlay: false,
                equipment: false,
                #[cfg(feature = "map-viewer")]
                revealed_missile: None,
                standard_stage_at: None,
                motion: Some(Arc::new(Straight { dir: [1.0, 0.0, 0.0], speed: 40.0, range_s: 2.0 })),
                running_for_life: false,
                hide_at_end: false,
                light: false,
                host_ints: Vec::new(),
                unit_flight: UnitFlight::weapon(&row, 2.0, "Exploding Arrow", 16, 0),
                nova_follow: None,
                hit_end_s: None,
                hostile: None,
                other: None,
                fire_cast: None,
                curse_area: None,
                copies: Vec::new(),
                bone_spear: None,
                culled: false,
                needs_repack: false,
                active_light_range: 0.0,
                late: None,
                held_since: None,
                catch_up: false,
                report: CastReport::default(),
            };
            fx.bind_flight_outcome(player_owner(None), Some(100.0));
            fx
        };

        // 1. STOPPED | LANDED stops cleanly and emits UnitHitEvent.
        let _ = take_unit_hits();
        let mut landed = make_fx(CAST_SERIAL_BASE + 901);
        outcomes::push_events_at(
            100.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 9101,
                    owner,
                    skill_id: 16,
                    missile_id: 6,
                    origin_hd: [10.0, 10.0],
                    dir_hd: [1.0, 0.0],
                    pierce_budget: 0,
                },
                ClientOutcomeEvent::Contact {
                    guid: 9101,
                    target,
                    cell_hd: [20.0, 10.0],
                    flags: FLAG_STOPPED | FLAG_LANDED,
                },
            ],
        );
        for k in 0..=20 {
            landed.step_projected(&id, None, 100.0 + f64::from(k) / 60.0).unwrap();
        }
        assert!(landed.hit_end_s.is_some_and(|t| (t - 0.25).abs() < 0.02), "{:?}", landed.hit_end_s);
        let hits: Vec<_> = take_unit_hits().into_iter().filter(|e| e.missile == "outcome_cast_arrow").collect();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].strike.removed && hits[0].strike.hit.client_dispatch);

        // 2. STOPPED without LANDED stops silently with no UnitHitEvent.
        let mut missed = make_fx(CAST_SERIAL_BASE + 902);
        outcomes::push_events_at(
            100.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 9102,
                    owner,
                    skill_id: 16,
                    missile_id: 6,
                    origin_hd: [10.0, 10.0],
                    dir_hd: [1.0, 0.0],
                    pierce_budget: 0,
                },
                ClientOutcomeEvent::Contact {
                    guid: 9102,
                    target,
                    cell_hd: [20.0, 10.0],
                    flags: FLAG_STOPPED,
                },
            ],
        );
        for k in 0..=20 {
            missed.step_projected(&id, None, 100.0 + f64::from(k) / 60.0).unwrap();
        }
        assert!(missed.hit_end_s.is_some_and(|t| (t - 0.25).abs() < 0.02), "{:?}", missed.hit_end_s);
        let miss_hits: Vec<_> = take_unit_hits().into_iter().filter(|e| e.missile == "outcome_cast_arrow").collect();
        assert!(miss_hits.is_empty(), "silent stop must not emit UnitHitEvent: {miss_hits:?}");

        // 3. PIERCED | LANDED keeps flying through and emits the piercing UnitHitEvent.
        let mut pierced = make_fx(CAST_SERIAL_BASE + 903);
        outcomes::push_events_at(
            100.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 9103,
                    owner,
                    skill_id: 16,
                    missile_id: 6,
                    origin_hd: [10.0, 10.0],
                    dir_hd: [1.0, 0.0],
                    pierce_budget: 1,
                },
                ClientOutcomeEvent::Contact {
                    guid: 9103,
                    target,
                    cell_hd: [20.0, 10.0],
                    flags: FLAG_PIERCED | FLAG_LANDED,
                },
            ],
        );
        for k in 0..=24 {
            pierced.step_projected(&id, None, 100.0 + f64::from(k) / 60.0).unwrap();
        }
        assert_eq!(pierced.hit_end_s, None);
        assert!((pierced.range_s - 2.0).abs() < 1e-4);
        assert!(!pierced.unit_flight.as_ref().unwrap().done);
        let pierce_hits: Vec<_> = take_unit_hits().into_iter().filter(|e| e.missile == "outcome_cast_arrow").collect();
        assert_eq!(pierce_hits.len(), 1);
        assert!(!pierce_hits[0].strike.removed && pierce_hits[0].strike.hit.client_dispatch);
    }

    #[test]
    fn cast_fx_syncs_motion_outcome_born_on_init_cull_and_reentry() {
        use super::{CAST_SERIAL_BASE, CastFx, CastReport};
        use crate::map_particles::castapi::EffectMotion;
        use crate::map_particles::native_particles::NativeEffect;
        use d2r_particles::pvm::{EffectInstance, InstanceConfig};
        use std::sync::{Arc, Mutex};

        struct BornSpy(Arc<Mutex<Vec<f64>>>);
        impl EffectMotion for BornSpy {
            fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
                ([0.0; 3], [1.0, 0.0, 0.0])
            }
            fn speed_at(&self, _t: f32) -> f32 {
                0.0
            }
            fn update_outcome_born(&self, born_s: f64) {
                self.0.lock().unwrap().push(born_s);
            }
        }

        let log = Arc::new(Mutex::new(Vec::new()));
        let effect = NativeEffect::synthetic(0.0);
        let inst = EffectInstance::new(effect.program.clone(), InstanceConfig::default()).unwrap();
        let mut fx = CastFx {
            effect,
            key: "synthetic/born_spy.particles".into(),
            inst,
            anchor: [10.0, 0.0, 10.0],
            dir: [1.0, 0.0, 0.0],
            table_motion: None,
            secondary_of: None,
            range_s: 1e31,
            offset: [0.0; 3],
            track: None,
            release_delay_s: 0.25,
            start: None,
            position: [10.0, 0.0, 10.0],
            frames: Vec::new(),
            serial: CAST_SERIAL_BASE + 950,
            overlay: false,
            equipment: false,
            #[cfg(feature = "map-viewer")]
            revealed_missile: None,
            standard_stage_at: None,
            motion: Some(Arc::new(BornSpy(log.clone()))),
            running_for_life: false,
            hide_at_end: false,
            light: false,
            host_ints: Vec::new(),
            unit_flight: None,
            nova_follow: None,
            hit_end_s: None,
            hostile: None,
            other: None,
            fire_cast: None,
            curse_area: None,
            copies: Vec::new(),
            bone_spear: None,
            culled: false,
            needs_repack: false,
            active_light_range: 0.0,
            late: None,
            held_since: None,
            catch_up: false,
            report: CastReport::default(),
        };

        fx.cull_offscreen(50.0);
        assert_eq!(*log.lock().unwrap(), vec![50.25]);
        let id = glam::Mat4::IDENTITY.to_cols_array();
        fx.step_projected(&id, None, 60.0).unwrap();
        let entries = log.lock().unwrap();
        assert!(entries.len() >= 2, "reentry shift must sync motion born_s: {entries:?}");
        assert!((*entries.last().unwrap() - 60.0).abs() < 0.2, "got {entries:?}");
    }
}

/// The local cast charge when the local tables cannot give it. With
/// server-owned resources (`map_player_hit::server_owned_resources`, the connected client) the local charge
/// changes nothing, so 0; otherwise the error stands.
fn server_cost(e: &'static str) -> std::result::Result<i32, &'static str> {
    if crate::map_player_hit::server_owned_resources() { Ok(0) } else { Err(e) }
}
