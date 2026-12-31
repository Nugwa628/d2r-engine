//! Warlock blade/weapon skills from installed D2R 3.4 tables, missile definitions,
//! animation timelines, and original particle programs:
//! - Echoing Strike (388, `cltdofunc 104`, `srvdofunc 166`): boomerang `echoingstrike` (706 ->
//!   `soaringstrike` -> `vfx_soaringstrike_missile.particles`, `Vel = 24`, `Range = 20` outward +
//!   20 return frames); projectile count scales via `calc5` from Mirrored Blades base level
//!   (`(mb > 0) ? (1 + mb / 5) : 1`). `echoingstrike_detonate` (720) maps to `vfx_empty.particles`.
//! - Blade Warp (390, `cltdofunc 104`, `srvdofunc 166`, `lob = 1`, `warp = 1`): `bladewarp` (707 ->
//!   `bladedance` -> `vfx_bladeDance_missile.particles`, `Vel = 36`, `Range = 20`) terminating at
//!   the cast target (clamped to max range) with `bladewarpexplode` (692 -> `bladedanceexplode` ->
//!   `vfx_bladeDance_spawn.particles`, `Range = 16`) and `HitSound = Warlock_Skill_Blade_Dance_01`.
//! - Cleave (391, `cltstfunc 59`, `cltdofunc 103`, `srvdofunc 164`, `anim = SQ`, `seqnum = 24`):
//!   weapon-family root-attached slash sweep (`vfx_cleaveWarlock_{1hs,1ht,2hs,2ht,stf}[_left_to_right].particles`)
//!   timed from each clip's `SpawnVFX` event in `combined.timelines`.
//! - Mirrored Blades (392, `cltstfunc 57`, `cltdofunc 104`, `srvdofunc 166`, `anim = SQ`,
//!   `seqnum = 25`, `cltcalc2 = 4`): strike slash ribbon overlays
//!   (`fx_hit_attack_mirrored_blades_{1..5}_overlay.particles`) scaled by `calc5 = min(2 + lvl / 5, 5)`,
//!   timed from `AnimateMirroredAttachmentProperty` / `AnimationReleasePoint` in `combined.timelines`.
//!
//! Server owns hits, damage, teleport relocation, and mana. Off switch: `D2R_WARLOCK_BLADES=0`.
//!
//! Unresolved runtime attributes / presentation details kept explicit (no synthetic replacements):
//! - Runtime `__a_MissileWeaponType` and `__a_WeaponState` host bindings for equipped weapon mesh
//!   selection and active Hex tint on `vfx_soaringstrike_missile`, `vfx_bladeDance_missile`,
//!   `vfx_bladeDance_spawn`, `vfx_cleaveWarlock_*`, and `vfx_warlock_psychic_cast_1_hex` (programs
//!   use their authored defaults).
//! - Runtime `__a_SkillParam1` (cleave arc degrees from `calc5`/`calc6`) and `__a_AnimationRate`
//!   forwarding on `vfx_cleaveWarlock_*`.
//! - Exact multi-copy angular spread / stagger for `cltdofunc 104` (Echoing Strike `calc5 > 1`
//!   and Mirrored Blades `calc5` slash overlays) is not declared in `skills.txt`/`missiles.txt`.
//! - Actor-stage `ModelRole::MirroredWeapon` attachment copies (`cltcalc2 = 4`,
//!   `AnimateMirroredAttachmentProperty`) and ranged `ModelFadeInDefinitionComponent`
//!   (`isMirroredBladesOnly`) are outside the particle cast path (`weaponcast/mirrored_blades.rs`
//!   holds the item-rig loader).

use super::{int, json_of, tsv_rows, Read};
use crate::map_particles::cast::{
    self, Creation, MissilePlan, Release, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT,
};
use crate::map_particles::castapi::castoverlay::{overlay_program, OVERLAY_TXT};
use crate::map_particles::castapi::diabclip::{clip_fx, clip_plan};
use crate::map_particles::castapi::meteor_indicator::{root_rotation, Root};
use crate::map_particles::castapi::{
    CastOwner,
    push_hit, unit_sub, CastInput, CastSkill, EffectMotion, EffectUnit, Fixed, HitEvent,
};
use crate::map_particles::diablo::CLASSIC_HZ;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock, atomic::{AtomicU8, Ordering}};

pub const ECHOING_STRIKE: u32 = 388;
pub const BLADE_WARP: u32 = 390;
pub const CLEAVE: u32 = 391;
pub const MIRRORED_BLADES: u32 = 392;

// Only the local Echoing Strike presentation reads this input. An unknown
// rank supplies no extra blades. The skill-level cache stores effective ranks.
static ECHO_SYNERGY: AtomicU8 = AtomicU8::new(0);

pub(crate) fn note_echo_synergy(hard: Option<u8>) {
    ECHO_SYNERGY.store(hard.unwrap_or(0), Ordering::Relaxed);
}

const OFF_ENV: &str = "D2R_WARLOCK_BLADES";
const ROOT: [f32; 4] = [0.0, 0.3826834, 0.0, 0.9238795];
const WARLOCK_GRAPH: &str = "data/hd/character/player/warlock/warlock_state_machine.json";
const WARLOCK_TIMELINES: &str = "data/hd/character/player/warlock/animation/combined.timelines";
const PLRMODE_TXT: &str = "data/global/excel/plrmode.txt";

const MIRRORED_OVERLAY_PROGRAMS: [&str; 5] = [
    "data/hd/vfx/particles/overlays/warlock/attack_mirrored_blades/fx_hit_attack_mirrored_blades_1_overlay.particles",
    "data/hd/vfx/particles/overlays/warlock/attack_mirrored_blades/fx_hit_attack_mirrored_blades_2_overlay.particles",
    "data/hd/vfx/particles/overlays/warlock/attack_mirrored_blades/fx_hit_attack_mirrored_blades_3_overlay.particles",
    "data/hd/vfx/particles/overlays/warlock/attack_mirrored_blades/fx_hit_attack_mirrored_blades_4_overlay.particles",
    "data/hd/vfx/particles/overlays/warlock/attack_mirrored_blades/fx_hit_attack_mirrored_blades_5_overlay.particles",
];

/// Max melee visual anchor distance (HD units) when Mirrored Blades is cast on bare ground via melee clip.
const MIRRORED_MELEE_MAX_DIST: f32 = 6.0;
const MIRRORED_MELEE_FORWARD_DIST: f32 = 4.0;
/// Presentation-only 1-frame stagger between Mirrored Blades slash overlays (exact cadence UNRESOLVED).
const MIRRORED_STRIKE_STAGGER_S: f32 = 1.0 / CLASSIC_HZ;
/// Presentation-only per-step fan angle (radians, 6 deg) when Echoing Strike launches multiple copies (UNRESOLVED).
const ECHO_FAN_STEP_RAD: f32 = 6.0 * std::f32::consts::PI / 180.0;

static ECHOING_STRIKE_FX: EchoingStrikeFx = EchoingStrikeFx;
static BLADE_WARP_FX: BladeWarpFx = BladeWarpFx;
static CLEAVE_FX: CleaveFx = CleaveFx;
static MIRRORED_BLADES_FX: MirroredBladesFx = MirroredBladesFx;

#[derive(Clone, Debug)]
struct WarpConfig {
    explode: MissilePlan,
    hit_sound: Option<String>,
}

#[derive(Clone, Debug)]
struct CleaveSweep {
    program: String,
    follows_root: bool,
    time: f32,
    duration: f32,
}

#[derive(Clone, Debug)]
struct CleaveConfig {
    by_clip: BTreeMap<String, CleaveSweep>,
    default_sweep: CleaveSweep,
}

#[derive(Clone, Debug, PartialEq)]
struct MirroredRelease {
    time: f32,
    bone: String,
    from_release_point: bool,
}

#[derive(Clone, Debug)]
struct MirroredConfig {
    strike_releases: BTreeMap<String, MirroredRelease>,
}

static WARP_CONFIG: OnceLock<WarpConfig> = OnceLock::new();
static CLEAVE_CONFIG: OnceLock<CleaveConfig> = OnceLock::new();
static MIRRORED_CONFIG: OnceLock<MirroredConfig> = OnceLock::new();

pub(crate) fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

pub(crate) fn skill(id: u32) -> Option<&'static dyn CastSkill> {
    if !on() {
        return None;
    }
    match id {
        ECHOING_STRIKE => Some(&ECHOING_STRIKE_FX),
        BLADE_WARP => Some(&BLADE_WARP_FX),
        CLEAVE => Some(&CLEAVE_FX),
        MIRRORED_BLADES => Some(&MIRRORED_BLADES_FX),
        _ => None,
    }
}

/// Release marker for Warlock `SQ` blade clips that carry `SpawnVFX` (Cleave 391) or
/// `AnimateMirroredAttachmentProperty` (Mirrored Blades 392) instead of `AnimationReleasePoint`.
pub(crate) fn release(skill: u32, clip: &str, clip_s: f32) -> Option<(Release, String)> {
    if !on() {
        return None;
    }
    match skill {
        CLEAVE => {
            let (time, note) = match CLEAVE_CONFIG.get().and_then(|c| c.by_clip.get(clip)) {
                Some(sweep) => (
                    sweep.time.clamp(0.0, clip_s.max(0.0)),
                    format!("{clip}: Cleave SpawnVFX at {:.3} s on root (combined.timelines)", sweep.time),
                ),
                None => {
                    let t = (clip_s * 0.4).clamp(0.0, clip_s.max(0.0));
                    (t, format!("{clip}: Cleave clip not in combined.timelines SpawnVFX table, using {:.3} s", t))
                }
            };
            Some((
                Release {
                    time,
                    bone: "root".into(),
                    offset: [0.0; 3],
                },
                note,
            ))
        }
        MIRRORED_BLADES => {
            let (time, bone, note) = match MIRRORED_CONFIG.get().and_then(|c| c.strike_releases.get(clip)) {
                Some(entry) => {
                    let t = entry.time.clamp(0.0, clip_s.max(0.0));
                    let source = if entry.from_release_point {
                        "AnimationReleasePoint"
                    } else {
                        "AnimateMirroredAttachmentProperty"
                    };
                    (
                        t,
                        entry.bone.clone(),
                        format!("{clip}: Mirrored Blades {source} strike at {:.3} s (combined.timelines)", entry.time),
                    )
                }
                None => {
                    let t = (clip_s * 0.5).clamp(0.0, clip_s.max(0.0));
                    (t, String::new(), format!("{clip}: Mirrored Blades clip strike fallback at {t:.3} s"))
                }
            };
            Some((
                Release {
                    time,
                    bone,
                    offset: [0.0; 3],
                },
                note,
            ))
        }
        _ => None,
    }
}

type Row = BTreeMap<String, String>;

fn skill_row<'a>(skills: &'a [Row], id: u32) -> Result<&'a Row, String> {
    skills
        .iter()
        .find(|r| int(r, "*Id") == Some(id as i32))
        .ok_or_else(|| format!("skills.txt has no row {id}"))
}

fn missile_row<'a>(missiles: &'a [Row], name: &str) -> Result<&'a Row, String> {
    missiles
        .iter()
        .find(|r| r.get("Missile").is_some_and(|m| m.eq_ignore_ascii_case(name)))
        .ok_or_else(|| format!("missiles.txt has no row {name}"))
}

fn attach_caster(read: Read, plan: &mut MissilePlan, s: &Row, overlays: &[Row]) {
    match super::class_caster(read, s, overlays) {
        Ok(caster) => plan.caster = caster,
        Err(reason) => plan.caster_withheld = Some(reason),
    }
}

fn local_level_opt(skill_id: u32) -> Option<i32> {
    super::war_cry_presentation::local_level(skill_id).map(i32::from)
}

/// Echoing Strike projectile count from installed `skills.txt 388 calc5`:
/// `(skill('Mirrored Blades'.blvl) > 0) ? (1+(skill('Mirrored Blades'.blvl)/5)) : 1`.
pub(crate) fn echo_attack_count(mirrored_blades_blvl: i32) -> usize {
    if mirrored_blades_blvl > 0 {
        ((1 + mirrored_blades_blvl / 5) as usize).clamp(1, 5)
    } else {
        1
    }
}

/// Cleave attackable arc slices out of 30 (`skills.txt 391 calc5 = (lvl >= 20) ? 20 : lvl + 10`).
pub(crate) fn cleave_arc_slices(level: i32) -> i32 {
    let lvl = level.max(1);
    if lvl >= 20 { 20 } else { lvl + 10 }
}

/// Mirrored Blades attack count from installed `skills.txt 392 calc5 = min((2 + (lvl / 5)), 5)`.
pub(crate) fn mirrored_attack_count(level: i32) -> usize {
    ((2 + level.max(1) / 5) as usize).clamp(2, 5)
}

fn horizontal_dir(origin: [f32; 3], target: [f32; 3], fallback: [f32; 3]) -> ([f32; 3], f32) {
    let dx = target[0] - origin[0];
    let dz = target[2] - origin[2];
    let len = dx.hypot(dz);
    if len > 1e-4 {
        ([dx / len, 0.0, dz / len], len)
    } else {
        let flen = fallback[0].hypot(fallback[2]);
        let dir = if flen > 1e-4 {
            [fallback[0] / flen, 0.0, fallback[2] / flen]
        } else {
            [0.0, 0.0, 1.0]
        };
        (dir, 0.0)
    }
}

fn rotate_y(dir: [f32; 3], angle_rad: f32) -> [f32; 3] {
    let (s, c) = angle_rad.sin_cos();
    [dir[0] * c + dir[2] * s, 0.0, -dir[0] * s + dir[2] * c]
}

/// Echoing Strike boomerang motion: advances along `dir` for `half_s`, then retraces `-dir` back to origin.
#[derive(Clone, Copy, Debug)]
struct BoomerangFlight {
    dir: [f32; 3],
    speed: f32,
    half_s: f32,
}

impl EffectMotion for BoomerangFlight {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        if self.half_s <= 0.0 {
            return ([0.0; 3], self.dir);
        }
        let clamped = t.clamp(0.0, self.half_s * 2.0);
        if clamped <= self.half_s {
            let d = self.speed * clamped;
            (self.dir.map(|c| c * d), self.dir)
        } else {
            let ret = clamped - self.half_s;
            let d = self.speed * (self.half_s - ret).max(0.0);
            let rev = [-self.dir[0], 0.0, -self.dir[2]];
            (self.dir.map(|c| c * d), rev)
        }
    }

    fn speed_at(&self, t: f32) -> f32 {
        if t >= 0.0 && t < self.half_s * 2.0 {
            self.speed
        } else {
            0.0
        }
    }
}

/// Blade Warp straight flight stopping cleanly at the target point (clamped to `Range`).
#[derive(Clone, Copy, Debug)]
struct WarpFlight {
    dir: [f32; 3],
    speed: f32,
    travel_s: f32,
}

impl EffectMotion for WarpFlight {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let clamped = t.clamp(0.0, self.travel_s);
        let d = self.speed * clamped;
        (self.dir.map(|c| c * d), self.dir)
    }

    fn speed_at(&self, t: f32) -> f32 {
        if t >= 0.0 && t < self.travel_s {
            self.speed
        } else {
            0.0
        }
    }
}

struct EchoingStrikeFx;

impl CastSkill for EchoingStrikeFx {
    fn id(&self) -> u32 {
        ECHOING_STRIKE
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 388 Echoing Strike (cltdofunc=104, srvdofunc=166, cltmissilea=echoingstrike, calc5=Mirrored Blades count)",
            "installed missiles.txt 706 echoingstrike (pCltDoFunc=75, Vel=24, Range=20, MissileWeaponVFX=1) -> soaringstrike.json",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skill_row(&skills, ECHOING_STRIKE)?;
        if int(s, "cltdofunc") != Some(104) || int(s, "srvdofunc") != Some(166) {
            return Err("unsupported Echoing Strike skill functions".into());
        }
        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let map = json_of(read, MISSILES_JSON)?;
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);

        let m_name = s
            .get("cltmissilea")
            .filter(|v| !v.is_empty())
            .ok_or("missing Echoing Strike cltmissilea")?;
        let m = missile_row(&missiles, m_name)?;
        if int(m, "MissileWeaponVFX") != Some(1) {
            return Err("unexpected Echoing Strike MissileWeaponVFX".into());
        }
        let mut plan = cast::missile_unit_plan(
            read,
            &map,
            m,
            ECHOING_STRIKE,
            "Echoing Strike",
            Creation::Single,
            0,
        )?;
        // Verify echoingstrike_detonate resolves cleanly (installed soaringstrike_detonate.json maps to vfx_empty.particles).
        if let Some(det_name) = m.get("ExplosionMissile").filter(|v| !v.is_empty()) {
            let det = cast::explosion_plan(read, &map, &missiles, det_name, ECHOING_STRIKE, "Echoing Strike")?;
            if !det.program.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/vfx_empty.particles") {
                plan.subs.push(unit_sub(det));
            }
        }
        attach_caster(read, &mut plan, s, &overlays);
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        self.spawn_for(plan, cast, CastOwner::Avatar)
    }

    fn spawn_for(
        &self,
        plan: &MissilePlan,
        cast: &CastInput,
        owner: CastOwner,
    ) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.origin.into_iter().all(f32::is_finite) || !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Echoing Strike coordinates".into()));
        }
        let (base_dir, _) = horizontal_dir(cast.origin, cast.target, cast.facing);
        let release_s = cast.release.time.max(0.0);
        let half_s = plan.range_s();
        let total_s = half_s * 2.0;
        let total_frames = plan.range_frames * 2.0;
        let speed = plan.speed_world_per_s;
        let track = plan.track_transition.zip(cast.release_rel);
        // Peer casts do not carry hard points in Mirrored Blades. Show
        // the base blade without borrowing the observer's bonus.
        let count = if owner.is_local() {
            echo_attack_count(i32::from(ECHO_SYNERGY.load(Ordering::Relaxed)))
        } else {
            1
        };
        let center = (count as f32 - 1.0) * 0.5;

        let mut units = Vec::with_capacity(count);
        for i in 0..count {
            let angle = (i as f32 - center) * ECHO_FAN_STEP_RAD;
            let dir = if angle.abs() < 1e-6 { base_dir } else { rotate_y(base_dir, angle) };
            units.push(EffectUnit {
                missile: None,
                program: plan.program.clone(),
                anchor: cast.origin,
                delay_s: release_s,
                life_s: total_s,
                offset: plan.offset,
                track,
                missile_frames: Some((total_frames, CLASSIC_HZ)),
                motion: Arc::new(BoomerangFlight { dir, speed, half_s }),
                running_for_life: true,
                hide_at_end: true,
                light: true,
                label: "Echoing Strike blade".into(),
                host_ints: Vec::new(),
                seed: None,
                policies: vec![
                    "skills.txt 388 Echoing Strike boomerang weapon flight (presentation only; server owns hits)".into(),
                ],
                model_missile: false,
            });
        }
        Some(Ok(units))
    }
}

struct BladeWarpFx;

impl CastSkill for BladeWarpFx {
    fn id(&self) -> u32 {
        BLADE_WARP
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 390 Blade Warp (cltdofunc=104, srvdofunc=166, lob=1, warp=1, cltmissilea=bladewarp)",
            "installed missiles.txt 707 bladewarp (Vel=36, Range=20, HitSound=Warlock_Skill_Blade_Dance_01) -> 692 bladewarpexplode (Range=16)",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skill_row(&skills, BLADE_WARP)?;
        if int(s, "cltdofunc") != Some(104) || int(s, "srvdofunc") != Some(166) {
            return Err("unsupported Blade Warp skill functions".into());
        }
        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let map = json_of(read, MISSILES_JSON)?;
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);

        let m_name = s
            .get("cltmissilea")
            .filter(|v| !v.is_empty())
            .ok_or("missing Blade Warp cltmissilea")?;
        let m = missile_row(&missiles, m_name)?;
        if int(m, "MissileWeaponVFX") != Some(1) {
            return Err("unexpected Blade Warp MissileWeaponVFX".into());
        }
        let mut plan = cast::missile_unit_plan(
            read,
            &map,
            m,
            BLADE_WARP,
            "Blade Warp",
            Creation::Single,
            0,
        )?;
        let explode_name = m
            .get("ExplosionMissile")
            .filter(|v| !v.is_empty())
            .ok_or("missing Blade Warp ExplosionMissile")?;
        let explode = cast::explosion_plan(read, &map, &missiles, explode_name, BLADE_WARP, "Blade Warp")?;
        let def = json_of(read, &format!("data/hd/missiles/{}.json", explode.entity))?;
        let (program, offset, hard_kill) = overlay_program(&def, &explode.entity)?;
        if program != explode.program || offset != explode.offset || hard_kill || root_rotation(&def) != Some(ROOT) {
            return Err("unexpected Blade Warp explosion HD definition".into());
        }
        let hit_sound = m
            .get("HitSound")
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        let _ = WARP_CONFIG.set(WarpConfig {
            explode: explode.clone(),
            hit_sound,
        });
        plan.subs.push(unit_sub(explode));
        attach_caster(read, &mut plan, s, &overlays);
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.origin.into_iter().all(f32::is_finite) || !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Blade Warp coordinates".into()));
        }
        let Some(cfg) = WARP_CONFIG.get() else {
            return Some(Err("Blade Warp config not loaded".into()));
        };
        let (dir, target_dist) = horizontal_dir(cast.origin, cast.target, cast.facing);
        let release_s = cast.release.time.max(0.0);
        let speed = plan.speed_world_per_s.max(1e-3);
        let max_range_s = plan.range_s();
        let max_dist = speed * max_range_s;
        let dist = if target_dist > 1e-4 {
            target_dist.min(max_dist)
        } else {
            max_dist
        };
        let travel_s = (dist / speed).clamp(1.0 / CLASSIC_HZ, max_range_s);
        let travel_frames = (travel_s * CLASSIC_HZ).max(1.0);
        let end_anchor = warp_end_anchor(cast.origin, cast.target, dir, target_dist, dist);
        let track = plan.track_transition.zip(cast.release_rel);

        if let Some(hit_sound) = &cfg.hit_sound {
            push_hit(HitEvent {
                skill: "Blade Warp".into(),
                missile: plan.missile.clone(),
                after_cast_s: release_s + travel_s,
                world: end_anchor,
                hit_sound: Some(hit_sound.clone()),
                wall: false,
            });
        }

        let flight = EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: cast.origin,
            delay_s: release_s,
            life_s: travel_s,
            offset: plan.offset,
            track,
            missile_frames: Some((travel_frames, CLASSIC_HZ)),
            // The one-tick lifetime schedules the arrival. Stop motion sooner
            // when the aimed point is closer than one velocity step.
            motion: Arc::new(WarpFlight { dir, speed, travel_s: dist / speed }),
            running_for_life: true,
            hide_at_end: true,
            light: true,
            label: "Blade Warp blade".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: vec![
                "skills.txt 390 Blade Warp flight and arrival burst (presentation only; server owns warp and AoE)".into(),
            ],
            model_missile: false,
        };

        let explode = EffectUnit {
            missile: None,
            program: cfg.explode.program.clone(),
            anchor: end_anchor,
            delay_s: release_s + travel_s,
            life_s: cfg.explode.range_s(),
            offset: cfg.explode.offset,
            track: None,
            missile_frames: Some((cfg.explode.range_frames, CLASSIC_HZ)),
            motion: Arc::new(Root {
                dir: [0.0, 0.0, 1.0],
                q: Some(ROOT),
            }),
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label: "Blade Warp arrival burst".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        };

        Some(Ok(vec![flight, explode]))
    }
}

fn load_cleave_sweeps(read: Read) -> Result<CleaveConfig, String> {
    let graph = json_of(read, WARLOCK_GRAPH)?;
    let timelines = json_of(read, WARLOCK_TIMELINES)?;
    let modes = tsv_rows(&read(PLRMODE_TXT)?);
    let sq = modes
        .iter()
        .position(|m| m.get("Code").is_some_and(|c| c == "SQ"))
        .map(|n| n as i64)
        .ok_or("missing player mode SQ")?;

    let mut by_clip = BTreeMap::new();
    for state in graph["states"].as_array().ok_or("missing Warlock states")? {
        if state["modeId"] != sq || state["skillIndex"] != CLEAVE || state["loopCount"] != 1 {
            continue;
        }
        let Some(bindings) = state["animationBindings"].as_object() else {
            continue;
        };
        for clip in bindings
            .values()
            .filter_map(Value::as_array)
            .flatten()
            .filter_map(Value::as_str)
        {
            let Ok((effects, duration)) = clip_fx(&timelines, clip) else {
                continue;
            };
            if let Some(fx) = effects.into_iter().find(|fx| fx.played() && !fx.program.is_empty()) {
                by_clip.insert(
                    clip.to_owned(),
                    CleaveSweep {
                        follows_root: fx.kind == "SpawnVFX" && fx.bone == "root" && fx.translation_offset == [0.; 3]
                            && cleave_attached(&timelines["timelines"][clip]),
                        program: fx.program,
                        time: fx.time,
                        duration: duration.max(0.4),
                    },
                );
            }
        }
    }
    let default_sweep = by_clip
        .get("1hs_skill4_A1")
        .or_else(|| by_clip.values().next())
        .cloned()
        .ok_or("no Warlock Cleave SpawnVFX clips in combined.timelines")?;
    Ok(CleaveConfig { by_clip, default_sweep })
}

fn cleave_attached(timeline: &Value) -> bool {
    let Some(events) = timeline["animationEvents"].as_array() else { return false };
    let mut effects = events.iter().filter(|e| e["type"] == "SpawnVFX");
    let Some(params) = effects.next().and_then(|e| e["eventParams"].as_array()) else { return false };
    effects.next().is_none() && params.iter().any(|p| p["parameterName"] == "attachToEntity" && p["value"] == true)
}

// The sweep is its own program, separate from the caster overlay. Follow only
// the drawn assignment at spawn and keep the last position on loss of its root.
struct CleaveMotion {
    root: crate::map_particles::cast::player_caster::TrackedRoot,
    origin: [f32; 3],
    dir: [f32; 3],
    last: std::sync::Mutex<[f32; 3]>,
}

impl EffectMotion for CleaveMotion {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = self.root.position() {
            *last = std::array::from_fn(|i| at[i] - self.origin[i]);
        }
        (*last, self.dir)
    }

    fn speed_at(&self, _t: f32) -> f32 {
        0.
    }
}

struct CleaveFx;

impl CastSkill for CleaveFx {
    fn id(&self) -> u32 {
        CLEAVE
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 391 Cleave (cltstfunc=59, cltdofunc=103, srvdofunc=164, anim=SQ, seqnum=24)",
            "installed warlock_state_machine.json SKILL_CLEAVE/SKILL_CLEAVE_2 & combined.timelines SpawnVFX vfx_cleaveWarlock_*.particles",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skill_row(&skills, CLEAVE)?;
        if s.get("anim").map(String::as_str) != Some("SQ")
            || int(s, "seqnum") != Some(24)
            || int(s, "cltstfunc") != Some(59)
            || int(s, "cltdofunc") != Some(103)
        {
            return Err("unsupported Cleave skill functions".into());
        }
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);
        let cfg = load_cleave_sweeps(read)?;

        // Verify every distinct weapon-family sweep program exists in installed files and prebind all of them.
        let mut unique: BTreeMap<String, CleaveSweep> = BTreeMap::new();
        for sweep in cfg.by_clip.values() {
            let key = sweep.program.to_ascii_lowercase();
            let entry = unique.entry(key).or_insert_with(|| sweep.clone());
            entry.duration = entry.duration.max(sweep.duration);
        }
        for sweep in unique.values() {
            if read(&sweep.program)?.is_empty() {
                return Err(format!("empty Cleave sweep program {}", sweep.program));
            }
        }

        let primary_key = cfg.default_sweep.program.to_ascii_lowercase();
        let mut plan = clip_plan(
            CLEAVE,
            "Cleave",
            &cfg.default_sweep.program,
            cfg.default_sweep.duration,
        );
        plan.missile = "cleave".into();
        for (key, sweep) in unique {
            if key == primary_key {
                continue;
            }
            let mut sub = clip_plan(CLEAVE, "Cleave", &sweep.program, sweep.duration);
            sub.missile = "cleave".into();
            plan.subs.push(unit_sub(sub));
        }
        let _ = CLEAVE_CONFIG.set(cfg);
        attach_caster(read, &mut plan, s, &overlays);
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        self.spawn_for(plan, cast, CastOwner::Avatar)
    }

    fn spawn_for(
        &self,
        _plan: &MissilePlan,
        cast: &CastInput,
        owner: CastOwner,
    ) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.origin.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Cleave origin".into()));
        }
        let Some(cfg) = CLEAVE_CONFIG.get() else {
            return Some(Err("Cleave config not loaded".into()));
        };
        let binding = cfg.by_clip.get(&cast.clip);
        let sweep = binding.unwrap_or(&cfg.default_sweep);
        let (dir, _) = horizontal_dir(cast.origin, cast.target, cast.facing);
        let root = match owner {
            CastOwner::Local(id) | CastOwner::Peer(id, _) if binding.is_some_and(|s| s.follows_root) => {
                crate::map_particles::cast::player_caster::TrackedRoot::capture(id)
            }
            _ => None,
        };
        let motion: Arc<dyn EffectMotion> = match root {
            Some(root) => Arc::new(CleaveMotion { root, origin: cast.origin, dir, last: Default::default() }),
            None => Arc::new(Fixed { dir }),
        };
        let _arc_slices = cleave_arc_slices(local_level_opt(CLEAVE).unwrap_or(1));
        let delay_s = cast.release.time.max(0.0);

        let unit = EffectUnit {
            missile: None,
            program: sweep.program.clone(),
            anchor: cast.origin,
            delay_s,
            life_s: sweep.duration,
            offset: [0.0; 3],
            track: None,
            missile_frames: None,
            motion,
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label: "Cleave weapon sweep".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: vec![
                "skills.txt 391 Cleave weapon-family SpawnVFX arc sweep (presentation only; server owns melee hits)".into(),
            ],
            model_missile: false,
        };
        Some(Ok(vec![unit]))
    }
}

fn warp_end_anchor(origin: [f32; 3], target: [f32; 3], dir: [f32; 3], target_dist: f32, dist: f32) -> [f32; 3] {
    let y = if target_dist > 1e-4 {
        let frac = (dist / target_dist).clamp(0.0, 1.0);
        origin[1] + (target[1] - origin[1]) * frac
    } else {
        target[1]
    };
    [origin[0] + dir[0] * dist, y, origin[2] + dir[2] * dist]
}

fn parse_mirrored_release(events: &[Value]) -> Option<MirroredRelease> {
    // Melee Mirrored Blades timelines ramp mirror alpha 0->1 then fade 1->0 starting at the strike moment.
    let fade_out_start = events
        .iter()
        .filter(|e| e["type"] == "AnimateMirroredAttachmentProperty")
        .filter(|e| {
            e["eventParams"].as_array().is_some_and(|params| {
                params.iter().any(|p| {
                    p["parameterName"] == "startValue"
                        && p["value"].as_f64().is_some_and(|v| v > 0.5)
                })
            })
        })
        .filter_map(|e| e["eventTimestamp"].as_f64())
        .next();
    if let Some(t) = fade_out_start {
        return Some(MirroredRelease {
            time: t as f32,
            bone: String::new(),
            from_release_point: false,
        });
    }
    // Ranged Mirrored Blades timelines (`bow_skill3_A1/A2`, `xbw_skill3_A1`) carry an explicit
    // `AnimationReleasePoint` (e.g. `eventTimestamp = 0.333333373`, `boneName = "L_weapon_attach"`).
    events
        .iter()
        .filter(|e| e["type"] == "AnimationReleasePoint")
        .find_map(|e| {
            let t = e["eventTimestamp"].as_f64()?;
            let bone = e["eventParams"]
                .as_array()
                .and_then(|params| {
                    params.iter().find_map(|p| {
                        (p["parameterName"] == "boneName")
                            .then(|| p["value"].as_str())
                            .flatten()
                    })
                })
                .unwrap_or("")
                .to_owned();
            Some(MirroredRelease {
                time: t as f32,
                bone,
                from_release_point: true,
            })
        })
}

fn load_mirrored_strike_times(read: Read) -> Result<MirroredConfig, String> {
    let graph = json_of(read, WARLOCK_GRAPH)?;
    let timelines = json_of(read, WARLOCK_TIMELINES)?;
    let mut strike_releases = BTreeMap::new();
    for state in graph["states"].as_array().ok_or("missing Warlock states")? {
        if state["skillIndex"] != MIRRORED_BLADES {
            continue;
        }
        let Some(bindings) = state["animationBindings"].as_object() else {
            continue;
        };
        for clip in bindings
            .values()
            .filter_map(Value::as_array)
            .flatten()
            .filter_map(Value::as_str)
        {
            let timeline = &timelines["timelines"][clip];
            let Some(events) = timeline["animationEvents"].as_array() else {
                continue;
            };
            if let Some(release) = parse_mirrored_release(events) {
                strike_releases.insert(clip.to_owned(), release);
            }
        }
    }
    Ok(MirroredConfig { strike_releases })
}

struct MirroredBladesFx;

impl CastSkill for MirroredBladesFx {
    fn id(&self) -> u32 {
        MIRRORED_BLADES
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 392 Mirrored Blades (cltstfunc=57, cltdofunc=104, srvdofunc=166, cltcalc2=4, calc5=min(2+lvl/5,5))",
            "installed data/hd/vfx/particles/overlays/warlock/attack_mirrored_blades/fx_hit_attack_mirrored_blades_{1..5}_overlay.particles",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skill_row(&skills, MIRRORED_BLADES)?;
        if s.get("anim").map(String::as_str) != Some("SQ")
            || int(s, "seqnum") != Some(25)
            || int(s, "cltstfunc") != Some(57)
            || int(s, "cltdofunc") != Some(104)
        {
            return Err("unsupported Mirrored Blades skill functions".into());
        }
        for program in MIRRORED_OVERLAY_PROGRAMS {
            if read(program)?.is_empty() {
                return Err(format!("empty Mirrored Blades overlay program {program}"));
            }
        }
        let cfg = load_mirrored_strike_times(read)?;
        let _ = MIRRORED_CONFIG.set(cfg);

        // Typical Mirrored Blades swing window (0.6 s = 15 classic frames).
        let life_s = 15.0 / CLASSIC_HZ;
        let mut plan = clip_plan(MIRRORED_BLADES, "Mirrored Blades", MIRRORED_OVERLAY_PROGRAMS[0], life_s);
        plan.missile = "mirrored_blades".into();
        for &program in &MIRRORED_OVERLAY_PROGRAMS[1..] {
            let mut sub = clip_plan(MIRRORED_BLADES, "Mirrored Blades", program, life_s);
            sub.missile = "mirrored_blades".into();
            plan.subs.push(unit_sub(sub));
        }
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        self.spawn_for(plan, cast, CastOwner::Avatar)
    }

    fn spawn_for(
        &self,
        plan: &MissilePlan,
        cast: &CastInput,
        owner: CastOwner,
    ) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.origin.into_iter().all(f32::is_finite) || !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Mirrored Blades coordinates".into()));
        }
        let (dir, dist) = horizontal_dir(cast.origin, cast.target, cast.facing);
        let ranged = cast.clip.starts_with("bow_") || cast.clip.starts_with("xbw_");
        let anchor = if ranged || dist <= MIRRORED_MELEE_MAX_DIST {
            cast.target
        } else {
            [
                cast.origin[0] + dir[0] * MIRRORED_MELEE_FORWARD_DIST,
                cast.origin[1],
                cast.origin[2] + dir[2] * MIRRORED_MELEE_FORWARD_DIST,
            ]
        };
        let level = match owner {
            CastOwner::Peer(_, level) => level.map(i32::from),
            CastOwner::Local(_) | CastOwner::Avatar => local_level_opt(MIRRORED_BLADES),
        };
        // Missing rank preserves only the base presentation. The server owns
        // the number of successful swings and projectile launches.
        let count = mirrored_attack_count(level.unwrap_or(1));
        let release_s = cast.release.time.max(0.0);
        let life_s = plan.range_s().max(0.4);

        let mut units = Vec::with_capacity(count);
        for (i, &program) in MIRRORED_OVERLAY_PROGRAMS.iter().take(count).enumerate() {
            units.push(EffectUnit {
                missile: None,
                program: program.to_owned(),
                anchor,
                delay_s: release_s + (i as f32) * MIRRORED_STRIKE_STAGGER_S,
                life_s,
                offset: [0.0; 3],
                track: None,
                missile_frames: None,
                motion: Arc::new(Fixed { dir }),
                running_for_life: true,
                hide_at_end: false,
                light: false,
                label: "Mirrored Blades strike overlay".into(),
                host_ints: Vec::new(),
                seed: None,
                policies: vec![
                    "skills.txt 392 Mirrored Blades multi-strike slash overlays (presentation only; server owns hits)".into(),
                ],
                model_missile: false,
            });
        }
        Some(Ok(units))
    }
}

#[cfg(test)]
mod attachment_clocks;

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_particles::pvm::EffectProgram;

    fn read(path: &str) -> Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require()
            .read(path)
            .map_err(|e| e.to_string())
    }

    fn test_cast(origin: [f32; 3], target: [f32; 3], clip: &str, release_s: f32) -> CastInput {
        CastInput {
            origin,
            target,
            facing: [0.0, 0.0, 1.0],
            clip: clip.into(),
            clip_s: 0.6667,
            release: Release {
                time: release_s,
                bone: String::new(),
                offset: [0.0; 3],
            },
            release_rel: None,
            caster: None,
            grid: None,
        }
    }

    #[test]
    #[ignore = "installed Cleave timelines and an isolated connected root publisher"]
    fn installed_cleave_sweeps_follow_one_drawn_assignment() {
        use crate::map_particles::cast::player_caster::RootPublisher;
        let cleave = skill(CLEAVE).unwrap();
        let plan = cleave.plan(&read).unwrap();
        let timelines = json_of(&read, WARLOCK_TIMELINES).unwrap();
        let publisher = RootPublisher::default();
        let root = |id, generation, at| (id, Some(generation), at, glam::Mat4::IDENTITY.to_cols_array());
        for family in ["1hs", "1ht", "2hs", "2ht", "stf"] {
            for attack in [1, 2] {
                let clip = format!("{family}_skill4_A{attack}");
                let (effects, duration) = clip_fx(&timelines, &clip).unwrap();
                let [sweep] = effects.as_slice() else { panic!("expected one sweep for {clip}") };
                assert_eq!((sweep.kind.as_str(), sweep.bone.as_str()), ("SpawnVFX", "root"));
                assert!(sweep.played() && sweep.translation_offset == [0.; 3]);
                let marker = release(CLEAVE, &clip, duration).unwrap().0;
                assert_eq!(marker.time, sweep.time);
                let mut input = test_cast([2., 3., 4.], [6., 3., 4.], &clip, marker.time);
                input.clip_s = duration;
                input.release = marker;
                let local = |at| root(8, 0, at);
                let peer = |at| root(9, 3, at);
                publisher.publish([local(input.origin), peer(input.origin)]);
                let spawn = |owner| {
                    let mut units = cleave.spawn_for(&plan, &input, owner).unwrap().unwrap();
                    assert_eq!(units.len(), 1);
                    let u = units.pop().unwrap();
                    assert_eq!(u.program, sweep.program);
                    assert_eq!(u.delay_s, sweep.time);
                    assert_eq!(u.motion.path(0.).0, [0.; 3]);
                    u
                };
                let own = spawn(CastOwner::Local(8));
                let other = spawn(CastOwner::Peer(9, None));
                let viewer = spawn(CastOwner::Avatar);
                publisher.publish([local([6., 3., 4.]), peer([2., 4., 7.])]);
                assert_eq!(own.motion.path(0.05).0, [4., 0., 0.]);
                assert_eq!(other.motion.path(0.05).0, [0., 1., 3.]);
                assert_eq!(viewer.motion.path(0.05).0, [0.; 3]);
                // A missing root and a same-frame reassignment both break continuity.
                publisher.publish([root(9, 4, [90.; 3])]);
                publisher.publish([local([88.; 3]), peer([99.; 3])]);
                assert_eq!(own.motion.path(0.1).0, [4., 0., 0.]);
                assert_eq!(other.motion.path(0.1).0, [0., 1., 3.]);
            }
        }
        publisher.publish(std::iter::empty());
    }

    static LEVEL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn mirrored_blades_do_not_borrow_the_observers_rank() {
        let _level_lock = LEVEL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let plan = clip_plan(MIRRORED_BLADES, "Mirrored Blades", MIRRORED_OVERLAY_PROGRAMS[0], 0.6);
        let cast = test_cast([0.; 3], [3., 0., 0.], "1hs_MirroredBlades_A1", 0.3);
        let count = |owner| MIRRORED_BLADES_FX.spawn_for(&plan, &cast, owner).unwrap().unwrap().len();
        let previous = crate::classfx::war_cry_presentation::local_level(MIRRORED_BLADES);
        crate::world_frame::note_local_skill_level(MIRRORED_BLADES, Some(15));
        let local = count(CastOwner::Local(8));
        let remote = count(CastOwner::Peer(9, None));
        let ranks = [1, 4, 5, 10, 14, 15, 20].map(|level| count(CastOwner::Peer(9, Some(level))));
        let echo = clip_plan(ECHOING_STRIKE, "Echoing Strike", "", 0.8);
        let fan = |owner| ECHOING_STRIKE_FX.spawn_for(&echo, &cast, owner).unwrap().unwrap().len();
        let hard = ECHO_SYNERGY.load(Ordering::Relaxed);
        crate::world_frame::note_echo_synergy(Some(10));
        let after_echo = count(CastOwner::Local(8));
        crate::world_frame::note_local_skill_level(MIRRORED_BLADES, Some(1));
        let after_mirror = fan(CastOwner::Local(8));
        let peer = count(CastOwner::Peer(9, Some(15)));
        let peer_fan = fan(CastOwner::Peer(9, Some(15)));
        crate::world_frame::note_echo_synergy(None);
        let unknown = fan(CastOwner::Local(8));
        crate::world_frame::note_echo_synergy(Some(hard));
        crate::world_frame::note_local_skill_level(MIRRORED_BLADES, previous);
        assert_eq!(ranks, [2, 2, 3, 4, 4, 5, 5]);
        assert_eq!((after_echo, after_mirror), (5, 3));
        assert_eq!((peer, peer_fan, unknown), (5, 1, 1));
        assert_eq!(local, 5);
        assert_eq!(remote, 2, "an unknown peer rank only supports the base overlays");
    }

    #[test]
    #[ignore = "installed Blade Warp program and one isolated sound queue"]
    fn installed_blade_warp_stops_at_its_burst_even_inside_one_tick() {
        use crate::map_particles::castapi::take_hit_events;
        let warp = skill(BLADE_WARP).unwrap();
        let plan = warp.plan(&read).unwrap();
        let timelines = json_of(&read, WARLOCK_TIMELINES).unwrap();
        let clip = "1hs_cast";
        let marker = cast::clip_release(&timelines, clip).unwrap();
        let speed = plan.speed_world_per_s;
        let tick = 1. / CLASSIC_HZ;
        let step = speed * tick;
        assert!(step > 2. && step < 4.);
        let origin = [14., 3., 20.];
        assert!(take_hit_events().is_empty());
        for owner in [CastOwner::Local(8), CastOwner::Peer(9, None)] {
            for dx in [4., speed * plan.range_s() + 2., 2.] {
                let mut input = test_cast(origin, [origin[0] + dx, origin[1], origin[2]], clip, marker.time);
                input.release = marker.clone();
                let units = warp.spawn_for(&plan, &input, owner).unwrap().unwrap();
                let [flight, burst] = units.as_slice() else { panic!("expected one flight and one arrival") };
                let distance = dx.min(speed * plan.range_s());
                let duration = (distance / speed).max(tick);
                assert_eq!(flight.delay_s, marker.time);
                assert!((flight.life_s - duration).abs() < 1e-5);
                assert!((burst.delay_s - marker.time - duration).abs() < 1e-5);
                assert_eq!(burst.anchor, [origin[0] + distance, origin[1], origin[2]]);
                let events = take_hit_events();
                let [sound] = events.as_slice() else { panic!("expected one arrival cue") };
                assert_eq!(sound.world, burst.anchor);
                assert_eq!(sound.after_cast_s, burst.delay_s);
                for t in [0., tick * 0.25, 2. / 60., duration, duration + tick] {
                    let delta = flight.motion.path(t).0;
                    let want = (speed * t).min(distance);
                    assert!((delta[0] - want).abs() < 1e-4, "{owner:?} dx={dx} t={t} displacement={delta:?}");
                    assert_eq!([delta[1], delta[2]], [0., 0.]);
                }
                if dx < step {
                    assert_eq!(flight.motion.speed_at(2. / 60.), 0.);
                }
            }
        }
    }

    #[test]
    fn warlock_blade_formulas_and_motions_match_tables() {
        // Echoing Strike calc5: Mirrored Blades base level synergy.
        assert_eq!(echo_attack_count(0), 1);
        assert_eq!(echo_attack_count(1), 1);
        assert_eq!(echo_attack_count(4), 1);
        assert_eq!(echo_attack_count(5), 2);
        assert_eq!(echo_attack_count(10), 3);
        assert_eq!(echo_attack_count(20), 5);
        assert_eq!(echo_attack_count(30), 5);

        // Cleave calc5: arc slices out of 30.
        assert_eq!(cleave_arc_slices(1), 11);
        assert_eq!(cleave_arc_slices(10), 20);
        assert_eq!(cleave_arc_slices(20), 20);

        // Mirrored Blades calc5: min(2 + lvl / 5, 5).
        assert_eq!(mirrored_attack_count(1), 2);
        assert_eq!(mirrored_attack_count(4), 2);
        assert_eq!(mirrored_attack_count(5), 3);
        assert_eq!(mirrored_attack_count(10), 4);
        assert_eq!(mirrored_attack_count(15), 5);
        assert_eq!(mirrored_attack_count(20), 5);

        // Boomerang outbound -> apex -> return to origin.
        let boom = BoomerangFlight {
            dir: [1.0, 0.0, 0.0],
            speed: 48.0,
            half_s: 0.8,
        };
        assert_eq!(boom.path(0.0), ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]));
        let (apex, apex_dir) = boom.path(0.8);
        assert!((apex[0] - 38.4).abs() < 1e-4 && apex_dir == [1.0, 0.0, 0.0]);
        let (mid_ret, ret_dir) = boom.path(1.2);
        assert!((mid_ret[0] - 19.2).abs() < 1e-4 && ret_dir == [-1.0, 0.0, 0.0]);
        let (end, _) = boom.path(1.6);
        assert!(end[0].abs() < 1e-4);
        assert_eq!(boom.speed_at(1.6), 0.0);

        // Blade Warp stops cleanly at target distance.
        let warp = WarpFlight {
            dir: [0.0, 0.0, 1.0],
            speed: 72.0,
            travel_s: 0.25,
        };
        assert!((warp.path(0.25).0[2] - 18.0).abs() < 1e-4);
        assert!((warp.path(1.0).0[2] - 18.0).abs() < 1e-4);
        assert_eq!(warp.speed_at(0.25), 0.0);

        // Clamped Blade Warp interpolates elevation along the horizontal clamp fraction.
        let clamped = warp_end_anchor([0.0, 2.0, 0.0], [40.0, 10.0, 0.0], [1.0, 0.0, 0.0], 40.0, 20.0);
        assert_eq!(clamped, [20.0, 6.0, 0.0]);
        let unclamped = warp_end_anchor([0.0, 2.0, 0.0], [10.0, 10.0, 0.0], [1.0, 0.0, 0.0], 10.0, 10.0);
        assert_eq!(unclamped, [10.0, 10.0, 0.0]);

        // Mirrored Blades release parser handles both melee AnimateMirroredAttachmentProperty and
        // ranged AnimationReleasePoint (bow/xbw).
        let melee_events: Value = serde_json::json!([
            {
                "type": "AnimateMirroredAttachmentProperty",
                "eventTimestamp": 0.333333373,
                "eventParams": [{"parameterName": "startValue", "value": 1.0}]
            }
        ]);
        let melee_rel = parse_mirrored_release(melee_events.as_array().unwrap()).unwrap();
        assert!((melee_rel.time - (1.0 / 3.0)).abs() < 1e-5);
        assert!(melee_rel.bone.is_empty());
        assert!(!melee_rel.from_release_point);

        let ranged_events: Value = serde_json::json!([
            {
                "type": "AnimateMirroredAttachmentProperty",
                "eventTimestamp": 0.0,
                "eventParams": [{"parameterName": "startValue", "value": 0.0}]
            },
            {
                "type": "AnimationReleasePoint",
                "eventTimestamp": 0.333333373,
                "eventParams": [{"parameterName": "boneName", "value": "L_weapon_attach"}]
            }
        ]);
        let ranged_rel = parse_mirrored_release(ranged_events.as_array().unwrap()).unwrap();
        assert!((ranged_rel.time - (1.0 / 3.0)).abs() < 1e-5);
        assert_eq!(ranged_rel.bone, "L_weapon_attach");
        assert!(ranged_rel.from_release_point);
        assert_eq!(parse_mirrored_release(&[]), None);
    }

    #[test]
    #[ignore = "requires installed D2R 3.4 game files (D2R_GAME_FILES)"]
    fn installed_warlock_blade_skills_plan_bind_and_spawn_original_programs() {
        let _level_lock = LEVEL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (id, expected_suffix, expects_caster) in [
            (ECHOING_STRIKE, "/vfx_soaringstrike_missile.particles", true),
            (BLADE_WARP, "/vfx_bladedance_missile.particles", true),
            (CLEAVE, "/vfx_cleavewarlock_1hs.particles", true),
            (MIRRORED_BLADES, "/fx_hit_attack_mirrored_blades_1_overlay.particles", false),
        ] {
            let k = skill(id).unwrap_or_else(|| panic!("skill {id} missing"));
            let p = k.plan(&read).unwrap_or_else(|e| panic!("plan {id}: {e}"));
            assert!(
                p.program.to_ascii_lowercase().ends_with(expected_suffix),
                "skill {id} program {} did not end with {expected_suffix}",
                p.program
            );
            assert_eq!(
                p.caster.as_ref().is_some_and(|c| c.overlay == "warlock_psychic_cast_1"),
                expects_caster,
                "caster overlay mismatch for {id}"
            );
            for row in p.all() {
                EffectProgram::bind(&read(&row.program).unwrap()).unwrap_or_else(|e| {
                    panic!("bind {} for skill {id}: {e}", row.program)
                });
            }
            if let Some(caster) = &p.caster {
                EffectProgram::bind(&read(&caster.program).unwrap()).unwrap();
            }
        }

        // Echoing Strike scales boomerang copies from Mirrored Blades level.
        let echo_skill = skill(ECHOING_STRIKE).unwrap();
        let echo_plan = echo_skill.plan(&read).unwrap();
        crate::world_frame::note_echo_synergy(Some(0));
        let e1 = echo_skill
            .spawn(&echo_plan, &test_cast([0.0; 3], [20.0, 0.0, 0.0], "1hs_cast", 0.3))
            .unwrap()
            .unwrap();
        assert_eq!(e1.len(), 1);
        assert!((e1[0].life_s - 1.6).abs() < 1e-4);
        crate::world_frame::note_echo_synergy(Some(15));
        let e4 = echo_skill
            .spawn(&echo_plan, &test_cast([0.0; 3], [20.0, 0.0, 0.0], "1hs_cast", 0.3))
            .unwrap()
            .unwrap();
        assert_eq!(e4.len(), 4);
        let cast = test_cast([0.0; 3], [20.0, 0.0, 0.0], "1hs_cast", 0.3);
        // Even the same numeric ID must not inherit the viewer's synergy on rejoin.
        for (owner, expected) in [(CastOwner::Local(8), 4), (CastOwner::Peer(8, None), 1)] {
            let blades = echo_skill.spawn_for(&echo_plan, &cast, owner).unwrap().unwrap();
            assert_eq!(blades.len(), expected);
        }
        crate::world_frame::note_echo_synergy(None);

        // Blade Warp spawns flight blade + arrival explosion at target.
        let warp_skill = skill(BLADE_WARP).unwrap();
        let warp_plan = warp_skill.plan(&read).unwrap();
        let wu = warp_skill
            .spawn(&warp_plan, &test_cast([0.0; 3], [18.0, 0.0, 0.0], "1hs_cast", 0.3))
            .unwrap()
            .unwrap();
        assert_eq!(wu.len(), 2);
        assert!(wu[0].program.to_ascii_lowercase().ends_with("/vfx_bladedance_missile.particles"));
        assert!(wu[1].program.to_ascii_lowercase().ends_with("/vfx_bladedance_spawn.particles"));
        assert_eq!(wu[1].anchor, [18.0, 0.0, 0.0]);
        assert!((wu[1].delay_s - (wu[0].delay_s + wu[0].life_s)).abs() < 1e-4);

        // Cleave picks each weapon family's SpawnVFX sweep program and timing.
        let cleave_skill = skill(CLEAVE).unwrap();
        let cleave_plan = cleave_skill.plan(&read).unwrap();
        assert_eq!(cleave_plan.subs.len(), 5);
        for (clip, suffix, expected_time) in [
            ("1hs_skill4_A1", "/vfx_cleavewarlock_1hs.particles", 0.26),
            ("1hs_skill4_A2", "/vfx_cleavewarlock_1hs_left_to_right.particles", 0.27),
            ("2hs_skill4_A1", "/vfx_cleavewarlock_2hs.particles", 0.216),
            ("stf_skill4_A1", "/vfx_cleavewarlock_stf.particles", 0.25),
        ] {
            let (rel, _) = release(CLEAVE, clip, 0.7).unwrap();
            assert!((rel.time - expected_time).abs() < 1e-4, "{clip}");
            let cu = cleave_skill
                .spawn(&cleave_plan, &test_cast([0.0; 3], [5.0, 0.0, 0.0], clip, rel.time))
                .unwrap()
                .unwrap();
            assert_eq!(cu.len(), 1);
            assert!(cu[0].program.to_ascii_lowercase().ends_with(suffix), "{clip}: {}", cu[0].program);
        }

        // Mirrored Blades scales strike overlays 2..=5 and provides melee and ranged release timing.
        let mb_skill = skill(MIRRORED_BLADES).unwrap();
        let mb_plan = mb_skill.plan(&read).unwrap();
        assert_eq!(mb_plan.subs.len(), 4);
        let (rel, _) = release(MIRRORED_BLADES, "1hs_MirroredBlades_A1", 0.6).unwrap();
        assert!((rel.time - (1.0 / 3.0)).abs() < 1e-3);
        for ranged_clip in ["bow_skill3_A1", "bow_skill3_A2", "xbw_skill3_A1"] {
            let (ranged_rel, _) = release(MIRRORED_BLADES, ranged_clip, 0.8333).unwrap();
            assert!((ranged_rel.time - (1.0 / 3.0)).abs() < 1e-3, "{ranged_clip}");
            assert_eq!(ranged_rel.bone, "L_weapon_attach", "{ranged_clip}");
        }
        crate::classfx::war_cry_presentation::note_local_level(MIRRORED_BLADES, Some(1));
        let m2 = mb_skill
            .spawn(&mb_plan, &test_cast([0.0; 3], [3.0, 0.0, 0.0], "1hs_MirroredBlades_A1", rel.time))
            .unwrap()
            .unwrap();
        assert_eq!(m2.len(), 2);
        crate::classfx::war_cry_presentation::note_local_level(MIRRORED_BLADES, Some(15));
        let m5 = mb_skill
            .spawn(&mb_plan, &test_cast([0.0; 3], [3.0, 0.0, 0.0], "1hs_MirroredBlades_A1", rel.time))
            .unwrap()
            .unwrap();
        assert_eq!(m5.len(), 5);
        crate::classfx::war_cry_presentation::note_local_level(MIRRORED_BLADES, None);
    }
}
