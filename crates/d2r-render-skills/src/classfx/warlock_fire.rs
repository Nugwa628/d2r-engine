//! Fire Warlock skills from installed D2R 3.4 tables, missile definitions, and original particle programs:
//! - Blood Boil (380, `cltdofunc 105`, `srvdofunc 160`): `bloodboilexplode` (719) burst at each confirmed detonation in connected play.
//! - Ring of Fire (394, `cltdofunc 99`, `srvdofunc 154`): 16/32 decelerating `ringoffire` (689) missiles and terminal
//!   `ringoffireexplode` (730) bursts around the caster.
//! - Sigil: Rancor (396, `cltdofunc 101`, `srvdofunc 157`): `sigilrancorsmall`/`medium`/`large` (700/687/703 ->
//!   `seal_rancor`) placed at the cast target, replacing any earlier running sigil (`calc3 = 1`).
//! - Flame Wave (398, `cltdofunc 100`, `srvdofunc 156`): symmetric unveiling wall (`flamewaveunveiling` 708 ->
//!   `flamewave` 690, half-width `dm12` = 4..7, hold delay `par3` = 17 frames) and lingering ground fire trail
//!   (`flamewavelingerfire` 716).
//! - Apocalypse (401, `cltprgfunc1 91`, `srvdofunc 123`): stationary target pentagram (`apocalypse` 722 ->
//!   `apocalypse_missile`, `Range = par1 = 50` frames); per-target ground crack eruptions (`apocalypse` overlay 296 ->
//!   `vfx_chaos_apocalypse.particles`) arrive separately through S2C 0x11 when the server timer expires.
//!
//! Server owns hits, damage, resistance penalties, and mana. Off switch: `D2R_WARLOCK_FIRE=0`.

use super::{int, json_of, tsv_rows, Read};
#[cfg(not(test))]
use crate::map_external_units::with_external_units;
#[cfg(test)]
use tests::with_external_units;
use crate::map_particles::cast::{
    self, Creation, MissilePlan, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT,
};
use crate::map_particles::castapi::castoverlay::{overlay_program, OVERLAY_TXT};
use crate::map_particles::castapi::diabclip::clip_plan;
use crate::map_particles::castapi::firewall::{range_expr, source_program, WORLD_PER_SUBTILE};
use crate::map_particles::castapi::meteor_indicator::{root_rotation, Root};
use crate::map_particles::castapi::{unit_sub, CastInput, CastOwner, CastSkill, EffectMotion, EffectUnit, Fixed};
use crate::map_particles::diablo::{ring_dir, CLASSIC_HZ, RING_X};
use crate::map_units::UnitMode;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

pub const BLOOD_BOIL: u32 = 380;
pub const RING_OF_FIRE: u32 = 394;
pub const SIGIL_RANCOR: u32 = 396;
pub const FLAME_WAVE: u32 = 398;
pub const APOCALYPSE: u32 = 401;

const OFF_ENV: &str = "D2R_WARLOCK_FIRE";
const ROOT: [f32; 4] = [0.0, 0.3826834, 0.0, 0.9238795];
const MISSILE_RADIUS_ATTR: &str = "__a_MissileRadius";
const WARLOCK_DEMONS: [&str; 3] = ["wargoatman", "warbighead", "warputriddefiler"];

static BLOOD_BOIL_FX: BloodBoilFx = BloodBoilFx;
static RING_OF_FIRE_FX: RingOfFireFx = RingOfFireFx;
static SIGIL_RANCOR_FX: SigilRancorFx = SigilRancorFx;
static FLAME_WAVE_FX: FlameWaveFx = FlameWaveFx;
static APOCALYPSE_FX: ApocalypseFx = ApocalypseFx;

#[derive(Clone, Debug)]
struct RingConfig {
    distances: Vec<f32>,
    explode: MissilePlan,
}

#[derive(Clone, Debug)]
struct WaveConfig {
    param1: i32,
    param2: i32,
    delay_frames: u32,
    period: u32,
    step: u32,
    trail_extra_frames: i32,
    trail: MissilePlan,
}

#[derive(Clone, Debug)]
struct SigilConfig {
    range_expr: String,
}

static RING_CONFIG: OnceLock<RingConfig> = OnceLock::new();
static WAVE_CONFIG: OnceLock<WaveConfig> = OnceLock::new();
static SIGIL_CONFIG: OnceLock<SigilConfig> = OnceLock::new();

pub(crate) fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

pub(crate) fn skill(id: u32) -> Option<&'static dyn CastSkill> {
    if !on() {
        return None;
    }
    match id {
        BLOOD_BOIL => Some(&BLOOD_BOIL_FX),
        RING_OF_FIRE => Some(&RING_OF_FIRE_FX),
        SIGIL_RANCOR => Some(&SIGIL_RANCOR_FX),
        FLAME_WAVE => Some(&FLAME_WAVE_FX),
        APOCALYPSE => Some(&APOCALYPSE_FX),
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

fn local_level(skill_id: u32) -> i32 {
    i32::from(super::war_cry_presentation::local_level(skill_id).unwrap_or(1).max(1))
}

/// D2 diminishing-returns formula `dm(lvl, a, b) = a + (b - a) * ((110 * lvl) / (lvl + 6)) / 100`.
pub(crate) fn dm(level: i32, a: i32, b: i32) -> i32 {
    let lvl = level.max(1);
    a + (b - a) * ((110 * lvl) / (lvl + 6)) / 100
}

/// Ring of Fire missile count from installed `calc2 = ((lvl>=10)?32:16)`.
pub(crate) fn ring_missile_count(level: i32) -> usize {
    if level >= 10 { 32 } else { 16 }
}

/// Apocalypse pentagram radius in subtiles from installed `aurarangecalc` (13 / 15 / 17 at ranks 1-9 / 10-19 / 20+).
pub(crate) fn apocalypse_radius(level: i32) -> i32 {
    if level >= 20 {
        17
    } else if level >= 10 {
        15
    } else {
        13
    }
}

/// Apocalypse `__a_MissileRadius` host float (2 * R in particle space -> 26 / 30 / 34).
pub(crate) fn apocalypse_missile_radius(level: i32) -> f32 {
    (apocalypse_radius(level) * 2) as f32
}

#[derive(Clone, Copy, Debug)]
struct ApocalypseMotion {
    root: Root,
    missile_radius: f32,
}

impl EffectMotion for ApocalypseMotion {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        self.root.path(t)
    }

    fn speed_at(&self, t: f32) -> f32 {
        self.root.speed_at(t)
    }

    fn rotation_at(&self, t: f32) -> Option<[f32; 4]> {
        self.root.rotation_at(t)
    }

    fn host_float_at(&self, _t: f32) -> Option<(&'static str, f32)> {
        Some((MISSILE_RADIUS_ATTR, self.missile_radius))
    }

    fn tick_cull_safe(&self) -> bool {
        self.root.tick_cull_safe()
    }
}

/// Decelerating straight flight interpolated across 25 Hz classic step distances.
#[derive(Clone, Debug)]
struct AccelFlight {
    dir: [f32; 3],
    distances: Arc<[f32]>,
    range_s: f32,
}

impl AccelFlight {
    fn sample_distance(&self, t: f32) -> f32 {
        if self.distances.is_empty() {
            return 0.0;
        }
        if self.distances.len() == 1 {
            return self.distances[0];
        }
        let x = t.clamp(0.0, self.range_s) * CLASSIC_HZ;
        let i = (x.floor() as usize).min(self.distances.len() - 2);
        let frac = (x - i as f32).clamp(0.0, 1.0);
        self.distances[i] + (self.distances[i + 1] - self.distances[i]) * frac
    }
}

impl EffectMotion for AccelFlight {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let d = self.sample_distance(t);
        (self.dir.map(|c| c * d), self.dir)
    }

    fn speed_at(&self, t: f32) -> f32 {
        if t < 0.0 || t >= self.range_s || self.distances.len() < 2 {
            return 0.0;
        }
        let i = ((t * CLASSIC_HZ).floor() as usize).min(self.distances.len() - 2);
        ((self.distances[i + 1] - self.distances[i]) * CLASSIC_HZ).max(0.0)
    }
}

/// Flame Wave segment motion: holds at the unveiled wall offset for `hold_s`, then advances at `speed` for `travel_s`.
#[derive(Clone, Copy, Debug)]
struct DelayedStraight {
    dir: [f32; 3],
    hold_s: f32,
    speed: f32,
    travel_s: f32,
}

impl EffectMotion for DelayedStraight {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let move_t = (t - self.hold_s).clamp(0.0, self.travel_s);
        (self.dir.map(|c| c * self.speed * move_t), self.dir)
    }

    fn speed_at(&self, t: f32) -> f32 {
        if t >= self.hold_s && t < self.hold_s + self.travel_s {
            self.speed
        } else {
            0.0
        }
    }
}

struct RingOfFireFx;

impl CastSkill for RingOfFireFx {
    fn id(&self) -> u32 {
        RING_OF_FIRE
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 394 Ring of Fire (cltdofunc=99, srvdofunc=154, calc2=((lvl>=10)?32:16))",
            "installed missiles.txt 689 ringoffire (Vel=25, Accel=-1000, Range=11, AlwaysExplode=1) & 730 ringoffireexplode",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skill_row(&skills, RING_OF_FIRE)?;
        if int(s, "cltdofunc") != Some(99) || int(s, "srvdofunc") != Some(154) {
            return Err("unsupported Ring of Fire skill functions".into());
        }
        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let map = json_of(read, MISSILES_JSON)?;
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);

        let m_name = s
            .get("cltmissilea")
            .filter(|v| !v.is_empty())
            .ok_or("missing Ring of Fire cltmissilea")?;
        let m = missile_row(&missiles, m_name)?;
        let mut plan = cast::missile_unit_plan(read, &map, m, RING_OF_FIRE, "Ring of Fire", Creation::Ring, 0)?;

        let explode_name = m
            .get("ExplosionMissile")
            .filter(|v| !v.is_empty())
            .ok_or("missing Ring of Fire ExplosionMissile")?;
        let explode = cast::explosion_plan(read, &map, &missiles, explode_name, RING_OF_FIRE, "Ring of Fire")?;
        let distances = cast::tick_distances(&plan);
        if distances.len() < 2 {
            return Err("Ring of Fire decelerating distance table empty".into());
        }
        let _ = RING_CONFIG.set(RingConfig {
            distances,
            explode: explode.clone(),
        });
        plan.subs.push(unit_sub(explode));
        attach_caster(read, &mut plan, s, &overlays);
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.origin.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Ring of Fire origin".into()));
        }
        let Some(cfg) = RING_CONFIG.get() else {
            return Some(Err("Ring of Fire config not loaded".into()));
        };
        let level = local_level(RING_OF_FIRE);
        let count = ring_missile_count(level);
        let stride = (RING_X.len() / count).max(1);
        let release_s = cast.release.time.max(0.0);
        let range_s = plan.range_s();
        let distances: Arc<[f32]> = Arc::from(cfg.distances.as_slice());
        let end_dist = *cfg.distances.last().unwrap_or(&0.0);
        let track = plan.track_transition.zip(cast.release_rel);

        let mut units = Vec::with_capacity(count * 2);
        for i in (0..RING_X.len()).step_by(stride) {
            let dir = ring_dir(i);
            let motion = Arc::new(AccelFlight {
                dir,
                distances: Arc::clone(&distances),
                range_s,
            });
            units.push(EffectUnit {
                missile: None,
                program: plan.program.clone(),
                anchor: cast.origin,
                delay_s: release_s,
                life_s: range_s,
                offset: plan.offset,
                track,
                missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                motion,
                running_for_life: false,
                hide_at_end: false,
                light: true,
                label: "Ring of Fire missile".into(),
                host_ints: Vec::new(),
                seed: None,
                policies: vec!["skills.txt 394 Ring of Fire radial ring (presentation only; server owns hits)".into()],
                model_missile: false,
            });

            // Terminal ExplosionMissile (`ringoffireexplode`, AlwaysExplode=1) at end of flight.
            let end_anchor = [
                cast.origin[0] + dir[0] * end_dist,
                cast.origin[1],
                cast.origin[2] + dir[2] * end_dist,
            ];
            units.push(EffectUnit {
                missile: None,
                program: cfg.explode.program.clone(),
                anchor: end_anchor,
                delay_s: release_s + range_s,
                life_s: cfg.explode.range_s(),
                offset: cfg.explode.offset,
                track: None,
                missile_frames: Some((cfg.explode.range_frames, CLASSIC_HZ)),
                motion: Arc::new(Fixed { dir }),
                running_for_life: true,
                hide_at_end: false,
                light: true,
                label: "Ring of Fire explode".into(),
                host_ints: Vec::new(),
                seed: None,
                policies: Vec::new(),
                model_missile: false,
            });
        }
        Some(Ok(units))
    }
}

struct FlameWaveFx;

impl CastSkill for FlameWaveFx {
    fn id(&self) -> u32 {
        FLAME_WAVE
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 398 Flame Wave (cltdofunc=100, srvdofunc=156, calc1=dm12, calc2=par3=17)",
            "installed missiles.txt 708 flamewaveunveiling -> 690 flamewave -> 716 flamewavelingerfire",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skill_row(&skills, FLAME_WAVE)?;
        if int(s, "cltdofunc") != Some(100) || int(s, "srvdofunc") != Some(156) {
            return Err("unsupported Flame Wave skill functions".into());
        }
        let param1 = int(s, "Param1").filter(|&v| v > 0).ok_or("missing Flame Wave Param1")?;
        let param2 = int(s, "Param2").filter(|&v| v >= param1).ok_or("missing Flame Wave Param2")?;
        let delay_frames = int(s, "Param3").filter(|&v| v > 0).ok_or("missing Flame Wave Param3")? as u32;

        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let map = json_of(read, MISSILES_JSON)?;
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);

        let unveil_name = s
            .get("cltmissilea")
            .filter(|v| !v.is_empty())
            .ok_or("missing Flame Wave cltmissilea")?;
        let unveil = missile_row(&missiles, unveil_name)?;
        let period = int(unveil, "Param1").filter(|&v| v > 0).ok_or("missing flamewaveunveiling Param1")? as u32;
        let step = int(unveil, "Param2").filter(|&v| v > 0).ok_or("missing flamewaveunveiling Param2")? as u32;
        let wall_name = unveil
            .get("CltSubMissile1")
            .filter(|v| !v.is_empty())
            .ok_or("missing flamewaveunveiling CltSubMissile1")?;
        let wall = missile_row(&missiles, wall_name)?;
        let trail_extra_frames = int(wall, "Param2").unwrap_or(68).max(0);
        let trail_name = wall
            .get("CltSubMissile2")
            .filter(|v| !v.is_empty())
            .ok_or("missing flamewave CltSubMissile2")?;

        let mut plan = cast::missile_unit_plan(read, &map, wall, FLAME_WAVE, "Flame Wave", Creation::Single, 0)?;
        let mut trail = cast::explosion_plan(read, &map, &missiles, trail_name, FLAME_WAVE, "Flame Wave")?;
        let base_trail_range = int(missile_row(&missiles, trail_name)?, "Range").unwrap_or(7).max(1);
        trail.range_frames = (base_trail_range + trail_extra_frames) as f32;

        let _ = WAVE_CONFIG.set(WaveConfig {
            param1,
            param2,
            delay_frames,
            period,
            step,
            trail_extra_frames,
            trail: trail.clone(),
        });
        plan.subs.push(unit_sub(trail));
        attach_caster(read, &mut plan, s, &overlays);
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.origin.into_iter().all(f32::is_finite) || !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Flame Wave coordinates".into()));
        }
        let Some(cfg) = WAVE_CONFIG.get() else {
            return Some(Err("Flame Wave config not loaded".into()));
        };
        let dx = cast.target[0] - cast.origin[0];
        let dz = cast.target[2] - cast.origin[2];
        let len = dx.hypot(dz);
        let dir = if len > 1e-4 {
            [dx / len, 0.0, dz / len]
        } else {
            cast.facing
        };
        let perp = [-dir[2], 0.0, dir[0]];

        let level = local_level(FLAME_WAVE);
        let half_width = dm(level, cfg.param1, cfg.param2).clamp(1, 12);
        let release_s = cast.release.time.max(0.0);
        let travel_s = plan.range_s();
        let speed = plan.speed_world_per_s;
        let trail_life_s = cfg.trail.range_s();
        let trail_frames = cfg.trail.range_frames;

        let mut offsets: Vec<(i32, u32)> = Vec::with_capacity((half_width * 2 + 1) as usize);
        offsets.push((0, 0));
        for dist in 1..=half_width {
            let unveil_frame = ((dist as u32 - 1) / cfg.step) * cfg.period;
            offsets.push((-dist, unveil_frame));
            offsets.push((dist, unveil_frame));
        }

        // Sample ground trail fires behind the moving wall on center and every second column so the blazing
        // carpet stays dense while keeping total unit count moderate.
        let trail_steps: [u32; 5] = [4, 12, 20, 28, 36];
        let mut units = Vec::with_capacity(offsets.len() * (1 + trail_steps.len()));

        for (offset, unveil_frame) in offsets {
            let anchor = [
                cast.origin[0] + perp[0] * (offset as f32 * WORLD_PER_SUBTILE),
                cast.origin[1],
                cast.origin[2] + perp[2] * (offset as f32 * WORLD_PER_SUBTILE),
            ];
            let hold_frames = cfg.delay_frames.saturating_sub(unveil_frame + 1);
            let hold_s = hold_frames as f32 / CLASSIC_HZ;
            let start_s = release_s + unveil_frame as f32 / CLASSIC_HZ;
            let life_s = hold_s + travel_s;
            units.push(EffectUnit {
                missile: None,
                program: plan.program.clone(),
                anchor,
                delay_s: start_s,
                life_s,
                offset: plan.offset,
                track: None,
                missile_frames: Some((plan.range_frames + hold_frames as f32, CLASSIC_HZ)),
                motion: Arc::new(DelayedStraight {
                    dir,
                    hold_s,
                    speed,
                    travel_s,
                }),
                running_for_life: false,
                hide_at_end: false,
                light: true,
                label: "Flame Wave wall".into(),
                host_ints: Vec::new(),
                seed: None,
                policies: vec!["skills.txt 398 Flame Wave unveiling wall (presentation only; server owns hits)".into()],
                model_missile: false,
            });

            if offset.unsigned_abs() % 2 == 0 {
                let move_start_s = start_s + hold_s;
                for frame in trail_steps {
                    let t = frame as f32 / CLASSIC_HZ;
                    if t >= travel_s {
                        continue;
                    }
                    let dist = speed * t;
                    let trail_anchor = [anchor[0] + dir[0] * dist, anchor[1], anchor[2] + dir[2] * dist];
                    units.push(EffectUnit {
                        missile: None,
                        program: cfg.trail.program.clone(),
                        anchor: trail_anchor,
                        delay_s: move_start_s + t,
                        life_s: trail_life_s,
                        offset: cfg.trail.offset,
                        track: None,
                        missile_frames: Some((trail_frames, CLASSIC_HZ)),
                        motion: Arc::new(Fixed { dir }),
                        running_for_life: true,
                        hide_at_end: false,
                        light: false,
                        label: "Flame Wave trail".into(),
                        host_ints: Vec::new(),
                        seed: None,
                        policies: Vec::new(),
                        model_missile: false,
                    });
                }
            }
        }
        Some(Ok(units))
    }
}

struct ApocalypseFx;

impl CastSkill for ApocalypseFx {
    fn id(&self) -> u32 {
        APOCALYPSE
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 401 Apocalypse (cltprgfunc1=91, srvdofunc=123, cltmissilea=apocalypse, srvoverlay=apocalypse)",
            "installed missiles.txt 722 apocalypse (Range=par1=50, TravelSound=Warlock_Skill_Apocalypse_01) -> apocalypse_missile.json",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skill_row(&skills, APOCALYPSE)?;
        if int(s, "srvdofunc") != Some(123) || int(s, "cltprgfunc1") != Some(91) {
            return Err("unsupported Apocalypse skill functions".into());
        }
        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let map = json_of(read, MISSILES_JSON)?;
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);

        let m_name = s
            .get("cltmissilea")
            .filter(|v| !v.is_empty())
            .ok_or("missing Apocalypse cltmissilea")?;
        let m = missile_row(&missiles, m_name)?;
        let frames = int(m, "Param1").filter(|&v| v > 0).ok_or("missing Apocalypse Param1 range")?;
        let mut plan = cast::explosion_plan(read, &map, &missiles, m_name, APOCALYPSE, "Apocalypse")?;
        let def = json_of(read, &format!("data/hd/missiles/{}.json", plan.entity))?;
        let (program, offset, hard_kill) = overlay_program(&def, &plan.entity)?;
        if program != plan.program || offset != plan.offset || hard_kill || root_rotation(&def) != Some(ROOT) {
            return Err("unexpected Apocalypse pentagram HD definition".into());
        }
        plan.range_frames = frames as f32;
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
        if !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Apocalypse target".into()));
        }
        let level = match owner {
            CastOwner::Peer(_, level) => level.map(i32::from).unwrap_or(1).max(1),
            CastOwner::Local(_) | CastOwner::Avatar => local_level(APOCALYPSE),
        };
        let release_s = cast.release.time.max(0.0);
        let unit = EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: cast.target,
            delay_s: release_s,
            life_s: plan.range_s(),
            offset: plan.offset,
            track: None,
            missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            motion: Arc::new(ApocalypseMotion {
                root: Root {
                    dir: [0.0, 0.0, 1.0],
                    q: Some(ROOT),
                },
                missile_radius: apocalypse_missile_radius(level),
            }),
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label: "Apocalypse pentagram".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: vec!["skills.txt 401 Apocalypse target pentagram (per-target crack eruptions arrive via S2C 0x11 overlay 296)".into()],
            model_missile: false,
        };
        Some(Ok(vec![unit]))
    }
}

struct SigilRancorFx;

impl CastSkill for SigilRancorFx {
    fn id(&self) -> u32 {
        SIGIL_RANCOR
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 396 Sigil Rancor (cltdofunc=101, srvdofunc=157, calc3=1 missile limit)",
            "installed missiles.txt 700/687/703 sigilrancor{small,medium,large} -> seal_rancor.json",
        ]
    }

    fn replaces_running(&self) -> Option<&'static str> {
        Some("skills.txt 396 calc3 = 1 active Sigil: Rancor limit")
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skill_row(&skills, SIGIL_RANCOR)?;
        if int(s, "cltdofunc") != Some(101) || int(s, "srvdofunc") != Some(157) {
            return Err("unsupported Sigil: Rancor skill functions".into());
        }
        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let map = json_of(read, MISSILES_JSON)?;
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);

        let m_name = s
            .get("cltmissilea")
            .filter(|v| !v.is_empty())
            .ok_or("missing Sigil: Rancor cltmissilea")?;
        let m = missile_row(&missiles, m_name)?;
        let range = m.get("Range").map(String::as_str).unwrap_or("");
        let sample_frames = range_expr(range, 20)?;
        let (entity, program, offset) = source_program(read, &map, m_name, "")?;
        let def = json_of(read, &format!("data/hd/missiles/{entity}.json"))?;
        let (src, pos, hard_kill) = overlay_program(&def, &entity)?;
        if src != program || pos != offset || hard_kill || root_rotation(&def) != Some(ROOT) {
            return Err("unexpected Sigil: Rancor HD definition".into());
        }
        let _ = SIGIL_CONFIG.set(SigilConfig {
            range_expr: range.to_owned(),
        });
        let mut plan = clip_plan(SIGIL_RANCOR, "Sigil Rancor", &program, sample_frames as f32 / CLASSIC_HZ);
        plan.missile = m_name.clone();
        plan.entity = entity;
        plan.offset = offset;
        plan.range_frames = sample_frames as f32;
        attach_caster(read, &mut plan, s, &overlays);
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Sigil: Rancor target".into()));
        }
        let level = local_level(SIGIL_RANCOR);
        let frames = SIGIL_CONFIG
            .get()
            .and_then(|cfg| range_expr(&cfg.range_expr, level).ok())
            .unwrap_or(100 + level * 25)
            .max(1) as f32;
        let life_s = frames / CLASSIC_HZ;
        let unit = EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: cast.target,
            delay_s: cast.release.time.max(0.0),
            life_s,
            offset: plan.offset,
            track: None,
            missile_frames: Some((frames, CLASSIC_HZ)),
            motion: Arc::new(Root {
                dir: [0.0, 0.0, 1.0],
                q: Some(ROOT),
            }),
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label: "Sigil: Rancor ground decal".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: vec!["skills.txt 396 Sigil Rancor placement (presentation only; server owns curse pulses)".into()],
            model_missile: false,
        };
        Some(Ok(vec![unit]))
    }
}

fn is_warlock_demon_monstats(monstats: &str) -> bool {
    WARLOCK_DEMONS.iter().any(|k| monstats.eq_ignore_ascii_case(k))
}

struct BloodBoilFx;

impl CastSkill for BloodBoilFx {
    fn id(&self) -> u32 {
        BLOOD_BOIL
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 380 Blood Boil (cltdofunc=105, srvdofunc=160, pettype=demon, cltmissilea=bloodboilexplode)",
            "installed missiles.txt 719 bloodboilexplode (Range=16, TravelSound=Warlock_Skill_Blood_Boil_03) -> bloodboilexplode.json",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skill_row(&skills, BLOOD_BOIL)?;
        if int(s, "cltdofunc") != Some(105) || int(s, "srvdofunc") != Some(160) {
            return Err("unsupported Blood Boil skill functions".into());
        }
        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let map = json_of(read, MISSILES_JSON)?;
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);

        let m_name = s
            .get("cltmissilea")
            .filter(|v| !v.is_empty())
            .ok_or("missing Blood Boil cltmissilea")?;
        let mut plan = cast::explosion_plan(read, &map, &missiles, m_name, BLOOD_BOIL, "Blood Boil")?;
        let def = json_of(read, &format!("data/hd/missiles/{}.json", plan.entity))?;
        let (program, offset, hard_kill) = overlay_program(&def, &plan.entity)?;
        if program != plan.program || offset != plan.offset || hard_kill || root_rotation(&def) != Some(ROOT) {
            return Err("unexpected Blood Boil HD definition".into());
        }
        attach_caster(read, &mut plan, s, &overlays);
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        let release_s = cast.release.time.max(0.0);
        let demon_positions: Vec<[f32; 3]> = with_external_units(|store| {
            store
                .iter()
                .filter_map(|(_, u)| {
                    if matches!(u.mode, UnitMode::Death | UnitMode::Dead) {
                        return None;
                    }
                    let is_demon = is_warlock_demon_monstats(&u.monstats);
                    (is_demon && u.pos.into_iter().all(f32::is_finite)).then_some(u.pos)
                })
                .collect()
        });
        Some(Ok(demon_positions.into_iter().map(|pos| blood_boil_unit(plan, pos, release_s)).collect()))
    }

    fn spawn_for(&self, plan: &MissilePlan, cast: &CastInput, owner: CastOwner) -> Option<Result<Vec<EffectUnit>, String>> {
        match owner {
            CastOwner::Avatar => self.spawn(plan, cast),
            // A cast starts the overlay. Only a confirmed detonation identifies a victim.
            CastOwner::Local(_) | CastOwner::Peer(..) => Some(Ok(Vec::new())),
        }
    }
}

/// A confirmed detonation has already reached its release frame.
pub(crate) fn confirmed_blood_boil(plan: &MissilePlan, target: [f32; 3]) -> Result<EffectUnit, String> {
    if plan.skill != BLOOD_BOIL
        || plan.missile != "bloodboilexplode"
        || plan.program != "data/hd/vfx/particles/missiles/blood_boil/vfx_blood_boil.particles"
        || plan.range_frames != 16.0
        || !plan.offset.into_iter().chain(target).all(f32::is_finite)
    {
        return Err("invalid Blood Boil detonation plan or target".into());
    }
    Ok(blood_boil_unit(plan, target, 0.0))
}

fn blood_boil_unit(plan: &MissilePlan, target: [f32; 3], delay_s: f32) -> EffectUnit {
    EffectUnit {
        missile: None,
        program: plan.program.clone(),
        anchor: target,
        delay_s,
        life_s: plan.range_s(),
        offset: plan.offset,
        track: None,
        missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
        motion: Arc::new(Root {
            dir: [0.0, 0.0, 1.0],
            q: Some(ROOT),
        }),
        running_for_life: true,
        hide_at_end: false,
        light: true,
        label: "Blood Boil explosion".into(),
        host_ints: Vec::new(),
        seed: None,
        policies: vec!["skills.txt 380 Blood Boil detonation at summoned demons (presentation only; server owns damage)".into()],
        model_missile: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::cast::Release;
    use crate::map_particles::cast_decals::{routed, Scope};
    use d2r_particles::pvm::EffectProgram;

    use crate::map_external_units::{ExternalUnit, ExternalUnits};
    use crate::map_particles::castapi::CastOwner;

    std::thread_local! {
        static STAGED: std::cell::RefCell<Option<ExternalUnits>> = const { std::cell::RefCell::new(None) };
    }

    // Only this test thread overrides the lookup. Never install test units into the scene.
    pub(super) fn with_external_units<R>(f: impl FnOnce(&mut ExternalUnits) -> R) -> R {
        STAGED.with(|slot| match slot.borrow_mut().as_mut() {
            Some(store) => f(store),
            None => crate::map_external_units::with_external_units(f),
        })
    }

    #[test]
    #[ignore = "requires installed D2R 3.4 game files (D2R_GAME_FILES)"]
    fn installed_blood_boil_connected_cast_waits_for_detonations() {
        let skill = skill(BLOOD_BOIL).unwrap();
        let plan = skill.plan(&read).unwrap();
        assert_eq!(plan.missile, "bloodboilexplode");
        assert_eq!(plan.range_frames, 16.0);
        let rows = tsv_rows(&read(MISSILES_TXT).unwrap());
        let row = missile_row(&rows, &plan.missile).unwrap();
        assert_eq!(int(row, "*ID"), Some(719));
        assert_eq!(row.get("TravelSound").unwrap(), "Warlock_Skill_Blood_Boil_03");
        let overlay = plan.caster.as_ref().unwrap();
        assert_eq!(overlay.overlay, "warlock_fire_cast_1");
        EffectProgram::bind(&read(&overlay.program).unwrap()).unwrap();
        EffectProgram::bind(&read(&plan.program).unwrap()).unwrap();
        let cast = test_cast([10.0, 0.0, 12.0], [20.0, 0.0, 22.0]);
        let mut staged = ExternalUnits::default();
        for (i, (kind, mode)) in [
            ("wargoatman", UnitMode::Neutral),
            ("warbighead", UnitMode::Walk),
            ("warputriddefiler", UnitMode::Dead),
            ("fallen1", UnitMode::Neutral),
        ].into_iter().enumerate() {
            assert!(staged.set(i as u64 + 1, ExternalUnit {
                monstats: kind.into(),
                pos: [30.0 + i as f32, 1.0, 40.0],
                facing: Some(0.0),
                mode,
                clip_t: 0.0,
                life: 1.0,
                rh: None,
                sh: None,
                ghostly_mode: None,
                parts: None,
                color_shift: None,
            }));
        }
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                STAGED.with(|slot| slot.replace(None));
            }
        }
        let _reset = Reset;
        STAGED.with(|slot| assert!(slot.replace(Some(staged)).is_none()));
        let spawn = |owner| skill.spawn_for(&plan, &cast, owner).expect("custom dispatch").unwrap();
        let avatar = spawn(CastOwner::Avatar);
        assert_eq!(avatar.len(), 2);
        assert_eq!(avatar[0].anchor, [30.0, 1.0, 40.0]);
        assert_eq!(avatar[1].anchor, [31.0, 1.0, 40.0]);
        assert!(avatar.iter().all(|u| u.delay_s == cast.release.time && u.program == plan.program));
        let counts = [CastOwner::Local(7), CastOwner::Peer(8, None), CastOwner::Peer(9, Some(4))]
            .map(|owner| spawn(owner).len());
        assert_eq!(counts, [0, 0, 0], "only a confirmed detonation may explode in a connected world");
    }

    fn read(path: &str) -> Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require()
            .read(path)
            .map_err(|e| e.to_string())
    }

    fn test_cast(origin: [f32; 3], target: [f32; 3]) -> CastInput {
        CastInput {
            origin,
            target,
            facing: [0.0, 0.0, 1.0],
            clip: "hth_cast".into(),
            clip_s: 0.6,
            release: Release {
                time: 0.3,
                bone: String::new(),
                offset: [0.0; 3],
            },
            release_rel: None,
            caster: None,
            grid: None,
        }
    }

    #[test]
    #[ignore = "requires installed D2R 3.4 game files (D2R_GAME_FILES)"]
    fn installed_blood_boil_confirmation_is_one_stationary_original_missile() {
        let plan = skill(BLOOD_BOIL).unwrap().plan(&read).unwrap();
        let target = [17.25, -2.0, 43.5];
        let u = confirmed_blood_boil(&plan, target).unwrap();
        assert_eq!(u.program, plan.program);
        assert_eq!(u.anchor, target);
        assert_eq!(u.delay_s, 0.0);
        assert_eq!(u.life_s, 16.0 / CLASSIC_HZ);
        assert_eq!(u.missile_frames, Some((16.0, CLASSIC_HZ)));
        assert_eq!(u.offset, plan.offset);
        assert!(u.track.is_none() && u.running_for_life && !u.hide_at_end && u.light);
        assert!(u.seed.is_none() && u.host_ints.is_empty());
        for t in [0.0, u.life_s] {
            assert_eq!(u.motion.path(t), ([0.0; 3], [0.0, 0.0, 1.0]));
            assert_eq!(u.motion.speed_at(t), 0.0);
            assert_eq!(u.motion.rotation_at(t), Some(ROOT));
        }
        for bad in [[f32::NAN, 1.0, 2.0], [1.0, f32::INFINITY, 2.0], [1.0, 2.0, f32::NEG_INFINITY]] {
            assert!(confirmed_blood_boil(&plan, bad).is_err());
        }
        let mut invalid = plan.clone();
        invalid.skill = RING_OF_FIRE;
        assert!(confirmed_blood_boil(&invalid, target).is_err());
        let mut invalid = plan.clone();
        invalid.missile.clear();
        assert!(confirmed_blood_boil(&invalid, target).is_err());
        let mut invalid = plan.clone();
        invalid.program.clear();
        assert!(confirmed_blood_boil(&invalid, target).is_err());
        let mut invalid = plan.clone();
        invalid.range_frames = 0.0;
        assert!(confirmed_blood_boil(&invalid, target).is_err());
        let mut invalid = plan;
        invalid.offset[1] = f32::NAN;
        assert!(confirmed_blood_boil(&invalid, target).is_err());
    }

    #[test]
    fn fire_warlock_level_formulas_and_motions_match_tables() {
        assert_eq!(ring_missile_count(1), 16);
        assert_eq!(ring_missile_count(9), 16);
        assert_eq!(ring_missile_count(10), 32);
        assert_eq!(ring_missile_count(20), 32);

        // Flame Wave half-width `dm12` with Param1=4, Param2=7.
        assert_eq!(dm(1, 4, 7), 4);
        assert_eq!(dm(4, 4, 7), 5);
        assert_eq!(dm(10, 4, 7), 6);
        assert_eq!(dm(20, 4, 7), 6);

        let accel = AccelFlight {
            dir: [1.0, 0.0, 0.0],
            distances: Arc::from([0.0f32, 2.0, 3.5, 4.0].as_slice()),
            range_s: 3.0 / CLASSIC_HZ,
        };
        assert_eq!(accel.path(0.0).0, [0.0, 0.0, 0.0]);
        assert!((accel.path(0.5 / CLASSIC_HZ).0[0] - 1.0).abs() < 1e-5);
        assert!((accel.path(3.0 / CLASSIC_HZ).0[0] - 4.0).abs() < 1e-5);
        assert_eq!(accel.speed_at(3.0 / CLASSIC_HZ), 0.0);

        let wave = DelayedStraight {
            dir: [0.0, 0.0, 1.0],
            hold_s: 0.64,
            speed: 56.25,
            travel_s: 1.6,
        };
        assert_eq!(wave.path(0.0).0, [0.0; 3]);
        assert_eq!(wave.path(0.64).0, [0.0; 3]);
        assert_eq!(wave.speed_at(0.3), 0.0);
        assert!((wave.speed_at(0.7) - 56.25).abs() < 1e-5);
        assert!((wave.path(1.64).0[2] - 56.25).abs() < 1e-4);

        assert!(is_warlock_demon_monstats("wargoatman"));
        assert!(is_warlock_demon_monstats("WarBigHead"));
        assert!(is_warlock_demon_monstats("warputriddefiler"));
        assert!(!is_warlock_demon_monstats("skeleton"));
        assert!(!is_warlock_demon_monstats("fallen1"));
    }

    #[test]
    fn apocalypse_missile_radius_scales_across_rank_tiers() {
        for (level, radius, attr) in [
            (0, 13, 26.0),
            (1, 13, 26.0),
            (9, 13, 26.0),
            (10, 15, 30.0),
            (19, 15, 30.0),
            (20, 17, 34.0),
            (30, 17, 34.0),
        ] {
            assert_eq!(apocalypse_radius(level), radius, "rank {level}");
            assert_eq!(apocalypse_missile_radius(level), attr, "rank {level}");
        }

        let plan = clip_plan(APOCALYPSE, "Apocalypse", "vfx_chaos_apocalypse_pentagram.particles", 2.0);
        let cast = test_cast([0.0; 3], [14.0, 1.0, 18.0]);
        let previous = crate::world_frame::local_skill_level(APOCALYPSE);
        let spawn_attr = |owner| {
            let units = APOCALYPSE_FX.spawn_for(&plan, &cast, owner).unwrap().unwrap();
            assert_eq!(units.len(), 1);
            assert_eq!(units[0].motion.rotation_at(0.0), Some(ROOT));
            units[0].motion.host_float_at(0.0)
        };

        let mut local_vals = Vec::new();
        for (lvl, expected) in [(1u8, 26.0), (10, 30.0), (20, 34.0)] {
            crate::world_frame::note_local_skill_level(APOCALYPSE, Some(lvl));
            let attr = spawn_attr(CastOwner::Local(8));
            assert_eq!(attr, Some((MISSILE_RADIUS_ATTR, expected)));
            local_vals.push(attr.unwrap().1);
        }
        assert_eq!(local_vals, vec![26.0, 30.0, 34.0]);

        // Peer casts use their own reported level and never inherit the local observer's rank.
        assert_eq!(spawn_attr(CastOwner::Peer(9, None)), Some((MISSILE_RADIUS_ATTR, 26.0)));
        assert_eq!(spawn_attr(CastOwner::Peer(9, Some(9))), Some((MISSILE_RADIUS_ATTR, 26.0)));
        assert_eq!(spawn_attr(CastOwner::Peer(9, Some(10))), Some((MISSILE_RADIUS_ATTR, 30.0)));
        assert_eq!(spawn_attr(CastOwner::Peer(9, Some(20))), Some((MISSILE_RADIUS_ATTR, 34.0)));

        crate::world_frame::note_local_skill_level(APOCALYPSE, previous);
    }

    #[test]
    #[ignore = "requires installed D2R 3.4 game files (D2R_GAME_FILES)"]
    fn installed_fire_warlock_skills_plan_bind_and_spawn_original_programs() {
        for (id, expected_prog, expects_decal) in [
            (RING_OF_FIRE, "/vfx_ringoffire_evol.particles", false),
            (FLAME_WAVE, "/vfx_chaos_flamewave_wall.particles", false),
            (APOCALYPSE, "/vfx_chaos_apocalypse_pentagram.particles", true),
            (SIGIL_RANCOR, "/vfx_seal_rancor.particles", true),
            (BLOOD_BOIL, "/vfx_blood_boil.particles", true),
        ] {
            let k = skill(id).unwrap_or_else(|| panic!("skill {id} missing"));
            let p = k.plan(&read).unwrap_or_else(|e| panic!("plan {id}: {e}"));
            assert!(
                p.program.ends_with(expected_prog),
                "skill {id} program {} did not end with {expected_prog}",
                p.program
            );
            assert!(
                p.caster.as_ref().is_some_and(|c| c.overlay == "warlock_fire_cast_1"),
                "skill {id} missing warlock_fire_cast_1 caster overlay"
            );
            assert_eq!(routed(Scope::Compared, &p.program), expects_decal, "decal routing for {id}");
            for row in p.all() {
                EffectProgram::bind(&read(&row.program).unwrap()).unwrap_or_else(|e| {
                    panic!("bind {} for skill {id}: {e}", row.program)
                });
            }
            if let Some(caster) = &p.caster {
                EffectProgram::bind(&read(&caster.program).unwrap()).unwrap();
            }
        }

        // Ring of Fire spawns 16 (lvl 1) and 32 (lvl 10) pairs of flight + terminal explosion units.
        let ring_skill = skill(RING_OF_FIRE).unwrap();
        let ring_plan = ring_skill.plan(&read).unwrap();
        crate::classfx::war_cry_presentation::note_local_level(RING_OF_FIRE, Some(1));
        let u1 = ring_skill.spawn(&ring_plan, &test_cast([0.0; 3], [10.0, 0.0, 0.0])).unwrap().unwrap();
        assert_eq!(u1.len(), 32);
        crate::classfx::war_cry_presentation::note_local_level(RING_OF_FIRE, Some(10));
        let u10 = ring_skill.spawn(&ring_plan, &test_cast([0.0; 3], [10.0, 0.0, 0.0])).unwrap().unwrap();
        assert_eq!(u10.len(), 64);
        crate::classfx::war_cry_presentation::note_local_level(RING_OF_FIRE, None);

        // Flame Wave spawns symmetric wall segments + lingering fire trail units.
        let wave_skill = skill(FLAME_WAVE).unwrap();
        let wave_plan = wave_skill.plan(&read).unwrap();
        crate::classfx::war_cry_presentation::note_local_level(FLAME_WAVE, Some(1));
        let wu = wave_skill.spawn(&wave_plan, &test_cast([0.0; 3], [20.0, 0.0, 0.0])).unwrap().unwrap();
        let walls = wu.iter().filter(|u| u.program.ends_with("/vfx_chaos_flamewave_wall.particles")).count();
        let trails = wu.iter().filter(|u| u.program.ends_with("/vfx_chaos_flamewave_trail.particles")).count();
        assert_eq!(walls, 9);
        assert!(trails >= 25, "expected ground trail fires, got {trails}");
        crate::classfx::war_cry_presentation::note_local_level(FLAME_WAVE, None);

        // Apocalypse spawns the 50-frame (2.0 s) target pentagram at cast.target with rank-scaled __a_MissileRadius.
        let apoc_skill = skill(APOCALYPSE).unwrap();
        let apoc_plan = apoc_skill.plan(&read).unwrap();
        for (lvl, expected) in [(1u8, 26.0), (10, 30.0), (20, 34.0)] {
            crate::world_frame::note_local_skill_level(APOCALYPSE, Some(lvl));
            let au = apoc_skill.spawn(&apoc_plan, &test_cast([0.0; 3], [14.0, 1.0, 18.0])).unwrap().unwrap();
            assert_eq!(au.len(), 1);
            assert_eq!(au[0].anchor, [14.0, 1.0, 18.0]);
            assert!((au[0].life_s - 2.0).abs() < 1e-4);
            assert_eq!(au[0].motion.host_float_at(0.0), Some((MISSILE_RADIUS_ATTR, expected)));
        }
        crate::world_frame::note_local_skill_level(APOCALYPSE, None);

        // Sigil: Rancor replaces running and scales duration with level.
        let sigil_skill = skill(SIGIL_RANCOR).unwrap();
        assert!(sigil_skill.replaces_running().is_some());
        let sigil_plan = sigil_skill.plan(&read).unwrap();
        crate::classfx::war_cry_presentation::note_local_level(SIGIL_RANCOR, Some(4));
        let su = sigil_skill.spawn(&sigil_plan, &test_cast([0.0; 3], [8.0, 0.0, 6.0])).unwrap().unwrap();
        assert_eq!(su.len(), 1);
        assert!((su[0].life_s - 8.0).abs() < 1e-4);
        crate::classfx::war_cry_presentation::note_local_level(SIGIL_RANCOR, None);
    }
}
