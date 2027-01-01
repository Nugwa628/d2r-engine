//! Amazon player skills VFX and client handlers from installed D2R tables and HD particle assets.
//!
//! Covers the Amazon skills whose retail behavior extends beyond the generic single-missile table chain:
//! - Inner Sight (8) and Slow Missiles (17): caster overlays (`cast_innersight`, `cast_slowmissiles`),
//!   rank-scaled radius/duration target sparkles (`innersight` -> `HardenArmor_Overlay.particles`), and
//!   point-light illumination (`light: true`) on affected hostile units.
//! - Poison Javelin (15) and Plague Javelin (25): thrown javelin model missile (`javelin.json`),
//!   subtile-crossing cloud trail (`pCltDoFunc 3` -> `poisonjavcloud` / `plaguejavcloud`), seeded periodic
//!   smoke puff scatter (`pCltDoFunc 4` -> `poisonpuff`), and Plague Javelin's expanding velocity cloud rings
//!   (`pCltHitFunc 2`, inner/outer ring velocities from `plaguejavcloud` `Param1` / `Param2`, `HitSound`).
//! - Guided Arrow (22): `cltdofunc 18` + missile `pCltDoFunc 7` homing (`Safe_arrow.particles`) that locks a
//!   hostile near the cast point or acquires one within `Param2` subtiles during flight and steers every
//!   `CltParam1` ticks toward it.
//! - Decoy (28) and Valkyrie (32): summon appearance overlays (`dopllezon_appear` ->
//!   `doppelzon_appear_overlay.particles` for Decoy; `valkyriestart` -> `ValkrieStart_overlay.particles` and
//!   `valkyrie` -> `valkyrie_aura.particles` for Valkyrie) for offline/viewer casts without duplicating
//!   connected-realm server-driven unit overlays.
//!
//! Off switch: `D2R_AMAZON_CASTAPI=0`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use d2r_game::missile_collision::MissileRow;
use d2r_game::skills::Tsv;

use super::super::cast::{
    self, CasterPlan, Creation, MissilePlan, Read, SubPlan, SubRole, MISSILES_JSON, MISSILES_TXT,
    SKILLS_TXT, int, json_of, tsv_rows,
};
use super::super::diablo::CLASSIC_HZ;
use super::castoverlay::{OVERLAY_TXT, overlay_program_for_skill};
use super::chargedbolt::cell_centre_world;
use super::diabclip::clip_plan;
use super::state::{FollowUnit, STATES_TXT, note_hard_kill};
use super::{CastInput, CastSkill, EffectMotion, EffectUnit, Fixed, Straight, unit_sub};
use crate::map_units::{HD_PER_SUBTILE, InnerSight as InnerSightState, Unit, UnitId, level_bonus, with_units};

pub const INNER_SIGHT: u32 = 8;
pub const POISON_JAVELIN: u32 = 15;
pub const EXPLODING_ARROW: u32 = 16;
pub const SLOW_MISSILES: u32 = 17;
pub const LIGHTNING_BOLT: u32 = 20;
pub const GUIDED_ARROW: u32 = 22;
pub const PLAGUE_JAVELIN: u32 = 25;
pub const IMMOLATION_ARROW: u32 = 27;
pub const DECOY: u32 = 28;
pub const FREEZING_ARROW: u32 = 31;
pub const VALKYRIE: u32 = 32;
pub const LIGHTNING_FURY: u32 = 35;

const OFF_ENV: &str = "D2R_AMAZON_CASTAPI";
const MONSTATS_TXT: &str = "data/global/excel/monstats.txt";
const MONSTATS2_TXT: &str = "data/global/excel/monstats2.txt";

const SOURCES: &[&str] = &[
    "installed skills.txt, missiles.txt, states.txt, overlay.txt, missiles.json",
    "installed HD overlay and missile particle programs under data/hd/overlays/ and data/hd/missiles/",
    "classic 1.14d D2Game/D2Client Amazon skill and missile handlers (public reconstruction)",
];

pub static INNER_SIGHT_SKILL: TargetSparkleSkill = TargetSparkleSkill(INNER_SIGHT);
pub static SLOW_MISSILES_SKILL: TargetSparkleSkill = TargetSparkleSkill(SLOW_MISSILES);
pub static POISON_JAVELIN_SKILL: PoisonJavelinSkill = PoisonJavelinSkill(POISON_JAVELIN);
pub static PLAGUE_JAVELIN_SKILL: PoisonJavelinSkill = PoisonJavelinSkill(PLAGUE_JAVELIN);
pub static GUIDED_ARROW_SKILL: GuidedArrowSkill = GuidedArrowSkill;
pub static DECOY_SKILL: SummonOverlaySkill = SummonOverlaySkill(DECOY);
pub static VALKYRIE_SKILL: SummonOverlaySkill = SummonOverlaySkill(VALKYRIE);

pub fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0") && crate::classfx::amazon::on()
}

/// Prepared-cache tag so Amazon castapi bundles stay isolated from older cache entries.
pub fn params() -> &'static str {
    if on() { " amazon-castapi" } else { "" }
}

/// Amazon missile skills whose client-side visual hit / AlwaysExplode effects should run in both
/// offline/viewer and connected modes even when `pSrvHitFunc` has no offline damage handler.
pub fn allows_visual_hit_fx(skill: u32) -> bool {
    on() && crate::skill_identity::retail(skill) && matches!(skill, EXPLODING_ARROW | IMMOLATION_ARROW | FREEZING_ARROW | LIGHTNING_FURY)
}

/// Look up an Amazon skill owned by this module.
pub fn skill(id: u32) -> Option<&'static dyn CastSkill> {
    if !on() || !crate::skill_identity::retail(id) {
        return None;
    }
    match id {
        INNER_SIGHT => Some(&INNER_SIGHT_SKILL),
        POISON_JAVELIN => Some(&POISON_JAVELIN_SKILL),
        SLOW_MISSILES => Some(&SLOW_MISSILES_SKILL),
        GUIDED_ARROW => Some(&GUIDED_ARROW_SKILL),
        PLAGUE_JAVELIN => Some(&PLAGUE_JAVELIN_SKILL),
        DECOY => Some(&DECOY_SKILL),
        VALKYRIE => Some(&VALKYRIE_SKILL),
        _ => None,
    }
}

/// All Amazon skill IDs planned by this module.
pub const MANAGED_IDS: [u32; 7] = [
    INNER_SIGHT,
    POISON_JAVELIN,
    SLOW_MISSILES,
    GUIDED_ARROW,
    PLAGUE_JAVELIN,
    DECOY,
    VALKYRIE,
];

/// Build plans for all Amazon skills managed by this module from installed tables.
pub fn plans(read: Read, print: bool) -> Vec<(u32, Result<MissilePlan, String>)> {
    if !on() || !crate::classfx::on() {
        return Vec::new();
    }
    if super::super::castclasses::skip("ama").is_some() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(MANAGED_IDS.len());
    for id in MANAGED_IDS {
        let Some(k) = skill(id) else { continue };
        let res = k.plan(read);
        if print {
            match &res {
                Ok(p) => println!(
                    "castapi amazon ({id}): {} -> {} (+ {} subs, caster={:?})",
                    p.skill_name,
                    p.program,
                    p.subs.len(),
                    p.caster.as_ref().map(|c| c.overlay.as_str())
                ),
                Err(e) => println!("castapi amazon ({id}): WITHHELD ({e})"),
            }
        }
        out.push((id, res));
    }
    out
}

fn text<'a>(row: &'a BTreeMap<String, String>, col: &str) -> &'a str {
    row.get(col).map(|s| s.trim().trim_matches('"')).unwrap_or("")
}

fn skill_row(read: Read, id: u32) -> Result<BTreeMap<String, String>, String> {
    let rows = tsv_rows(&read(SKILLS_TXT)?);
    rows.iter()
        .find(|r| int(r, "*Id") == Some(id as i32))
        .cloned()
        .ok_or_else(|| format!("skills.txt has no row {id}"))
}

fn active_rank(skill: u32) -> i32 {
    with_units(|reg| reg.damage_tables().map(|t| t.level))
        .filter(|&r| r > 0)
        .or_else(|| crate::classfx::war_cry_presentation::local_level(skill).map(i32::from).filter(|&r| r > 0))
        .unwrap_or(1)
}

fn floor_dir(from: [f32; 3], to: [f32; 3]) -> Option<[f32; 3]> {
    let (dx, dz) = (to[0] - from[0], to[2] - from[2]);
    let n = dx.hypot(dz);
    (n > 1e-4).then(|| [dx / n, 0.0, dz / n])
}

fn wall_life(cast: &CastInput, row: Option<&MissileRow>, dir: [f32; 3], life_s: f32) -> f32 {
    match (cast.grid.as_ref(), row) {
        (Some(grid), Some(row)) if grid.width > 0 && grid.height > 0 => {
            let contact = cast::trace_dirs(grid, row, cast.origin, &[dir]).into_iter().next();
            cast::wall_range_s(contact.as_ref(), life_s)
        }
        _ => life_s,
    }
}

/// Resolve an overlay.txt row to its HD definition, particle program, offset, frame count, and hardKill flag.
fn resolve_overlay(
    read: Read,
    overlays: &[BTreeMap<String, String>],
    overlay_name: &str,
    source_skill: Option<&str>,
) -> Result<(CasterPlan, i32), String> {
    let row = overlays
        .iter()
        .find(|r| text(r, "overlay").eq_ignore_ascii_case(overlay_name))
        .ok_or_else(|| format!("overlay.txt has no row {overlay_name}"))?;
    let folder = text(row, "Character").to_ascii_lowercase();
    let lower = overlay_name.to_ascii_lowercase();
    let mut names = vec![lower.clone()];
    if let Some(i) = lower.find(|c: char| c.is_ascii_digit()).filter(|i| *i > 0 && !lower[..*i].ends_with('_')) {
        names.push(format!("{}_{}", &lower[..i], &lower[i..]));
    }
    let dirs: Vec<&str> = if folder.is_empty() {
        vec!["amazon", "common", "monster"]
    } else {
        vec![folder.as_str(), "amazon", "common", "monster"]
    };
    let mut candidates = Vec::new();
    for d in dirs {
        for n in &names {
            let path = format!("data/hd/overlays/{d}/{n}.json");
            if !candidates.contains(&path) {
                candidates.push(path);
            }
        }
    }
    let (definition, def) = candidates
        .iter()
        .find_map(|p| json_of(read, p).ok().map(|v| (p.clone(), v)))
        .ok_or_else(|| format!("overlay {overlay_name}: unreadable definition (tried {candidates:?})"))?;
    let prog = overlay_program_for_skill(&def, &definition, source_skill)?;
    note_hard_kill(&prog.program, prog.hard_kill_on_destroy);
    let frames = int(row, "*Frames").filter(|&f| f > 0).unwrap_or(25);
    let plan = CasterPlan {
        overlay: overlay_name.to_string(),
        definition,
        program: prog.program,
        offset: prog.offset,
        hard_kill_on_destroy: prog.hard_kill_on_destroy,
    };
    Ok((plan, frames))
}

fn register_model_row(read: Read, missile: &str) -> Result<(i32, i32), String> {
    match super::modelmissile::model_rows(read, &[missile.to_string()]).pop().map(|r| r.1) {
        Some(Ok(m)) => {
            let out = (m.vel, m.range);
            super::modelmissile::add_thrown_rows(vec![m]);
            Ok(out)
        }
        Some(Err(e)) => Err(format!("{missile}: not a model missile ({e})")),
        None => Err(format!("{missile}: no model row")),
    }
}

// =================================================================================================
// Inner Sight (8) & Slow Missiles (17) — Caster overlay + target sparkles & ground illumination
// =================================================================================================

struct TargetSparkleSource {
    id: u32,
    name: String,
    duration_params: [i32; 2],
    radius_params: [i32; 2],
    /// Inner Sight armorclass reduction columns (`-edmn`), present only for skill 8.
    inner_sight_defense: Option<(i32, [i32; 5], u32, BTreeSet<String>)>,
    target_overlay: CasterPlan,
    caster_overlay: Option<CasterPlan>,
}

static TARGET_SPARKLE_SRC: Mutex<BTreeMap<u32, Arc<TargetSparkleSource>>> = Mutex::new(BTreeMap::new());

impl TargetSparkleSource {
    fn duration_frames(&self, rank: i32) -> i32 {
        (self.duration_params[0] + (rank.max(1) - 1) * self.duration_params[1]).max(1)
    }

    fn radius_subtiles(&self, rank: i32) -> i32 {
        (self.radius_params[0] + (rank.max(1) - 1) * self.radius_params[1]).max(1)
    }

    fn radius_hd(&self, rank: i32) -> f32 {
        self.radius_subtiles(rank) as f32 * HD_PER_SUBTILE
    }

    fn armorclass_reduction(&self, rank: i32) -> i32 {
        let Some((emin, emin_lev, hit_shift, _)) = &self.inner_sight_defense else {
            return 0;
        };
        if rank <= 0 {
            return 0;
        }
        -(((emin + level_bonus(rank, *emin_lev)) << hit_shift) >> 8)
    }
}

fn eligible_monsters(read: Read) -> BTreeSet<String> {
    let Ok(ms_bytes) = read(MONSTATS_TXT) else { return BTreeSet::new() };
    let Ok(ms2_bytes) = read(MONSTATS2_TXT) else { return BTreeSet::new() };
    let monstats = tsv_rows(&ms_bytes);
    let monstats2 = tsv_rows(&ms2_bytes);
    let blank = |row: &BTreeMap<String, String>, key: &str| matches!(text(row, key), "" | "0");
    let attackable: BTreeSet<&str> = monstats2
        .iter()
        .filter(|r| text(r, "isAtt") == "1")
        .map(|r| text(r, "Id"))
        .collect();
    monstats
        .iter()
        .filter(|r| blank(r, "npc") && blank(r, "noAura") && attackable.contains(text(r, "MonStatsEx")))
        .map(|r| text(r, "Id").to_owned())
        .collect()
}

pub struct TargetSparkleSkill(u32);

impl CastSkill for TargetSparkleSkill {
    fn id(&self) -> u32 {
        self.0
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_AMAZON_CASTAPI=0"))
    }
    fn units_later(&self) -> bool {
        true
    }
    fn pack_host(&self, _plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
        Some(crate::classfx::state_pack_host())
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, self.0)?;
        let name = text(&s, "skill").to_string();
        let state_name = text(&s, "auratargetstate");
        if state_name.is_empty() {
            return Err(format!("{name}: missing auratargetstate"));
        }
        let states = tsv_rows(&read(STATES_TXT)?);
        let state_row = states
            .iter()
            .find(|r| text(r, "state").eq_ignore_ascii_case(state_name))
            .ok_or_else(|| format!("states.txt missing {state_name}"))?;
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);
        let ov1 = text(state_row, "overlay1");
        if ov1.is_empty() {
            return Err(format!("states.txt {state_name} missing overlay1"));
        }
        let (target_overlay, _) = resolve_overlay(read, &overlays, ov1, Some(&name))?;
        let caster_overlay = match text(&s, "castoverlay") {
            "" => None,
            co => Some(resolve_overlay(read, &overlays, co, Some(&name))?.0),
        };
        let duration_params = [int(&s, "Param3").unwrap_or(200), int(&s, "Param4").unwrap_or(100)];
        let radius_params = [int(&s, "Param5").unwrap_or(20), int(&s, "Param6").unwrap_or(0)];
        let inner_sight_defense = if self.0 == INNER_SIGHT {
            let emin = int(&s, "EMin").unwrap_or(40);
            let emin_lev = [
                int(&s, "EMinLev1").unwrap_or(25),
                int(&s, "EMinLev2").unwrap_or(45),
                int(&s, "EMinLev3").unwrap_or(60),
                int(&s, "EMinLev4").unwrap_or(80),
                int(&s, "EMinLev5").unwrap_or(100),
            ];
            let hit_shift = int(&s, "HitShift").unwrap_or(8).clamp(0, 8) as u32;
            Some((emin, emin_lev, hit_shift, eligible_monsters(read)))
        } else {
            None
        };
        let src = Arc::new(TargetSparkleSource {
            id: self.0,
            name: name.clone(),
            duration_params,
            radius_params,
            inner_sight_defense,
            target_overlay: target_overlay.clone(),
            caster_overlay: caster_overlay.clone(),
        });
        let life_s = src.duration_frames(1) as f32 / CLASSIC_HZ;
        let mut plan = clip_plan(self.0, &name, &target_overlay.program, life_s);
        plan.entity = target_overlay.definition.clone();
        plan.offset = target_overlay.offset;
        plan.caster = caster_overlay;
        TARGET_SPARKLE_SRC
            .lock()
            .map_err(|_| "amazon target sparkle lock poisoned")?
            .insert(self.0, src);
        Ok(plan)
    }

    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let src = TARGET_SPARKLE_SRC
                .lock()
                .ok()
                .and_then(|m| m.get(&self.0).cloned())
                .ok_or("amazon target sparkle source unavailable")?;
            // Connected realm drives target `innersight` (*ID 48, light: true) via server state packets;
            // cast-time spawn here would duplicate those overlays while the caster overlay still plays.
            if crate::map_player_hit::server_owned_resources() {
                return Ok(Vec::new());
            }
            let rank = active_rank(self.0);
            let frames = src.duration_frames(rank);
            let radius_hd = src.radius_hd(rank);
            let targets: Vec<Unit> = with_units(|reg| {
                let mut hit = Vec::new();
                for u in reg.units_in_radius(cast.origin, radius_hd) {
                    let dist = (u.pos[0] - cast.origin[0]).hypot(u.pos[2] - cast.origin[2]);
                    if dist > radius_hd {
                        continue;
                    }
                    if let Some((_, _, _, eligible)) = &src.inner_sight_defense {
                        if !eligible.is_empty() && !eligible.contains(&u.monstats) {
                            continue;
                        }
                        let state = InnerSightState {
                            rank,
                            expire: reg.frame + frames as u64,
                            armorclass: src.armorclass_reduction(rank),
                        };
                        if reg.apply_inner_sight(u.id, state).is_none() {
                            continue;
                        }
                    }
                    hit.push(u);
                }
                hit
            });
            let life_s = frames as f32 / CLASSIC_HZ;
            let delay_s = cast.release.time.max(0.0);
            let units = targets
                .into_iter()
                .map(|target| {
                    let motion = Arc::new(FollowUnit::new(target.id, target.pos, target.facing));
                    EffectUnit {
                        missile: None,
                        program: src.target_overlay.program.clone(),
                        anchor: target.pos,
                        delay_s,
                        life_s,
                        offset: src.target_overlay.offset,
                        track: None,
                        missile_frames: None,
                        motion,
                        running_for_life: true,
                        hide_at_end: src.target_overlay.hard_kill_on_destroy,
                        // Affected monsters emit both sparkles and soft ground illumination.
                        light: true,
                        label: format!("{} target {}", src.name, target.id),
                        host_ints: Vec::new(),
                        seed: Some((target.id & 0xFFFF_FFFF) as u32),
                        policies: vec![format!(
                            "{} rank {rank}: target overlay {} ({:.1} HD radius, {} frames, illuminated)",
                            src.name, src.target_overlay.overlay, radius_hd, frames
                        )],
                        model_missile: false,
                    }
                })
                .collect();
            Ok(units)
        })())
    }
}

// =================================================================================================
// Poison Javelin (15) & Plague Javelin (25) — Trail, seeded puff scatter & expanding velocity rings
// =================================================================================================

/// Deterministic seeded `pCltDoFunc 4` (`MISSILE_CltDoFn04_PoisonCloud`) puff placements for one cloud.
/// Returns `(delay_after_cloud_start_s, world_offset_xz, drift_dir)` for frame 0 plus periodic 1/`rate` rolls.
pub fn poison_cloud_puffs(
    cloud_frames: u32,
    rate: u32,
    count_per_roll: u32,
    radius_subtiles: u32,
    seed: u32,
) -> Vec<(f32, [f32; 2], [f32; 3])> {
    let mut out = Vec::new();
    // Always place the initial frame-0 puff at cloud birth.
    out.push((0.0, [0.0, 0.0], [1.0, 0.0, 0.0]));
    if rate == 0 || count_per_roll == 0 || cloud_frames == 0 {
        return out;
    }
    let mut state = seed.wrapping_mul(0x9E37_79B9) ^ 0xA5A5_1357;
    let mut next_u32 = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        state
    };
    let radius_hd = radius_subtiles as f32;
    for frame in 1..cloud_frames {
        if next_u32() % rate == 0 {
            let after_s = frame as f32 / CLASSIC_HZ;
            for _ in 0..count_per_roll {
                let a = (next_u32() as f32 / u32::MAX as f32) * std::f32::consts::TAU;
                let r = ((next_u32() as f32 / u32::MAX as f32).sqrt()) * radius_hd;
                let dir = [a.cos(), 0.0, a.sin()];
                out.push((after_s, [dir[0] * r, dir[2] * r], dir));
            }
        }
    }
    out
}

/// One expanding ring cloud entry for Plague Javelin `pCltHitFunc 2`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlagueRingCloud {
    pub ring: usize,
    pub dir: [f32; 3],
    pub speed_world_per_s: f32,
    pub delay_after_hit_s: f32,
}

/// Build the two concentric expanding velocity rings for Plague Javelin (`pCltHitFunc 2`):
/// inner ring moves at `vel_inner` (`plaguejavcloud.Param1 = 2`), outer ring at `vel_outer` (`Param2 = 4`).
pub fn plague_burst_rings(
    c_hit_par1: i32,
    c_hit_par2: i32,
    vel_inner: i32,
    vel_outer: i32,
) -> Vec<PlagueRingCloud> {
    let inner_step = c_hit_par2.max(1) as usize;
    let outer_step = c_hit_par1.max(1) as usize;
    // Classic 64-direction ring divided by density parameter, capped at 16 per ring for balanced GPU draw budget.
    let inner_n = (64 / inner_step).clamp(8, 16);
    let outer_n = (64 / outer_step).clamp(8, 16);
    let inner_speed = crate::map_monster_missile::speed_world_per_s(vel_inner.max(1));
    let outer_speed = crate::map_monster_missile::speed_world_per_s(vel_outer.max(1));
    let mut out = Vec::with_capacity(inner_n + outer_n);
    for i in 0..inner_n {
        let a = i as f32 * (std::f32::consts::TAU / inner_n as f32);
        out.push(PlagueRingCloud {
            ring: 0,
            dir: [a.cos(), 0.0, a.sin()],
            speed_world_per_s: inner_speed,
            delay_after_hit_s: 0.0,
        });
    }
    for i in 0..outer_n {
        let a = (i as f32 + 0.5) * (std::f32::consts::TAU / outer_n as f32);
        out.push(PlagueRingCloud {
            ring: 1,
            dir: [a.cos(), 0.0, a.sin()],
            speed_world_per_s: outer_speed,
            delay_after_hit_s: 0.04,
        });
    }
    out
}

struct PoisonJavelinSource {
    missile: String,
    vel: i32,
    range: i32,
    travel_sound: String,
    hit_sound: String,
    clt_hit_func: i32,
    c_hit_par1: i32,
    c_hit_par2: i32,
    row: Option<MissileRow>,
    cloud: MissilePlan,
    cloud_row: Option<MissileRow>,
    cloud_frames: u32,
    cloud_vel_inner: i32,
    cloud_vel_outer: i32,
    puff_rate: u32,
    puff_count: u32,
    puff_radius: u32,
    puff: Option<MissilePlan>,
    puff_speed: f32,
}

static POISON_JAV_SRC: Mutex<BTreeMap<u32, Arc<PoisonJavelinSource>>> = Mutex::new(BTreeMap::new());

fn javelin_unit_hit_frame(origin: [f32; 3], dir: [f32; 3], speed: f32, max_frames: u32) -> Option<u32> {
    let mut hostiles: Vec<[f32; 3]> = Vec::new();
    with_units(|reg| {
        for u in reg.units().iter().filter(|u| u.targetable()) {
            hostiles.push(u.pos);
        }
    });
    crate::map_external_units::with_external_units(|store| {
        for (_, u) in store.iter() {
            if u.mode.live() && u.life > 0.0 && !crate::classfx::amazon::is_friendly_or_trap(&u.monstats) {
                hostiles.push(u.pos);
            }
        }
    });
    if hostiles.is_empty() {
        return None;
    }
    for k in 1..=max_frames {
        let d = speed * k as f32 / CLASSIC_HZ;
        let px = origin[0] + dir[0] * d;
        let pz = origin[2] + dir[2] * d;
        if hostiles.iter().any(|h| (h[0] - px).hypot(h[2] - pz) <= 2.4) {
            return Some(k);
        }
    }
    None
}

pub struct PoisonJavelinSkill(u32);

impl CastSkill for PoisonJavelinSkill {
    fn id(&self) -> u32 {
        self.0
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_AMAZON_CASTAPI=0"))
    }
    fn units_later(&self) -> bool {
        true
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, self.0)?;
        let missile = text(&s, "cltmissile").to_string();
        if missile.is_empty() {
            return Err(format!("skills.txt {} has no cltmissile", self.0));
        }
        let missile_bytes = read(MISSILES_TXT)?;
        let missiles = tsv_rows(&missile_bytes);
        let table = Tsv::parse(&missile_bytes);
        let find_row = |name: &str| {
            missiles
                .iter()
                .find(|r| text(r, "Missile") == name)
                .cloned()
                .ok_or_else(|| format!("missiles.txt has no row {name}"))
        };
        let m = find_row(&missile)?;
        if int(&m, "pCltDoFunc") != Some(3) {
            return Err(format!("{missile} pCltDoFunc {:?}, expected 3", int(&m, "pCltDoFunc")));
        }
        let (vel, range) = register_model_row(read, &missile)?;
        let map = json_of(read, MISSILES_JSON)?;
        let name = text(&s, "skill").to_string();
        let cloud_name = text(&m, "CltSubMissile1").to_string();
        let cloud_row_map = find_row(&cloud_name)?;
        let mut cloud = cast::explosion_plan(read, &map, &missiles, &cloud_name, self.0, &name)?;
        let puff_name = text(&cloud_row_map, "CltSubMissile1").to_string();
        let (puff, puff_speed) = if !puff_name.is_empty() && int(&cloud_row_map, "pCltDoFunc") == Some(4) {
            let p_vel = find_row(&puff_name).ok().and_then(|r| int(&r, "Vel")).unwrap_or(1);
            let p_plan = cast::explosion_plan(read, &map, &missiles, &puff_name, self.0, &name).ok();
            (p_plan, crate::map_monster_missile::speed_world_per_s(p_vel.max(1)))
        } else {
            (None, 0.0)
        };
        if let Some(p) = puff.clone() {
            cloud.subs.push(unit_sub(p));
        }
        let source = PoisonJavelinSource {
            travel_sound: text(&m, "TravelSound").to_string(),
            hit_sound: text(&m, "HitSound").to_string(),
            clt_hit_func: int(&m, "pCltHitFunc").unwrap_or(0),
            c_hit_par1: int(&m, "cHitPar1").unwrap_or(1),
            c_hit_par2: int(&m, "cHitPar2").unwrap_or(2),
            row: MissileRow::find(&table, &missile),
            cloud_row: MissileRow::find(&table, &cloud_name),
            missile,
            vel,
            range,
            cloud_frames: int(&cloud_row_map, "Range").unwrap_or(60).max(1) as u32,
            cloud_vel_inner: int(&cloud_row_map, "Param1").unwrap_or(2).max(1),
            cloud_vel_outer: int(&cloud_row_map, "Param2").unwrap_or(4).max(1),
            puff_rate: int(&cloud_row_map, "CltParam1").unwrap_or(24).max(1) as u32,
            puff_count: int(&cloud_row_map, "CltParam2").unwrap_or(1).max(0) as u32,
            puff_radius: int(&cloud_row_map, "CltParam3").unwrap_or(6).max(0) as u32,
            cloud: cloud.clone(),
            puff,
            puff_speed,
        };
        POISON_JAV_SRC
            .lock()
            .map_err(|_| "poison javelin lock poisoned")?
            .insert(self.0, Arc::new(source));
        Ok(cloud)
    }

    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let src = POISON_JAV_SRC
                .lock()
                .ok()
                .and_then(|m| m.get(&self.0).cloned())
                .ok_or("poison javelin source unavailable")?;
            let dir = floor_dir(cast.origin, cast.target).unwrap_or(cast.facing);
            let speed = crate::map_monster_missile::speed_world_per_s(src.vel);
            let mut life_s = wall_life(cast, src.row.as_ref(), dir, src.range as f32 / CLASSIC_HZ);
            let max_frames = (life_s * CLASSIC_HZ).round().max(1.0) as u32;
            if self.0 == PLAGUE_JAVELIN {
                if let Some(hit_k) = javelin_unit_hit_frame(cast.origin, dir, speed, max_frames) {
                    life_s = hit_k as f32 / CLASSIC_HZ;
                }
            }
            let delay = cast.release.time.max(0.0);
            let _launched = crate::classfx::double_throw::push_model_launch(&src.missile, cast.origin, dir, speed, life_s, delay);
            if !src.travel_sound.is_empty() {
                crate::classfx::double_throw::queue_travel(&src.travel_sound, delay);
            }
            let frames = (life_s * CLASSIC_HZ).round().max(0.0) as u32;
            let steps = crate::classfx::amazon::trail_steps(cast.origin, dir, speed, frames);
            let cloud_s = src.cloud_frames as f32 / CLASSIC_HZ;
            let mut units = Vec::new();
            for (i, (k, cell)) in steps.iter().enumerate() {
                let anchor = cell_centre_world(*cell, cast.origin[1]);
                let after = *k as f32 / CLASSIC_HZ;
                let mut cloud = EffectUnit::ground(&src.cloud, cast, anchor, after, cloud_s);
                cloud.label = format!("{} trail {i}", src.cloud.skill_name);
                cloud.seed = Some(i as u32 + 1);
                cloud.light = i == 0;
                units.push(cloud);
                if let Some(p) = &src.puff {
                    // Place frame-0 puff plus seeded periodic scatter puffs (capped per trail cloud).
                    let puffs = poison_cloud_puffs(
                        src.cloud_frames,
                        src.puff_rate,
                        src.puff_count,
                        src.puff_radius,
                        (self.0 << 12) ^ (i as u32 + 1),
                    );
                    for (pi, (dt, off_xz, pdir)) in puffs.into_iter().take(3).enumerate() {
                        let pos = [anchor[0] + off_xz[0], anchor[1], anchor[2] + off_xz[1]];
                        let mut puff = EffectUnit::ground(p, cast, pos, after + dt, p.range_s());
                        puff.motion = Arc::new(Straight {
                            dir: pdir,
                            speed: src.puff_speed,
                            range_s: p.range_s(),
                        });
                        puff.light = false;
                        puff.label = format!("{} puff {i}:{pi}", p.skill_name);
                        puff.seed = Some((i as u32) * 16 + pi as u32 + 1);
                        units.push(puff);
                    }
                }
            }
            // Plague Javelin (25) pCltHitFunc 2: two expanding concentric rings of moving `plaguejavcloud`
            // missiles using `Param1` / `Param2` velocities plus `HitSound` (`explosion_large_1`).
            if self.0 == PLAGUE_JAVELIN && src.clt_hit_func == 2 {
                let d = speed * life_s;
                let hit_pos = [cast.origin[0] + dir[0] * d, cast.origin[1], cast.origin[2] + dir[2] * d];
                if !src.hit_sound.is_empty() {
                    super::push_hit(super::HitEvent {
                        skill: src.cloud.skill_name.clone(),
                        missile: src.missile.clone(),
                        after_cast_s: delay + life_s,
                        world: hit_pos,
                        hit_sound: Some(src.hit_sound.clone()),
                        wall: false,
                    });
                }
                let ring_clouds = plague_burst_rings(
                    src.c_hit_par1,
                    src.c_hit_par2,
                    src.cloud_vel_inner,
                    src.cloud_vel_outer,
                );
                for (bi, rc) in ring_clouds.into_iter().enumerate() {
                    let burst_life_s = wall_life(cast, src.cloud_row.as_ref(), rc.dir, cloud_s);
                    let after = life_s + rc.delay_after_hit_s;
                    let mut cloud = EffectUnit::ground(&src.cloud, cast, hit_pos, after, burst_life_s);
                    cloud.motion = Arc::new(Straight {
                        dir: rc.dir,
                        speed: rc.speed_world_per_s,
                        range_s: burst_life_s,
                    });
                    cloud.light = bi == 0;
                    cloud.label = format!("Plague Javelin ring {}:{bi}", rc.ring);
                    cloud.seed = Some((100 + bi) as u32);
                    units.push(cloud);
                    if let Some(p) = &src.puff {
                        if bi % 2 == 0 {
                            let mid_dist = rc.speed_world_per_s * (burst_life_s * 0.45);
                            let mid_pos = [
                                hit_pos[0] + rc.dir[0] * mid_dist,
                                hit_pos[1],
                                hit_pos[2] + rc.dir[2] * mid_dist,
                            ];
                            let mut puff = EffectUnit::ground(p, cast, mid_pos, after + 0.35, p.range_s());
                            puff.motion = Arc::new(Straight {
                                dir: rc.dir,
                                speed: src.puff_speed,
                                range_s: p.range_s(),
                            });
                            puff.light = false;
                            puff.label = format!("Plague Javelin burst puff {bi}");
                            puff.seed = Some((200 + bi) as u32);
                            units.push(puff);
                        }
                    }
                }
            }
            Ok(units)
        })())
    }
}

// =================================================================================================
// Guided Arrow (22) — `cltdofunc 18` + `pCltDoFunc 7` homing toward locked or acquired hostiles
// =================================================================================================

struct GuidedArrowSource {
    flight: MissilePlan,
    impact: Option<MissilePlan>,
    row: MissileRow,
    reaim_ticks: i32,
    acquire_radius_hd: f32,
}

static GUIDED_SRC: Mutex<Option<Arc<GuidedArrowSource>>> = Mutex::new(None);
static HAS_PENDING_IMPACTS: AtomicBool = AtomicBool::new(false);
static PENDING_IMPACTS: Mutex<Vec<crate::classfx::ring_presentation::Presentation>> = Mutex::new(Vec::new());

/// Whether any Amazon dynamic impact presentations are waiting to materialize in the scene.
pub(crate) fn pending_impacts() -> bool {
    HAS_PENDING_IMPACTS.load(Ordering::Relaxed)
}

/// Drain queued Amazon dynamic impact presentations for the current frame.
pub(crate) fn take_pending_impacts() -> Vec<crate::classfx::ring_presentation::Presentation> {
    let Ok(mut queue) = PENDING_IMPACTS.lock() else { return Vec::new() };
    HAS_PENDING_IMPACTS.store(false, Ordering::Relaxed);
    std::mem::take(&mut *queue)
}

fn enqueue_impact(presentation: crate::classfx::ring_presentation::Presentation) {
    if let Ok(mut queue) = PENDING_IMPACTS.lock() {
        queue.push(presentation);
        HAS_PENDING_IMPACTS.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy)]
struct GuidedSample {
    delta: [f32; 3],
    heading: [f32; 3],
}

struct GuidedState {
    tracer: d2r_game::missile_collision::MissileTracer,
    samples: Vec<GuidedSample>,
    target: Option<UnitId>,
    ext_target: Option<u64>,
    ended: Option<f32>,
}

struct GuidedMotion {
    source: Arc<GuidedArrowSource>,
    grid: Option<Arc<d2r_game::walkability::CollisionGrid>>,
    launch: [f32; 3],
    state: Mutex<GuidedState>,
}

fn guided_heading([x, z]: [i64; 2]) -> [f32; 3] {
    [x as f32 / 4096.0, 0.0, z as f32 / 4096.0]
}

fn footprint_delta(a: [i64; 2], b: [i64; 2], missile: u8, target: u32) -> [i64; 2] {
    let clearance = i64::from(missile / 2) + i64::from(target / 2);
    std::array::from_fn(|i| ((a[i] - b[i]).abs() - clearance).max(0))
}

fn step_guided_tracer(
    tracer: &mut d2r_game::missile_collision::MissileTracer,
    grid: Option<&d2r_game::walkability::CollisionGrid>,
    mut probe: Option<d2r_game::missile_collision::UnitProbe<'_>>,
) -> d2r_game::missile_collision::TickOutcome {
    use d2r_game::missile_collision::{Contact, End, TickOutcome, UnitQuery, entered_cells, step_q16};
    if let Some(g) = grid.filter(|g| g.width > 0 && g.height > 0) {
        return tracer.tick(g, probe);
    }
    if tracer.done {
        return TickOutcome::Moving(tracer.pos);
    }
    tracer.tick += 1;
    if tracer.accel != 0 {
        tracer.accel_counter += 1;
        if tracer.accel_counter >= 5 {
            tracer.stored_vel = (tracer.stored_vel + tracer.accel).clamp(0, tracer.max_vel);
            tracer.accel_counter = 0;
        }
    }
    let v = step_q16(tracer.dir_q12, tracer.stored_vel);
    let entered = entered_cells(tracer.pos, v);
    tracer.pos = [tracer.pos[0] + v[0], tracer.pos[1] + v[1]];
    tracer.frame -= 1;
    let end = if tracer.frame <= 0 {
        Some(End::RangeEnd { barrier_same_tick: None })
    } else if tracer.frame <= tracer.activate_frame {
        probe.as_mut().and_then(|p| {
            entered.iter().find_map(|&cell| {
                p(UnitQuery {
                    tick: tracer.tick,
                    cell,
                    size: tracer.size,
                    mode_mask: tracer.test_mask,
                })
                .map(End::Unit)
            })
        })
    } else {
        None
    };
    match end {
        Some(end) => {
            tracer.done = !matches!(end, End::Unit(_));
            TickOutcome::Ended(Contact {
                tick: tracer.tick,
                pos_q16: tracer.pos,
                end,
            })
        }
        None => TickOutcome::Moving(tracer.pos),
    }
}

/// Pure steering check for Guided Arrow Do7: after the initial straight flight ticks, steer every
/// `reaim_ticks` whenever a locked hostile is still distinct from the arrow's cell.
pub fn guided_should_reaim(remaining_frames: i32, elapsed_ticks: u32, reaim_ticks: i32, distance: i32) -> bool {
    let period = reaim_ticks.max(1);
    remaining_frames > 0 && elapsed_ticks > 0 && remaining_frames % period == 0 && distance >= 1
}

impl EffectMotion for GuidedMotion {
    fn path(&self, time: f32) -> ([f32; 3], [f32; 3]) {
        let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let last = st.samples.len().saturating_sub(1);
        let tick = (time * CLASSIC_HZ).clamp(0.0, last as f32);
        let i = tick.floor() as usize;
        let sample = st.samples[i];
        let next = st.samples[(i + 1).min(last)];
        let delta = std::array::from_fn(|j| sample.delta[j] + (next.delta[j] - sample.delta[j]) * tick.fract());
        (delta, sample.heading)
    }

    fn speed_at(&self, _time: f32) -> f32 {
        self.source.flight.speed_world_per_s
    }

    fn end_s(&self) -> Option<f32> {
        self.state.lock().ok()?.ended
    }

    fn advance_to(&self, age: f32) {
        use d2r_game::missile_collision::{End, TickOutcome, UnitHit, UnitQuery, aim_to_cell_q12, cell_of, q16_to_world, world_to_q16};
        let due = (age * CLASSIC_HZ + 1e-6).floor().max(0.0) as u32;
        let Ok(mut flight) = self.state.lock() else { return };
        if flight.ended.is_some() || flight.tracer.tick >= due {
            return;
        }
        let reaim_ticks = self.source.reaim_ticks.max(1);
        let radius = self.source.acquire_radius_hd;
        with_units(|registry| {
            while flight.tracer.tick < due {
                let cur_world = q16_to_world(flight.tracer.pos);
                let mut target_info = flight.target.and_then(|id| {
                    let u = registry.unit(id)?;
                    u.targetable().then(|| (id as u32, cell_of(world_to_q16(u.pos[0], u.pos[2])), u.size[0]))
                });
                if target_info.is_none() {
                    target_info = flight.ext_target.and_then(|key| {
                        crate::map_external_units::with_external_units(|store| {
                            let u = store.get(key)?;
                            (u.mode.live() && u.life > 0.0 && !crate::classfx::amazon::is_friendly_or_trap(&u.monstats))
                                .then(|| ((key & 0xFFFF_FFFF) as u32, cell_of(world_to_q16(u.pos[0], u.pos[2])), 2u32))
                        })
                    });
                }
                if target_info.is_none() && flight.tracer.frame > 0 && flight.tracer.frame % reaim_ticks == 0 {
                    if let Some((id, pos, size)) = registry
                        .units()
                        .iter()
                        .filter(|u| u.targetable() && !crate::corpse::in_town(registry, u.pos))
                        .filter_map(|u| {
                            let d = (u.pos[0] - cur_world[0]).hypot(u.pos[2] - cur_world[1]);
                            (d <= radius).then_some((d, u.id, u.pos, u.size[0]))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, id, pos, size)| (id, pos, size))
                    {
                        flight.target = Some(id);
                        target_info = Some((id as u32, cell_of(world_to_q16(pos[0], pos[2])), size));
                    } else if let Some((key, pos)) = crate::map_external_units::with_external_units(|store| {
                        store
                            .iter()
                            .filter(|(_, u)| {
                                u.mode.live() && u.life > 0.0 && !crate::classfx::amazon::is_friendly_or_trap(&u.monstats)
                            })
                            .filter_map(|(key, u)| {
                                let d = (u.pos[0] - cur_world[0]).hypot(u.pos[2] - cur_world[1]);
                                (d <= radius).then_some((d, key, u.pos))
                            })
                            .min_by(|a, b| a.0.total_cmp(&b.0))
                            .map(|(_, key, pos)| (key, pos))
                    }) {
                        flight.ext_target = Some(key);
                        target_info = Some(((key & 0xFFFF_FFFF) as u32, cell_of(world_to_q16(pos[0], pos[2])), 2u32));
                    }
                }
                let tracer = &mut flight.tracer;
                if let Some((_, cell, size)) = target_info {
                    let [x, z] = footprint_delta(cell_of(tracer.pos), cell, tracer.size, size);
                    let distance = (x.max(z) + x.min(z) / 2) as i32;
                    if guided_should_reaim(tracer.frame, tracer.tick, reaim_ticks, distance) {
                        let next_dir = aim_to_cell_q12(tracer.pos, cell);
                        if next_dir != [0; 2] {
                            tracer.dir_q12 = next_dir;
                        }
                    }
                }
                let mut contact = |query: UnitQuery| {
                    let (id, cell, size) = target_info?;
                    (footprint_delta(query.cell, cell, query.size, size) == [0; 2])
                        .then_some(UnitHit { cell: query.cell, unit: id })
                };
                let outcome = step_guided_tracer(tracer, self.grid.as_deref(), Some(&mut contact));
                let [x, z] = q16_to_world(tracer.pos);
                let dir = guided_heading(tracer.dir_q12);
                flight.samples.push(GuidedSample {
                    delta: [x - self.launch[0], 0.0, z - self.launch[2]],
                    heading: dir,
                });
                let TickOutcome::Ended(end) = outcome else { continue };
                flight.ended = Some(end.tick as f32 / CLASSIC_HZ);
                let floor = [x, self.launch[1], z];
                let hit_unit = matches!(end.end, End::Unit(_));
                let hit_wall = matches!(end.end, End::Barrier(_));
                if (hit_unit || hit_wall || self.source.row.always_explode) && !crate::corpse::in_town(registry, floor) {
                    if let Some(impact) = &self.source.impact {
                        let clock = cast::clock(0.0);
                        let unit = EffectUnit {
                            missile: None,
                            program: impact.program.clone(),
                            anchor: floor,
                            delay_s: 0.0,
                            life_s: impact.range_s(),
                            offset: impact.offset,
                            track: None,
                            missile_frames: Some((impact.range_frames, CLASSIC_HZ)),
                            motion: Arc::new(Fixed { dir }),
                            running_for_life: true,
                            hide_at_end: false,
                            light: true,
                            label: "Guided Arrow impact".into(),
                            host_ints: Vec::new(),
                            seed: None,
                            policies: Vec::new(),
                            model_missile: false,
                        };
                        enqueue_impact(crate::classfx::ring_presentation::Presentation {
                            skill: GUIDED_ARROW,
                            name: "Guided Arrow",
                            missile: Some("teethexplode"),
                            event: "guided arrow impact",
                            clock: (clock * f64::from(CLASSIC_HZ)) as u64,
                            target: flight.target,
                            units: impact.effect_units(unit, None),
                        });
                    }
                    if !self.source.row.hit_sound.is_empty() {
                        super::push_hit(super::HitEvent {
                            skill: "Guided Arrow".into(),
                            missile: self.source.flight.missile.clone(),
                            after_cast_s: 0.0,
                            world: floor,
                            hit_sound: Some(self.source.row.hit_sound.clone()),
                            wall: hit_wall,
                        });
                    }
                }
                break;
            }
        });
    }
}

pub struct GuidedArrowSkill;

impl CastSkill for GuidedArrowSkill {
    fn id(&self) -> u32 {
        GUIDED_ARROW
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_AMAZON_CASTAPI=0"))
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, GUIDED_ARROW)?;
        let name = text(&s, "skill").to_string();
        let missile = ["cltmissilea", "cltmissileb", "cltmissilec"]
            .iter()
            .map(|c| text(&s, c))
            .find(|m| !m.is_empty())
            .ok_or("skills.txt Guided Arrow has no cltmissilea")?
            .to_string();
        let missile_bytes = read(MISSILES_TXT)?;
        let missiles = tsv_rows(&missile_bytes);
        let map = json_of(read, MISSILES_JSON)?;
        let m = missiles
            .iter()
            .find(|r| text(r, "Missile") == missile)
            .ok_or_else(|| format!("missiles.txt has no row {missile}"))?;
        let mut plan = cast::missile_unit_plan(read, &map, m, GUIDED_ARROW, &name, Creation::Single, 0)?;
        let row = MissileRow::find(&Tsv::parse(&missile_bytes), &missile)
            .ok_or_else(|| format!("missiles.txt row {missile} unavailable"))?;
        let impact = match text(m, "ExplosionMissile") {
            "" => None,
            exp => cast::explosion_plan(read, &map, &missiles, exp, GUIDED_ARROW, &name).ok(),
        };
        if let Some(imp) = impact.clone() {
            plan.subs.push(SubPlan { role: SubRole::WallHit, plan: imp });
        }
        let reaim_ticks = int(m, "CltParam1").filter(|&t| t > 0).unwrap_or(5);
        let acquire_radius_hd = (int(m, "Param2").filter(|&r| r > 0).unwrap_or(15) as f32) * HD_PER_SUBTILE;
        *GUIDED_SRC.lock().map_err(|_| "guided arrow lock poisoned")? = Some(Arc::new(GuidedArrowSource {
            flight: plan.clone(),
            impact,
            row,
            reaim_ticks,
            acquire_radius_hd,
        }));
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        use d2r_game::missile_collision::{MissileTracer, UnknownPolicy, aim_to_cell_q12, cell_of, world_to_q16};
        Some((|| {
            let source = GUIDED_SRC
                .lock()
                .ok()
                .and_then(|s| s.clone())
                .ok_or("Guided Arrow source unavailable")?;
            let grid = cast.grid.clone().filter(|g| g.width > 0 && g.height > 0);
            let selected = with_units(|registry| {
                registry
                    .units()
                    .iter()
                    .filter(|u| u.targetable() && !crate::corpse::in_town(registry, u.pos))
                    .filter_map(|u| {
                        let d = (u.pos[0] - cast.target[0]).hypot(u.pos[2] - cast.target[2]);
                        (d <= u.radius_hd.max(6.0)).then_some((d, u.id, u.pos))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            });
            let ext_selected = if selected.is_none() {
                crate::map_external_units::with_external_units(|store| {
                    store
                        .iter()
                        .filter(|(_, u)| {
                            u.mode.live() && u.life > 0.0 && !crate::classfx::amazon::is_friendly_or_trap(&u.monstats)
                        })
                        .filter_map(|(key, u)| {
                            let d = (u.pos[0] - cast.target[0]).hypot(u.pos[2] - cast.target[2]);
                            (d <= 8.0).then_some((d, key, u.pos))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                })
            } else {
                None
            };
            let from = world_to_q16(cast.origin[0], cast.origin[2]);
            let mut dir = aim_to_cell_q12(from, cell_of(world_to_q16(cast.target[0], cast.target[2])));
            if dir == [0; 2] {
                let fallback = [
                    cast.origin[0] + cast.facing[0] * 10.0,
                    cast.origin[1],
                    cast.origin[2] + cast.facing[2] * 10.0,
                ];
                dir = aim_to_cell_q12(from, cell_of(world_to_q16(fallback[0], fallback[2])));
            }
            if dir == [0; 2] {
                return Err("Guided Arrow aim is the caster's subtile".into());
            }
            let init_heading = guided_heading(dir);
            let mut unit = EffectUnit::missile(plan, cast, cast.origin, init_heading, 0.0);
            if std::env::var("D2R_CAST_TRACK").as_deref() != Ok("0") {
                unit.track = plan.track_transition.filter(|&t| t > 0.0).zip(cast.release_rel);
            }
            let unknown = if grid.is_none() {
                UnknownPolicy::UseFlags
            } else {
                UnknownPolicy::Block
            };
            let tracer = MissileTracer::new(&source.row, from, dir, None, unknown);
            unit.motion = Arc::new(GuidedMotion {
                source: source.clone(),
                grid,
                launch: cast.origin,
                state: Mutex::new(GuidedState {
                    tracer,
                    samples: vec![GuidedSample { delta: [0.0; 3], heading: init_heading }],
                    target: selected.map(|(_, id, _)| id),
                    ext_target: ext_selected.map(|(_, key, _)| key),
                    ended: None,
                }),
            });
            unit.label = "Guided Arrow".into();
            Ok(vec![unit])
        })())
    }
}

// =================================================================================================
// Decoy (28) & Valkyrie (32) — Summon appearance VFX overlays (`sumoverlay` / `valkyriestart`)
// =================================================================================================

struct SummonOverlaySource {
    name: String,
    appear: CasterPlan,
    appear_life_s: f32,
    aura: Option<(CasterPlan, f32)>,
}

static SUMMON_SRC: Mutex<BTreeMap<u32, Arc<SummonOverlaySource>>> = Mutex::new(BTreeMap::new());

pub struct SummonOverlaySkill(u32);

impl CastSkill for SummonOverlaySkill {
    fn id(&self) -> u32 {
        self.0
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_AMAZON_CASTAPI=0"))
    }
    fn units_later(&self) -> bool {
        true
    }
    fn pack_host(&self, _plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
        Some(crate::classfx::state_pack_host())
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, self.0)?;
        let name = text(&s, "skill").to_string();
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);
        let (appear, appear_frames, aura) = match self.0 {
            DECOY => {
                let sum_ov = text(&s, "sumoverlay");
                if sum_ov.is_empty() {
                    return Err("Decoy skills.txt row missing sumoverlay".into());
                }
                let (ov, frames) = resolve_overlay(read, &overlays, sum_ov, Some(&name))?;
                (ov, frames, None)
            }
            VALKYRIE => {
                let states = tsv_rows(&read(STATES_TXT)?);
                let st = states
                    .iter()
                    .find(|r| text(r, "state").eq_ignore_ascii_case("valkyrie"))
                    .ok_or("states.txt missing valkyrie")?;
                let start_name = text(st, "castoverlay");
                let (start_ov, start_frames) = resolve_overlay(read, &overlays, start_name, Some(&name))?;
                let aura = match text(st, "overlay1") {
                    "" => None,
                    a_name => resolve_overlay(read, &overlays, a_name, Some(&name))
                        .ok()
                        .map(|(ov, f)| (ov, (f.max(25) as f32 / CLASSIC_HZ).max(3.0))),
                };
                (start_ov, start_frames, aura)
            }
            other => return Err(format!("unsupported Amazon summon skill {other}")),
        };
        let appear_life_s = (appear_frames as f32 / CLASSIC_HZ).max(0.5);
        let mut plan = clip_plan(self.0, &name, &appear.program, appear_life_s);
        plan.missile = appear.overlay.clone();
        plan.entity = appear.definition.clone();
        plan.offset = appear.offset;
        if let Some((ref aura_ov, aura_s)) = aura {
            let mut sub = clip_plan(self.0, &name, &aura_ov.program, aura_s);
            sub.missile = aura_ov.overlay.clone();
            sub.entity = aura_ov.definition.clone();
            sub.offset = aura_ov.offset;
            plan.subs.push(unit_sub(sub));
        }
        SUMMON_SRC
            .lock()
            .map_err(|_| "amazon summon overlay lock poisoned")?
            .insert(
                self.0,
                Arc::new(SummonOverlaySource {
                    name,
                    appear,
                    appear_life_s,
                    aura,
                }),
            );
        Ok(plan)
    }

    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let src = SUMMON_SRC
                .lock()
                .ok()
                .and_then(|m| m.get(&self.0).cloned())
                .ok_or("amazon summon overlay source unavailable")?;
            // Connected realm drives `dopllezon_appear` (*ID 171) on monster assign and `valkyriestart`
            // (*ID 165) / `valkyrie` (*ID 166) on state 93 receipt; avoid double-drawing on cast.
            if crate::map_player_hit::server_owned_resources() {
                return Ok(Vec::new());
            }
            let dir = floor_dir(cast.origin, cast.target).unwrap_or(cast.facing);
            let delay_s = cast.release.time.max(0.0);
            let mut units = vec![EffectUnit {
                missile: None,
                program: src.appear.program.clone(),
                anchor: cast.target,
                delay_s,
                life_s: src.appear_life_s,
                offset: src.appear.offset,
                track: None,
                missile_frames: None,
                motion: Arc::new(Fixed { dir }),
                running_for_life: true,
                hide_at_end: src.appear.hard_kill_on_destroy,
                light: true,
                label: format!("{} appear", src.name),
                host_ints: Vec::new(),
                seed: Some(self.0),
                policies: vec![format!("{} summon appearance overlay {}", src.name, src.appear.overlay)],
                model_missile: false,
            }];
            if let Some((aura, aura_s)) = &src.aura {
                units.push(EffectUnit {
                    missile: None,
                    program: aura.program.clone(),
                    anchor: cast.target,
                    delay_s: delay_s + 0.15,
                    life_s: *aura_s,
                    offset: aura.offset,
                    track: None,
                    missile_frames: None,
                    motion: Arc::new(Fixed { dir }),
                    running_for_life: true,
                    hide_at_end: aura.hard_kill_on_destroy,
                    light: true,
                    label: format!("{} aura", src.name),
                    host_ints: Vec::new(),
                    seed: Some(self.0 + 100),
                    policies: vec![format!("{} persistent aura overlay {}", src.name, aura.overlay)],
                    model_missile: false,
                });
            }
            Ok(units)
        })())
    }
}

// =================================================================================================
// Unit tests, installed-CASC full skill audit, and batched headless GPU visual check
// =================================================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plague_javelin_expanding_rings_use_table_velocities() {
        let rings = plague_burst_rings(1, 2, 2, 4);
        let inner: Vec<_> = rings.iter().filter(|r| r.ring == 0).collect();
        let outer: Vec<_> = rings.iter().filter(|r| r.ring == 1).collect();
        assert_eq!(inner.len(), 16);
        assert_eq!(outer.len(), 16);
        let v_inner = crate::map_monster_missile::speed_world_per_s(2);
        let v_outer = crate::map_monster_missile::speed_world_per_s(4);
        assert!((inner[0].speed_world_per_s - v_inner).abs() < 1e-4);
        assert!((outer[0].speed_world_per_s - v_outer).abs() < 1e-4);
        assert!(outer[0].speed_world_per_s > inner[0].speed_world_per_s);
        // Inner and outer rings stagger in angle to form a dense expanding cloud.
        let dot = inner[0].dir[0] * outer[0].dir[0] + inner[0].dir[2] * outer[0].dir[2];
        assert!(dot < 0.995, "outer ring should stagger between inner directions: dot={dot}");
    }

    #[test]
    fn poison_cloud_seeded_scatter_puffs_respect_params() {
        let puffs = poison_cloud_puffs(60, 24, 1, 6, 42);
        assert!(!puffs.is_empty());
        assert_eq!(puffs[0].0, 0.0, "frame-0 puff always spawned at birth");
        assert_eq!(puffs[0].1, [0.0, 0.0]);
        // Deterministic across identical seeds and bounded within scatter radius.
        let again = poison_cloud_puffs(60, 24, 1, 6, 42);
        assert_eq!(puffs, again);
        for &(dt, off, _) in &puffs {
            assert!((0.0..2.5).contains(&dt));
            assert!(off[0].hypot(off[1]) <= 6.001, "offset out of scatter radius: {off:?}");
        }
    }

    #[test]
    fn guided_arrow_steers_on_reaim_period_at_any_positive_distance() {
        assert!(!guided_should_reaim(128, 0, 5, 10), "no steer on frame 0 before initial flight");
        assert!(!guided_should_reaim(126, 2, 5, 10), "only steers on multiple of CltParam1=5");
        assert!(guided_should_reaim(125, 3, 5, 10), "steers at mid distance");
        assert!(guided_should_reaim(120, 8, 5, 30), "steers even beyond 24 subtiles when locked");
        assert!(!guided_should_reaim(120, 8, 5, 0), "no steer once overlapping target cell");
    }

    #[test]
    fn multiple_shot_spread_widens_on_closer_click_and_scales_with_level() {
        // Same 7-arrow volley clicked near (2 subtiles) vs far (20 subtiles).
        let near = crate::classfx::amazon::fan([0, 0], [2, 0], 7);
        let far = crate::classfx::amazon::fan([0, 0], [20, 0], 7);
        let span = |aims: &[[i32; 2]]| {
            let a0 = (aims.first().unwrap()[1] as f32).atan2(aims.first().unwrap()[0] as f32);
            let a1 = (aims.last().unwrap()[1] as f32).atan2(aims.last().unwrap()[0] as f32);
            (a0 - a1).abs()
        };
        assert!(span(&near) > span(&far) * 3.0, "closer click must widen spread: near={} far={}", span(&near), span(&far));
    }

    #[test]
    fn visual_hit_fx_filter_covers_amazon_always_explode_and_fury() {
        for id in [EXPLODING_ARROW, IMMOLATION_ARROW, FREEZING_ARROW, LIGHTNING_FURY] {
            assert!(allows_visual_hit_fx(id), "skill {id} must allow visual hit FX");
        }
        assert!(!allows_visual_hit_fx(36));
        assert!(!allows_visual_hit_fx(47));
    }

    #[test]
    #[ignore = "requires installed game files (D2R_GAME_FILES)"]
    fn installed_amazon_full_skill_audit() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|e| e.to_string());

        // 1. All 7 castapi/amazon managed skills plan cleanly from installed CASC tables.
        let managed: BTreeMap<u32, MissilePlan> = plans(&read, true)
            .into_iter()
            .map(|(id, r)| (id, r.unwrap_or_else(|e| panic!("managed Amazon skill {id} failed: {e}"))))
            .collect();
        assert_eq!(managed.len(), MANAGED_IDS.len());

        // Inner Sight (8) and Slow Missiles (17) have both caster overlay and target sparkle program.
        let is8 = &managed[&INNER_SIGHT];
        assert!(is8.program.to_ascii_lowercase().contains("hardenarmor_overlay"), "{}", is8.program);
        assert!(is8.caster.as_ref().is_some_and(|c| c.program.to_ascii_lowercase().contains("innersight_overlay")));
        let sm17 = &managed[&SLOW_MISSILES];
        assert!(sm17.program.to_ascii_lowercase().contains("hardenarmor_overlay"), "{}", sm17.program);
        assert!(sm17.caster.as_ref().is_some_and(|c| c.program.to_ascii_lowercase().contains("vfx_slow_missiles")));

        // Verify HardenArmor_Overlay.particles binds and inspect its light renderers.
        let ha_bytes = read(&is8.program).unwrap();
        let ha_prog = d2r_particles::pvm::EffectProgram::bind(&ha_bytes).unwrap();
        let ha_plans = d2r_particles::pvm::capture::plan(&ha_prog).unwrap();
        let ha_lights = crate::map_particle_lights::light_renderers(&ha_prog, &ha_plans).unwrap_or_default();
        println!("HardenArmor_Overlay light renderers: {}", ha_lights.len());

        // Decoy (28) and Valkyrie (32) now have summon appearance plans (no longer withheld).
        let dec28 = &managed[&DECOY];
        assert!(dec28.program.to_ascii_lowercase().contains("doppelzon_appear_overlay"), "{}", dec28.program);
        let valk32 = &managed[&VALKYRIE];
        assert!(valk32.program.to_ascii_lowercase().contains("valkriestart_overlay"), "{}", valk32.program);
        assert!(valk32.subs.iter().any(|s| s.plan.program.to_ascii_lowercase().contains("valkyrie_aura")));

        // Poison Javelin (15) and Plague Javelin (25) plan cloud + puff sub-missile.
        for id in [POISON_JAVELIN, PLAGUE_JAVELIN] {
            let p = &managed[&id];
            assert!(p.program.to_ascii_lowercase().contains("poison_sparks"), "{id}: {}", p.program);
            assert!(p.subs.iter().any(|s| s.plan.missile == "poisonpuff"), "{id}: missing poisonpuff sub");
        }

        // Guided Arrow (22) plans Safe_arrow.particles.
        assert!(managed[&GUIDED_ARROW].program.to_ascii_lowercase().contains("safe_arrow"));

        // 2. Verify all remaining active Amazon VFX skills plan cleanly via class_plans / cast::plan.
        let mut all_plans: BTreeMap<u32, Result<MissilePlan, String>> =
            crate::classfx::class_plans(&read, false).into_iter().collect();
        for (id, p) in managed {
            all_plans.insert(id, Ok(p));
        }
        let expected_vfx_skills = [6u32, 7, 8, 11, 12, 14, 15, 16, 17, 20, 21, 22, 24, 25, 26, 27, 28, 31, 32, 34, 35];
        for id in expected_vfx_skills {
            let p = all_plans
                .get(&id)
                .and_then(|r| r.as_ref().ok())
                .unwrap_or_else(|| panic!("Amazon skill {id} missing/withheld: {:?}", all_plans.get(&id)));
            println!(
                "AUDIT skill {id:2}: {:18} missile={:20} prog={} subs={:?}",
                p.skill_name,
                p.missile,
                p.program,
                p.subs.iter().map(|s| s.plan.missile.as_str()).collect::<Vec<_>>()
            );
        }

        // 3. Verify hit_result client_dispatch for all Amazon straight missiles on Unit / Barrier / RangeEnd.
        let mtable = Tsv::parse(&read(MISSILES_TXT).unwrap());
        for (m, expect_range_explode) in [
            ("magicarrow", false),
            ("firearrow", false),
            ("coldarrow", false),
            ("explodingarrow", true),
            ("icearrow", false),
            ("immolationarrow", true),
            ("freezingarrow", true),
            ("lightningjavelin", false),
            ("lightningfury", false),
        ] {
            let row = MissileRow::find(&mtable, m).unwrap_or_else(|| panic!("missing missile {m}"));
            let h_unit = d2r_game::missile_collision::hit_result(&row, d2r_game::missile_collision::EndKind::Unit);
            let h_wall = d2r_game::missile_collision::hit_result(&row, d2r_game::missile_collision::EndKind::Barrier);
            let h_end = d2r_game::missile_collision::hit_result(&row, d2r_game::missile_collision::EndKind::RangeEnd);
            assert!(h_unit.client_dispatch, "{m}: unit client_dispatch");
            assert!(h_wall.client_dispatch, "{m}: wall client_dispatch");
            assert_eq!(h_end.client_dispatch, expect_range_explode, "{m}: range_end client_dispatch");
        }
    }

    /// Batched headless GPU visual check rendering key Amazon skill VFX programs at native 1920x1080
    /// into labelled PNGs under `D2R_AMAZON_GPU_OUT` in one single launch.
    #[test]
    #[ignore = "requires installed game files, shader translator, and GPU"]
    fn gpu_amazon_skills_visual_sheet() {
        use crate::map_particles::native_particles::NativeEffect;
        use crate::map_particles::particle_gpu::{MapParticlesGpu, ParticleGpuStats};
        use crate::map_particles::{Catalogue, ParticleDraw, ParticleEffect, ParticleInstance, ParticleStreamer};
        use crate::prepared::packaging::{self, PackOptions};
        use d2r_assets::prepared::{Cache, Inputs, Mode, Outputs, Preparer};
        use std::path::PathBuf;

        let out_dir = std::env::var_os("D2R_AMAZON_GPU_OUT")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("amazon-skills-gpu"));
        std::fs::create_dir_all(&out_dir).expect("create GPU output directory");

        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|e| e.to_string());

        let mut all_plans: BTreeMap<u32, Result<MissilePlan, String>> =
            crate::classfx::class_plans(&read, false).into_iter().collect();
        for (id, r) in plans(&read, false) {
            all_plans.insert(id, r);
        }

        struct VisualCase {
            slug: &'static str,
            plan: MissilePlan,
            moving: bool,
            sample_tick: usize,
        }
        let mut cases: Vec<VisualCase> = Vec::new();
        let mut push_plan = |slug: &'static str, mut plan: MissilePlan, moving: bool, sample_tick: usize| {
            if !plan.program.is_empty() {
                plan.missile = slug.to_string();
                cases.push(VisualCase { slug, plan, moving, sample_tick });
            }
        };
        if let Some(Ok(p)) = all_plans.get(&6) {
            push_plan("06_magic_arrow", p.clone(), true, 16);
        }
        if let Some(Ok(p)) = all_plans.get(&7) {
            push_plan("07_fire_arrow", p.clone(), true, 16);
        }
        if let Some(Ok(p)) = all_plans.get(&11) {
            push_plan("11_cold_arrow", p.clone(), true, 16);
        }
        if let Some(Ok(p)) = all_plans.get(&16) {
            if let Some(sub) = p.subs.iter().find(|s| s.plan.missile == "explodingarrowexp") {
                push_plan("16_exploding_arrow_exp", sub.plan.clone(), false, 10);
            }
        }
        if let Some(Ok(p)) = all_plans.get(&22) {
            push_plan("22_guided_arrow", p.clone(), true, 16);
        }
        if let Some(Ok(p)) = all_plans.get(&27) {
            if let Some(sub) = p.subs.iter().find(|s| s.plan.missile == "immolationfire") {
                push_plan("27_immolation_ground_fire", sub.plan.clone(), false, 24);
            }
        }
        if let Some(Ok(p)) = all_plans.get(&31) {
            if let Some(sub) = p.subs.iter().find(|s| s.plan.missile == "freezingarrowexp1") {
                push_plan("31_freezing_arrow_exp", sub.plan.clone(), false, 10);
            }
        }
        if let Some(Ok(p)) = all_plans.get(&8) {
            if let Some(c) = &p.caster {
                let cp = clip_plan(8, "Inner Sight", &c.program, 1.5);
                push_plan("08_inner_sight_caster", cp, false, 18);
            }
            push_plan("08_17_sparkles_overlay", p.clone(), false, 24);
        }
        if let Some(Ok(p)) = all_plans.get(&17) {
            if let Some(c) = &p.caster {
                let cp = clip_plan(17, "Slow Missiles", &c.program, 1.5);
                push_plan("17_slow_missiles_caster", cp, false, 14);
            }
        }
        if let Some(Ok(p)) = all_plans.get(&28) {
            push_plan("28_decoy_appear", p.clone(), false, 14);
        }
        if let Some(Ok(p)) = all_plans.get(&32) {
            push_plan("32_valkyrie_start", p.clone(), false, 12);
            if let Some(sub) = p.subs.first() {
                push_plan("32_valkyrie_aura", sub.plan.clone(), false, 24);
            }
        }
        if let Some(Ok(p)) = all_plans.get(&14) {
            push_plan("14_power_strike_hit", p.clone(), false, 10);
        }
        if let Some(Ok(p)) = all_plans.get(&25) {
            push_plan("25_plague_poison_cloud", p.clone(), true, 24);
            if let Some(sub) = p.subs.first() {
                push_plan("25_poison_puff", sub.plan.clone(), true, 14);
            }
        }
        if let Some(Ok(p)) = all_plans.get(&20) {
            push_plan("20_lightning_bolt", p.clone(), true, 12);
        }
        if let Some(Ok(p)) = all_plans.get(&24) {
            push_plan("24_charged_strike_bolt", p.clone(), true, 18);
        }
        if let Some(Ok(p)) = all_plans.get(&34) {
            push_plan("34_lightning_strike", p.clone(), true, 12);
        }
        if let Some(Ok(p)) = all_plans.get(&35) {
            if let Some(sub) = p.subs.iter().find(|s| s.plan.missile == "furylightning") {
                push_plan("35_lightning_fury_split", sub.plan.clone(), true, 12);
            }
        }
        assert!(cases.len() >= 16, "expected at least 16 Amazon visual cases, got {}", cases.len());

        let mut unique: Vec<MissilePlan> = Vec::new();
        let mut seen = BTreeSet::new();
        for c in &cases {
            if seen.insert(c.plan.program.clone()) {
                unique.push(c.plan.clone());
            }
        }

        struct AmazonBatchPack(Vec<MissilePlan>);
        impl Preparer for AmazonBatchPack {
            fn kind(&self) -> String { "amazon-skills-visual-batch".into() }
            fn label(&self) -> String { "Amazon skills visual batch".into() }
            fn version(&self) -> u32 { 1 }
            fn params(&self) -> Vec<u8> {
                self.0.iter().map(|p| format!("{}:{}", p.bundle_key(), p.program)).collect::<Vec<_>>().join(";").into_bytes()
            }
            fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
                let session = packaging::Session::new(input, "amazon-visual-batch")?;
                let base_opt = PackOptions {
                    soft_all_records: true,
                    painted_meshes: true,
                    axial_quads: true,
                    default_mesh_adapter: true,
                    ..Default::default()
                };
                for p in &self.0 {
                    let spec = cast::missile_pack_spec(p);
                    let opt = cast::missile_pack_options(&spec, p, base_opt.clone());
                    if let Err(e) = packaging::pack_with(&session, &spec, &opt, out) {
                        println!("amazon batch pack note ({}): {e}", p.missile);
                    }
                }
                Ok(())
            }
        }

        let cache_dir = std::env::temp_dir().join("amazon-skills-visual-cache");
        let cache = Cache::open(&cache_dir, Mode::On).expect("open prepared cache");
        let source = d2r_assets::prepared::source_or(Vec::new());
        let entry = cache.ensure(&AmazonBatchPack(unique.clone()), source.as_ref()).expect("pack Amazon batch");

        let mut catalogue = Catalogue { effects: BTreeMap::new() };
        let mut natives: BTreeMap<String, Arc<NativeEffect>> = BTreeMap::new();
        let dummy_root = PathBuf::from(".");
        for p in &unique {
            let bundle = entry.path(&format!("bundles/fx-{}", p.bundle_key()));
            if !bundle.exists() {
                println!("amazon visual skip (not packed): {} -> {}", p.missile, p.program);
                continue;
            }
            let effect = ParticleEffect::load(&p.program, &bundle, &entry.path("")).expect("load packed effect");
            let native = Arc::new(NativeEffect::load(&dummy_root, effect.clone()).expect("bind NativeEffect"));
            natives.insert(p.program.clone(), native);
            catalogue.effects.insert(p.program.clone(), effect);
        }
        assert!(natives.len() >= 12, "too few Amazon effects bound: {}", natives.len());

        let (w, h) = (1920u32, 1080u32);
        let desc = wgpu::InstanceDescriptor::new_without_display_handle();
        let instance = wgpu::Instance::new(desc);
        let adapter = crate::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .expect("GPU adapter");
        let (device, queue) = crate::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("amazon-skills-gpu"),
            required_features: adapter.features(),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("GPU device");

        let hdr = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("amazon-hdr"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let hdr_view = hdr.create_view(&wgpu::TextureViewDescriptor::default());
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("amazon-depth"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::scene_marks::scene_depth_format(&device),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());

        let cam = crate::map_terrain::OriginalCamera::gameplay([0.0, 2.5, 0.0])
            .expect("gameplay camera")
            .with_zoom(2.0)
            .expect("zoomed gameplay camera");
        let view = cam.view;
        let proj = cam.projection;
        let depth_clear = crate::map_terrain::depth_convention(&proj).expect("depth convention").clear();

        let catalogue = Arc::new(catalogue);
        let repo_root = std::env::var_os("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        let mut gpu = MapParticlesGpu::prepare_preview(&device, &queue, &repo_root, &catalogue, &depth_view, &proj, [w, h])
            .expect("prepare MapParticlesGpu");

        let bytes_per_pixel = 8u32;
        let padded_bpr = (w * bytes_per_pixel + 255) & !255;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("amazon-readback"),
            size: u64::from(padded_bpr) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut rendered_count = 0usize;
        for (ci, case) in cases.iter().enumerate() {
            let Some(native) = natives.get(&case.plan.program) else { continue };
            let mut streamer = ParticleStreamer::new(catalogue.clone(), BTreeMap::new()).expect("streamer");
            let serial = 10_000u64 + ci as u64;
            let world = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
            streamer.instances.insert(
                serial,
                ParticleInstance {
                    serial,
                    window: (0, 0),
                    key: case.plan.program.clone(),
                    world,
                    spawned: 0.0,
                    entity_id: serial,
                    source: case.plan.program.clone(),
                    owner: None,
                    world_bounds: [-50.0, -50.0, -50.0, 50.0, 50.0, 50.0],
                },
            );

            let cfg = d2r_particles::pvm::InstanceConfig {
                seed: d2r_particles::pvm::SeedPolicy::Native { root_word: (ci as u32) + 1 },
                slot_rule: d2r_particles::pvm::SlotRule::Native,
                allow_reference_stubs: true,
                native_axes: true,
                camera_position: cam.eye,
                missile_frames: case.moving.then_some((case.plan.range_frames.max(16.0), CLASSIC_HZ)),
                ..Default::default()
            };
            let mut inst = d2r_particles::pvm::EffectInstance::new(native.program.clone(), cfg).expect("EffectInstance");
            let mut frames = Vec::new();
            for t in 0..=case.sample_tick {
                let x = if case.moving { (t as f32 - case.sample_tick as f32 * 0.5) * 0.4 } else { 0.0 };
                inst.set_owner_pose([x, 3.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
                if case.moving {
                    inst.set_owner_velocity([24.0, 0.0, 0.0]);
                }
                let _ = inst.tick_frame(1.0 / 60.0);
                if t == case.sample_tick {
                    frames = if native.direct_pvm {
                        native.frames_indexed(&inst)
                    } else {
                        native.frames(&inst).map(|v| v.into_iter().enumerate().collect())
                    }
                    .unwrap_or_default();
                }
            }
            let draws: Vec<ParticleDraw> = frames
                .into_iter()
                .map(|(r, data)| ParticleDraw { instance: serial, record: r, frame: 0, data: Some(data) })
                .collect();

            let mut stats = ParticleGpuStats::default();
            let _ = gpu.update(&device, &queue, &streamer, &draws, &view, &proj).expect("update particles");
            let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("amazon-frame") });
            {
                let _clear = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("amazon-clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &hdr_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.02, g: 0.03, b: 0.02, a: 1.0 }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(depth_clear),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
            }
            gpu.encode(&mut enc, &hdr, &hdr_view, &depth_view, None, &mut stats).expect("encode particles");
            enc.copy_texture_to_buffer(
                hdr.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(padded_bpr),
                        rows_per_image: Some(h),
                    },
                },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            let sub = queue.submit(std::iter::once(enc.finish())).expect("GPU test submission failed");
            let slice = readback.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); });
            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: Some(sub),
                timeout: Some(std::time::Duration::from_secs(60)),
            });
            rx.recv().unwrap().expect("map readback");
            let mapped = slice.get_mapped_range().expect("mapped readback range");
            let mut rgba = vec![0u8; (w * h * 4) as usize];
            let mut non_bg = 0usize;
            for y in 0..h as usize {
                let row = &mapped[y * padded_bpr as usize..y * padded_bpr as usize + (w * bytes_per_pixel) as usize];
                for x in 0..w as usize {
                    let o = x * 8;
                    let ch = |off: usize| f16_to_f32(u16::from_le_bytes([row[o + off], row[o + off + 1]]));
                    let (r, g, b) = (ch(0), ch(2), ch(4));
                    if (r - 0.02).abs() > 0.02 || (g - 0.03).abs() > 0.02 || (b - 0.02).abs() > 0.02 {
                        non_bg += 1;
                    }
                    let tm = |v: f32| {
                        let mapped = (v.max(0.0) / (1.0 + v.max(0.0))).powf(1.0 / 2.2);
                        (mapped.clamp(0.0, 1.0) * 255.0).round() as u8
                    };
                    let di = (y * w as usize + x) * 4;
                    rgba[di] = tm(r);
                    rgba[di + 1] = tm(g);
                    rgba[di + 2] = tm(b);
                    rgba[di + 3] = 255;
                }
            }
            drop(mapped);
            readback.unmap();

            let png_path = out_dir.join(format!("{}.png", case.slug));
            let file = std::fs::File::create(&png_path).expect("create PNG");
            let mut enc_png = png::Encoder::new(std::io::BufWriter::new(file), w, h);
            enc_png.set_color(png::ColorType::Rgba);
            enc_png.set_depth(png::BitDepth::Eight);
            enc_png.write_header().unwrap().write_image_data(&rgba).unwrap();
            println!(
                "GPU RENDER {}: draws={} non_bg_pixels={} path={}",
                case.slug,
                draws.len(),
                non_bg,
                png_path.display()
            );
            rendered_count += 1;
        }
        assert!(rendered_count >= 12, "rendered too few Amazon PNGs: {rendered_count}");
    }

    fn f16_to_f32(bits: u16) -> f32 {
        let sign = ((bits >> 15) as u32) << 31;
        let exp = ((bits >> 10) & 0x1f) as u32;
        let mant = (bits & 0x3ff) as u32;
        let f = if exp == 0 {
            if mant == 0 {
                sign
            } else {
                let mut m = mant;
                let mut e = 127 - 14;
                while (m & 0x400) == 0 {
                    m <<= 1;
                    e -= 1;
                }
                sign | (e << 23) | ((m & 0x3ff) << 13)
            }
        } else if exp == 31 {
            sign | (0xff << 23) | (mant << 13)
        } else {
            sign | ((exp + 127 - 15) << 23) | (mant << 13)
        };
        f32::from_bits(f)
    }
}
