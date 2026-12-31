//! Warlock Sigil, Chaos, and Eldritch skills from installed D2R 3.4 tables, missile definitions,
//! and original particle programs:
//! - Engorge (379, `cltdofunc 102`, `srvdofunc 161`): corpse consumption burst (`engorgecorpseeffect` 718 ->
//!   `vfx_demon_engorgeCorpseEffect.particles` with blood decal), blood-ribbon projectiles (`engorge` 710 ->
//!   `vfx_demon_engorge.particles`) from the corpse to each living summoned demon, and per-demon `engorgecast`
//!   (`srvoverlay` *ID 302 -> `vfx_demon_engorgeCast.particles`) delivered via S2C 0x11. Installed state 211
//!   (`engorgestate` *ID 303 -> `vfx_demon_engorgeState.particles`) is a 519-byte empty asset with zero layers.
//! - Sigil: Lethargy (393, `cltdofunc 101`, `srvdofunc 157`): `sigillethargysmall`/`medium`/`large` (699/686/702 ->
//!   `seal_lethargy`) placed at the cast target, replacing any earlier running Sigil: Lethargy (`calc3 = 1`).
//! - Miasma Chains (399, `srvdofunc 167`): tethered chain beam (`miasmachains` 712 ->
//!   `vfx_chaos_miasma_bolt_chain.particles`, `Range = auralencalc = 125` frames, `__a_Target` float3 link to the
//!   caster) and lingering tethered cloud (`miasmachainscloud` 696 -> `vfx_chaos_miasma_chain_cloud.particles`).
//! - Sigil: Death (400, `cltdofunc 101`, `srvdofunc 157`): `sigildeathsmall`/`medium`/`large` (701/688/704 ->
//!   `seal_death`) placed at the cast target, replacing any earlier running Sigil: Death (`calc3 = 1`).
//! - Abyss (402, `cltdofunc 28`, `srvdofunc 28`): stationary rift vortex (`abysscenter` 709 ->
//!   `vfx_chaos_abyss_hole.particles`, `Range = Param2 = 50` frames) and closing burst (`abyssexplode` 715 ->
//!   `vfx_chaos_abyss_explosion.particles`). Intermediate `abyss` (714 -> `vfx_chaos_abyss_meteorTemp.particles`)
//!   is identical to `vfx_empty.particles` and omitted.
//!
//! Server owns hits, damage, pulls, curses, and mana. Off switch: `D2R_WARLOCK_ELDRITCH=0`.

use super::{int, json_of, tsv_rows, Read};
use crate::map_external_units::with_external_units;
use crate::map_particles::buff::avatar_root;
use crate::map_particles::cast::{
    self, Creation, MissilePlan, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT,
};
use crate::map_particles::castapi::castoverlay::{overlay_program, OVERLAY_TXT};
use crate::map_particles::castapi::diabclip::clip_plan;
use crate::map_particles::castapi::firewall::{range_expr, source_program};
use crate::map_particles::castapi::meteor_indicator::{root_rotation, Root};
use crate::map_particles::castapi::miasma::ChainPrograms;
use crate::map_particles::castapi::{
    CastOwner,
    push_hit, unit_sub, CastInput, CastSkill, EffectMotion, EffectUnit, HitEvent, Straight,
};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_units::UnitMode;
use crate::prepared::packaging::{flight_instance, EffectSimulation, SimulationHost};
use d2r_particles::pvm::{EffectInstance, EffectProgram, InstanceConfig, SeedPolicy, SlotRule};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

pub const ENGORGE: u32 = 379;
pub const SIGIL_LETHARGY: u32 = 393;
pub const MIASMA_CHAINS: u32 = 399;
pub const SIGIL_DEATH: u32 = 400;
pub const ABYSS: u32 = 402;
const ENHANCED_ENTROPY: u32 = 397;

const OFF_ENV: &str = "D2R_WARLOCK_ELDRITCH";
pub(crate) const ROOT: [f32; 4] = [0.0, 0.3826834, 0.0, 0.9238795];
const WARLOCK_DEMONS: [&str; 3] = ["wargoatman", "warbighead", "warputriddefiler"];
const TARGET_ATTR: &str = "__a_Target";
const FLOAT3_TYPE: u32 = 33;
const MIASMA_LOCK_RADIUS_WORLD: f32 = 6.0;
const MIASMA_MIN_SPAN_WORLD: f32 = 2.0;

static ENGORGE_FX: EngorgeFx = EngorgeFx;
static SIGIL_LETHARGY_FX: SigilLethargyFx = SigilLethargyFx;
static MIASMA_CHAINS_FX: MiasmaChainsFx = MiasmaChainsFx;
static SIGIL_DEATH_FX: SigilDeathFx = SigilDeathFx;
static ABYSS_FX: AbyssFx = AbyssFx;

#[derive(Clone, Debug)]
struct EngorgeConfig {
    corpse: MissilePlan,
}

#[derive(Clone, Debug)]
struct SigilConfig {
    range_expr: String,
}

#[derive(Clone, Debug)]
struct MiasmaConfig {
    cloud: MissilePlan,
    cloud_base_frames: u32,
    cloud_per_level: u32,
    maker_sound: Option<String>,
    maker_life_s: Option<f32>,
}

#[derive(Clone, Debug)]
struct AbyssConfig {
    explode: MissilePlan,
}

static ENGORGE_CONFIG: OnceLock<EngorgeConfig> = OnceLock::new();
static LETHARGY_CONFIG: OnceLock<SigilConfig> = OnceLock::new();
static DEATH_CONFIG: OnceLock<SigilConfig> = OnceLock::new();
static MIASMA_CONFIG: OnceLock<MiasmaConfig> = OnceLock::new();
static ABYSS_CONFIG: OnceLock<AbyssConfig> = OnceLock::new();

pub(crate) fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

pub(crate) fn skill(id: u32) -> Option<&'static dyn CastSkill> {
    if !on() {
        return None;
    }
    match id {
        ENGORGE => Some(&ENGORGE_FX),
        SIGIL_LETHARGY => Some(&SIGIL_LETHARGY_FX),
        MIASMA_CHAINS => Some(&MIASMA_CHAINS_FX),
        SIGIL_DEATH => Some(&SIGIL_DEATH_FX),
        ABYSS => Some(&ABYSS_FX),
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

fn is_warlock_demon(monstats: &str) -> bool {
    WARLOCK_DEMONS
        .iter()
        .any(|k| monstats.eq_ignore_ascii_case(k))
}

/// Miasma Chains cloud frame count from installed `missiles.txt` 696:
/// `par2 + min(EnhancedEntropy.lvl * par3, 100)`.
pub(crate) fn miasma_cloud_frames(base: u32, per_level: u32, entropy_level: u32) -> u32 {
    base + entropy_level.saturating_mul(per_level).min(100)
}

/// Shared stationary ground sigil planner for Sigil: Lethargy (393) and Sigil: Death (400).
fn sigil_plan(
    read: Read,
    id: u32,
    name: &str,
    slot: &OnceLock<SigilConfig>,
) -> Result<MissilePlan, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skill_row(&skills, id)?;
    if int(s, "cltdofunc") != Some(101) || int(s, "srvdofunc") != Some(157) {
        return Err(format!("unsupported {name} skill functions"));
    }
    let missiles = tsv_rows(&read(MISSILES_TXT)?);
    let map = json_of(read, MISSILES_JSON)?;
    let overlays = tsv_rows(&read(OVERLAY_TXT)?);

    let m_name = s
        .get("cltmissilea")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("missing {name} cltmissilea"))?;
    let m = missile_row(&missiles, m_name)?;
    let range = m.get("Range").map(String::as_str).unwrap_or("");
    let sample_frames = range_expr(range, 20)?;
    let (entity, program, offset) = source_program(read, &map, m_name, "")?;
    let def = json_of(read, &format!("data/hd/missiles/{entity}.json"))?;
    let (src, pos, hard_kill) = overlay_program(&def, &entity)?;
    if src != program || pos != offset || hard_kill || root_rotation(&def) != Some(ROOT) {
        return Err(format!("unexpected {name} HD definition"));
    }
    let _ = slot.set(SigilConfig {
        range_expr: range.to_owned(),
    });
    let mut plan = clip_plan(id, name, &program, sample_frames as f32 / CLASSIC_HZ);
    plan.missile = m_name.clone();
    plan.entity = entity;
    plan.offset = offset;
    plan.range_frames = sample_frames as f32;
    attach_caster(read, &mut plan, s, &overlays);
    Ok(plan)
}

fn sigil_spawn(
    id: u32,
    label: &str,
    policy: &str,
    slot: &OnceLock<SigilConfig>,
    plan: &MissilePlan,
    cast: &CastInput,
) -> Option<Result<Vec<EffectUnit>, String>> {
    if !cast.target.into_iter().all(f32::is_finite) {
        return Some(Err(format!("invalid {label} target")));
    }
    let level = local_level(id);
    let frames = slot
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
        label: label.into(),
        host_ints: Vec::new(),
        seed: None,
        policies: vec![policy.into()],
        model_missile: false,
    };
    Some(Ok(vec![unit]))
}

struct EngorgeFx;

impl CastSkill for EngorgeFx {
    fn id(&self) -> u32 {
        ENGORGE
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 379 Engorge (cltdofunc=102, srvdofunc=161, pettype=demon, TargetCorpse=1, srvoverlay=engorgecast)",
            "installed missiles.txt 710 engorge (Vel=100, Range=12) & 718 engorgecorpseeffect (Range=7)",
            "installed overlay.txt 302 engorgecast (S2C 0x11 demon burst) & 303 engorgestate (519-byte empty asset)",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skill_row(&skills, ENGORGE)?;
        if int(s, "cltdofunc") != Some(102) || int(s, "srvdofunc") != Some(161) {
            return Err("unsupported Engorge skill functions".into());
        }
        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let map = json_of(read, MISSILES_JSON)?;
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);

        let m_a_name = s
            .get("cltmissilea")
            .filter(|v| !v.is_empty())
            .ok_or("missing Engorge cltmissilea")?;
        let m_a = missile_row(&missiles, m_a_name)?;
        let mut plan = cast::missile_unit_plan(
            read,
            &map,
            m_a,
            ENGORGE,
            "Engorge",
            Creation::Single,
            0,
        )?;
        let def_a = json_of(read, &format!("data/hd/missiles/{}.json", plan.entity))?;
        if root_rotation(&def_a) != Some(ROOT) {
            return Err("unexpected Engorge missile HD definition".into());
        }

        let m_b_name = s
            .get("cltmissileb")
            .filter(|v| !v.is_empty())
            .ok_or("missing Engorge cltmissileb")?;
        let m_b = missile_row(&missiles, m_b_name)?;
        let range_b = int(m_b, "Range").filter(|&v| v > 0).unwrap_or(7);
        // `missiles.json` omits `engorgecorpseeffect`, while the installed entity
        // `data/hd/missiles/engorgecorpseeffect.json` exists directly in CASC.
        let corpse = match cast::explosion_plan(read, &map, &missiles, m_b_name, ENGORGE, "Engorge")
        {
            Ok(p) => p,
            Err(_) => {
                let def_b = json_of(read, &format!("data/hd/missiles/{m_b_name}.json"))?;
                let (program, offset, hard_kill) = overlay_program(&def_b, m_b_name)?;
                if hard_kill || root_rotation(&def_b) != Some(ROOT) {
                    return Err("unexpected Engorge corpse HD definition".into());
                }
                let mut p = clip_plan(ENGORGE, "Engorge", &program, range_b as f32 / CLASSIC_HZ);
                p.missile = m_b_name.clone();
                p.entity = m_b_name.clone();
                p.offset = offset;
                p.range_frames = range_b as f32;
                p
            }
        };

        let _ = ENGORGE_CONFIG.set(EngorgeConfig {
            corpse: corpse.clone(),
        });
        plan.subs.push(unit_sub(corpse));
        attach_caster(read, &mut plan, s, &overlays);
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Engorge corpse target".into()));
        }
        let Some(cfg) = ENGORGE_CONFIG.get() else {
            return Some(Err("Engorge config not loaded".into()));
        };
        let release_s = cast.release.time.max(0.0);
        let demon_positions: Vec<[f32; 3]> = with_external_units(|store| {
            store
                .iter()
                .filter_map(|(_, u)| {
                    if matches!(u.mode, UnitMode::Death | UnitMode::Dead) {
                        return None;
                    }
                    (is_warlock_demon(&u.monstats) && u.pos.into_iter().all(f32::is_finite))
                        .then_some(u.pos)
                })
                .collect()
        });

        let mut units = Vec::with_capacity(1 + demon_positions.len());
        units.push(EffectUnit {
            missile: None,
            program: cfg.corpse.program.clone(),
            anchor: cast.target,
            delay_s: release_s,
            life_s: cfg.corpse.range_s(),
            offset: cfg.corpse.offset,
            track: None,
            missile_frames: Some((cfg.corpse.range_frames, CLASSIC_HZ)),
            motion: Arc::new(Root {
                dir: [0.0, 0.0, 1.0],
                q: Some(ROOT),
            }),
            running_for_life: true,
            hide_at_end: false,
            light: false,
            label: "Engorge corpse burst".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: vec![
                "skills.txt 379 Engorge corpse consumption and blood stream (presentation only; server owns demon buff and S2C 0x11 engorgecast 302)".into(),
            ],
            model_missile: false,
        });

        let speed = plan.speed_world_per_s;
        let max_life_s = plan.range_s();
        for demon_pos in demon_positions {
            let dx = demon_pos[0] - cast.target[0];
            let dz = demon_pos[2] - cast.target[2];
            let dist = dx.hypot(dz);
            let dir = if dist > 1e-4 {
                [dx / dist, 0.0, dz / dist]
            } else {
                [0.0, 0.0, 1.0]
            };
            let travel_s = if dist > 1e-4 && speed > 0.0 {
                (dist / speed).clamp(1.0 / CLASSIC_HZ, max_life_s)
            } else {
                max_life_s
            };
            units.push(EffectUnit {
                missile: None,
                program: plan.program.clone(),
                anchor: cast.target,
                delay_s: release_s,
                life_s: travel_s,
                offset: plan.offset,
                track: None,
                missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                motion: Arc::new(Straight {
                    dir,
                    speed,
                    range_s: travel_s,
                }),
                running_for_life: true,
                hide_at_end: false,
                light: true,
                label: "Engorge blood stream".into(),
                host_ints: Vec::new(),
                seed: None,
                policies: Vec::new(),
                model_missile: false,
            });
        }
        Some(Ok(units))
    }
}

struct SigilLethargyFx;

impl CastSkill for SigilLethargyFx {
    fn id(&self) -> u32 {
        SIGIL_LETHARGY
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 393 Sigil Lethargy (cltdofunc=101, srvdofunc=157, calc3=1 missile limit)",
            "installed missiles.txt 699/686/702 sigillethargy{small,medium,large} -> seal_lethargy.json",
        ]
    }

    fn replaces_running(&self) -> Option<&'static str> {
        Some("skills.txt 393 calc3 = 1 active Sigil: Lethargy limit")
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        sigil_plan(read, SIGIL_LETHARGY, "Sigil Lethargy", &LETHARGY_CONFIG)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        sigil_spawn(
            SIGIL_LETHARGY,
            "Sigil: Lethargy ground decal",
            "skills.txt 393 Sigil Lethargy placement (presentation only; server owns curse pulses)",
            &LETHARGY_CONFIG,
            plan,
            cast,
        )
    }
}

struct SigilDeathFx;

impl CastSkill for SigilDeathFx {
    fn id(&self) -> u32 {
        SIGIL_DEATH
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 400 Sigil Death (cltdofunc=101, srvdofunc=157, calc3=1 missile limit)",
            "installed missiles.txt 701/688/704 sigildeath{small,medium,large} -> seal_death.json",
        ]
    }

    fn replaces_running(&self) -> Option<&'static str> {
        Some("skills.txt 400 calc3 = 1 active Sigil: Death limit")
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        sigil_plan(read, SIGIL_DEATH, "Sigil Death", &DEATH_CONFIG)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        sigil_spawn(
            SIGIL_DEATH,
            "Sigil: Death ground decal",
            "skills.txt 400 Sigil Death placement (presentation only; server owns execute pulses)",
            &DEATH_CONFIG,
            plan,
            cast,
        )
    }
}

#[derive(Clone, Debug)]
enum ChainSource {
    Avatar,
    Player(Option<crate::map_particles::cast::player_caster::TrackedRoot>),
}

/// Tethered Miasma Chains motion: advances the chain head from the caster to the target over
/// `flight_s`, then holds the cast aim (or follows a standalone target) while streaming
/// the live caster endpoint into `__a_Target`.
#[derive(Debug)]
struct MiasmaChainMotion {
    anchor: [f32; 3],
    target_unit: Option<u64>,
    last_dest: Mutex<[f32; 3]>,
    fallback_dir: [f32; 3],
    speed: f32,
    flight_s: f32,
    target_y_offset: f32,
    source: ChainSource,
    stationary_cloud: bool,
}

impl MiasmaChainMotion {
    fn current_dest(&self) -> [f32; 3] {
        if let Some(key) = self.target_unit {
            let live = with_external_units(|store| {
                let u = store.get(key)?;
                (!matches!(u.mode, UnitMode::Death | UnitMode::Dead)
                    && u.pos.into_iter().all(f32::is_finite))
                .then_some(u.pos)
            });
            if let Some(pos) = live {
                *self.last_dest.lock().unwrap_or_else(|e| e.into_inner()) = pos;
                return pos;
            }
        }
        *self.last_dest.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn caster_end(&self) -> [f32; 3] {
        let src = match &self.source {
            ChainSource::Avatar => avatar_root().map(|r| r.at),
            ChainSource::Player(track) => track.as_ref().and_then(|root| root.position()),
        }
        .unwrap_or(self.anchor);
        [
            src[0] - self.anchor[0],
            src[1] - self.anchor[1] + self.target_y_offset,
            src[2] - self.anchor[2],
        ]
    }
}

impl EffectMotion for MiasmaChainMotion {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let dest = self.current_dest();
        let rel = [
            dest[0] - self.anchor[0],
            dest[1] - self.anchor[1],
            dest[2] - self.anchor[2],
        ];
        let dist = rel[0].hypot(rel[2]);
        let dir = if dist > 1e-4 {
            [rel[0] / dist, 0.0, rel[2] / dist]
        } else {
            self.fallback_dir
        };
        if self.stationary_cloud || self.flight_s <= 0.0 || t >= self.flight_s {
            return (rel, dir);
        }
        let frac = (t / self.flight_s).clamp(0.0, 1.0);
        ([rel[0] * frac, rel[1] * frac, rel[2] * frac], dir)
    }

    fn speed_at(&self, t: f32) -> f32 {
        if !self.stationary_cloud && t >= 0.0 && t < self.flight_s {
            self.speed
        } else {
            0.0
        }
    }

    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        Some(ROOT)
    }

    fn host_float3_at(&self, _t: f32) -> Option<(&'static str, [f32; 3], u32)> {
        Some((TARGET_ATTR, self.caster_end(), FLOAT3_TYPE))
    }
}

/// Pack-time simulation host for Miasma Chains link and cloud programs: drives a representative
/// non-zero `__a_Target` span so ribbon, chain-link, and cloud emitters reserve full capacity.
#[derive(Clone, Debug)]
struct MiasmaChainPackHost {
    sim: InstanceConfig,
    speed: f32,
    y_offset: f32,
    stationary: bool,
}

impl EffectSimulation for MiasmaChainPackHost {
    fn instance(&self, program: Arc<EffectProgram>) -> Result<EffectInstance, String> {
        flight_instance(program, self.sim.clone())
    }

    fn before_frame(&self, inst: &mut EffectInstance, frame: usize) {
        let t = frame as f32 / 60.0;
        let span = 24.0f32;
        let z = if self.stationary || self.speed <= 0.0 {
            span
        } else {
            (self.speed * t).min(span)
        };
        let vel = if !self.stationary && self.speed > 0.0 && z < span {
            [0.0, 0.0, self.speed]
        } else {
            [0.0; 3]
        };
        inst.set_owner_velocity(vel);
        inst.set_owner_pose([0.0, self.y_offset, z], ROOT);
        let _ = inst.set_host_float3(TARGET_ATTR, [0.0, self.y_offset, 0.0], FLOAT3_TYPE);
    }

    fn label(&self) -> String {
        format!(
            "miasma-chain-pack speed {} y {} stationary {} sim {:?}",
            self.speed, self.y_offset, self.stationary, self.sim
        )
    }

    fn complete_label(&self) -> bool {
        true
    }

    fn reseeded(&self, root_word: u32) -> Option<SimulationHost> {
        let sim = InstanceConfig {
            seed: SeedPolicy::Native { root_word },
            ..self.sim.clone()
        };
        Some(SimulationHost(Arc::new(Self { sim, ..self.clone() })))
    }
}

struct MiasmaChainsFx;

impl CastSkill for MiasmaChainsFx {
    fn id(&self) -> u32 {
        MIASMA_CHAINS
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 399 Miasma Chains (srvdofunc=167, srvmissilea=miasmachainsmaker, auralencalc=125)",
            "installed missiles.txt 712 miasmachains (Vel=35, Range=125) -> miasma_chains.json (__a_Target tether)",
            "installed missiles.txt 696 miasmachainscloud (Range=50+min(EnhancedEntropy*5,100)) -> miasma_chains_cloud.json",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skill_row(&skills, MIASMA_CHAINS)?;
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);
        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let programs = ChainPrograms::load(read)?;

        let mut plan = programs.link.plan;
        let cloud = programs.cloud.plan;
        let link_def = json_of(read, &format!("data/hd/missiles/{}.json", plan.entity))?;
        let cloud_def = json_of(read, &format!("data/hd/missiles/{}.json", cloud.entity))?;
        if root_rotation(&link_def) != Some(ROOT) || root_rotation(&cloud_def) != Some(ROOT) {
            return Err("unexpected Miasma Chains HD definition".into());
        }

        let cloud_row = missile_row(&missiles, &cloud.missile)?;
        let cloud_base_frames = int(cloud_row, "Param2").filter(|&v| v > 0).unwrap_or(50) as u32;
        let cloud_per_level = int(cloud_row, "Param3").filter(|&v| v >= 0).unwrap_or(5) as u32;
        let maker_sound = miasma_maker_sound(s, &missiles);
        let maker_life_s = missile_row(&missiles, "miasmachainsmaker").ok()
            .filter(|row| int(row, "Vel") == Some(0))
            .and_then(|row| int(row, "Range")).filter(|&frames| frames > 0)
            .map(|frames| frames as f32 / CLASSIC_HZ);
        let _ = MIASMA_CONFIG.set(MiasmaConfig {
            cloud: cloud.clone(),
            cloud_base_frames,
            cloud_per_level,
            maker_sound,
            maker_life_s,
        });
        plan.subs.push(unit_sub(cloud));
        attach_caster(read, &mut plan, s, &overlays);
        Ok(plan)
    }

    fn pack_host(&self, plan: &MissilePlan) -> Option<SimulationHost> {
        let is_link = plan.missile == "miasmachains";
        let is_cloud = plan.missile == "miasmachainscloud";
        if !is_link && !is_cloud {
            return None;
        }
        let sim = InstanceConfig {
            seed: SeedPolicy::Reference,
            slot_rule: SlotRule::ReferenceAddsSlot,
            allow_reference_stubs: true,
            native_axes: true,
            missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            ..Default::default()
        };
        Some(SimulationHost(Arc::new(MiasmaChainPackHost {
            sim,
            speed: plan.speed_world_per_s,
            y_offset: plan.offset[1],
            stationary: is_cloud,
        })))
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
        if !cast.origin.into_iter().all(f32::is_finite)
            || !cast.target.into_iter().all(f32::is_finite)
        {
            return Some(Err("invalid Miasma Chains coordinates".into()));
        }
        let Some(cfg) = MIASMA_CONFIG.get() else {
            return Some(Err("Miasma Chains config not loaded".into()));
        };

        // A connected cast supplies an aim. The server resolves contacts and
        // barriers, so a nearby monster cannot tell us the impact position.
        let standalone = matches!(owner, CastOwner::Avatar);
        let locked = if standalone {
            with_external_units(|store| {
                let mut best: Option<(u64, [f32; 3], f32)> = None;
                for (key, u) in store.iter() {
                    if matches!(u.mode, UnitMode::Death | UnitMode::Dead)
                        || is_warlock_demon(&u.monstats)
                        || !u.pos.into_iter().all(f32::is_finite)
                    {
                        continue;
                    }
                    let d = (u.pos[0] - cast.target[0]).hypot(u.pos[2] - cast.target[2]);
                    if d <= MIASMA_LOCK_RADIUS_WORLD && best.is_none_or(|b| d < b.2) {
                        best = Some((key, u.pos, d));
                    }
                }
                best.map(|(k, pos, _)| (k, pos))
            })
        } else {
            None
        };

        let (target_unit, mut dest) = match locked {
            Some((key, pos)) => (Some(key), pos),
            None => (None, cast.target),
        };
        let dx = dest[0] - cast.origin[0];
        let dz = dest[2] - cast.origin[2];
        let mut dist = dx.hypot(dz);
        let fallback_dir = if dist > 1e-4 {
            [dx / dist, 0.0, dz / dist]
        } else {
            let fl = cast.facing[0].hypot(cast.facing[2]);
            let f = if fl > 1e-4 {
                [cast.facing[0] / fl, 0.0, cast.facing[2] / fl]
            } else {
                [0.0, 0.0, 1.0]
            };
            if standalone {
                dest = [
                    cast.origin[0] + f[0] * MIASMA_MIN_SPAN_WORLD,
                    cast.origin[1],
                    cast.origin[2] + f[2] * MIASMA_MIN_SPAN_WORLD,
                ];
                dist = MIASMA_MIN_SPAN_WORLD;
            }
            f
        };

        let release_s = cast.release.time.max(0.0);
        let life_s = plan.range_s();
        let speed = plan.speed_world_per_s;
        let flight_s = if speed > 0.0 {
            (dist / speed).clamp(1.0 / CLASSIC_HZ, life_s)
        } else {
            1.0 / CLASSIC_HZ
        };
        // The caster overlay describes the program, not who cast the skill.
        let source = match owner {
            CastOwner::Avatar => ChainSource::Avatar,
            CastOwner::Local(id) | CastOwner::Peer(id, _) => {
                ChainSource::Player(crate::map_particles::cast::player_caster::TrackedRoot::capture(id))
            }
        };

        let link_motion = Arc::new(MiasmaChainMotion {
            anchor: cast.origin,
            target_unit,
            last_dest: Mutex::new(dest),
            fallback_dir,
            speed,
            flight_s,
            target_y_offset: plan.offset[1],
            source: source.clone(),
            stationary_cloud: false,
        });

        let entropy_lvl = if owner.is_local() {
            u32::from(super::war_cry_presentation::local_level(ENHANCED_ENTROPY).unwrap_or(0))
        } else {
            0
        };
        let cloud_frames = miasma_cloud_frames(
            cfg.cloud_base_frames,
            cfg.cloud_per_level,
            entropy_lvl,
        ) as f32;
        let cloud_life_s = cloud_frames / CLASSIC_HZ;
        let cloud_motion = Arc::new(MiasmaChainMotion {
            anchor: cast.origin,
            target_unit,
            last_dest: Mutex::new(dest),
            fallback_dir,
            speed: 0.0,
            flight_s: 0.0,
            target_y_offset: cfg.cloud.offset[1],
            source,
            stationary_cloud: true,
        });

        let link_unit = EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: cast.origin,
            delay_s: release_s,
            life_s,
            offset: plan.offset,
            track: None,
            missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            motion: link_motion,
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label: "Miasma Chains tether".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: vec![
                "skills.txt 399 Miasma Chains tethered beam and cloud (presentation only; server owns hits and damage)".into(),
            ],
            model_missile: false,
        };
        let cloud_unit = EffectUnit {
            missile: None,
            program: cfg.cloud.program.clone(),
            anchor: cast.origin,
            delay_s: release_s + flight_s,
            life_s: cloud_life_s,
            offset: cfg.cloud.offset,
            track: None,
            missile_frames: Some((cloud_frames, CLASSIC_HZ)),
            motion: cloud_motion,
            running_for_life: true,
            hide_at_end: true,
            light: false,
            label: "Miasma Chains cloud".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        };
        if standalone && let Some(sound) = &cfg.maker_sound {
            push_hit(HitEvent {
                skill: "Miasma Chains".into(),
                missile: "miasmachainsmaker".into(),
                after_cast_s: release_s + flight_s,
                world: dest,
                hit_sound: Some(sound.clone()),
                wall: false,
            });
        }
        Some(Ok(vec![link_unit, cloud_unit]))
    }
}

/// The stationary maker starts at the source. Its travel cue belongs to
/// the release, independent of where the travelling chain makes contact.
pub(crate) fn chain_maker_travel(link: &crate::map_particles::castapi::LifeEvent) {
    use crate::map_particles::castapi::{LifeEvent, push_life};
    let Some(cfg) = MIASMA_CONFIG.get() else { return };
    let Some(life_s) = cfg.maker_life_s.filter(|_| cfg.maker_sound.is_some()) else { return };
    push_life(LifeEvent {
        skill: MIASMA_CHAINS, missile: "miasmachainsmaker".into(), program: String::new(),
        after_cast_s: link.after_cast_s, life_s, world: link.world, live_end: false,
    });
}

/// Resolves `missiles.txt` `TravelSound` for Miasma Chains' invisible `srvmissilea` maker row
/// (`miasmachainsmaker` *ID 711 -> `Warlock_Skill_Miasma_Chain_Impact_03`).
fn miasma_maker_sound(skill_row: &Row, missiles: &[Row]) -> Option<String> {
    let maker = skill_row.get("srvmissilea")?.trim();
    if maker.is_empty() {
        return None;
    }
    let row = missile_row(missiles, maker).ok()?;
    row.get("TravelSound")
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

struct AbyssFx;

impl CastSkill for AbyssFx {
    fn id(&self) -> u32 {
        ABYSS
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 402 Abyss (cltdofunc=28, srvdofunc=28, cltmissilea=abysscenter)",
            "installed missiles.txt 709 abysscenter (Range=Param2=50, AlwaysExplode=1) -> abyss_meteor_target_indicator.json",
            "installed missiles.txt 715 abyssexplode (CltHitSubMissile2) -> abyss_meteor_explode.json",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skill_row(&skills, ABYSS)?;
        if int(s, "cltdofunc") != Some(28) || int(s, "srvdofunc") != Some(28) {
            return Err("unsupported Abyss skill functions".into());
        }
        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let map = json_of(read, MISSILES_JSON)?;
        let overlays = tsv_rows(&read(OVERLAY_TXT)?);

        let m_name = s
            .get("cltmissilea")
            .filter(|v| !v.is_empty())
            .ok_or("missing Abyss cltmissilea")?;
        let m = missile_row(&missiles, m_name)?;
        let frames = int(m, "Param2")
            .filter(|&v| v > 0)
            .ok_or("missing Abyss Param2 duration")?;
        let mut plan = cast::explosion_plan(read, &map, &missiles, m_name, ABYSS, "Abyss")?;
        let def = json_of(read, &format!("data/hd/missiles/{}.json", plan.entity))?;
        let (program, offset, hard_kill) = overlay_program(&def, &plan.entity)?;
        if program != plan.program
            || offset != plan.offset
            || hard_kill
            || root_rotation(&def) != Some(ROOT)
        {
            return Err("unexpected Abyss vortex HD definition".into());
        }
        plan.range_frames = frames as f32;

        let explode_name = m
            .get("CltHitSubMissile2")
            .filter(|v| !v.is_empty())
            .ok_or("missing Abyss CltHitSubMissile2")?;
        let explode = cast::explosion_plan(read, &map, &missiles, explode_name, ABYSS, "Abyss")?;
        let exp_def = json_of(read, &format!("data/hd/missiles/{}.json", explode.entity))?;
        let (exp_prog, exp_off, exp_hard) = overlay_program(&exp_def, &explode.entity)?;
        if exp_prog != explode.program
            || exp_off != explode.offset
            || exp_hard
            || root_rotation(&exp_def) != Some(ROOT)
        {
            return Err("unexpected Abyss explosion HD definition".into());
        }

        let _ = ABYSS_CONFIG.set(AbyssConfig {
            explode: explode.clone(),
        });
        plan.subs.push(unit_sub(explode));
        attach_caster(read, &mut plan, s, &overlays);
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Abyss target".into()));
        }
        let Some(cfg) = ABYSS_CONFIG.get() else {
            return Some(Err("Abyss config not loaded".into()));
        };
        let release_s = cast.release.time.max(0.0);
        let vortex_s = plan.range_s();
        let vortex = EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: cast.target,
            delay_s: release_s,
            life_s: vortex_s,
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
            label: "Abyss rift vortex".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: vec![
                "skills.txt 402 Abyss vortex and closing burst (presentation only; server owns pull and damage)".into(),
            ],
            model_missile: false,
        };
        let explode = EffectUnit {
            missile: None,
            program: cfg.explode.program.clone(),
            anchor: cast.target,
            delay_s: release_s + vortex_s,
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
            label: "Abyss closing burst".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        };
        Some(Ok(vec![vortex, explode]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::cast::Release;
    use crate::map_particles::cast_decals::{routed, Scope};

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
    #[ignore = "requires installed game files and an isolated external unit store"]
    fn installed_connected_miasma_chains_keep_cast_aim() {
        use crate::map_external_units::{ExternalUnit, ExternalUnits};
        use crate::map_particles::castapi;

        struct Restore(ExternalUnits, Vec<HitEvent>);
        impl Drop for Restore {
            fn drop(&mut self) {
                with_external_units(|store| *store = std::mem::take(&mut self.0));
                let _ = castapi::take_hit_events();
                for event in self.1.drain(..) {
                    push_hit(event);
                }
            }
        }

        let _restore = Restore(
            with_external_units(std::mem::take),
            castapi::take_hit_events(),
        );
        castapi::register_warlock_flights(|| true);
        let skill = skill(MIASMA_CHAINS).unwrap();
        let plan = skill.plan(&read).unwrap();
        let policy = castapi::miasma::policy(MIASMA_CHAINS);
        assert!(!policy.caster_only(&plan) && policy.server_contacts(&plan.missile));
        let mut cast = test_cast([4., 1., 6.], [4., 2., 14.]);
        cast.caster = plan.caster.clone();
        let spawn = |owner, input: &CastInput| {
            let units = skill.spawn_for(&plan, input, owner).unwrap().unwrap();
            assert_eq!(units.len(), 2);
            assert_eq!(units[0].program, plan.program);
            assert_eq!(units[1].program, plan.subs[0].plan.program);
            units
        };
        let owners = [CastOwner::Local(8), CastOwner::Peer(9, None)];
        let clean = spawn(owners[0], &cast);
        let travel = clean[1].delay_s - clean[0].delay_s;
        assert!(travel > 0. && travel < clean[0].life_s);
        let endpoints = |units: &[EffectUnit]| -> [[f32; 3]; 2] {
            std::array::from_fn(|i| {
                let d = units[i].motion.path(plan.range_s()).0;
                std::array::from_fn(|j| units[i].anchor[j] + d[j])
            })
        };
        assert_eq!(endpoints(&clean), [cast.target; 2]);

        let rows = tsv_rows(&read("data/global/excel/monstats.txt").unwrap());
        let kind = rows
            .iter()
            .filter_map(|row| row.get("Id"))
            .find(|id| !id.is_empty() && !is_warlock_demon(id))
            .unwrap();
        let place = |pos| {
            let unit = ExternalUnit {
                monstats: kind.clone(),
                pos,
                facing: Some(0.),
                mode: UnitMode::Neutral,
                clip_t: 0.,
                life: 1.,
                rh: None,
                sh: None,
                ghostly_mode: None,
                parts: None,
                color_shift: None,
            };
            assert!(with_external_units(|store| store.set(23, unit)));
        };
        let near = [5., 2., 14.];
        let moved = [8., 2., 15.];
        place(near);
        let standalone = skill.spawn(&plan, &cast).unwrap().unwrap();
        let connected = owners.map(|owner| spawn(owner, &cast));
        let samples = || connected.each_ref().map(|units| endpoints(units));
        assert_eq!(endpoints(&standalone), [near; 2]);
        let initial = samples();
        place(moved);
        assert_eq!(endpoints(&standalone), [moved; 2]);
        let during = samples();
        assert!(with_external_units(|store| store.remove(23)));
        let absent = samples();
        place([2., 2., 11.]);
        let reused = samples();

        for (phase, pair) in [
            ("initial", initial),
            ("moved", during),
            ("absent", absent),
            ("reused", reused),
        ] {
            assert_eq!(pair, [[cast.target; 2]; 2], "{phase}");
        }
        for units in connected {
            assert_eq!(units[1].delay_s, clean[1].delay_s);
            assert_eq!(
                units[0].motion.path(travel / 2.),
                clean[0].motion.path(travel / 2.)
            );
        }
        assert!(with_external_units(|store| store.remove(23)));
        let same = test_cast(cast.origin, cast.origin);
        for owner in owners {
            assert_eq!(endpoints(&spawn(owner, &same)), [same.origin; 2]);
        }
        assert_ne!(
            endpoints(&skill.spawn(&plan, &same).unwrap().unwrap()),
            [same.origin; 2]
        );
    }

    #[test]
    fn warlock_eldritch_formulas_and_chain_motion_match_tables() {
        assert_eq!(miasma_cloud_frames(50, 5, 0), 50);
        assert_eq!(miasma_cloud_frames(50, 5, 10), 100);
        assert_eq!(miasma_cloud_frames(50, 5, 20), 150);
        assert_eq!(miasma_cloud_frames(50, 5, 40), 150);

        let motion = MiasmaChainMotion {
            anchor: [10.0, 0.0, 20.0],
            target_unit: None,
            last_dest: Mutex::new([10.0, 0.0, 30.0]),
            fallback_dir: [0.0, 0.0, 1.0],
            speed: 50.0,
            flight_s: 0.2,
            target_y_offset: 4.0,
            source: ChainSource::Player(None),
            stationary_cloud: false,
        };
        assert_eq!(motion.path(0.0).0, [0.0, 0.0, 0.0]);
        assert!((motion.path(0.1).0[2] - 5.0).abs() < 1e-4);
        assert!((motion.path(0.2).0[2] - 10.0).abs() < 1e-4);
        assert!((motion.path(2.0).0[2] - 10.0).abs() < 1e-4);
        assert_eq!(motion.speed_at(0.1), 50.0);
        assert_eq!(motion.speed_at(0.2), 0.0);
        assert_eq!(motion.rotation_at(0.1), Some(ROOT));
        assert_eq!(
            motion.host_float3_at(0.1),
            Some((TARGET_ATTR, [0.0, 4.0, 0.0], FLOAT3_TYPE))
        );

        let skill_row = Row::from([("srvmissilea".into(), "miasmachainsmaker".into())]);
        let missiles = vec![Row::from([
            ("Missile".into(), "miasmachainsmaker".into()),
            ("TravelSound".into(), "Warlock_Skill_Miasma_Chain_Impact_03".into()),
        ])];
        assert_eq!(
            miasma_maker_sound(&skill_row, &missiles).as_deref(),
            Some("Warlock_Skill_Miasma_Chain_Impact_03")
        );
    }

    #[test]
    #[ignore = "requires installed D2R 3.4 game files (D2R_GAME_FILES)"]
    fn installed_warlock_eldritch_skills_plan_bind_and_spawn_original_programs() {
        for (id, expected_prog, expects_decal) in [
            (ENGORGE, "/vfx_demon_engorge.particles", false),
            (SIGIL_LETHARGY, "/vfx_seal_lethargy.particles", true),
            (MIASMA_CHAINS, "/vfx_chaos_miasma_bolt_chain.particles", true),
            (SIGIL_DEATH, "/vfx_seal_death.particles", true),
            (ABYSS, "/vfx_chaos_abyss_hole.particles", true),
        ] {
            let k = skill(id).unwrap_or_else(|| panic!("skill {id} missing"));
            let p = k.plan(&read).unwrap_or_else(|e| panic!("plan {id}: {e}"));
            assert!(
                p.program.to_ascii_lowercase().ends_with(expected_prog),
                "skill {id} program {} did not end with {expected_prog}",
                p.program
            );
            assert_eq!(
                routed(Scope::Compared, &p.program),
                expects_decal,
                "decal routing mismatch for skill {id} ({})",
                p.program
            );
            EffectProgram::bind(&read(&p.program).unwrap())
                .unwrap_or_else(|e| panic!("bind {id} {}: {e}", p.program));
            assert!(p.caster.is_some(), "skill {id} missing caster overlay");
            for sub in &p.subs {
                EffectProgram::bind(&read(&sub.plan.program).unwrap())
                    .unwrap_or_else(|e| panic!("bind {id} sub {}: {e}", sub.plan.program));
            }
            let cast = test_cast([0.0, 0.0, 0.0], [10.0, 0.0, 12.0]);
            let units = k
                .spawn(&p, &cast)
                .unwrap_or_else(|| panic!("skill {id} returned None from spawn"))
                .unwrap_or_else(|e| panic!("spawn {id}: {e}"));
            match id {
                ENGORGE => {
                    assert!(!units.is_empty());
                    assert!(routed(Scope::Compared, &units[0].program));
                }
                SIGIL_LETHARGY | SIGIL_DEATH => {
                    assert_eq!(units.len(), 1);
                    assert_eq!(units[0].anchor, cast.target);
                }
                MIASMA_CHAINS => {
                    assert_eq!(units.len(), 2);
                    assert!(units[0].motion.host_float3_at(0.1).is_some());
                    assert!(units[1].motion.host_float3_at(0.1).is_some());
                    assert!(units[1].delay_s > units[0].delay_s);
                    assert!(units[1].hide_at_end);
                    super::super::war_cry_presentation::note_local_level(ENHANCED_ENTROPY, Some(5));
                    let spawn = |owner| k.spawn_for(&p, &cast, owner).unwrap().unwrap();
                    let peer = spawn(CastOwner::Peer(8, None));
                    let local = spawn(CastOwner::Local(8));
                    super::super::war_cry_presentation::note_local_level(ENHANCED_ENTROPY, None);
                    assert_eq!(peer.len(), 2);
                    assert_eq!(local.len(), 2);
                    assert!(local[1].life_s > peer[1].life_s);
                    let hits = crate::map_particles::castapi::take_hit_events();
                    assert!(
                        hits.iter().any(|h| {
                            h.missile == "miasmachainsmaker"
                                && h.hit_sound.as_deref() == Some("Warlock_Skill_Miasma_Chain_Impact_03")
                        }),
                        "expected miasmachainsmaker impact sound cue, got {hits:?}"
                    );
                }
                ABYSS => {
                    assert_eq!(units.len(), 2);
                    assert_eq!(units[0].anchor, cast.target);
                    assert_eq!(units[1].anchor, cast.target);
                    assert!((units[0].life_s - 2.0).abs() < 1e-4);
                    assert!((units[1].delay_s - (cast.release.time + 2.0)).abs() < 1e-4);
                }
                _ => unreachable!(),
            }
        }
    }
}
