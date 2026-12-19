//! Necromancer skill 74. The client layers are bound once and spawned only after the
//! selected death, the current mana pool and the caster's release have all been checked.
use super::{
    cast,
    ring_presentation::{self, Presentation, Row},
    transformed_melee::ManaCost,
};
use crate::corpse::{CorpseHandle, consume_if, resolve};
use crate::map_monsters::calculate_percentage as percent;
use crate::map_particles::{
    cast::{Creation, MissilePlan, Read, SubPlan, SubRole},
    castapi::{LifeEvent, EffectMotion, EffectUnit, push_life},
    diablo::CLASSIC_HZ,
};
use crate::map_player_hit::{player_level, spend_player_mana};
use crate::map_units::{D2Seed, UnitRegistry, with_units};
use d2r_game::path::cell_of;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

const ID: u32 = 74;
const NAME: &str = "Corpse Explosion";
const SOUND: &str = "necromancer_corpseexp_1";
const GUTS: &str = "corpseexplosion";
const FLASH: &str = "explodingarrowexp";
const LARGE_BLOOD: &str = "bigblood1";
const MEDIUM_BLOOD: &str = "bigblood2";

/// `D2R_CE_LIQUID74=0`: the cast pack keeps the guts program's Diablo_Liquid renderers on the retained Uber binding
/// (the former opaque white quads).
pub const LIQUID_ENV74: &str = "D2R_CE_LIQUID74";

fn liquid_omitted74() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(LIQUID_ENV74).map_or(true, |v| v.trim() != "0" && v.trim() != "off"))
}

/// The guts program (`corpse_explode_guts/vfx_corpse_explosion`)
/// carries two Diablo_Liquid billboards: layer 16 (BillboardingMode 5) and layer 27 (mode 3). Both use UVDistortion
/// and the LiquidBase / LiquidMask / SpeckleMap textures. The cast pack has no original liquid receiver. The retained
/// Uber binding reads none of the Liquid.* slots, so the cast drew 48 opaque white quads for the 0.64 s of the
/// spray (r2 frames 578-593). The pack omits these renderers, as the Bestiary detonation of the same program
/// already does. The flash, guts meshes, bone fragments and blood decals stay drawn.
/// Open: the original red spray needs the liquid receiver for modes 3/5 with UVDistortion (not ported here).
pub fn omit_liquid74(source: &str) -> bool {
    liquid_omitted74()
        && (source.eq_ignore_ascii_case(crate::prepared::packaging::SUICIDE_CORPSE)
            || source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/corpse_explode_guts_poison/vfx_poison_explosion.particles")
            || source.eq_ignore_ascii_case("data/hd/vfx/particles/character/enemy/bloodgolem/spawn/vfx_bloodgolem_spawn_bloodspray.particles")
            || source.eq_ignore_ascii_case("data/hd/vfx/particles/character/enemy/bloodgolem/spawn/vfx_bloodgolem_despawn_bloodspray.particles")
            || source.eq_ignore_ascii_case("data/hd/vfx/particles/character/enemy/irongolem/death/vfx_irongolem_despawn_metalpsray.particles")
            || source.eq_ignore_ascii_case("data/hd/vfx/particles/character/enemy/irongolem/death/vfx_irongolem_despawn_metalpsray_head.particles"))
}

/// Cast entry parameter token, so an entry packed with the other choice is not reused.
pub fn liquid_params74() -> &'static str {
    if liquid_omitted74() { " ce-liquid-omitted74" } else { "" }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BodySize {
    Small,
    Medium,
    Large,
}

struct BodyLife {
    size: BodySize,
    level: i32,
    fixed: bool,
    hp: [i32; 2],
}
pub(super) struct Layer {
    pub plan: MissilePlan,
    pub rotation: [f32; 4],
    pub hard_kill: bool,
    anim_end_s: f32,
}
struct Source {
    params: [i32; 5],
    mana: ManaCost,
    hp: BTreeMap<String, BodyLife>,
    level_hp: Vec<i32>,
    layers: BTreeMap<&'static str, Layer>,
    guts_timeout_s: f32,
}

static SOURCE: Mutex<Option<Arc<Source>>> = Mutex::new(None);
static PENDING: Mutex<Option<(CorpseHandle, i32, f64)>> = Mutex::new(None);
/// The decal renderer can take ownership of a batch at the same release as the primary effects.
/// Receivers get the consumed death, cast clock in seconds and the authored blood missiles.
pub type BloodReceiver = fn(CorpseHandle, f64, Vec<EffectUnit>);
type BloodBatch = (CorpseHandle, f64, Vec<EffectUnit>);
#[derive(Clone)]
enum BloodSink {
    Callback(BloodReceiver),
    Scene(std::sync::mpsc::Sender<BloodBatch>),
}
static BLOOD_RECEIVER: Mutex<Option<BloodSink>> = Mutex::new(None);

/// Subscribe the current world scene. Dropping the scene drops its queue and pending units.
pub fn subscribe_blood() -> std::sync::mpsc::Receiver<BloodBatch> {
    let (send, receive) = std::sync::mpsc::channel();
    *BLOOD_RECEIVER.lock().unwrap_or_else(|e| e.into_inner()) = Some(BloodSink::Scene(send));
    receive
}

pub fn set_blood_receiver(receiver: Option<BloodReceiver>) {
    *BLOOD_RECEIVER
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = receiver.map(BloodSink::Callback);
}

fn number(row: &Row, key: &str) -> Result<i32, String> {
    cast::int(row, key).ok_or_else(|| format!("missing {NAME} field {key}"))
}

pub(super) fn layer(
    read: Read,
    map: &serde_json::Value,
    missiles: &[Row],
    missile: &str,
    filtered: bool,
    skill: u32,
    name: &str,
) -> Result<Layer, String> {
    let entity = cast::hd_missile(map, missile)
        .ok_or_else(|| format!("missing HD mapping for {missile}"))?;
    let path = format!("data/hd/missiles/{entity}.json");
    let mut definition = cast::json_of(read, &path)?;
    let entities = definition["entities"]
        .as_array_mut()
        .ok_or("missing HD entities")?;
    let mut rotation = None;
    let mut hard_kill = None;
    entities.retain(|entity| {
        let Some(comps) = entity["components"].as_array() else {
            return false;
        };
        let get = |ty: &str| comps.iter().find(|c| c["type"] == ty);
        if let Some(root) = get("UnitRootComponent") {
            rotation =
                Some(["x", "y", "z", "w"].map(|axis| {
                    root["rotationOverride"][axis].as_f64().unwrap_or(f64::NAN) as f32
                }));
            return true;
        }
        let filter = get("UnitSourceSkillFilterComponent");
        let keep = if filtered {
            filter.is_some_and(|c| c["sourceSkill"] == name)
        } else {
            filter.is_none()
        };
        if keep {
            if let Some(vfx) = get("VfxDefinitionComponent") {
                hard_kill = vfx["hardKillOnDestroy"].as_bool();
            }
        }
        keep
    });
    let read_layer = |rel: &str| {
        if rel == path {
            serde_json::to_vec(&definition).map_err(|e| e.to_string())
        } else {
            read(rel)
        }
    };
    let row = missiles
        .iter()
        .find(|row| row.get("Missile").is_some_and(|name| name == missile))
        .ok_or_else(|| format!("missing {missile} missile"))?;
    let plan = if skill == ID && matches!(missile, LARGE_BLOOD | MEDIUM_BLOOD) {
        cast::missile_unit_plan(&read_layer, map, row, skill, name, Creation::Single, 0)?
    } else {
        cast::explosion_plan(&read_layer, map, missiles, missile, skill, name)?
    };
    // The client marks the final animation frame when current + speed reaches AnimLen.
    let anim_end_s = if skill == ID {
        let speed = number(row, "AnimSpeed")?;
        if speed <= 0 {
            return Err(format!("{missile}: invalid AnimSpeed"));
        }
        ((number(row, "AnimLen")? as f32 * 16. / speed as f32).ceil() - 1.).max(0.) / CLASSIC_HZ
    } else {
        0.
    };
    Ok(Layer {
        plan,
        anim_end_s,
        rotation: rotation
            .filter(|q| q.iter().all(|n| n.is_finite()))
            .ok_or("invalid source rotation")?,
        hard_kill: hard_kill.ok_or("missing source lifetime")?,
    })
}

pub fn plan(read: Read, row: &Row, install: bool) -> Result<MissilePlan, String> {
    if install {
        *SOURCE.lock().map_err(|_| "corpse source lock")? = None;
    }
    for (key, value) in [
        ("skill", NAME),
        ("charclass", "nec"),
        ("TargetCorpse", "1"),
        ("srvstfunc", "17"),
        ("srvdofunc", "55"),
        ("cltdofunc", "32"),
        ("aurarangecalc", "ln34"),
        ("calc1", "par1"),
        ("calc2", "par2"),
        ("calc3", "par5"),
        ("EType", "fire"),
        ("cltmissilea", "corpseexplosion"),
        ("cltmissileb", "explodingarrowexp"),
        ("cltmissilec", "redlightmissile"),
        ("stsound", "necromancer_corpse_cast"),
        ("tgtsound", SOUND),
    ] {
        if row.get(key).map(String::as_str) != Some(value) {
            return Err(format!("{NAME}: unexpected {key}"));
        }
    }
    let mut params = [0; 5];
    for (i, num) in params.iter_mut().enumerate() {
        *num = number(row, &format!("Param{}", i + 1))?;
    }
    let mana = ManaCost::parse(row)?;
    let map = cast::json_of(read, cast::MISSILES_JSON)?;
    let missiles = cast::tsv_rows(&read(cast::MISSILES_TXT)?);
    let guts = missiles
        .iter()
        .find(|r| r.get("Missile").is_some_and(|v| v == GUTS))
        .ok_or("missing guts missile")?;
    if guts.get("SubMissile1").map(String::as_str) != Some(LARGE_BLOOD)
        || guts.get("SubMissile2").map(String::as_str) != Some(MEDIUM_BLOOD)
    {
        return Err("unexpected Corpse Explosion blood sub-missiles".into());
    }
    let guts_timeout_s = number(guts, "CltParam1")? as f32 / CLASSIC_HZ;
    let mut layers = BTreeMap::new();
    for name in [GUTS, FLASH] {
        layers.insert(
            name,
            layer(read, &map, &missiles, name, name == FLASH, ID, NAME)?,
        );
    }
    if map["redlightmissile"] != "null" {
        return Err("red light missile has a new HD mapping".into());
    }
    let mut top = layers[GUTS].plan.clone();
    // Blood sub-missiles use the projected decal receiver. Only the primary effects
    // belong in the mesh/billboard catalogue that determines spell admission.
    top.subs.push(SubPlan {
        role: SubRole::Unit,
        plan: layers[FLASH].plan.clone(),
    });
    let needs_source = install || SOURCE.lock().is_ok_and(|s| s.is_none());
    if needs_source {
        for name in [LARGE_BLOOD, MEDIUM_BLOOD] {
            match layer(read, &map, &missiles, name, false, ID, NAME) {
                Ok(blood) => {
                    layers.insert(name, blood);
                }
                Err(error) if install => println!("906 {NAME} {name} unavailable ({error})"),
                Err(_) => {}
            }
        }
        // The viewer runs Normal, non-ladder. Keep level rows for champion and unique corpses
        // which use their modified level, without their individual rolls or player-count bonus.
        let sizes: BTreeMap<_, _> = cast::tsv_rows(&read("data/global/excel/monstats2.txt")?)
            .iter() // Borrowed rows
            .filter_map(|r| {
                let size = if cast::int(&r, "small") == Some(1) {
                    BodySize::Small
                } else if cast::int(&r, "large") == Some(1) {
                    BodySize::Large
                } else {
                    BodySize::Medium
                };
                Some((r.get("Id")?.clone(), size))
            })
            .collect();
        let hp = cast::tsv_rows(&read("data/global/excel/monstats.txt")?)
            .iter() // Borrowed rows
            .filter_map(|r| {
                Some((
                    r.get("Id")?.clone(),
                    BodyLife {
                        size: *sizes.get(r.get("MonStatsEx")?)?,
                        level: cast::int(&r, "Level")?,
                        fixed: cast::int(&r, "noRatio") == Some(1),
                        hp: [cast::int(&r, "minHP")?, cast::int(&r, "maxHP")?],
                    },
                ))
            })
            .collect();
        let level_hp = cast::tsv_rows(&read("data/global/excel/monlvl.txt")?)
            .iter()
            .map(|r| cast::int(r, "HP").unwrap_or(0))
            .collect();
        *SOURCE.lock().map_err(|_| "corpse source lock")? = Some(Arc::new(Source {
            params,
            mana,
            hp,
            level_hp,
            layers,
            guts_timeout_s,
        }));
    }
    Ok(top)
}

pub(super) fn rank() -> i32 {
    if super::skill_test()
        || std::env::var_os(crate::map_monsters::SKILL_LEVEL_ENV).is_some()
    {
        crate::map_monsters::skill_level().0
    } else {
        cast::SKILL_LEVEL
    }
}

pub fn ce_aim(handle: CorpseHandle) -> Result<[f32; 3], &'static str> {
    let at = crate::corpse::aim(ID, handle).ok_or("the selected corpse is no longer available")?;
    let source = SOURCE
        .lock()
        .ok()
        .and_then(|s| s.clone())
        .ok_or("corpse explosion source unavailable")?;
    if !cast::plan_ready(ID) {
        return Err("corpse explosion effects are unavailable");
    }
    let funded = crate::map_player_hit::can_afford_cast_mana(source.mana.cost256(rank()))
        .ok_or("active player mana unavailable")?;
    if !funded {
        return Err("insufficient mana");
    }
    Ok(at)
}

pub fn begin_ce(handle: CorpseHandle, clip: &str, seconds: f32) {
    cancel_ce();
    let release = super::timelines(ID).and_then(|t| cast::clip_release(&t, clip).ok());
    if let Some(r) = release.filter(|r| (0.0..=seconds).contains(&r.time)) {
        *PENDING.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((handle, rank(), cast::clock(0.) + f64::from(r.time)));
    }
}

pub fn cancel_ce() {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).take();
}

struct Burst {
    at: [f32; 3],
    size: BodySize,
    hits: usize,
    physical: i32,
    fire: i32,
}

fn commit(
    reg: &mut UnitRegistry,
    h: CorpseHandle,
    source: &Source,
    rank: i32,
    caster_level: i32,
    spend: impl FnOnce(i32) -> bool,
) -> Option<Burst> {
    let corpse = resolve(reg, ID, h)?;
    reg.damage_tables()?;
    let body = source.hp.get(&corpse.monstats)?;
    let level = body.level.checked_add(corpse.level_add)?;
    let scale = *source.level_hp.get(
        usize::try_from(level)
            .ok()?
            .min(source.level_hp.len().checked_sub(1)?),
    )?;
    let hp = body.hp.map(|n| {
        if body.fixed {
            n
        } else {
            crate::map_units::apply_ratio(scale, n, 100)
        }
    });
    let base = hp[0].checked_add(hp[1])?.checked_mul(128)?;
    let [lo, hi, radius, step, fire_pct] = source.params;
    let radius = radius.checked_add(rank.checked_sub(1)?.checked_mul(step)?)?;
    if rank <= 0 || radius <= 0 || base <= 0 || lo < 0 || hi < lo {
        return None;
    }
    let min = percent(lo, base, 100);
    let max = percent(hi, base, 100);
    let mut seed = corpse.corpse_seed;
    let roll = min + seed.roll_limited(max - min) as i32;
    let roll = if level > caster_level {
        percent(roll, caster_level, level)
    } else {
        roll
    };
    let fire = percent(roll, fire_pct.clamp(0, 100), 100);
    let physical = percent(roll, 100 - fire_pct.clamp(0, 100), 100);
    let at = corpse.pos;
    let size = body.size;
    let center = cell_of([at[0], at[2]]);
    let inner = i64::from(radius / 2).pow(2);
    let outer = i64::from((radius + 1) / 2).pow(2);
    let targets: Vec<_> = reg
        .units()
        .iter()
        .filter(|u| {
            u.targetable()
                && reg.kind(u.kind).corpse.hostile
                && !crate::corpse::in_town(reg, u.pos)
        })
        .filter_map(|u| {
            let p = cell_of([u.pos[0], u.pos[2]]);
            let d = (i64::from(p[0]) - i64::from(center[0])).pow(2)
                + (i64::from(p[1]) - i64::from(center[1])).pow(2);
            (d <= outer).then_some((u.id, if d <= inner { physical } else { 0 }))
        })
        .collect();
    if !consume_if(reg, ID, h, |_| spend(source.mana.cost256(rank))) {
        return None;
    }
    let hits = targets.len();
    for (id, phys) in targets {
        let before = reg.unit(id).map(|u| u.hp256);
        let result = reg.corpse_blast_damage(id, phys, fire);
        let after = reg.unit(id).map(|u| u.hp256);
        println!(
            "906 Corpse Explosion corpse {} target {id} hp256 {before:?} -> {after:?}, {result:?}",
            h.id
        );
    }
    Some(Burst {
        at,
        size,
        hits,
        physical,
        fire,
    })
}

struct GroundRotation {
    dir: [f32; 3],
    root: [f32; 4],
    speed: f32,
    moving_s: f32,
    /// ce-pool 1211: guts residence (unit age s), see [`EffectMotion::residence_s`].
    resident_s: Option<f32>,
}
impl EffectMotion for GroundRotation {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        (
            self.dir
                .map(|v| v * self.speed * t.clamp(0., self.moving_s)),
            self.dir,
        )
    }
    fn speed_at(&self, t: f32) -> f32 {
        if t < self.moving_s { self.speed } else { 0. }
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        Some(self.root)
    }
    fn residence_s(&self) -> Option<f32> {
        self.resident_s
    }
}

impl Layer {
    fn unit(&self, anchor: [f32; 3], quadrant: usize, life_s: f32) -> EffectUnit {
        // cltdofunc 32 aims at a diagonal and separately sets missile direction with init function 8.
        // For quadrant zero the path goes to (-16,-16) and the 64-way facing is 16.
        let d = std::f32::consts::FRAC_1_SQRT_2;
        let diagonals = [[-d, 0., -d], [-d, 0., d], [d, 0., d], [d, 0., -d]];
        let dir = diagonals[quadrant];
        let heading =
            crate::map_particles::diablo::heading_quat(diagonals[[1, 0, 3, 2][quadrant]]);
        let [_, y, _, w] = self.rotation;
        let root = [
            0.,
            heading[1] * w + heading[3] * y,
            0.,
            heading[3] * w - heading[1] * y,
        ];
        EffectUnit {
            missile: None,
            program: self.plan.program.clone(),
            anchor,
            delay_s: 0.,
            life_s,
            offset: self.plan.offset,
            track: None,
            missile_frames: Some((self.plan.range_frames, CLASSIC_HZ)),
            motion: Arc::new(GroundRotation {
                dir,
                root,
                speed: self.plan.speed_world_per_s,
                moving_s: self.anim_end_s,
                // ce-pool 1211: SOURCE: missiles.txt `corpseexplosion` has pCltDoFunc 69 and CltParam1 750
                // ("guts timeout"). Client do 69 starts the countdown at the last animation frame.
                // The guts missile stays for `life_s` = animation end + CltParam1, beyond the 13 Range frames.
                // HYPOTHESIS: the program's isRunning follows the owner unit's lifetime.
                // The program's ground pool decal layers live only while it runs.
                resident_s: (self.plan.missile == GUTS).then_some(life_s),
            }),
            running_for_life: true,
            hide_at_end: self.hard_kill,
            light: true,
            label: self.plan.missile.clone(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        }
    }
}

fn release_units(
    source: &Source,
    size: BodySize,
    center: [f32; 3],
    mut seed: D2Seed,
) -> Vec<EffectUnit> {
    let (count, scatter, blood) = match size {
        BodySize::Small => (1, 0, None),
        BodySize::Medium => (2, 2, Some((MEDIUM_BLOOD, 3, 1))),
        BodySize::Large => (3, 3, Some((LARGE_BLOOD, 4, 2))),
    };
    // The two initial target-coordinate rolls precede the per-group quadrant rolls.
    seed.roll_limited(3);
    seed.roll_limited(3);
    let mut units = Vec::new();
    let mut at = center;
    let mut quadrant = 0;
    for (name, count, scatter) in std::iter::once((GUTS, count, scatter)).chain(blood) {
        let origin = at; // The second group starts at the last primary missile's origin.
        let start = seed.roll_limited(4) as usize;
        for i in 0..count {
            let mut offset = || 2. * (seed.roll_limited(scatter * 2) as i32 - scatter) as f32;
            at = [origin[0] + offset(), origin[1], origin[2] + offset()];
            quadrant = (start + i) % 4;
            let Some(layer) = source.layers.get(name) else {
                continue;
            };
            let life = if name == GUTS {
                layer.anim_end_s + source.guts_timeout_s
            } else {
                layer.plan.range_s()
            };
            units.push(layer.unit(at, quadrant, life));
        }
    }
    let flash = &source.layers[FLASH];
    units.push(flash.unit(center, quadrant, flash.plan.range_s()));
    units
}

/// Snap a connected corpse-skill target to the exact drawn position of the nearest dead
/// monster in `ExternalUnits` within 8 HD units so carcasses & Revive land dead-center on the corpse.
pub(super) fn snap_dead_corpse(target: [f32; 3]) -> ([f32; 3], Option<String>) {
    crate::map_external_units::with_external_units(|store| {
        store
            .iter()
            .filter(|(_, u)| !u.mode.live())
            .filter_map(|(_, u)| {
                let d = (u.pos[0] - target[0]).hypot(u.pos[2] - target[2]);
                (d <= 8.0).then_some((d, u.pos, u.monstats.clone()))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, pos, mon)| (pos, Some(mon)))
    })
    .unwrap_or((target, None))
}

/// Spawn the original `corpseexplosion`
/// guts carcass at the exact dead corpse position with its full `anim_end_s + guts_timeout_s` lifetime
/// (`CltParam1 = 750` frames = 30.0 s) and ground rotation so it does not vanish after 0.52 s.
pub(super) fn connected_guts_unit(target: [f32; 3], delay_s: f32) -> Result<Vec<EffectUnit>, String> {
    let source = SOURCE
        .lock()
        .ok()
        .and_then(|s| s.clone())
        .ok_or_else(|| "Corpse Explosion source unavailable".to_string())?;
    let (center, _) = snap_dead_corpse(target);
    let layer = source
        .layers
        .get(GUTS)
        .ok_or_else(|| "Corpse Explosion guts layer missing".to_string())?;
    let [cx, cz] = cell_of([center[0], center[2]]);
    let mut seed = D2Seed::for_unit(((cx as u64) << 32) ^ (cz as u64 & 0xFFFF_FFFF), 70);
    let quadrant = seed.roll_limited(4) as usize;
    let life = layer.anim_end_s + source.guts_timeout_s;
    let mut unit = layer.unit(center, quadrant, life);
    unit.delay_s = delay_s.max(0.);
    Ok(vec![unit])
}

/// Spawn the original guts (`corpseexplosion`) + flash
/// (`explodingarrowexp`, `"Corpse Explosion"`) units at the targeted corpse position at `delay_s`.
/// Server owns corpse consumption, radius, and damage. The decal missiles (`bigblood1`/`bigblood2` of a medium or
/// large body) are not in the mesh/billboard particle catalogue; they go to the blood decal receiver with the same
/// start, as in the standalone release.
pub(super) fn connected_units(center: [f32; 3], delay_s: f32) -> Result<Vec<EffectUnit>, String> {
    let source = SOURCE
        .lock()
        .ok()
        .and_then(|s| s.clone())
        .ok_or_else(|| "Corpse Explosion source unavailable".to_string())?;
    let (center, monstats) = snap_dead_corpse(center);
    let size = monstats
        .as_deref()
        .and_then(|mon| source.hp.get(mon).map(|b| b.size))
        .unwrap_or(BodySize::Medium);
    let [cx, cz] = cell_of([center[0], center[2]]);
    let seed = D2Seed::for_unit(((cx as u64) << 32) ^ (cz as u64 & 0xFFFF_FFFF), 74);
    let (mut blood, mut units): (Vec<EffectUnit>, Vec<EffectUnit>) = release_units(&source, size, center, seed)
        .into_iter()
        .partition(|u| matches!(u.label.as_str(), LARGE_BLOOD | MEDIUM_BLOOD));
    // Anchor the primary guts carcass directly on the exact corpse position (no scatter offset on the first pile).
    if let Some(first_guts) = units.iter_mut().find(|u| u.label == GUTS) {
        first_guts.anchor = center;
    }
    let delay = delay_s.max(0.);
    for u in units.iter_mut().chain(&mut blood) {
        u.delay_s = delay;
    }
    // The cast's units start at the cast clock now; the server corpse has no viewer death handle.
    send_blood(CorpseHandle { id: 0, death: 0 }, cast::clock(0.), blood);
    Ok(units)
}

fn send_blood(handle: CorpseHandle, release: f64, blood: Vec<EffectUnit>) {
    if blood.is_empty() {
        return;
    }
    let receiver = BLOOD_RECEIVER.lock().unwrap_or_else(|error| error.into_inner()).clone();
    println!("906 corpse explosion blood: {} decal missile(s) {}", blood.len(), if receiver.is_some() { "to the receiver" } else { "dropped (no receiver)" });
    match receiver {
        Some(BloodSink::Callback(receive)) => receive(handle, release, blood),
        Some(BloodSink::Scene(send)) => {
            let _ = send.send((handle, release, blood));
        }
        None => {}
    }
}

pub fn tick_ce(active: bool) {
    if !active {
        cancel_ce();
        return;
    }
    let now = cast::clock(0.);
    let pending = PENDING
        .lock()
        .ok()
        .and_then(|mut p| p.take_if(|(_, _, due)| now >= *due));
    let Some((handle, rank, _)) = pending else {
        return;
    };
    let Some(source) = SOURCE.lock().ok().and_then(|s| s.clone()) else {
        return;
    };
    let burst = with_units(|reg| {
        commit(reg, handle, &source, rank, player_level(), |cost| {
            spend_player_mana(cost).is_some_and(|(_, _, spent)| spent)
        })
    });
    let Some(burst) = burst else {
        println!("906 Corpse Explosion refused at release {handle:?}");
        return;
    };
    present(&source, &burst, handle, now);
    println!(
        "906 Corpse Explosion consumed {handle:?} rank {rank} at {:?}, {} targets, physical256={} fire256={}",
        burst.at, burst.hits, burst.physical, burst.fire
    );
}

fn present(source: &Source, burst: &Burst, handle: CorpseHandle, now: f64) {
    // The viewer has no client caster RNG. Use a separate per-death visual stream.
    let (blood, units): (Vec<_>, Vec<_>) = release_units(
        source,
        burst.size,
        burst.at,
        D2Seed::for_unit(handle.death, handle.id),
    )
    .into_iter()
    .partition(|u| matches!(u.label.as_str(), LARGE_BLOOD | MEDIUM_BLOOD));
    send_blood(handle, now, blood);
    let flash = &source.layers[FLASH].plan;
    push_life(LifeEvent {
        skill: ID,
        missile: flash.missile.clone(),
        program: flash.program.clone(),
        after_cast_s: 0.,
        life_s: flash.range_s(),
        world: burst.at,
        live_end: false,
    });
    ring_presentation::enqueue(Presentation {
        skill: ID,
        name: NAME,
        missile: None,
        event: "corpse explosion",
        clock: (now * f64::from(CLASSIC_HZ)) as u64,
        target: Some(handle.id),
        units,
    });
    ring_presentation::queue_state_sound((ID, handle.id, burst.at, SOUND));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_units::{D2Seed, DamageTables, UnitHitResult, UnitKind};

    fn hostile() -> UnitKind {
        let mut kind = UnitKind::blank("fallen1", "fallen");
        kind.corpse = crate::corpse::CorpseRules {
            selectable: true,
            soft: true,
            revive: true,
            switch_ai: true,
            hostile: true,
        };
        kind
    }

    #[test]
    fn guts_liquid_omitted_only_for_the_guts_program() {
        if std::env::var_os(LIQUID_ENV74).is_some() {
            return; // an explicit switch decides
        }
        assert!(omit_liquid74(crate::prepared::packaging::SUICIDE_CORPSE));
        assert!(omit_liquid74(&crate::prepared::packaging::SUICIDE_CORPSE.to_ascii_uppercase()));
        assert!(!omit_liquid74("data/hd/vfx/particles/missiles/exp_arrow_explode/vfx_exp_arrow_explode_corpse_explosion.particles"));
        assert!(!omit_liquid74("data/hd/vfx/particles/character/enemy/fallenshaman1/death/vfx_fallenshaman_bloodspray.particles"));
        assert_eq!(liquid_params74(), " ce-liquid-omitted74");
    }

    #[test]
    fn corpse_explosion_registered_death_spend_refusal_radius_resist_and_stale_identity() {
        let mut reg = UnitRegistry::new();
        let k = reg.add_kind(hostile());
        let mut fireproof = hostile();
        fireproof.monstats = "fireproof".into();
        fireproof.resist[2] = 100;
        let immune = reg.add_kind(fireproof);
        let mut ally = hostile();
        ally.monstats = "ally".into();
        ally.corpse.hostile = false;
        let friendly = reg.add_kind(ally);
        reg.set_damage_tables(
            Some(DamageTables {
                level: 20,
                skills: vec![],
                missiles: vec![],
                static_field_min: 0,
            }),
            D2Seed::default(),
        );
        let mut mana = 25 * 256;
        let row = Row::from_iter(
            [
                ("mana", "15"),
                ("lvlmana", "1"),
                ("minmana", "1"),
                ("manashift", "8"),
            ]
            .map(|(k, v)| (k.into(), v.into())),
        );
        let source = Source {
            params: [70, 120, 8, 1, 50],
            mana: ManaCost::parse(&row).unwrap(),
            hp: BTreeMap::from([(
                "fallen1".into(),
                BodyLife {
                    size: BodySize::Small,
                    level: 1,
                    fixed: true,
                    hp: [100, 100],
                },
            )]),
            level_hp: vec![0, 100],
            layers: BTreeMap::new(),
            guts_timeout_s: 30.,
        };
        let pay = |balance: &mut i32, cost: i32| {
            if cost > *balance {
                false
            } else {
                *balance -= cost;
                true
            }
        };
        let body = reg.spawn(k, [20., 0., 20.], 0.);
        assert!(crate::corpse::handle_for(&reg, ID, body).is_none());
        assert_eq!(
            reg.damage(body, 1000, "weapon", None),
            UnitHitResult::Killed
        );
        assert!(crate::corpse::handle_for(&reg, ID, body).is_none());
        reg.advance(5.);
        let h = crate::corpse::handle_for(&reg, ID, body).unwrap();
        let point = |cells: i32| [20. + 2. * cells as f32, 0., 20.];
        let inside = reg.spawn(k, point(4), 0.);
        let outside = reg.spawn(k, point(5), 0.);
        // As in the Fallen recording, the dying neighbour becomes a distinct fresh corpse.
        let neighbour = reg.spawn(k, point(2), 0.);
        {
            let victim = reg.unit_mut(neighbour).unwrap();
            victim.hp = 1;
            victim.hp256 = 256;
        }
        let resist = reg.spawn(immune, point(1), 0.);
        let ally = reg.spawn(friendly, point(1), 0.);
        for id in [inside, outside, resist, ally] {
            let u = reg.unit_mut(id).unwrap();
            u.hp = 200;
            u.hp_max = 200;
            u.hp256 = 200 * 256;
        }
        assert!(commit(&mut reg, h, &source, 20, 1, |n| pay(&mut mana, n)).is_none());
        assert_eq!(mana, 25 * 256);
        assert_eq!(reg.unit(inside).unwrap().hp, 200);
        assert_eq!(crate::corpse::handle_for(&reg, ID, body), Some(h));
        let result = commit(&mut reg, h, &source, 1, 1, |n| pay(&mut mana, n)).unwrap();
        assert_eq!(mana, 10 * 256);
        assert_eq!(result.hits, 3);
        assert!(reg.unit(body).is_none());
        reg.advance(5.);
        assert!(crate::corpse::handle_for(&reg, ID, neighbour).is_some());
        let damage = result.physical + result.fire;
        assert!((70 * 256 - 1..120 * 256).contains(&damage));
        assert_eq!(reg.unit(inside).unwrap().hp256, 200 * 256 - damage);
        assert_eq!(reg.unit(resist).unwrap().hp256, 200 * 256 - result.physical);
        for id in [outside, ally] {
            assert_eq!(reg.unit(id).unwrap().hp, 200);
        }
        assert!(
            commit(&mut reg, h, &source, 1, 1, |_| panic!(
                "stale handle charged"
            ))
            .is_none()
        );
        let body = reg.spawn(k, point(0), 0.);
        reg.damage(body, 1000, "weapon", None);
        reg.advance(5.);
        let previous = crate::corpse::handle_for(&reg, ID, body).unwrap();
        reg.resurrect(inside, body).unwrap();
        reg.damage(body, 1000, "weapon", None);
        reg.advance(5.);
        let h = crate::corpse::handle_for(&reg, ID, body).unwrap();
        assert_ne!(previous, h);
        assert!(
            commit(&mut reg, previous, &source, 20, 1, |_| panic!(
                "prior death charged"
            ))
            .is_none()
        );
        let fringe = reg.spawn(k, point(14), 0.);
        let u = reg.unit_mut(fringe).unwrap();
        u.hp = 200;
        u.hp_max = 200;
        u.hp256 = 200 * 256;
        mana = 34 * 256;
        let result = commit(&mut reg, h, &source, 20, 1, |n| pay(&mut mana, n)).unwrap();
        assert_eq!(mana, 0);
        assert_eq!(reg.unit(fringe).unwrap().hp256, 200 * 256 - result.fire);
    }

    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn corpse_explosion_installed_client_layers_and_table_rows() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|e| e.to_string());
        let rows = cast::tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let corpse_rows: Vec<_> = rows
            .iter()
            .filter(|r| cast::int(r, "TargetCorpse") == Some(1))
            .collect();
        let ids: Vec<_> = corpse_rows
            .iter()
            .filter(|r| r.get("charclass").is_some_and(|s| !s.is_empty()))
            .map(|r| cast::int(r, "*Id").unwrap())
            .collect();
        assert_eq!(ids, [70, 74, 80, 83, 95, 131, 142, 150, 379]);
        let plan = plan(
            &read,
            corpse_rows
                .iter()
                .find(|r| r.get("skill").is_some_and(|v| v == NAME))
                .unwrap(),
            true,
        )
        .unwrap();
        assert!(plan.program.ends_with("/vfx_corpse_explosion.particles"));
        assert!(
            plan.subs[0]
                .plan
                .program
                .ends_with("/vfx_exp_arrow_explode_corpse_explosion.particles")
        );
        assert_eq!(
            (plan.range_frames, plan.subs[0].plan.range_frames),
            (13., 16.)
        );
        let source = SOURCE.lock().unwrap().clone().unwrap();
        let timelines = cast::json_of(
            &read,
            "data/hd/character/player/necromancer/animation/combined.timelines",
        )
        .unwrap();
        assert!((cast::clip_release(&timelines, "hth_cast").unwrap().time - 0.3).abs() < 1e-6);
        let flash = &plan.subs[0].plan;
        let fireball = cast::plan(&read, 47).unwrap();
        let other = fireball
            .all()
            .into_iter()
            .find(|p| p.missile == FLASH)
            .unwrap();
        assert_ne!(flash.program, other.program);
        assert_ne!(flash.bundle_key(), other.bundle_key());
        let missile = ring_presentation::missile_row(&read, FLASH).unwrap();
        assert_eq!(missile["TravelSound"], "explosion_medium_1");
        assert_eq!(
            plan.all().len(),
            2,
            "only mesh effects enter the required cast pack"
        );
        static BLOOD: Mutex<Vec<(CorpseHandle, f64, Vec<String>)>> = Mutex::new(Vec::new());
        set_blood_receiver(Some(|h, clock, units| {
            BLOOD
                .lock()
                .unwrap()
                .push((h, clock, units.into_iter().map(|u| u.label).collect()));
        }));
        for (monster, size, counts) in [
            ("fallen1", BodySize::Small, [1, 0, 0]),
            ("zombie1", BodySize::Medium, [2, 0, 3]),
            ("brute1", BodySize::Large, [3, 4, 0]),
        ] {
            assert_eq!(source.hp[monster].size, size);
            let center = [15., 1., 21.];
            let units = release_units(&source, size, center, D2Seed::for_unit(7, 13));
            for (name, count) in [GUTS, LARGE_BLOOD, MEDIUM_BLOOD].into_iter().zip(counts) {
                assert_eq!(units.iter().filter(|u| u.label == name).count(), count);
            }
            for unit in &units {
                assert_eq!(unit.delay_s, 0.);
                if unit.label == GUTS {
                    assert!((unit.life_s - 30.48).abs() < 1e-5);
                    assert_eq!(unit.motion.residence_s(), Some(unit.life_s));
                    assert_eq!(unit.missile_frames, Some((13., CLASSIC_HZ)));
                    assert_eq!(unit.motion.path(1.).0, [0.; 3]);
                    if size == BodySize::Small {
                        assert_eq!(unit.anchor, center);
                    }
                } else if unit.label != FLASH {
                    assert_eq!(unit.motion.residence_s(), None);
                    assert!(unit.motion.speed_at(0.) > 0.);
                    assert_eq!(unit.motion.path(0.32).0, unit.motion.path(1.).0);
                    assert_ne!(unit.motion.path(0.32).0, [0.; 3]);
                }
            }
            assert_eq!(units.iter().filter(|u| u.label == FLASH).count(), 1);
            assert_eq!(units.last().unwrap().anchor, center);
            let handle = CorpseHandle {
                id: 1234,
                death: 4567,
            };
            let burst = Burst {
                at: center,
                size,
                hits: 0,
                physical: 1,
                fire: 1,
            };
            present(&source, &burst, handle, 2.);
            let queued = ring_presentation::take()
                .into_iter()
                .find(|p| p.skill == ID && p.target == Some(handle.id))
                .unwrap();
            assert_eq!(queued.units.len(), counts[0] + 1);
            let cues = crate::map_particles::castapi::take_life_events()
                .into_iter()
                .filter(|e| e.skill == ID && e.world == center)
                .collect::<Vec<_>>();
            assert_eq!(cues.len(), 1);
            assert_eq!(
                (
                    cues[0].missile.as_str(),
                    cues[0].after_cast_s,
                    cues[0].life_s
                ),
                (FLASH, 0., 0.64)
            );
            assert!(
                ring_presentation::take_state_sounds().contains(&(ID, handle.id, center, SOUND))
            );
            let batches = std::mem::take(&mut *BLOOD.lock().unwrap());
            if size == BodySize::Small {
                assert!(batches.is_empty());
            } else {
                let expected = if size == BodySize::Large {
                    LARGE_BLOOD
                } else {
                    MEDIUM_BLOOD
                };
                assert_eq!(
                    batches,
                    [(
                        handle,
                        2.,
                        vec![expected.to_string(); counts[1] + counts[2]]
                    )]
                );
            }
        }
        // The connected cast (no server corpse in reach: a medium body) hands its decal missiles to the same
        // receiver and keeps them out of the particle units.
        let units = connected_units([15., 1., 21.], 0.3).unwrap();
        assert!(units.iter().all(|u| !matches!(u.label.as_str(), LARGE_BLOOD | MEDIUM_BLOOD) && u.delay_s == 0.3));
        assert_eq!(units.iter().filter(|u| u.label == GUTS).count(), 2);
        let batches = std::mem::take(&mut *BLOOD.lock().unwrap());
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].2, vec![MEDIUM_BLOOD.to_string(); 3]);
        set_blood_receiver(None);
    }

    #[test]
    #[ignore = "packs and binds installed Corpse Explosion programs offline"]
    fn corpse_explosion_prepared_programs() {
        use crate::map_particles::native_particles::NativeEffect;
        use crate::prepared::{effect_fixture::EffectFixture, packaging};
        use d2r_assets::prepared::{Inputs, Outputs, Preparer};
        struct Pack(MissilePlan);
        impl Preparer for Pack {
            fn kind(&self) -> String {
                self.0.bundle_key()
            }
            fn params(&self) -> Vec<u8> {
                crate::prepared::packaging::pack_rev_tag().into_bytes() // Native vector field / soft ribbon pair (empty when both are off)
            }
            fn version(&self) -> u32 {
                1
            }
            fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
                let session = packaging::Session::new(input, "cast")?;
                let spec = cast::missile_pack_spec(&self.0);
                let opt = cast::missile_pack_options(
                    &spec,
                    &self.0,
                    packaging::PackOptions {
                        soft_all_records: true,
                        painted_meshes: true,
                        axial_quads: true,
                        default_mesh_adapter: true,
                        variant_seeds: cast::variant_seeds(),
                        ..Default::default()
                    },
                );
                packaging::pack_with(&session, &spec, &opt, out)?;
                session.write_textures(out)
            }
        }
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        let rows = cast::tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let plan = plan(
            &read,
            rows.iter().find(|r| r["skill"] == NAME).unwrap(),
            false,
        )
        .unwrap();
        let programs = plan.all();
        let missiles: Vec<_> = programs.iter().map(|p| p.missile.as_str()).collect();
        assert_eq!(missiles, [GUTS, FLASH]);
        let mut refused = Vec::new();
        for p in programs {
            match EffectFixture::prepare(&Pack(p.clone())) {
                Ok(fixture) => {
                    let (_, fx) = fixture.load(&p.bundle_key(), &p.program);
                    let native = NativeEffect::load(files.mirror(), fx).unwrap();
                    assert_eq!(
                        native.configs.len(),
                        native.effect.records.len(),
                        "{}",
                        p.missile
                    );
                    eprintln!(
                        "{} -> {} bound draw records",
                        p.missile,
                        native.effect.records.len()
                    );
                }
                Err(error) => refused.push(format!("{}: {error}", p.missile)),
            }
        }
        assert!(refused.is_empty(), "{refused:?}");
    }
}
