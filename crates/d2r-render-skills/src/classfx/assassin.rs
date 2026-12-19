//! The Assassin client missiles that the table chain
//! withholds (`plan` refuses `lob` rows and the do functions 5 / 6).
//!
//! SOURCE (redivivus `D2Client/Skills/Skills.cpp`, `SkillsAss.cpp`, `Unit/Missile.cpp`: legacy code reconstruction of
//! the 1.14d client; D2R parity HYPOTHESIS), with the INSTALLED D2R tables (skills.txt, missiles.txt, missiles.json):
//! - Fire Blast (251, wiki page "Fire Trauma"): `lob` 1, no client do. `SKILL_ExecuteClientDoFunc` creates the
//!   `cltmissile` (installed `bomb in air` -> `expansion_fire_trauma_missile`) through
//!   `MISSILE_CreateFromUnitWithOffset` (flags 0x521, particle height 30): flag 0x400 total frames =
//!   (distance << 16) / (16 * stored velocity) with distance = max(dx, dy) + min(dx, dy) / 2 subtiles, flag 0x100
//!   `PARTICLE_InitProjectile` (the Volcano debris lob, `volcano::lob_heights`). At its last frame the missile
//!   explodes (`AlwaysExplode` 1, `MISSILE_ClientHitExplode`) and its client hit 44 `InAirLanding` places
//!   `CltHitSubMissile1` (`bomb on ground` -> `expansion_fire_trauma_ground`, Range 5) at the landing; that one
//!   explodes too (`AlwaysExplode` 1) into its `ExplosionMissile` (`bomb explosion` ->
//!   `expansion_fire_trauma_xplosion`, Range 20, TravelSound `sorceress_firebolt_impact_1`).
//! - Shock Web (256, wiki page "Shock Field"): client do 5 `Skills_CltDoFunc_Ass_AuraLevel_SpawnMissileRandom` ->
//!   `SKILL_SpawnRandomMissilesInArea`: `prgcalc1` lobs (installed `par1+lvl/par2+skill('Fire Trauma'.blvl)/3`) of
//!   `cltmissilea` (`shock field in air` -> `expansion_caltrops`), radius `aurarangecalc` (installed
//!   `(...)/4+1`); seed `InitSeed_Param_666(target x)` (low = target x, high 666); per lob x = roll(2r) - r + target x,
//!   then y likewise; a point within distance^2 < 4 of the caster is skipped; each lob flies from the caster as Fire
//!   Blast's and lands as `shock field on ground` (`expansion_shock_field`, Range 90, TravelSound
//!   `assassin_staticfield`). The farther the point, the more frames, the higher the arc (user note: "flies higher
//!   when further away", as the Barbarian Leap).
//! - Blade Fury (266): client do 6 `Skills_CltDoFunc_Ass_AuraLevel_SpawnMissileCharge`: while the skill's charge
//!   counter (param1) is 0 one `cltmissilea` (`bladefragment2` -> `expansion_bladefury_b`, Vel 22, Range 33)
//!   flies from the caster toward the target and the counter becomes `prgcalc1` (installed `par4` = 5), else the
//!   counter counts down. The client start 8 `SetChargeUpState` sets the counter to 0 when the charge state is new
//!   (stat list timeout 0x14 frames, refreshed to 7 frames on each later start).
//!
//! HOST POLICY / UNRESOLVED (also in each cast's policies):
//! - Coordinates: viewer world / 2 = subtile (x -> x, z -> y), as the Charged Bolt port; the game map origin is
//!   UNRESOLVED, so the Shock Web seed (target x) differs from retail's absolute subtile x.
//! - Lob start: `SKILL_ExecuteClientDoFunc` passes (target - caster) and (2 * target - caster) to
//!   `MISSILE_CreateFromUnitWithOffset(unit, missile, offset x/y, target x/y)`; read literally the lob would start at
//!   the target. The lob here flies from the caster root to the target subtile (server `SKILLS_CreateMissileFromOrigin`
//!   and the retail video): the reconstruction's argument roles are UNRESOLVED.
//! - Lob height: the classic particle z (2048 per screen pixel) through the Meteor fall's legacy height
//!   (`meteor::legacy3d_world`), as the Volcano debris (HYPOTHESIS).
//! - Blade Fury: the connected client starts one cast per pressed / repeated cast, not the classic sequence loop
//!   (`seqinput` 12 rewinds the sequence to point 11 so the MELEE_ATTACK point 12 repeats each frame). One do per
//!   cast here, the counter kept across casts on the wall clock with the classic timeouts (HYPOTHESIS until a GPU
//!   compare with the retail video). The blade starts at the caster root (the particle z 0xF lift is not applied).
//! - Skill level: the connected client's noted level of the skill (`war_cry_presentation::local_level`), else 1;
//!   Fire Blast's base level for the Shock Web synergy likewise, else 0.
//! - No unit hits (server authority); the TravelSound cues are queued at the unit starts.
//!
//! Off switch: `D2R_ASSASSIN=0` (all three entries).
use super::amazon::{floor_dir, level, skill_row, text, wall_life};
use super::{int, json_of, tsv_rows, Read};
use crate::map_particles::cast::{self, Creation, MissilePlan, SubPlan, SubRole, MISSILES_JSON, MISSILES_TXT};
use crate::map_particles::castapi::chargedbolt::{cell_centre_world, world_cell};
use crate::map_particles::castapi::{inferno, unit_sub, CastInput, CastSkill, CastTicker, EffectMotion, EffectUnit, TickCtx, TickOut};
use crate::map_units::D2Seed;
use d2r_game::missile_collision::{aim_to_cell_q12, q16_to_world, world_to_q16, MissileRow, MissileTracer, TickOutcome, UnknownPolicy};
use d2r_game::skills::Tsv;
use d2r_game::walkability::CollisionGrid;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub(crate) const FIRE_TRAUMA: u32 = 251;
pub(crate) const PSYCHIC_HAMMER: u32 = 253;
pub(crate) const TIGER_STRIKE: u32 = 254;
pub(crate) const DRAGON_TALON: u32 = 255;
pub(crate) const SHOCK_FIELD: u32 = 256;
pub(crate) const BLADE_SENTINEL: u32 = 257;
pub(crate) const FISTS_OF_FIRE: u32 = 259;
pub(crate) const COBRA_STRIKE: u32 = 265;
pub(crate) const BLADE_FURY: u32 = 266;
pub(crate) const CLAWS_OF_THUNDER: u32 = 269;
pub(crate) const DRAGON_TAIL: u32 = 270;
pub(crate) const MIND_BLAST: u32 = 273;
pub(crate) const BLADES_OF_ICE: u32 = 274;
pub(crate) const DRAGON_FLIGHT: u32 = 275;
pub(crate) const ROYAL_STRIKE: u32 = 280;
pub(crate) const BLADE_SENTINEL_KEY: u32 = 0x1204_0257;
const OFF_ENV: &str = "D2R_ASSASSIN";
pub const BLADE_SENTINEL_FX_ENV: &str = "D2R_BLADE_SENTINEL_FX";
/// Classic missile clock (frames per second).
const HZ: f32 = 25.0;
/// `MISSILE_CreateFromUnitWithOffset`: particle height 0 -> 0x1e.
const LOB_HEIGHT: i32 = 0x1e;
/// `SKILLSASS_CltSetChargeUpState`: a new charge stat list lives 0x14 frames, a refreshed one 7 frames.
#[allow(dead_code)]
const CHARGE_NEW_FRAMES: f32 = 20.0;
#[allow(dead_code)]
const CHARGE_REFRESH_FRAMES: f32 = 7.0;

pub(super) static FIRE_TRAUMA_SKILL: Lobbed = Lobbed(FIRE_TRAUMA);
pub(super) static SHOCK_FIELD_SKILL: Lobbed = Lobbed(SHOCK_FIELD);
pub(super) static BLADE_FURY_SKILL: BladeFury = BladeFury;
static PSYCHIC_HAMMER_SKILL: PsychicHammer = PsychicHammer;
static DRAGON_TALON_SKILL: DragonTalon = DragonTalon;
static DRAGON_TAIL_SKILL: TargetBurst = TargetBurst {
    id: DRAGON_TAIL,
    name: "Dragon Tail",
    missile: "dragontail missile",
    life_s: 0.64,
};
static MIND_BLAST_SKILL: MindBlast = MindBlast;
static DRAGON_FLIGHT_SKILL: DragonFlight = DragonFlight;
static ROYAL_STRIKE_SKILL: RoyalStrike = RoyalStrike;

const SOURCES: &[&str] = &[
    "wiki/Skills/Assassin (251 Fire Trauma, 256 Shock Field, 266 Blade Fury)",
    "redivivus Skills.cpp SKILL_ExecuteClientDoFunc / SKILL_SpawnRandomMissilesInArea (legacy code reconstruction)",
    "redivivus SkillsAss.cpp Skills_CltDoFunc_Ass_AuraLevel_SpawnMissileRandom / _SpawnMissileCharge, SKILLSASS_CltSetChargeUpState",
    "redivivus Missile.cpp MISSILE_CreateFromUnitWithOffset, MISSILE_ClientHitExplode, MISSILE_CltHitFn44_InAirLanding",
    "D2MOO SequenceTbls.cpp gPlayerSequenceBladeFury (MELEE_ATTACK at point 12)",
    "installed skills.txt, missiles.txt, missiles.json",
];

/// The Assassin port programs with one `Diablo_Standard_Mesh` renderer (`General.Mesh` an installed `_lod0` model;
/// SOURCE: the installed programs' renderer properties). They draw through standard-body (HYPOTHESIS as that
/// route: opaque Standard actor pipeline, no Transparency / Diffuse fade). Off: `D2R_ASSASSIN_STANDARD=0`.
/// Includes `expansion_fire_truamaground.particles` (`bomb on ground`, Standard-only bundle with 0 particle records,
/// user 2026-12-06 Fire Blast white lotus fix).
pub(crate) const STANDARD_PROGRAMS: [&str; 6] = [
    "data/hd/vfx/particles/missiles/expansion_bladefury/bladefury_missile.particles",
    "data/hd/vfx/particles/missiles/expansion_bladefury/bladefury_missile_1.particles",
    "data/hd/vfx/particles/missiles/expansion_bladefury/bladefury_missile_2.particles",
    "data/hd/vfx/particles/missiles/expansion_caltrops/expansion_caltrops.particles",
    "data/hd/vfx/particles/missiles/expansion_fire_trauma_missile/expansion_fire_truama.particles",
    "data/hd/vfx/particles/missiles/expansion_fire_trauma_ground/expansion_fire_truamaground.particles",
];

/// `expansion_fire_trauma_xplosion.particles`
/// layers L17, L19, L20, L23, L24 are `General.BillboardingMode = 0` (ScreenAligned) atlas quads. Without
/// `atlas_screen_aligned`, `packaging` baked them toward the fixed inspection camera (3, 2, -8), producing a vertical
/// 2D plane sliced flat by the ground depth buffer (same HOST POLICY as icesa / IB1). Off: `D2R_FIREBLAST_SA=0`.
pub(crate) const FIREBLAST_EXPLOSION_PROGRAM: &str =
    "data/hd/vfx/particles/missiles/expansion_fire_trauma_xplosion/expansion_fire_trauma_xplosion.particles";

pub(crate) fn fireblast_sa_on() -> bool {
    std::env::var("D2R_FIREBLAST_SA").map_or(true, |v| v.trim() != "0")
}

pub(crate) fn fireblast_screen_aligned(program: &str) -> bool {
    fireblast_sa_on() && program.eq_ignore_ascii_case(FIREBLAST_EXPLOSION_PROGRAM)
}

pub(crate) fn fireblast_sa_params() -> &'static str {
    if fireblast_sa_on() { " fb-sa" } else { " fb-sa-off" }
}

pub(crate) fn standard_on() -> bool {
    std::env::var("D2R_ASSASSIN_STANDARD").map_or(true, |v| v.trim() != "0")
}

pub(crate) fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

pub(crate) fn blade_sentinel_fx_on() -> bool {
    on() && std::env::var(BLADE_SENTINEL_FX_ENV).map_or(true, |v| v.trim() != "0")
}

// ---------------------------------------------------------------------------------------------------------------
// Blade Sentinel (257) body VFX: bladecreeper.json `entity_vfx_streaks` on bone `OuterRing_AuxSHJnt`
// ---------------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BladeSentinelBody {
    pub program: String,
    pub bone: String,
    pub local: [f32; 3],
    pub hard_kill: bool,
}

static BLADE_BODY: Mutex<Option<BladeSentinelBody>> = Mutex::new(None);
static LIVE_BLADES: Mutex<BTreeMap<u64, ([f32; 3], f32)>> = Mutex::new(BTreeMap::new());

/// Reads `data/hd/character/enemy/bladecreeper.json` `entity_vfx_streaks` (`VfxDefinitionComponent` +
/// `EntityAttachmentDefinitionComponent` targetbone `OuterRing_AuxSHJnt`) for Blade Sentinel (257).
pub(crate) fn read_blade_sentinel_body(read: Read) -> Result<BladeSentinelBody, String> {
    let path = "data/hd/character/enemy/bladecreeper.json";
    let def: serde_json::Value = serde_json::from_slice(&read(path)?).map_err(|e| format!("{path}: {e}"))?;
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&serde_json::Value> = e["components"].as_array().into_iter().flatten().collect();
        let Some(vfx) = comps.iter().find(|c| c["type"] == "VfxDefinitionComponent") else { continue };
        let Some(program) = vfx["filename"].as_str().filter(|f| !f.is_empty()) else { continue };
        let bone = comps
            .iter()
            .find(|c| c["type"] == "EntityAttachmentDefinitionComponent")
            .and_then(|c| c["targetbone"].as_str())
            .filter(|b| !b.is_empty())
            .unwrap_or("OuterRing_AuxSHJnt");
        let local = comps
            .iter()
            .find(|c| c["type"] == "TransformDefinitionComponent")
            .map(|t| ["x", "y", "z"].map(|k| t["position"][k].as_f64().unwrap_or(0.0) as f32))
            .unwrap_or([0.0; 3]);
        let hard_kill = vfx["hardKillOnDestroy"].as_bool().unwrap_or(false);
        return Ok(BladeSentinelBody { program: program.to_string(), bone: bone.to_string(), local, hard_kill });
    }
    Err(format!("{path}: no VfxDefinitionComponent"))
}

pub(super) fn blade_sentinel_plan(read: Read, print: bool) -> Vec<(u32, Result<MissilePlan, String>)> {
    if !blade_sentinel_fx_on() {
        return Vec::new();
    }
    let loaded = read_blade_sentinel_body(read).map(|b| {
        let plan = super::clip_plan(BLADE_SENTINEL_KEY, "Blade Sentinel", &b.program, 1.0);
        if print {
            println!("906 assassin Blade Sentinel body VFX: {} on bone {} local {:?}", b.program, b.bone, b.local);
        }
        if let Ok(mut g) = BLADE_BODY.lock() {
            *g = Some(b);
        }
        plan
    });
    if let (true, Err(e)) = (print, &loaded) {
        println!("906 assassin Blade Sentinel body VFX WITHHELD ({e})");
    }
    vec![(BLADE_SENTINEL_KEY, loaded)]
}

struct BladeSentinelMotion {
    unit: u64,
    bone: String,
    local: [f32; 3],
    born: f64,
    anchor: [f32; 3],
    last: Mutex<([f32; 3], f32)>,
}

impl BladeSentinelMotion {
    fn now(&self) -> ([f32; 3], f32) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let alive = LIVE_BLADES.lock().ok().and_then(|g| g.get(&self.unit).copied());
        let facing = alive.map(|s| s.1).unwrap_or(last.1);
        if let Some(w) = crate::map_monfx_bones::bone_world(self.unit, &self.bone) {
            let l = self.local;
            let pos = std::array::from_fn(|c| l[0] * w[c] + l[1] * w[4 + c] + l[2] * w[8 + c] + w[12 + c]);
            let bf = (w[8].hypot(w[10]) > 1e-3).then(|| w[10].atan2(w[8])).unwrap_or(facing);
            *last = (pos, bf);
        } else if let Some((pos, f)) = alive {
            *last = (std::array::from_fn(|c| pos[c] + self.local[c]), f);
        }
        *last
    }
}

impl EffectMotion for BladeSentinelMotion {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let (at, f) = self.now();
        (std::array::from_fn(|j| at[j] - self.anchor[j]), [f.cos(), 0.0, f.sin()])
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn live_range_s(&self) -> Option<f32> {
        let age = (cast::clock(self.born) - self.born).max(0.0) as f32;
        let alive = LIVE_BLADES.lock().ok().is_some_and(|g| g.contains_key(&self.unit));
        Some(if alive { age + 1.0 } else { 0.0 })
    }
}

/// Mounts `blade_creeper_streaks.particles` on each newly seen
/// live external `bladecreeper` unit, following bone `OuterRing_AuxSHJnt` while it lives (`D2R_BLADE_SENTINEL_FX=0` off).
pub fn sync_blade_sentinels(store: &crate::map_external_units::ExternalUnits) {
    if !blade_sentinel_fx_on() {
        return;
    }
    let Some(body) = BLADE_BODY.lock().ok().and_then(|g| g.clone()) else {
        return;
    };
    let mut next: BTreeMap<u64, ([f32; 3], f32)> = BTreeMap::new();
    for (id, u) in store.iter() {
        if u.monstats == "bladecreeper"
            && !matches!(u.mode, crate::map_units::UnitMode::Death | crate::map_units::UnitMode::Dead)
        {
            next.insert(id, (u.pos, u.facing.unwrap_or(0.0)));
        }
    }
    let mut live = LIVE_BLADES.lock().unwrap_or_else(|e| e.into_inner());
    let fresh: Vec<(u64, [f32; 3], f32)> = next
        .iter()
        .filter(|(id, _)| !live.contains_key(id))
        .map(|(&id, &(pos, facing))| (id, pos, facing))
        .collect();
    *live = next;
    drop(live);
    for (id, pos, facing) in fresh {
        crate::map_monfx_bones::add_wanted_bone("bladecreeper", &body.bone);
        let born = cast::clock(0.0);
        let unit = EffectUnit {
            missile: None,
            program: body.program.clone(),
            anchor: pos,
            delay_s: 0.0,
            life_s: 600.0,
            offset: [0.0; 3],
            track: None,
            missile_frames: None,
            motion: Arc::new(BladeSentinelMotion {
                unit: id,
                bone: body.bone.clone(),
                local: body.local,
                born,
                anchor: pos,
                last: Mutex::new((pos, facing)),
            }),
            running_for_life: true,
            hide_at_end: body.hard_kill,
            light: false,
            label: format!("Blade Sentinel streaks on {id:#x}"),
            host_ints: Vec::new(),
            seed: None,
            policies: vec![format!(
                "Blade Sentinel (257) bladecreeper.json entity_vfx_streaks ({}) on bone {} (SOURCE entity); bone world while live (HYPOTHESIS); {BLADE_SENTINEL_FX_ENV}=0 off",
                body.program, body.bone
            )],
            model_missile: false,
        };
        super::ring_presentation::enqueue(super::ring_presentation::Presentation {
            skill: BLADE_SENTINEL_KEY,
            name: "Blade Sentinel",
            missile: None,
            event: "Blade Sentinel streaks",
            clock: (born * 25.0) as u64,
            target: None,
            units: vec![unit],
        });
    }
}

/// The registry entry of an Assassin skill of this module.
pub(super) fn skill(skill: u32) -> Option<&'static dyn CastSkill> {
    if !on() {
        return None;
    }
    match skill {
        FIRE_TRAUMA => Some(&FIRE_TRAUMA_SKILL),
        PSYCHIC_HAMMER => Some(&PSYCHIC_HAMMER_SKILL),
        DRAGON_TALON => Some(&DRAGON_TALON_SKILL),
        SHOCK_FIELD => Some(&SHOCK_FIELD_SKILL),
        BLADE_FURY => Some(&BLADE_FURY_SKILL),
        DRAGON_TAIL => Some(&DRAGON_TAIL_SKILL),
        MIND_BLAST => Some(&MIND_BLAST_SKILL),
        DRAGON_FLIGHT => Some(&DRAGON_FLIGHT_SKILL),
        ROYAL_STRIKE => Some(&ROYAL_STRIKE_SKILL),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The lob (MISSILE_CreateFromUnitWithOffset flags 0x521)
// ---------------------------------------------------------------------------------------------------------------

/// `MakeMissile` flag 0x400: the lob's total frames from the subtile distance and the stored velocity.
pub(crate) fn lob_frames(from: [i64; 2], aim: [i64; 2], stored_vel: i64) -> u32 {
    let [x, y] = [0, 1].map(|i| (aim[i] - from[i]).abs());
    let distance = x.max(y) + x.min(y) / 2;
    ((distance << 16) / (16 * stored_vel.max(1))).max(1) as u32
}

/// One lob's ground track (world x/z offsets from the start per 25 Hz tick, tick 0 = start), its world heights, the
/// landing (world x/z) and its frame count.
#[derive(Clone, Debug)]
pub(crate) struct Lob {
    pub delta: Vec<[f32; 2]>,
    pub heights: Vec<f32>,
    pub landing: [f32; 2],
    pub ticks: u32,
    pub frames: u32,
}

/// The lob of `row` from the caster root `origin` to the subtile `aim`: the missile_collision step on the plan
/// grid (walls end it early), else a straight track to the subtile centre.
pub(crate) fn lob_path(row: &MissileRow, grid: Option<&CollisionGrid>, origin: [f32; 3], aim: [i64; 2]) -> Lob {
    let from = world_to_q16(origin[0], origin[2]);
    let from_cell = from.map(|v| v >> 16);
    // The nonzero-velocity classic missile constructor moves a coincident aim one cell on both axes (Volcano port).
    let aim = if aim == from_cell { [aim[0] + 1, aim[1] + 1] } else { aim };
    let frames = lob_frames(from_cell, aim, row.stored_vel());
    let mut delta = vec![[0.0f32; 2]];
    let ticks = match grid {
        Some(grid) => {
            let mut tracer = MissileTracer::new(row, from, aim_to_cell_q12(from, aim), Some(frames as i32), UnknownPolicy::Block);
            for _ in 0..4096 {
                let ended = matches!(tracer.tick(grid, None), TickOutcome::Ended(_));
                let p = q16_to_world(tracer.pos);
                delta.push([p[0] - origin[0], p[1] - origin[2]]);
                if ended {
                    break;
                }
            }
            tracer.tick
        }
        None => {
            let end = cell_centre_world([aim[0] as i32, aim[1] as i32], origin[1]);
            for k in 1..=frames {
                let f = k as f32 / frames as f32;
                delta.push([(end[0] - origin[0]) * f, (end[2] - origin[2]) * f]);
            }
            frames
        }
    };
    let last = *delta.last().unwrap_or(&[0.0; 2]);
    let heights = super::volcano::lob_heights(LOB_HEIGHT, frames, delta.len().saturating_sub(1))
        .into_iter()
        .map(|z| crate::map_particles::castapi::meteor::legacy3d_world([0, 0, z])[1])
        .collect();
    Lob { landing: [origin[0] + last[0], origin[2] + last[1]], delta, heights, ticks, frames }
}

struct LobMotion {
    delta: Vec<[f32; 2]>,
    heights: Vec<f32>,
    dir: [f32; 3],
}

impl EffectMotion for LobMotion {
    fn path(&self, time: f32) -> ([f32; 3], [f32; 3]) {
        let last = self.delta.len() - 1;
        let moment = (time * HZ).clamp(0.0, last as f32);
        let first = moment.floor() as usize;
        let f = moment.fract();
        let next = (first + 1).min(last);
        let [x, z] = std::array::from_fn(|i| self.delta[first][i] + f * (self.delta[next][i] - self.delta[first][i]));
        let y = match self.heights.len() {
            0 => 0.0,
            n => {
                let h0 = self.heights[first.min(n - 1)];
                h0 + f * (self.heights[next.min(n - 1)] - h0)
            }
        };
        ([x, y, z], self.dir)
    }
    fn speed_at(&self, time: f32) -> f32 {
        let first = (time * HZ).max(0.0) as usize;
        self.delta.get(first..first.saturating_add(2)).map_or(0.0, |p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]) * HZ)
    }
}

/// `SKILL_SpawnRandomMissilesInArea`: the lob aims around `base` (subtiles), the caster at `caster`.
pub(crate) fn scatter(base: [i64; 2], caster: [i64; 2], count: i32, radius: i32) -> Vec<[i64; 2]> {
    let mut seed = D2Seed { lo: base[0] as u32, hi: 666 };
    let mut out = Vec::new();
    for _ in 0..count.max(0) {
        let x = i64::from(seed.roll_limited(radius * 2)) - i64::from(radius) + base[0];
        let y = i64::from(seed.roll_limited(radius * 2)) - i64::from(radius) + base[1];
        let (dx, dy) = (x - caster[0], y - caster[1]);
        if dx * dx + dy * dy >= 4 {
            out.push([x, y]);
        }
    }
    out
}

/// Installed Shock Web count: `par1 + lvl / par2 + skill('Fire Trauma'.blvl) / 3`; radius = count / 4 + 1.
pub(crate) fn shock_count_radius(p1: i32, p2: i32, level: i32, fire_trauma: i32) -> (i32, i32) {
    let count = p1 + if p2 != 0 { level / p2 } else { 0 } + fire_trauma / 3;
    (count, count / 4 + 1)
}

// ---------------------------------------------------------------------------------------------------------------
// Fire Blast (251) / Shock Web (256)
// ---------------------------------------------------------------------------------------------------------------

struct LobSource {
    row: MissileRow,
    air: MissilePlan,
    ground: MissilePlan,
    ground_frames: i32,
    ground_sound: String,
    explosion: Option<(MissilePlan, i32, String)>,
    p1: i32,
    p2: i32,
}
static LOBS: Mutex<BTreeMap<u32, Arc<LobSource>>> = Mutex::new(BTreeMap::new());

pub struct Lobbed(u32);

impl CastSkill for Lobbed {
    fn id(&self) -> u32 {
        self.0
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_ASSASSIN=0"))
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, self.0)?;
        let name = text(&s, "skill").to_string();
        let missile = match self.0 {
            FIRE_TRAUMA => {
                if int(&s, "lob") != Some(1) || int(&s, "cltdofunc").unwrap_or(0) != 0 {
                    return Err(format!("{name}: lob {:?} cltdofunc {:?}, the port covers lob 1 without a client do", int(&s, "lob"), int(&s, "cltdofunc")));
                }
                text(&s, "cltmissile").to_string()
            }
            _ => {
                if int(&s, "cltdofunc") != Some(5) {
                    return Err(format!("{name}: cltdofunc {:?}, the port covers 5", int(&s, "cltdofunc")));
                }
                let calc = text(&s, "prgcalc1").replace(' ', "");
                let range = text(&s, "aurarangecalc").replace(' ', "");
                let synergy = "par1+lvl/par2+skill('FireTrauma'.blvl)/3";
                if calc != synergy || range != format!("({synergy})/4+1") {
                    return Err(format!("{name}: prgcalc1 {calc:?} / aurarangecalc {range:?}, the port covers {synergy} and ({synergy})/4+1"));
                }
                text(&s, "cltmissilea").to_string()
            }
        };
        if missile.is_empty() {
            return Err(format!("{name}: no client missile"));
        }
        let missile_bytes = read(MISSILES_TXT)?;
        let missiles = tsv_rows(&missile_bytes);
        let row = |n: &str| missiles.iter().find(|r| text(r, "Missile") == n).cloned().ok_or(format!("missiles.txt has no row {n}"));
        let m = row(&missile)?;
        if int(&m, "pCltHitFunc") != Some(44) || int(&m, "AlwaysExplode") != Some(1) {
            return Err(format!("{missile}: pCltHitFunc {:?} AlwaysExplode {:?}, the port covers 44 / 1", int(&m, "pCltHitFunc"), int(&m, "AlwaysExplode")));
        }
        let map = json_of(read, MISSILES_JSON)?;
        let mut air = cast::missile_unit_plan(read, &map, &m, self.0, &name, Creation::Single, 0)?;
        let ground_name = text(&m, "CltHitSubMissile1").to_string();
        let g = row(&ground_name)?;
        let ground = cast::explosion_plan(read, &map, &missiles, &ground_name, self.0, &name)?;
        air.subs.push(unit_sub(ground.clone()));
        let explosion = match (text(&g, "ExplosionMissile"), int(&g, "AlwaysExplode")) {
            ("", _) => None,
            (e, Some(1)) => {
                let er = row(e)?;
                let plan = cast::explosion_plan(read, &map, &missiles, e, self.0, &name)?;
                air.subs.push(unit_sub(plan.clone()));
                Some((plan, int(&er, "Range").unwrap_or(0), text(&er, "TravelSound").to_string()))
            }
            (e, a) => {
                println!("906 assassin: {name} ground {ground_name} explosion {e} not played (AlwaysExplode {a:?})");
                None
            }
        };
        let source = LobSource {
            row: MissileRow::find(&Tsv::parse(&missile_bytes), &missile).ok_or(format!("{missile}: no collision row"))?,
            air: air.clone(),
            ground,
            ground_frames: int(&g, "Range").unwrap_or(0),
            ground_sound: text(&g, "TravelSound").to_string(),
            explosion,
            p1: int(&s, "Param1").unwrap_or(0),
            p2: int(&s, "Param2").unwrap_or(0),
        };
        LOBS.lock().map_err(|_| "lob lock poisoned")?.insert(self.0, Arc::new(source));
        Ok(air)
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let src = LOBS.lock().ok().and_then(|l| l.get(&self.0).cloned()).ok_or("lob source unavailable")?;
            let level = level(self.0);
            let caster = world_cell(cast.origin).map(i64::from);
            let target = world_cell(cast.target).map(i64::from);
            let (aims, what) = if self.0 == SHOCK_FIELD {
                let ft = i32::from(super::war_cry_presentation::local_level(FIRE_TRAUMA).unwrap_or(0));
                let (count, radius) = shock_count_radius(src.p1, src.p2, level, ft);
                (scatter(target, caster, count, radius), format!("{count} lobs (prgcalc1 at level {level}, Fire Blast base level {ft}) within radius {radius} of subtile {target:?}, seed low = target x, high 666"))
            } else {
                (vec![target], format!("one lob to subtile {target:?}"))
            };
            let release = cast.release.time.max(0.0);
            let grid = cast.grid.as_deref();
            let mut units = Vec::new();
            for (i, aim) in aims.iter().enumerate() {
                let lob = lob_path(&src.row, grid, cast.origin, *aim);
                let land_s = lob.ticks as f32 / HZ;
                let landing = [lob.landing[0], cast.target[1], lob.landing[1]];
                let dy = cast.target[1] - cast.origin[1];
                let heights = if dy.abs() > 1e-4 && lob.heights.len() > 1 {
                    let denom = (lob.heights.len() - 1) as f32;
                    lob.heights.iter().enumerate().map(|(k, h)| *h + dy * (k as f32 / denom)).collect()
                } else {
                    lob.heights.clone()
                };
                let dir = floor_dir(cast.origin, landing).unwrap_or(cast.facing);
                let mut air = EffectUnit::ground(&src.air, cast, cast.origin, 0.0, land_s);
                air.missile_frames = Some((lob.ticks as f32, HZ));
                air.motion = Arc::new(LobMotion { delta: lob.delta.clone(), heights, dir });
                air.label = format!("{} lob {i}", src.air.skill_name);
                air.seed = Some(i as u32 + 1);
                if i == 0 {
                    air.policies.push(format!(
                        "{} (redivivus lob / client do, legacy code reconstruction): {what}; each lob {} (0x400 frames {} by subtile distance, InitProjectile height 30, gravity -0x1000) from the caster root, at its end client hit 44 -> {} ({:.2} s){}; HOST POLICY coordinates viewer world / 2, lob start = caster (argument roles UNRESOLVED), lob height through the Meteor legacy height (HYPOTHESIS); no unit hits; {OFF_ENV}=0 off",
                        src.air.skill_name,
                        src.air.missile,
                        lob.frames,
                        src.ground.missile,
                        src.ground_frames as f32 / HZ,
                        src.explosion.as_ref().map_or(String::new(), |(e, r, _)| format!(" -> {} ({:.2} s)", e.missile, *r as f32 / HZ))
                    ));
                }
                units.push(air);
                let mut ground = EffectUnit::ground(&src.ground, cast, landing, land_s, src.ground_frames.max(0) as f32 / HZ);
                ground.motion = Arc::new(crate::map_particles::castapi::Fixed { dir });
                ground.label = format!("{} ground {i}", src.ground.skill_name);
                ground.seed = Some(i as u32 + 1);
                units.push(ground);
                // `shock field on ground` (`assassin_staticfield`, Loop=1, Compound=-1) and `bomb explosion`
                // (`sorceress_firebolt_impact_1`) flow through `cast` -> `host_cast_missiles` at their exact
                // 3D landing point with exact `life_s` stop timers (no looping voice leak via `queue_travel`).
                let _ = &src.ground_sound;
                if let Some((e, range, _sound)) = &src.explosion {
                    let after = land_s + src.ground_frames.max(0) as f32 / HZ;
                    let mut ex = EffectUnit::ground(e, cast, landing, after, (*range).max(0) as f32 / HZ);
                    ex.motion = Arc::new(crate::map_particles::castapi::Fixed { dir });
                    ex.label = format!("{} explosion {i}", e.skill_name);
                    ex.seed = Some(i as u32 + 1);
                    units.push(ex);
                }
                println!("906 assassin: {} lob {i} to {aim:?}: {} frames, lands after {land_s:.2} s at [{:.1}, {:.1}], peak {:.2}", src.air.skill_name, lob.frames, lob.landing[0], lob.landing[1], lob.heights.iter().cloned().fold(0.0f32, f32::max));
            }
            if aims.is_empty() {
                return Err(format!("{}: no lob ({what}; every point within distance 2 of the caster)", src.air.skill_name));
            }
            println!("906 assassin: {} level {level}: {what}, release {release:.3} s", src.air.skill_name);
            Ok(units)
        })())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Blade Fury (266)
// ---------------------------------------------------------------------------------------------------------------

/// The charge counter of `Skills_CltDoFunc_Ass_AuraLevel_SpawnMissileCharge` (skill param1) and the time the charge
/// state ends (`SKILLSASS_CltSetChargeUpState` stat list timeout).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Charge {
    pub counter: i32,
    pub ends_s: f32,
}

/// One cast start + do at `now_s`: `true` when a blade flies. A start without a live charge state makes a new one
/// (counter 0, 0x14 frames); a start with one refreshes it (7 frames).
#[allow(dead_code)]
pub(crate) fn charge_do(state: &mut Option<Charge>, now_s: f32, reload: i32) -> bool {
    let live = state.filter(|c| now_s <= c.ends_s);
    let mut c = match live {
        Some(c) => Charge { counter: c.counter, ends_s: now_s + CHARGE_REFRESH_FRAMES / HZ },
        None => Charge { counter: 0, ends_s: now_s + CHARGE_NEW_FRAMES / HZ },
    };
    let fire = c.counter <= 0;
    c.counter = if fire { reload } else { c.counter - 1 };
    *state = Some(c);
    fire
}

struct FurySource {
    plan: MissilePlan,
    row: Option<MissileRow>,
    reload: i32,
}
static FURY: Mutex<Option<Arc<FurySource>>> = Mutex::new(None);

struct BladeFuryTicker {
    release_frame: u32,
    cadence: u32,
}

impl BladeFuryTicker {
    fn step_due(&self, frame: u32, held: bool, input_present: bool) -> (bool, bool) {
        if !input_present {
            return (false, true);
        }
        if frame < self.release_frame {
            return (false, !held);
        }
        if !held {
            return (false, true);
        }
        let k = frame - self.release_frame;
        (k > 0 && k % self.cadence == 0, false)
    }
}

impl CastTicker for BladeFuryTicker {
    fn frame(&mut self, frame: u32, ctx: &TickCtx) -> TickOut {
        let (fire, done) = self.step_due(frame, ctx.held, ctx.input_present);
        let mut out = TickOut { units: Vec::new(), done };
        if fire {
            let Some(src) = FURY.lock().ok().and_then(|f| f.clone()) else {
                out.done = true;
                return out;
            };
            let aim = if inferno::aim_on() { inferno::cast_aim() } else { None };
            let dir = aim.map_or(ctx.cast.facing, |a| inferno::aim_dir(ctx.caster_pos, a, ctx.cast.facing));
            let life_s = wall_life(ctx.cast, src.row.as_ref(), dir, src.plan.range_s());
            let mut blade = EffectUnit::missile(&src.plan, ctx.cast, ctx.caster_pos, dir, 0.0);
            blade.delay_s = 0.0;
            blade.life_s = life_s;
            blade.label = format!("{} blade (held)", src.plan.skill_name);
            out.units.push(blade);
        }
        out
    }
}

pub struct BladeFury;

impl CastSkill for BladeFury {
    fn id(&self) -> u32 {
        BLADE_FURY
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_ASSASSIN=0"))
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, BLADE_FURY)?;
        if int(&s, "cltdofunc") != Some(6) {
            return Err(format!("Blade Fury cltdofunc {:?}, the port covers 6", int(&s, "cltdofunc")));
        }
        let calc = text(&s, "prgcalc1").replace(' ', "");
        if calc != "par4" {
            return Err(format!("Blade Fury prgcalc1 {calc:?}, the port covers par4"));
        }
        let missile = text(&s, "cltmissilea").to_string();
        let missile_bytes = read(MISSILES_TXT)?;
        let missiles = tsv_rows(&missile_bytes);
        let m = missiles.iter().find(|r| text(r, "Missile") == missile.as_str()).ok_or(format!("missiles.txt has no row {missile}"))?;
        let map = json_of(read, MISSILES_JSON)?;
        let plan = cast::missile_unit_plan(read, &map, m, BLADE_FURY, text(&s, "skill"), Creation::Single, 0)?;
        *FURY.lock().map_err(|_| "Blade Fury lock poisoned")? = Some(Arc::new(FurySource {
            plan: plan.clone(),
            row: MissileRow::find(&Tsv::parse(&missile_bytes), &missile),
            reload: int(&s, "Param4").unwrap_or(0),
        }));
        Ok(plan)
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let src = FURY.lock().ok().and_then(|f| f.clone()).ok_or("Blade Fury source unavailable")?;
            let dir = floor_dir(cast.origin, cast.target).unwrap_or(cast.facing);
            let life_s = wall_life(cast, src.row.as_ref(), dir, src.plan.range_s());
            let mut blade = EffectUnit::missile(&src.plan, cast, cast.origin, dir, 0.0);
            blade.life_s = life_s;
            blade.label = format!("{} blade", src.plan.skill_name);
            blade.policies.push(format!(
                "Blade Fury (skills.txt 266, repeat 1, Param4 {}): initial {} ({:.1} world/s, {life_s:.2} s) at release, then one blade every {} game ticks while held toward live cursor aim; {OFF_ENV}=0 off",
                src.reload, src.plan.missile, src.plan.speed_world_per_s, src.reload.max(0) + 1
            ));
            println!("906 assassin: Blade Fury blade {} toward {:?}, {life_s:.2} s, release {:.3} s", src.plan.missile, world_cell(cast.target), cast.release.time);
            Ok(vec![blade])
        })())
    }
    fn ticker(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        let reload = FURY.lock().ok().and_then(|f| f.as_ref().map(|s| s.reload)).unwrap_or(5);
        let release_frame = (cast.release.time.max(0.0) * HZ).ceil() as u32;
        let cadence = (reload.max(0) + 1) as u32;
        Some(Box::new(BladeFuryTicker { release_frame, cadence }))
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Psychic Hammer (253), Dragon Tail (270), Mind Blast (273), Dragon Flight (275), Martial Arts 0xA3 releases
// ---------------------------------------------------------------------------------------------------------------

const PSYCHIC_HAMMER_HIT_PROGRAM: &str = "data/hd/vfx/particles/overlays/common/psychic_hammer_hit/vfx_psychic_hammer_hit.particles";
const DRAGON_FLIGHT_PROGRAM: &str = "data/hd/vfx/particles/overlays/assassin/dragonflight/vfx_assassin_dragonflight.particles";
const FIRE_HIT_PROGRAM: &str = "data/hd/vfx/particles/overlays/common/fire_hit/fire_hit.particles";
const FIST_IMPACT_PROGRAM: &str = "data/hd/vfx/particles/overlays/common/assassinfistimpact/vfx_assassin_fist_impact.particles";
const EXP_ARROW_EXPLODE_PROGRAM: &str = "data/hd/vfx/particles/missiles/exp_arrow_explode/vfx_exp_arrow_explode.particles";
const GROUND_FIRE_SMALL_PROGRAM: &str = "data/hd/vfx/particles/missiles/ground_fire_small/vfx_ground_fire_small.particles";
const ELECTRIC_NOVA_PROGRAM: &str = "data/hd/vfx/particles/missiles/electric_nova/electric_nova_missile.particles";
const CHARGED_BOLT_PROGRAM: &str = "data/hd/vfx/particles/missiles/charged_bolt/ChragedBolt.particles";
const ICE_EXPLODE_PROGRAM: &str = "data/hd/vfx/particles/missiles/Ice_IceArrowExplode/fx_ice_arrow_explode.particles";
const ICE_BREAK_PROGRAM: &str = "data/hd/vfx/particles/missiles/ice_break_small/fx_ice_break_sml.particles";
const METEOR_INDICATOR_PROGRAM: &str = "data/hd/vfx/particles/missiles/meteor_target_indicator/vfx_meteor_target_indicator.particles";
const METEOR_PROGRAM: &str = "data/hd/vfx/particles/missiles/meteor/vfx_meteor.particles";
const METEOR_FIRE_PROGRAM: &str = "data/hd/vfx/particles/missiles/meteor/vfx_meteor_fire.particles";
const ROYAL_LIGHTNING_PROGRAM: &str = "data/hd/vfx/particles/missiles/lightning_strike/Lightning_BR.particles";
const ICE_BOLT_PROGRAM: &str = "data/hd/vfx/particles/missiles/ice_bolt/fx_ice_projectile_bolt_fr_a.particles";
const TIGER_RELEASE_PROGRAMS: [&str; 3] = [
    "data/hd/vfx/particles/overlays/common/tigerstrike_1/vfx_assassin_tiger_strike_1.particles",
    "data/hd/vfx/particles/overlays/common/tigerstrike_2/vfx_assassin_tiger_strike_2.particles",
    "data/hd/vfx/particles/overlays/common/tigerstrike_3/vfx_assassin_tiger_strike_3.particles",
];
const COBRA_RELEASE_PROGRAMS: [&str; 3] = [
    "data/hd/vfx/particles/overlays/assassin/cobrastrike_1/vfx_assassin_cobrastrike_1.particles",
    "data/hd/vfx/particles/overlays/assassin/cobrastrike_2/vfx_assassin_cobrastrike_2.particles",
    "data/hd/vfx/particles/overlays/assassin/cobrastrike_3/vfx_assassin_cobrastrike_3.particles",
];

struct PsychicHammer;

impl CastSkill for PsychicHammer {
    fn id(&self) -> u32 { PSYCHIC_HAMMER }
    fn sources(&self) -> &'static [&'static str] {
        &["installed Psychic Hammer 253 (castoverlay psychic_hammer_curse + psychic_hammer_hit at target)"]
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let s = skill_row(read, PSYCHIC_HAMMER)?;
        let overlays = tsv_rows(&read(crate::map_particles::castapi::castoverlay::OVERLAY_TXT)?);
        let mut plan = super::clip_plan(PSYCHIC_HAMMER, "Psychic Hammer", PSYCHIC_HAMMER_HIT_PROGRAM, 0.72);
        plan.missile = "psychic_hammer_hit".into();
        if let Ok(c) = super::class_caster(read, &s, &overlays) {
            plan.caster = c;
        }
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        let mut u = EffectUnit::ground(plan, cast, cast.target, 0.0, plan.range_s());
        u.label = "Psychic Hammer hit".into();
        Some(Ok(vec![u]))
    }
}

struct MindBlast;

impl CastSkill for MindBlast {
    fn id(&self) -> u32 { MIND_BLAST }
    fn sources(&self) -> &'static [&'static str] {
        &["installed skills.txt Mind Blast 273 (cltmissilea mindblast center + tgtoverlay fist_will_cast)"]
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let map = json_of(read, MISSILES_JSON)?;
        let rows = tsv_rows(&read(MISSILES_TXT)?);
        let mut plan = cast::explosion_plan(read, &map, &rows, "mindblast center", MIND_BLAST, "Mind Blast")?;
        if plan.range_s() < 1.0 {
            plan.range_frames = 1.0 * HZ;
        }
        let overlays = tsv_rows(&read(crate::map_particles::castapi::castoverlay::OVERLAY_TXT)?);
        if let Ok(tgt) = super::named_overlay(read, "fist_will_cast", &overlays) {
            let mut sub = super::clip_plan(MIND_BLAST, "Mind Blast", &tgt.program, 0.8);
            sub.missile = "fist_will_cast".into();
            sub.offset = tgt.offset;
            plan.subs.push(SubPlan { role: SubRole::Unit, plan: sub });
        }
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        let mut burst = EffectUnit::ground(plan, cast, cast.target, 0.0, plan.range_s());
        burst.label = "Mind Blast mindblast center".into();
        let mut units = vec![burst];
        if let Some(tgt) = plan.subs.iter().find(|s| s.role == SubRole::Unit) {
            let mut ov = EffectUnit::ground(&tgt.plan, cast, cast.target, 0.0, tgt.plan.range_s());
            ov.label = "Mind Blast fist_will_cast".into();
            units.push(ov);
        }
        Some(Ok(units))
    }
}

struct TargetBurst {
    id: u32,
    name: &'static str,
    missile: &'static str,
    life_s: f32,
}

impl CastSkill for TargetBurst {
    fn id(&self) -> u32 { self.id }
    fn sources(&self) -> &'static [&'static str] {
        &["installed skills.txt cltmissile (Dragon Tail 270 dragontail missile / Mind Blast 273 mindblast center)"]
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let map = json_of(read, MISSILES_JSON)?;
        let rows = tsv_rows(&read(MISSILES_TXT)?);
        let mut plan = cast::explosion_plan(read, &map, &rows, self.missile, self.id, self.name)?;
        if plan.range_s() < self.life_s {
            plan.range_frames = self.life_s * HZ;
        }
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        let mut u = EffectUnit::ground(plan, cast, cast.target, 0.0, plan.range_s());
        u.label = format!("{} {}", self.name, self.missile);
        if self.id == DRAGON_TAIL {
            // Dragon Tail fire kick detonation (`explosion_medium_1` -> `explosionmed_hd_1`) at target impact.
            crate::map_particles::castapi::push_hit(crate::map_particles::castapi::HitEvent {
                skill: self.name.into(),
                missile: self.missile.into(),
                after_cast_s: cast.release.time.max(0.0),
                world: cast.target,
                hit_sound: Some("explosion_medium_1".into()),
                wall: false,
            });
        }
        Some(Ok(vec![u]))
    }
}

struct DragonTalon;

impl CastSkill for DragonTalon {
    fn id(&self) -> u32 { DRAGON_TALON }
    fn sources(&self) -> &'static [&'static str] {
        &["installed Dragon Talon 255 (KK kick sequence + assassinfootimpact impact overlay)"]
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let overlays = tsv_rows(&read(crate::map_particles::castapi::castoverlay::OVERLAY_TXT)?);
        let program = super::named_overlay(read, "assassinfootimpact", &overlays)
            .map(|c| c.program)
            .unwrap_or_else(|_| FIST_IMPACT_PROGRAM.to_owned());
        let mut plan = super::clip_plan(DRAGON_TALON, "Dragon Talon", &program, 0.56);
        plan.missile = "assassinfootimpact".into();
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        let mut u = EffectUnit::ground(plan, cast, cast.target, 0.0, plan.range_s());
        u.label = "Dragon Talon kick impact".into();
        u.light = false;
        Some(Ok(vec![u]))
    }
}

struct DragonFlight;

impl CastSkill for DragonFlight {
    fn id(&self) -> u32 { DRAGON_FLIGHT }
    fn sources(&self) -> &'static [&'static str] {
        &["installed Dragon Flight 275 (overlay dragonflight at takeoff and arrival)"]
    }
    fn plan(&self, _read: Read) -> Result<MissilePlan, String> {
        let mut plan = super::clip_plan(DRAGON_FLIGHT, "Dragon Flight", DRAGON_FLIGHT_PROGRAM, 0.8);
        plan.missile = "dragonflight".into();
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        let mut take_off = EffectUnit::ground(plan, cast, cast.origin, 0.0, plan.range_s());
        take_off.delay_s = 0.0;
        take_off.label = "Dragon Flight takeoff".into();
        let mut land = EffectUnit::ground(plan, cast, cast.target, 0.0, plan.range_s());
        land.label = "Dragon Flight arrival".into();
        // Dragon Flight arrival kick impact (`assassin_kick_1`) at target following `sorceress_teleport`.
        crate::map_particles::castapi::push_hit(crate::map_particles::castapi::HitEvent {
            skill: "Dragon Flight".into(),
            missile: "dragonflight".into(),
            after_cast_s: cast.release.time.max(0.0),
            world: cast.target,
            hit_sound: Some("assassin_kick_1".into()),
            wall: false,
        });
        Some(Ok(vec![take_off, land]))
    }
}

/// Installed Martial Arts release metadata cached by [`RoyalStrike::plan`] so `0xA3` releases use the
/// exact installed entity offsets, meteor indicator root rotation, and meteor fall payload.
#[derive(Clone, Debug)]
struct MaReleaseMeta {
    exp_arrow_offset: [f32; 3],
    ice_explode_offset: [f32; 3],
    charged_bolt_offset: [f32; 3],
    meteor_center_s: f32,
    meteor_indicator_rot: Option<[f32; 4]>,
    meteor_fall_payload: ([i64; 3], [i64; 3], u32),
}

impl Default for MaReleaseMeta {
    fn default() -> Self {
        // Installed defaults (missiles.txt royalstrikemeteorcenter CltParam1=59, CltParam2=25, CltParam3=15, Range=60;
        // exp_arrow_explode y=4.0; ice_arrow_explode (0, 5.0, 1.5); charged_bolt y=-0.25).
        Self {
            exp_arrow_offset: [0.0, 4.0, 0.0],
            ice_explode_offset: [0.0, 5.0, 1.5],
            charged_bolt_offset: [0.0, -0.25, 0.0],
            meteor_center_s: 60.0 / HZ,
            meteor_indicator_rot: Some([0.0, std::f32::consts::FRAC_1_SQRT_2 * 0.541_196_1, 0.0, 0.923_879_5]),
            meteor_fall_payload: ([-15 * 59 * 2048, 0, 25 * 59 * 2048], [15 * 2048, 0, -25 * 2048], 59),
        }
    }
}

static MA_META: Mutex<Option<MaReleaseMeta>> = Mutex::new(None);

fn ma_meta() -> MaReleaseMeta {
    MA_META.lock().ok().and_then(|g| g.clone()).unwrap_or_default()
}

/// Packs all Martial Arts `0xA3` release missiles and overlays under Phoenix Strike (280) so Assassin worlds
/// prebind every release program eagerly at load time (zero first-kick lazy-bind hitches and zero missing-catalogue
/// errors across Tiger Strike, Cobra Strike, Fists of Fire, Claws of Thunder, Blades of Ice, and Phoenix Strike).
struct RoyalStrike;

impl CastSkill for RoyalStrike {
    fn id(&self) -> u32 { ROYAL_STRIKE }
    fn sources(&self) -> &'static [&'static str] {
        &["installed Royal Strike / Phoenix Strike 280 and Martial Arts 0xA3 charge-up release missiles & overlays"]
    }
    fn units_later(&self) -> bool {
        true
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        use crate::map_particles::castapi::{firewall::source_program, meteor, meteor_indicator};
        let map = json_of(read, MISSILES_JSON)?;
        let rows = tsv_rows(&read(MISSILES_TXT)?);
        let row_of = |name: &str| {
            rows.iter()
                .find(|r| text(r, "Missile") == name)
                .ok_or_else(|| format!("missing {name} row"))
        };
        let cl_row = row_of("royalstrikechainlightning")?;
        let mut plan = cast::missile_unit_plan(read, &map, cl_row, ROYAL_STRIKE, "Phoenix Strike", Creation::Single, 0)?;

        let mut meta = MaReleaseMeta::default();
        let mut add_sub = |sub: MissilePlan| {
            if !plan.subs.iter().any(|existing| existing.plan.program.eq_ignore_ascii_case(&sub.program)) {
                plan.subs.push(unit_sub(sub));
            }
        };

        // Velocity missiles (moving bolts / novas).
        for (missile, label) in [
            ("clawsofthundernova", "Claws of Thunder"),
            ("clawsofthunderbolt", "Claws of Thunder"),
            ("royalstrikechaosice", "Phoenix Strike"),
        ] {
            if let Ok(r) = row_of(missile) {
                let sub = cast::missile_unit_plan(read, &map, r, ROYAL_STRIKE, label, Creation::Single, 0).or_else(|_| {
                    let (entity, program, offset) = source_program(read, &map, missile, label)?;
                    let range = int(r, "Range").unwrap_or(16).max(1) as f32;
                    let mut p = super::clip_plan(ROYAL_STRIKE, label, &program, range / HZ);
                    p.missile = missile.into();
                    p.entity = entity;
                    p.offset = offset;
                    Ok::<MissilePlan, String>(p)
                });
                if let Ok(sub) = sub {
                    if missile == "clawsofthunderbolt" {
                        meta.charged_bolt_offset = sub.offset;
                    }
                    add_sub(sub);
                }
            }
        }

        // Stationary explosion / ground-effect missiles.
        for (missile, label) in [
            ("fistsoffireexplode", "Fists of Fire"),
            ("fistsoffirefirewall", "Fists of Fire"),
            ("bladesoficeexplode", "Blades of Ice"),
            ("bladesoficecubes", "Blades of Ice"),
            ("royalstrikemeteor", "Phoenix Strike"),
        ] {
            if let Ok(sub) = cast::explosion_plan(read, &map, &rows, missile, ROYAL_STRIKE, label) {
                match missile {
                    "fistsoffireexplode" => meta.exp_arrow_offset = sub.offset,
                    "bladesoficeexplode" => meta.ice_explode_offset = sub.offset,
                    _ => {}
                }
                add_sub(sub);
            }
        }

        // Phoenix Strike meteor target indicator (`royalstrikemeteorcenter`) + fall payload + Meteor ground flames.
        if let Ok(center_row) = row_of("royalstrikemeteorcenter") {
            let range = int(center_row, "Range").unwrap_or(60).max(1) as f32;
            meta.meteor_center_s = range / HZ;
            if let Ok(payload) = meteor::fall_payload(center_row) {
                meta.meteor_fall_payload = payload;
            }
            if let Ok((entity, program, offset)) = source_program(read, &map, "royalstrikemeteorcenter", "Phoenix Strike") {
                if let Ok(def) = json_of(read, &format!("data/hd/missiles/{entity}.json")) {
                    meta.meteor_indicator_rot = meteor_indicator::root_rotation(&def);
                }
                let mut ind = super::clip_plan(ROYAL_STRIKE, "Phoenix Strike", &program, range / HZ);
                ind.missile = "royalstrikemeteorcenter".into();
                ind.entity = entity;
                ind.offset = offset;
                add_sub(ind);
            }
        }
        if let Ok((entity, program, offset)) = source_program(read, &map, "royalstrikemeteorfire", "Meteor") {
            let mut mfire = super::clip_plan(ROYAL_STRIKE, "Phoenix Strike", &program, 37.0 / HZ);
            mfire.missile = "royalstrikemeteorfire".into();
            mfire.entity = entity;
            mfire.offset = offset;
            add_sub(mfire);
        }

        // Martial Arts impact, release, and orbiting charge-up overlays (handles both `name.json` and `stem_N.json`
        // so Tiger Strike 1-3, Cobra Strike 1-3, and all 18 progressive charge orbs prebind eagerly with zero hitches).
        if let Ok(ov_bytes) = read(crate::map_particles::castapi::castoverlay::OVERLAY_TXT) {
            let overlays = tsv_rows(&ov_bytes);
            let ma_overlays = [
                "fire_hit",
                "assassinfistimpact",
                "tigerstrike1",
                "tigerstrike2",
                "tigerstrike3",
                "cobrastrike1",
                "cobrastrike2",
                "cobrastrike3",
                "progressive_damage_1",
                "progressive_damage_2",
                "progressive_damage_3",
                "progressive_steal_1",
                "progressive_steal_2",
                "progressive_steal_3",
                "progressive_other_1",
                "progressive_other_2",
                "progressive_other_3",
                "progressive_fire_1",
                "progressive_fire_2",
                "progressive_fire_3",
                "progressive_cold_1",
                "progressive_cold_2",
                "progressive_cold_3",
                "progressive_lightning_1",
                "progressive_lightning_2",
                "progressive_lightning_3",
            ];
            for name in ma_overlays {
                let Some(row) = overlays.iter().find(|r| text(r, "overlay").eq_ignore_ascii_case(name)) else {
                    continue;
                };
                let ch = text(row, "Character").to_ascii_lowercase();
                if ch.is_empty() {
                    continue;
                }
                let mut candidates = vec![format!("data/hd/overlays/{ch}/{}.json", name.to_ascii_lowercase())];
                if let Some(last) = name.chars().last().filter(|c| c.is_ascii_digit()) {
                    let stem = &name[..name.len() - 1];
                    if !stem.ends_with('_') {
                        candidates.push(format!("data/hd/overlays/{ch}/{}_{last}.json", stem.to_ascii_lowercase()));
                    }
                }
                for path in candidates {
                    if let Ok(def) = json_of(read, &path)
                        && let Ok((program, offset, _)) = crate::map_particles::castapi::castoverlay::overlay_program(&def, &path)
                    {
                        let mut ov_plan = super::clip_plan(ROYAL_STRIKE, "Martial Arts", &program, 0.72);
                        ov_plan.missile = name.into();
                        ov_plan.offset = offset;
                        add_sub(ov_plan);
                        break;
                    }
                }
            }
        }

        if let Ok(mut g) = MA_META.lock() {
            *g = Some(meta);
        }
        Ok(plan)
    }
    fn spawn(&self, _plan: &MissilePlan, _cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some(Ok(Vec::new()))
    }
}

fn static_unit_opts(program: &str, at: [f32; 3], offset: [f32; 3], delay_s: f32, life_s: f32, light: bool, label: &str) -> EffectUnit {
    EffectUnit {
        missile: None,
        program: program.into(),
        anchor: at,
        delay_s,
        life_s,
        offset,
        track: None,
        missile_frames: Some((life_s * HZ, HZ)),
        motion: Arc::new(crate::map_particles::castapi::Fixed { dir: [0.0, 0.0, 1.0] }),
        running_for_life: true,
        hide_at_end: false,
        light,
        label: label.into(),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    }
}

fn bolt_unit_opts(
    program: &str,
    at: [f32; 3],
    offset: [f32; 3],
    dir: [f32; 3],
    speed: f32,
    life_s: f32,
    light: bool,
    label: &str,
) -> EffectUnit {
    EffectUnit {
        missile: None,
        program: program.into(),
        anchor: at,
        delay_s: 0.0,
        life_s,
        offset,
        track: None,
        missile_frames: Some((life_s * HZ, HZ)),
        motion: Arc::new(crate::map_particles::castapi::Straight { dir, speed, range_s: life_s }),
        running_for_life: false,
        hide_at_end: false,
        light,
        label: label.into(),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    }
}

/// Outward curving/spiraling track for Phoenix Strike Charge 2 (`royalstrikechainlightning`, classic `pCltDoFunc 8`)
/// and Charge 3 (`royalstrikechaosice`, classic `pCltDoFunc 58`), with smooth tangent heading so missile ribbons
/// and bolts align cleanly along their travel curve.
struct SpiralBoltMotion {
    base_angle: f32,
    angular_vel: f32,
    speed: f32,
    range_s: f32,
}

impl SpiralBoltMotion {
    fn sample(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let tc = t.clamp(0.0, self.range_s);
        let r = self.speed * tc;
        let theta = self.base_angle + self.angular_vel * tc;
        let (st, ct) = theta.sin_cos();
        let pos = [r * ct, 0.0, r * st];
        // Derivative of (r*cos(theta), r*sin(theta)) = (v*cos - r*w*sin, v*sin + r*w*cos).
        let vx = self.speed * ct - r * self.angular_vel * st;
        let vz = self.speed * st + r * self.angular_vel * ct;
        let mag = vx.hypot(vz).max(1e-5);
        (pos, [vx / mag, 0.0, vz / mag])
    }
}

impl EffectMotion for SpiralBoltMotion {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        self.sample(t)
    }
    fn speed_at(&self, t: f32) -> f32 {
        let tc = t.clamp(0.0, self.range_s);
        let r = self.speed * tc;
        self.speed.hypot(r * self.angular_vel)
    }
}

fn spiral_bolt_unit(
    program: &str,
    at: [f32; 3],
    base_angle: f32,
    angular_vel: f32,
    speed: f32,
    life_s: f32,
    light: bool,
    label: &str,
) -> EffectUnit {
    EffectUnit {
        missile: None,
        program: program.into(),
        anchor: at,
        delay_s: 0.0,
        life_s,
        offset: [0.0; 3],
        track: None,
        missile_frames: Some((life_s * HZ, HZ)),
        motion: Arc::new(SpiralBoltMotion { base_angle, angular_vel, speed, range_s: life_s }),
        running_for_life: false,
        hide_at_end: false,
        light,
        label: label.into(),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    }
}

/// Build the original release VFX units for
/// Tiger Strike (254), Fists of Fire (259), Cobra Strike (265), Claws of Thunder (269),
/// Blades of Ice (274), and Phoenix Strike (280) at server-confirmed hit target `at` (plan HD) for charge `param` (1..=3).
pub fn ma_release_units(skill: u32, param: u8, at: [f32; 3]) -> Option<Vec<EffectUnit>> {
    use crate::map_particles::castapi::{meteor::MeteorFall, meteor_indicator::Root, push_hit, push_life, HitEvent, LifeEvent};
    let tier = param.clamp(1, 3) as usize;
    let meta = ma_meta();
    let queue_sound = |missile: &str, after_cast_s: f32, life_s: f32| {
        push_life(LifeEvent {
            skill,
            missile: missile.into(),
            program: String::new(),
            after_cast_s,
            life_s,
            world: at,
            live_end: false,
        });
    };
    let queue_hit = |skill_name: &str, missile: &str, sound: &str, after_cast_s: f32| {
        push_hit(HitEvent {
            skill: skill_name.into(),
            missile: missile.into(),
            after_cast_s,
            world: at,
            hit_sound: Some(sound.into()),
            wall: false,
        });
    };
    let units = match skill {
        TIGER_STRIKE => {
            queue_hit("Tiger Strike", "tigerstrike", "assassin_chargeup_tiger_1", 0.0);
            vec![
                static_unit_opts(TIGER_RELEASE_PROGRAMS[tier - 1], at, [0.0; 3], 0.0, 0.72, true, "Tiger Strike release"),
                static_unit_opts(FIST_IMPACT_PROGRAM, at, [0.0; 3], 0.0, 0.56, false, "Tiger Strike impact"),
            ]
        }
        COBRA_STRIKE => {
            queue_hit("Cobra Strike", "cobrastrike", "assassin_chargeup_cobra_1", 0.0);
            vec![static_unit_opts(COBRA_RELEASE_PROGRAMS[tier - 1], at, [0.0; 3], 0.0, 0.72, true, "Cobra Strike release")]
        }
        FISTS_OF_FIRE => {
            queue_hit("Fists of Fire", "fistsoffire", "explosion_medium_1", 0.0);
            let mut u = if tier == 1 {
                vec![static_unit_opts(FIRE_HIT_PROGRAM, at, [0.0; 3], 0.0, 0.64, true, "Fists of Fire hit")]
            } else {
                vec![static_unit_opts(
                    EXP_ARROW_EXPLODE_PROGRAM,
                    at,
                    meta.exp_arrow_offset,
                    0.0,
                    0.64,
                    true,
                    "Fists of Fire explode",
                )]
            };
            if tier >= 3 {
                queue_sound("firesmall", 0.08, 2.56);
                for (i, [dx, dz]) in [[0.0, 0.0], [2.5, 0.0], [-2.5, 0.0], [0.0, 2.5], [0.0, -2.5]].into_iter().enumerate() {
                    u.push(static_unit_opts(
                        GROUND_FIRE_SMALL_PROGRAM,
                        [at[0] + dx, at[1], at[2] + dz],
                        [0.0; 3],
                        0.08,
                        2.56,
                        i == 0,
                        "Fists of Fire burn",
                    ));
                }
            }
            u
        }
        CLAWS_OF_THUNDER => {
            let mut u = Vec::new();
            if tier == 1 {
                u.push(static_unit_opts(ROYAL_LIGHTNING_PROGRAM, at, [0.0; 3], 0.0, 0.48, true, "Claws of Thunder strike"));
                queue_sound("royalstrikechainlightning", 0.0, 0.48);
            } else {
                for i in 0..16 {
                    let a = (i as f32) * std::f32::consts::TAU / 16.0;
                    u.push(bolt_unit_opts(
                        ELECTRIC_NOVA_PROGRAM,
                        at,
                        [0.0; 3],
                        [a.cos(), 0.0, a.sin()],
                        56.25,
                        0.52,
                        i % 4 == 0,
                        "Claws of Thunder nova",
                    ));
                }
                queue_sound("royalstrikechainlightning", 0.0, 0.52);
                if tier >= 3 {
                    for i in 0..8 {
                        let a = (i as f32) * std::f32::consts::TAU / 8.0 + 0.2;
                        u.push(bolt_unit_opts(
                            CHARGED_BOLT_PROGRAM,
                            at,
                            meta.charged_bolt_offset,
                            [a.cos(), 0.0, a.sin()],
                            28.125,
                            1.6,
                            i % 4 == 0,
                            "Claws of Thunder bolt",
                        ));
                    }
                }
            }
            u
        }
        BLADES_OF_ICE => {
            queue_sound("bladesoficeexplode", 0.0, 0.64);
            let mut u = vec![static_unit_opts(
                ICE_EXPLODE_PROGRAM,
                at,
                meta.ice_explode_offset,
                0.0,
                0.64,
                true,
                "Blades of Ice explode",
            )];
            if tier >= 2 {
                queue_sound("bladesoficecubes", 0.05, 1.2);
                for (i, [dx, dz]) in [[0.0, 0.0], [2.2, 0.0], [-2.2, 0.0], [0.0, 2.2], [0.0, -2.2]].into_iter().enumerate() {
                    u.push(static_unit_opts(
                        ICE_BREAK_PROGRAM,
                        [at[0] + dx, at[1], at[2] + dz],
                        [0.0; 3],
                        0.05,
                        1.2,
                        i == 0,
                        "Blades of Ice shards",
                    ));
                }
            }
            u
        }
        ROYAL_STRIKE => {
            match tier {
                1 => {
                    let impact_s = meta.meteor_center_s;
                    let (pos, vel, frames) = meta.meteor_fall_payload;
                    let fall = MeteorFall::from_payload(pos, vel, frames);
                    let fall_anchor = [at[0] + fall.start[0], at[1] + fall.start[1], at[2] + fall.start[2]];
                    queue_sound("royalstrikemeteorcenter", 0.0, impact_s);
                    queue_hit("Phoenix Strike", "royalstrikemeteorcenter", "sorceress_meteor_impact", impact_s);
                    queue_sound("meteorfire", impact_s + 0.04, 1.48);
                    let mut indicator = static_unit_opts(
                        METEOR_INDICATOR_PROGRAM,
                        at,
                        [0.0; 3],
                        0.0,
                        impact_s,
                        true,
                        "Phoenix Strike meteor ring",
                    );
                    indicator.motion = Arc::new(Root { dir: [0.0, 0.0, 1.0], q: meta.meteor_indicator_rot });
                    let meteor_fall = EffectUnit {
                        missile: None,
                        program: METEOR_PROGRAM.into(),
                        anchor: fall_anchor,
                        delay_s: 0.0,
                        life_s: impact_s,
                        offset: [0.0; 3],
                        track: None,
                        missile_frames: Some((impact_s * HZ, HZ)),
                        motion: Arc::new(fall),
                        running_for_life: false,
                        hide_at_end: false,
                        light: true,
                        label: "Phoenix Strike meteor".into(),
                        host_ints: Vec::new(),
                        seed: None,
                        policies: Vec::new(),
                        model_missile: false,
                    };
                    let mut u = vec![
                        indicator,
                        meteor_fall,
                        static_unit_opts(
                            EXP_ARROW_EXPLODE_PROGRAM,
                            at,
                            meta.exp_arrow_offset,
                            impact_s,
                            0.64,
                            true,
                            "Phoenix Strike meteor explode",
                        ),
                    ];
                    for (i, [dx, dz]) in [[0.0, 0.0], [2.5, 0.0], [-2.5, 0.0], [0.0, 2.5], [0.0, -2.5]].into_iter().enumerate() {
                        u.push(static_unit_opts(
                            METEOR_FIRE_PROGRAM,
                            [at[0] + dx, at[1], at[2] + dz],
                            [0.0; 3],
                            impact_s + 0.04,
                            1.48,
                            i == 0,
                            "Phoenix Strike meteor fire",
                        ));
                    }
                    u
                }
                2 => {
                    queue_sound("royalstrikechainlightning", 0.0, 1.6);
                    (0..8).map(|i| {
                        let a = (i as f32) * std::f32::consts::TAU / 8.0;
                        let spin = if i % 2 == 0 { 1.35 } else { -1.35 };
                        spiral_bolt_unit(
                            ROYAL_LIGHTNING_PROGRAM,
                            at,
                            a,
                            spin,
                            46.0,
                            1.4,
                            i % 2 == 0,
                            "Phoenix Strike chain lightning",
                        )
                    }).collect()
                }
                _ => {
                    queue_sound("royalstrikechaosice", 0.0, 1.6);
                    (0..16).map(|i| {
                        let a = (i as f32) * std::f32::consts::TAU / 16.0;
                        let spin = if i % 2 == 0 { 0.55 } else { -0.55 };
                        spiral_bolt_unit(
                            ICE_BOLT_PROGRAM,
                            at,
                            a,
                            spin,
                            37.5,
                            1.6,
                            i % 4 == 0,
                            "Phoenix Strike chaos ice",
                        )
                    }).collect()
                }
            }
        }
        _ => return None,
    };
    Some(units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lob_frames_follow_the_0x400_distance_rule() {
        // stored velocity of Vel 12: (12 << 8) * 75 / 100 = 2304.
        let v = d2r_game::missile_collision::stored_vel(12);
        assert_eq!(v, 2304);
        // distance 10 subtiles: (10 << 16) / (16 * 2304) = 17.
        assert_eq!(lob_frames([0, 0], [10, 0], v), 17);
        // max + min / 2: (8, 4) -> 10.
        assert_eq!(lob_frames([0, 0], [8, -4], v), 17);
        // farther lobs take more frames, so they rise higher (user note: Shock Web arcs higher when farther).
        let near = super::super::volcano::lob_heights(LOB_HEIGHT, lob_frames([0, 0], [4, 0], v), 20);
        let far = super::super::volcano::lob_heights(LOB_HEIGHT, lob_frames([0, 0], [16, 0], v), 40);
        assert!(far.iter().max() > near.iter().max());
        assert_eq!(lob_frames([0, 0], [0, 0], v), 1);
    }

    #[test]
    fn lob_path_lands_on_the_aim_without_a_grid() {
        let row = MissileRow::find(&Tsv::parse(b"Missile\tVel\tMaxVel\tRange\tSize\tCollideType\nbomb in air\t12\t12\t50\t1\t6\n"), "bomb in air").unwrap();
        let lob = lob_path(&row, None, [1.0, 0.0, 1.0], [10, 0]);
        assert_eq!(lob.frames, 17);
        assert_eq!(lob.ticks, 17);
        assert_eq!(lob.delta.len(), 18);
        assert!((lob.landing[0] - 21.0).abs() < 1e-3 && (lob.landing[1] - 1.0).abs() < 1e-3, "{:?}", lob.landing);
        assert_eq!(lob.heights.len(), 18);
        assert!(lob.heights[8] > lob.heights[0], "{:?}", lob.heights);
        // InitProjectile's integer gravity leaves z = -gravity * n / 2 after n updates (not exactly 0).
        let peak = lob.heights.iter().cloned().fold(0.0f32, f32::max);
        assert!(lob.heights[17] < 0.25 * peak, "{:?}", lob.heights);
    }

    #[test]
    fn shock_web_scatter_follows_the_seeded_area_rule() {
        assert_eq!(shock_count_radius(6, 4, 1, 0), (6, 2));
        assert_eq!(shock_count_radius(6, 4, 8, 3), (9, 3));
        let pts = scatter([100, 50], [90, 50], 6, 2);
        // first two rolls of seed (100, 666), each & 3 (power of two) - 2 + base.
        let mut s = D2Seed { lo: 100, hi: 666 };
        let x = i64::from(s.roll_limited(4)) - 2 + 100;
        let y = i64::from(s.roll_limited(4)) - 2 + 50;
        assert_eq!(pts.len(), 6);
        assert_eq!(pts[0], [x, y]);
        assert!(pts.iter().all(|p| (98..=101).contains(&p[0]) && (48..=51).contains(&p[1])));
        // points within distance^2 < 4 of the caster are skipped.
        let near = scatter([100, 50], [100, 50], 40, 2);
        assert!(near.iter().all(|p| (p[0] - 100).pow(2) + (p[1] - 50).pow(2) >= 4));
        assert!(near.len() < 40);
    }

    #[test]
    fn blade_fury_charge_counter_follows_the_client_do() {
        let mut st = None;
        let t = 1.0 / HZ;
        // a new state fires at once, then 5 dos without a blade, then the sixth fires again.
        let fired: Vec<bool> = (0..7).map(|k| charge_do(&mut st, k as f32 * t, 5)).collect();
        assert_eq!(fired, [true, false, false, false, false, false, true]);
        // a gap beyond the 7 frame refresh timeout starts a new state: a blade at once.
        let mut st = None;
        assert!(charge_do(&mut st, 0.0, 5));
        assert!(!charge_do(&mut st, 0.5, 5));
        assert!(charge_do(&mut st, 0.5 + 8.0 * t, 5));
    }
    /// CPU ribbon probe of the Blade Fury program. Packs
    /// `bladefury_missile.particles` with cast's options and a flying owner (ribbon harness), then lists
    /// each record (layer, renderer, ribbon mode) and, per frame, the live particles of each layer and the drawn
    /// segments of each ribbon record. Answers whether layer 2 (Diablo_Uber_Ribbon) has live points and segments.
    #[test]
    #[ignore = "reads the installed game (D2R_GAME_FILES); CPU only"]
    fn bladefury_ribbon_probe() {
        use crate::map_particles::native_particles::NativeEffect;
        use crate::prepared::effect_fixture::EffectFixture;
        use crate::prepared::packaging::{self, SimulationHost, PackOptions, EffectSimulation, EffectSpec};
        use d2r_assets::prepared::{Inputs, Outputs, Preparer};
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        const FRAMES: usize = 90;
        fn sim() -> InstanceConfig {
            InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() }
        }
        // bladefragment2: 51.5625 world/s (log of round amasn5), identity heading.
        fn fly() -> packaging::EffectFlight {
            packaging::EffectFlight { sim: sim(), velocity: [51.5625, 0.0, 0.0], q: [0.0, 0.0, 0.0, 1.0], range_s: None }
        }
        struct P(String);
        impl Preparer for P {
            fn kind(&self) -> String { "bladefury-probe".into() }
            fn version(&self) -> u32 { 1 }
            fn label(&self) -> String { "blade fury ribbon probe".into() }
            fn params(&self) -> Vec<u8> { self.0.clone().into_bytes() }
            fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
                let s = packaging::Session::new(input, "bladefury")?;
                let opt = PackOptions { host: Some(SimulationHost(std::sync::Arc::new(fly()))), soft_all_records: true, painted_meshes: true, axial_quads: true, ..Default::default() };
                let spec = EffectSpec { key: "1204fury".into(), source: self.0.clone(), frames: FRAMES, sim: sim(), soft_ps: false, atlas_screen_aligned: false, lit: false, withhold_capsule_quads: false };
                let n = packaging::pack_with(&s, &spec, &opt, out)?;
                eprintln!("bladefury: {n} records");
                s.write_textures(out)
            }
        }
        let g = d2r_assets::gamefiles::require();
        let source = g.paths().find(|p| p.ends_with("/bladefury_missile.particles")).expect("bladefury_missile.particles").to_owned();
        let fixture = EffectFixture::prepare(&P(source.clone())).unwrap();
        let (j, effect) = fixture.load("1204fury", &source);
        for r in j["records"].as_array().unwrap() {
            eprintln!("record part {} layer {} renderer {} ribbon {} kind {} shader {}", r["part"], r["layer"], r["renderer"], r["ribbon"], r["kind"], r["shader"]);
        }
        eprintln!("ribbonLayers {} policies {} / {}", j["ribbonLayers"], j["ribbonModePolicy"], j["ribbonSlotPolicy"]);
        assert_eq!(j["ribbonLayers"], serde_json::json!([2]));
        let native = NativeEffect::load(g.mirror(), effect.clone()).unwrap();
        for (c, m) in native.configs.iter().zip(&native.ribbons) {
            eprintln!("config layer {} renderer {} particle {} ribbon mode {:?}", c.layer, c.renderer, c.particle, m);
        }
        eprintln!("ribbon uv flags {:?}", native.ribbon_uv);
        let f = fly();
        let mut inst = f.instance(native.program.clone()).unwrap();
        let mut drawn = false;
        for fr in 0..FRAMES {
            f.before_frame(&mut inst, fr);
            inst.tick_frame(1.0 / 60.0).unwrap();
            let live = native.frames(&inst).unwrap();
            let layers: Vec<usize> = (0..inst.pools.len()).map(|l| inst.alive(l)).collect();
            let segs: Vec<(u32, bool)> = effect.records.iter().zip(&live).zip(&native.ribbons).filter(|(_, m)| m.is_some()).map(|((rec, x), _)| (rec.part, x.sample[304..308] != [0; 4])).collect();
            drawn |= layers[2] > 0 && segs.iter().any(|&(_, segment)| segment);
            if fr % 6 == 0 {
                eprintln!("frame {fr}: alive per layer {layers:?}; ribbon records (part, segment drawn) {segs:?}");
                let pts: Vec<String> = inst.pools[2].particles.iter().filter(|p| !p.is_dead()).map(|p| format!("[{:.1},{:.1},{:.1}] id {}/{} life {:.2}", p.spawn_translate[0], p.spawn_translate[1], p.spawn_translate[2], p.self_id, p.parent_self_id, p.life_ratio)).collect();
                eprintln!("  layer 2 points (spawn translate): {}", pts.join("; "));
                let plans = d2r_particles::pvm::capture::plan(&native.program).unwrap();
                let j: serde_json::Value = serde_json::from_str(&inst.frame_json(&plans, fr as u64, 4096)).unwrap();
                for l in j["layers"].as_array().into_iter().flatten().filter(|l| l["index"] == 2) {
                    for (k, p) in l["particles"].as_array().into_iter().flatten().enumerate().filter(|(k, _)| *k == 0 || *k == 5) {
                        let ins: Vec<String> = p["inputs"].as_array().into_iter().flatten().map(|i| {
                            let w: Vec<String> = i["words"].as_array().into_iter().flatten().take(4).map(|x| format!("{:.3}", f32::from_bits(x.as_u64().unwrap_or(0) as u32))).collect();
                            format!("{}[s{} r{}]={}", i["name"].as_str().unwrap_or("?"), i["semantic"], i["resolved"], w.join(","))
                        }).collect();
                        eprintln!("  layer 2 particle {k} inputs: {}", ins.join(" | "));
                    }
                }
                let side: Vec<(u32, Vec<String>)> = effect.records.iter().zip(&live).filter(|(r, _)| r.part == 1 || r.part == 6).map(|(r, x)| (r.part, x.side.keys().map(|k| k.to_string()).collect())).collect();
                eprintln!("  side entries {side:?}");
                if let Some(u) = live.get(1) { eprintln!("  part 1 sample head {:?}", &u.sample[..64]); }
            }
        }
        assert!(drawn, "Blade Fury layer 2 never drew a live ribbon segment");
    }

    #[test]
    #[ignore = "reads installed Might aura and Fire Blast assets"]
    fn installed_might_stencil_and_fireblast_routing() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        // 1. Paladin Might (98), Holy Freeze (114), Redemption (124) match installed EnableAuraStencil layers.
        for (skill, path) in [
            (98u32, "data/hd/vfx/particles/overlays/paladin/aura_might_back/FX_Might_Overlay.particles"),
            (114, "data/hd/vfx/particles/overlays/paladin/holyfreeze/FX_holyfreeze_overlay.particles"),
            (124, "data/hd/vfx/particles/overlays/paladin/redemptionback/FX_Redemption_Overlay.particles"),
        ] {
            let prog = d2r_particles::pvm::EffectProgram::bind(&read(path).unwrap()).unwrap();
            assert!(crate::classfx::paladin_aura::uses_caster_depth(skill), "skill {skill} uses_caster_depth");
            assert!(crate::classfx::paladin_aura::ground_program(path), "skill {skill} ground_program");
            for (li, lp) in prog.layers.iter().enumerate() {
                let any_stencil = (0..lp.renderers.len()).any(|r| {
                    crate::map_particles::native_particles::renderer_properties(&prog, li, r as u64)
                        .unwrap()
                        .get("EnableAuraStencil")
                        .copied()
                        .unwrap_or(0) != 0
                });
                assert_eq!(
                    crate::classfx::paladin_aura::behind_caster(Some(skill), path, li),
                    any_stencil,
                    "skill {skill} layer {li}"
                );
            }
        }
        // 2. Fire Blast ground bomb routes through standard_body with its installed _lod0 model.
        let ground = "data/hd/vfx/particles/missiles/expansion_fire_trauma_ground/expansion_fire_truamaground.particles";
        assert!(crate::map_particles::standard_body::routed(ground));
        let gprog = d2r_particles::pvm::EffectProgram::bind(&read(ground).unwrap()).unwrap();
        let bodies = crate::map_particles::standard_body::Bodies::find(
            &gprog, |_, _| false, |p| read(p).is_ok(),
        ).unwrap().expect("bomb on ground Standard body");
        assert_eq!(bodies.bodies.len(), 1);
        assert!(bodies.bodies[0].model.contains("expansion_fire_trauma_missile"));
        // 3. Fire Blast explosion routes its mode-0 atlas quads through screen-aligned.d12.
        assert!(fireblast_screen_aligned(FIREBLAST_EXPLOSION_PROGRAM));
        // 4. Blade Sentinel (257) bladecreeper.json entity_vfx_streaks resolves bone + particles.
        let blade = read_blade_sentinel_body(&read).expect("bladecreeper entity_vfx_streaks");
        assert!(blade.program.ends_with("blade_creeper_streaks.particles"), "{}", blade.program);
        assert_eq!(blade.bone, "OuterRing_AuxSHJnt");
        assert!(read(&blade.program).is_ok(), "{}", blade.program);
    }

    #[test]
    fn probe_installed_assassin_overlays_and_missiles() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        let rows = tsv_rows(&read(crate::map_particles::castapi::castoverlay::OVERLAY_TXT).unwrap());
        let ids: &[u16] = &[
            148, 190, 191, 213, 214, 215, 218,
            230, 231, 232, 233, 234, 235, 236, 237, 238,
            239, 240, 241, 242, 243, 244, 245, 246, 247, 248,
            249, 250, 251, 252, 253, 257, 258, 259, 270, 271, 272,
            287, 288, 289, 290, 291, 292,
        ];
        for &id in ids {
            let Some(row) = rows.iter().find(|r| r.get("*ID").and_then(|s| s.parse::<u16>().ok()) == Some(id)) else {
                println!("OV {id}: missing row");
                continue;
            };
            let name = row.get("overlay").map(String::as_str).unwrap_or("");
            let ch = row.get("Character").map(|s| s.to_ascii_lowercase()).unwrap_or_default();
            let mut candidates = vec![format!("data/hd/overlays/{ch}/{name}.json")];
            if let Some(last) = name.chars().last().filter(|c| c.is_ascii_digit()) {
                let stem = &name[..name.len() - 1];
                if !stem.ends_with('_') {
                    candidates.push(format!("data/hd/overlays/{ch}/{stem}_{last}.json"));
                } else {
                    candidates.push(format!("data/hd/overlays/{ch}/{}{last}.json", &stem[..stem.len() - 1]));
                }
            }
            let found = candidates.iter().find_map(|p| {
                let def = json_of(&read, p).ok()?;
                let res = crate::map_particles::castapi::castoverlay::overlay_program(&def, p);
                Some((p.clone(), res))
            });
            println!("OV {id:>3} {name:<32} ({ch:<8}) -> {found:?}");
        }
        for ent in [
            "expansion_mindblast", "royalstrikechainlightning", "exp_arrow_explode",
            "electric_nova", "charged_bolt", "ice_arrow_explode", "ice_break_small",
            "meteor_target_indicator", "meteor", "ice_bolt", "ground_fire_small",
        ] {
            let p = format!("data/hd/missiles/{ent}.json");
            match json_of(&read, &p) {
                Ok(def) => {
                    let vfxs: Vec<String> = def["entities"].as_array().into_iter().flatten()
                        .flat_map(|e| e["components"].as_array().into_iter().flatten())
                        .filter(|c| c["type"] == "VfxDefinitionComponent")
                        .filter_map(|c| c["filename"].as_str().map(String::from))
                        .collect();
                    println!("MIS {ent:<28} -> {vfxs:?}");
                }
                Err(e) => println!("MIS {ent:<28} -> ERR {e}"),
            }
        }
    }

    #[test]
    fn assassin_kicks_and_ma_releases_stay_within_light_budget_and_fall_cleanly() {
        // All three Assassin kick finishers plus Phoenix Strike are registered in the cast registry.
        for id in [DRAGON_TALON, DRAGON_TAIL, DRAGON_FLIGHT, ROYAL_STRIKE] {
            assert!(skill(id).is_some(), "expected Assassin skill {id} in registry");
        }
        let target = [100.0, 2.0, 200.0];
        let mut all_six_tier3_lights = 0usize;
        for s in [TIGER_STRIKE, COBRA_STRIKE, FISTS_OF_FIRE, CLAWS_OF_THUNDER, BLADES_OF_ICE, ROYAL_STRIKE] {
            for tier in 1u8..=3 {
                let units = ma_release_units(s, tier, target).expect("MA release units");
                assert!(!units.is_empty(), "skill {s} tier {tier} produced no units");
                for u in &units {
                    assert!(u.program.ends_with(".particles"), "bad program {}", u.program);
                    assert!(u.life_s > 0.0, "non-positive life on {}", u.label);
                }
                if tier == 3 {
                    all_six_tier3_lights += units.iter().filter(|u| u.light).count();
                }
            }
        }
        // All 6 stacks firing simultaneously on one kick must stay well below the 64-light grid cap.
        assert!(
            all_six_tier3_lights <= 18,
            "all 6 tier-3 releases requested {all_six_tier3_lights} lights on a single kick"
        );
        // Fists of Fire tier 1 uses the verified installed fire_hit.particles path.
        let fof1 = ma_release_units(FISTS_OF_FIRE, 1, target).unwrap();
        assert_eq!(fof1[0].program, "data/hd/vfx/particles/overlays/common/fire_hit/fire_hit.particles");
        // Phoenix Strike tier 1 meteor starts high above target and falls onto target at impact.
        let ps1 = ma_release_units(ROYAL_STRIKE, 1, target).unwrap();
        let meteor = ps1.iter().find(|u| u.program == METEOR_PROGRAM).expect("falling meteor");
        assert!(meteor.anchor[1] > target[1] + 50.0, "meteor must start in the sky: {:?}", meteor.anchor);
        let (end_off, _) = meteor.motion.path(meteor.life_s);
        let landed = [meteor.anchor[0] + end_off[0], meteor.anchor[1] + end_off[1], meteor.anchor[2] + end_off[2]];
        assert!((landed[0] - target[0]).abs() < 1e-2 && (landed[1] - target[1]).abs() < 1e-2 && (landed[2] - target[2]).abs() < 1e-2, "landed={landed:?} target={target:?}");
        // Phoenix Strike tier 2 chain lightning spirals outward with unit tangent heading.
        let ps2 = ma_release_units(ROYAL_STRIKE, 2, target).unwrap();
        assert_eq!(ps2.len(), 8);
        let (p0, d0) = ps2[0].motion.path(0.0);
        let (p1, d1) = ps2[0].motion.path(0.5);
        assert_eq!(p0, [0.0, 0.0, 0.0]);
        assert!(p1[0].hypot(p1[2]) > 10.0, "chain lightning moved: {p1:?}");
        assert!((d0[0].hypot(d0[2]) - 1.0).abs() < 1e-4 && (d1[0].hypot(d1[2]) - 1.0).abs() < 1e-4);
        assert!((d0[0] * d1[0] + d0[2] * d1[2]) < 0.99, "spiral heading must curve: {d0:?} -> {d1:?}");
    }

    #[test]
    #[ignore = "reads installed D2R assets (D2R_GAME_FILES)"]
    fn installed_assassin_kicks_and_all_ma_release_programs_plan_cleanly() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        for id in [DRAGON_TALON, DRAGON_TAIL, DRAGON_FLIGHT, ROYAL_STRIKE] {
            let plan = skill(id).unwrap().plan(&read).unwrap_or_else(|e| panic!("skill {id} plan failed: {e}"));
            assert!(!plan.program.is_empty(), "skill {id} empty program");
            assert!(read(&plan.program).is_ok(), "skill {id} missing program {}", plan.program);
        }
        let royal = skill(ROYAL_STRIKE).unwrap().plan(&read).expect("RoyalStrike plan");
        let packed: std::collections::BTreeSet<String> = royal
            .all()
            .into_iter()
            .map(|p| p.program.to_ascii_lowercase())
            .collect();
        for s in [TIGER_STRIKE, COBRA_STRIKE, FISTS_OF_FIRE, CLAWS_OF_THUNDER, BLADES_OF_ICE, ROYAL_STRIKE] {
            for tier in 1u8..=3 {
                for u in ma_release_units(s, tier, [0.0; 3]).unwrap() {
                    assert!(read(&u.program).is_ok(), "skill {s} tier {tier} missing installed {}", u.program);
                    assert!(
                        packed.contains(&u.program.to_ascii_lowercase()),
                        "skill {s} tier {tier} program {} not pre-packed in RoyalStrike::plan",
                        u.program
                    );
                }
            }
        }
    }

    #[test]
    fn blade_fury_ticker_fires_every_cadence_tick_while_held() {
        let ticker = BladeFuryTicker { release_frame: 4, cadence: 6 };
        // Without input reporting the ticker terminates immediately.
        assert_eq!(ticker.step_due(0, true, false), (false, true));
        // Before release frame while held: wait, do not fire yet.
        assert_eq!(ticker.step_due(2, true, true), (false, false));
        // At release frame (initial press blade already spawned): do not double-fire.
        assert_eq!(ticker.step_due(4, true, true), (false, false));
        // Every 6 game frames (Param4=5 -> reload+1=6 ticks = 0.24 s at 25 Hz) fires a blade.
        assert_eq!(ticker.step_due(9, true, true), (false, false));
        assert_eq!(ticker.step_due(10, true, true), (true, false));
        assert_eq!(ticker.step_due(16, true, true), (true, false));
        // Releasing the button stops the channel cleanly.
        assert_eq!(ticker.step_due(17, false, true), (false, true));
    }

    #[test]
    #[ignore = "reads installed D2R assets (D2R_GAME_FILES)"]
    fn installed_psychic_hammer_and_mind_blast_overlays_resolve() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        let ph = skill(PSYCHIC_HAMMER).unwrap().plan(&read).expect("Psychic Hammer plan");
        let ph_caster = ph.caster.as_ref().expect("Psychic Hammer castoverlay psychic_hammer_curse");
        assert!(ph_caster.program.ends_with("vfx_psychic_hammer_curse.particles"), "{}", ph_caster.program);
        assert!(read(&ph_caster.program).is_ok());

        let mb = skill(MIND_BLAST).unwrap().plan(&read).expect("Mind Blast plan");
        assert!(mb.program.ends_with("vfx_mindblast_hit.particles"), "{}", mb.program);
        let fist = mb.subs.iter().find(|s| s.role == SubRole::Unit).expect("Mind Blast tgtoverlay fist_will_cast");
        assert!(fist.plan.program.ends_with("vfx_fist_will_cast.particles"), "{}", fist.plan.program);
        assert!(read(&fist.plan.program).is_ok());
    }
}

