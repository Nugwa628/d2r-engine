//! Skill 83. SrvDo63 spends a specific death and launches eight independently colliding
//! missiles. CltDo33 creates the burst at the same corpse and CltDo4 emits smoke from each cloud.
use super::corpse_explosion::{self, Layer};
use super::ring_presentation::{self, Presentation, Row};
use super::transformed_melee::ManaCost;
use super::war_cry_presentation::Ray;
use super::{cast, int};
use crate::corpse::{self, CorpseHandle};
use crate::map_particles::cast::{MissilePlan, Read, SubPlan, SubRole};
use crate::map_particles::castapi::{self as api, EffectMotion, Straight, EffectUnit};
use crate::map_particles::diablo::{CLASSIC_HZ, heading_quat};
use crate::map_particles::hitend::{UnitFlight, Units, units_on};
use crate::map_player_hit::{can_afford_cast_mana, spend_player_mana};
use crate::map_units::{
    D2Seed, UnitHitResult, UnitRegistry, elem_length, with_units,
};
use d2r_game::missile_collision::{MissileRow, cell_of, q16_to_world, world_to_q16};
use d2r_game::missile_unit_hit::TargetUnit;
use d2r_game::skills::Tsv;
use d2r_game::walkability::CollisionGrid;
use std::sync::{Arc, Mutex};

pub const ID: u32 = 83;
pub(super) const CLOUD: &str = "poisonexplosioncloud";
const NAME: &str = "Poison Explosion";
const BURST: &str = "poisoncorpseexplosion";
const PUFF: &str = "poisonpuff";
const SOUND: &str = "necromancer_corpseexp_1";
// Even entries of the installed 16-heading cloud constructor (main step 2, no second pass).
const HEADINGS: [[i32; 2]; 8] = [
    [0, 2],
    [2, 2],
    [2, 0],
    [2, -2],
    [0, -2],
    [-2, -2],
    [-2, 0],
    [-2, 2],
];

struct Source {
    mana: ManaCost,
    missile: Arc<MissileRow>,
    burst: Layer,
    cloud: Layer,
    puff: Layer,
    puff_speed: f32,
    puff_odds: i32,
    puff_radius: i32,
}
static SOURCE: Mutex<Option<Arc<Source>>> = Mutex::new(None);
static PENDING: Mutex<Option<(CorpseHandle, i32, f64)>> = Mutex::new(None);
static CLOUDS: Mutex<Vec<Clouds>> = Mutex::new(Vec::new());

fn read_source(read: Read, skill: &Row) -> Result<Source, String> {
    for (key, expected) in [
        ("*Id", "83"),
        ("skill", NAME),
        ("charclass", "nec"),
        ("TargetCorpse", "1"),
        ("srvstfunc", "17"),
        ("srvdofunc", "63"),
        ("srvmissilea", CLOUD),
        ("cltstfunc", "21"),
        ("cltdofunc", "33"),
        ("cltmissilea", BURST),
        ("cltmissileb", CLOUD),
        ("cltmissilec", "greenlightmissile"),
        ("stsound", "necromancer_corpse_cast"),
        ("tgtsound", SOUND),
        ("EType", "pois"),
    ] {
        if skill.get(key).map(String::as_str) != Some(expected) {
            return Err(format!("{NAME}: unexpected {key}"));
        }
    }
    let bytes = read(cast::MISSILES_TXT)?;
    let table = Tsv::parse(&bytes);
    let rows = cast::tsv_rows(&bytes);
    let map = cast::json_of(read, cast::MISSILES_JSON)?;
    let mut missile = MissileRow::find(&table, CLOUD).ok_or("missing cloud missile")?;
    let raw = rows
        .iter()
        .find(|r| r.get("Missile").is_some_and(|v| v == CLOUD))
        .ok_or("missing cloud row")?;
    if missile.skill != NAME
        || missile.srv_do_func != 3
        || missile.clt_do_func != 4
        || missile.collide_type != 3
        || missile.collide_friend
        || !missile.last_collide
        || missile.next_hit
        || missile.collide_kill
        || missile.vel != 0
        || missile.range <= 0
        || int(raw, "Param1") != Some(2)
        || int(raw, "CltParam2") != Some(1)
        || raw.get("CltSubMissile1").map(String::as_str) != Some(PUFF)
        || map["greenlightmissile"] != "null"
    {
        return Err("unsupported poison explosion missile layout".into());
    }
    // The constructor overrides velocity with Param1 << 7 before the normal 75% scaling.
    missile.vel = 1;
    let original = |name| corpse_explosion::layer(read, &map, &rows, name, false, ID, NAME);
    let puff = MissileRow::find(&table, PUFF).ok_or("missing poison puff")?;
    let mut cost = skill.clone();
    if cost.get("lvlmana").is_none_or(String::is_empty) {
        cost.insert("lvlmana".into(), "0".into());
    }
    Ok(Source {
        mana: ManaCost::parse(&cost)?,
        missile: Arc::new(missile),
        burst: original(BURST)?,
        cloud: original(CLOUD)?,
        puff: original(PUFF)?,
        puff_speed: crate::map_particles::diablo::classic_subtiles_per_frame(puff.vel)
            * 2.
            * CLASSIC_HZ,
        puff_odds: int(raw, "CltParam1")
            .filter(|n| *n > 0)
            .ok_or("invalid puff odds")?,
        puff_radius: int(raw, "CltParam3")
            .filter(|n| (1..=255).contains(n))
            .ok_or("invalid puff aim radius")?,
    })
}

pub fn plan(read: Read, row: &Row, install: bool) -> Result<MissilePlan, String> {
    let result = read_source(read, row).map(Arc::new);
    if install {
        *SOURCE.lock().unwrap_or_else(|e| e.into_inner()) = result.as_ref().ok().cloned();
    }
    let source = result?;
    let mut plan = source.burst.plan.clone();
    for layer in [&source.cloud, &source.puff] {
        plan.subs.push(SubPlan {
            role: SubRole::Unit,
            plan: layer.plan.clone(),
        });
    }
    Ok(plan)
}

fn source() -> Option<Arc<Source>> {
    SOURCE.lock().ok()?.clone()
}
pub fn aim(handle: CorpseHandle) -> Result<[f32; 3], &'static str> {
    let at = corpse::aim(ID, handle).ok_or("selected corpse unavailable")?;
    let source = source().ok_or("poison explosion source unavailable")?;
    if !cast::plan_ready(ID) || api::collision().is_none() || !units_on(ID) {
        return Err("poison explosion presentation or collision unavailable");
    }
    if can_afford_cast_mana(source.mana.cost256(corpse_explosion::rank())) != Some(true) {
        return Err("poison explosion requires available cast mana");
    }
    Ok(at)
}
pub fn begin(handle: CorpseHandle, clip: &str, seconds: f32) {
    let release = super::timelines(ID).and_then(|t| cast::clip_release(&t, clip).ok());
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = release
        .filter(|r| (0.0..=seconds).contains(&r.time))
        .map(|r| {
            (
                handle,
                corpse_explosion::rank(),
                cast::clock(0.) + f64::from(r.time),
            )
        });
}
pub fn cancel() {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).take();
}

pub(super) fn clear() {
    cancel();
    CLOUDS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Spawn the original `poisoncorpseexplosion` burst at the exact
/// snapped corpse position (persisting for the guts timeout), the 8 `poisonexplosioncloud` emitters on their
/// `MISSILES_SpawnRadialPattern` radius-2 ring (`HEADINGS` * 2 HD/subtile), and staggered `poisonpuff` smoke
/// puffs drifting outward from the ring positions. Server owns corpse consumption and poison damage.
pub(super) fn connected_units(center: [f32; 3], delay_s: f32) -> Result<Vec<EffectUnit>, String> {
    let source = source().ok_or_else(|| "Poison Explosion source unavailable".to_string())?;
    let (center, _) = corpse_explosion::snap_dead_corpse(center);
    let delay = delay_s.max(0.);
    let make = |layer: &Layer, name: &'static str, at: [f32; 3], delay_s: f32, life_s: f32, light: bool, motion: Arc<dyn EffectMotion>| EffectUnit {
        missile: None,
        program: layer.plan.program.clone(),
        anchor: at,
        delay_s,
        life_s,
        offset: layer.plan.offset,
        track: None,
        missile_frames: Some((layer.plan.range_frames, CLASSIC_HZ)),
        motion,
        running_for_life: true,
        hide_at_end: layer.hard_kill,
        light,
        label: name.into(),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    };
    let mut units = Vec::with_capacity(1 + HEADINGS.len() * 2);
    units.push(make(
        &source.burst,
        BURST,
        center,
        delay,
        source.burst.plan.range_s().max(30.5),
        true,
        Arc::new(MovingLayer::new(&source.burst, [0., 0., 1.], 0.)),
    ));
    for (i, h) in HEADINGS.into_iter().enumerate() {
        let dir = direction(h);
        // MISSILES_SpawnRadialPattern (radius = 2 subtiles = 4.0 HD): place each cloud around the corpse
        // instead of stacking all 16 emitters onto one floating point.
        let cloud_at = [center[0] + h[0] as f32 * 2., center[1], center[2] + h[1] as f32 * 2.];
        units.push(make(
            &source.cloud,
            CLOUD,
            cloud_at,
            delay,
            source.cloud.plan.range_s(),
            false,
            Arc::new(MovingLayer::new(&source.cloud, dir, 0.)),
        ));
        // Emit staggered client smoke puffs from each cloud ring position moving outward at `puff_speed`.
        let puff_delay = delay + 0.12 + (i as f32) * 0.24;
        units.push(make(
            &source.puff,
            PUFF,
            cloud_at,
            puff_delay,
            source.puff.plan.range_s(),
            false,
            Arc::new(MovingLayer::new(&source.puff, dir, source.puff_speed)),
        ));
    }
    Ok(units)
}

fn direction([x, z]: [i32; 2]) -> [f32; 3] {
    let (x, z) = (x as f32, z as f32);
    let length = x.hypot(z);
    [x / length, 0., z / length]
}

// Every collision sees the current hostile registry. Only the missile handler's accepted
// contact may roll the initial poison packet and install continuing damage.
struct Targets<'a> {
    reg: &'a mut UnitRegistry,
    rate: [i32; 2],
    duration: i32,
}
impl Units for Targets<'_> {
    fn targets(&self) -> Vec<TargetUnit> {
        self.reg
            .units()
            .iter()
            .filter(|u| {
                u.targetable()
                    && self.reg.kind(u.kind).corpse.hostile
                    && !corpse::in_town(self.reg, u.pos)
            })
            .filter_map(|u| {
                Some(TargetUnit::monster(
                    u32::try_from(u.id).ok()?,
                    cell_of(world_to_q16(u.pos[0], u.pos[2])),
                    u.size[0].min(255) as u8,
                ))
            })
            .collect()
    }
    fn damage(&mut self, id: u32, _: &str, _: &str) -> bool {
        self.reg
            .damage_poison_range(u64::from(id), NAME, CLOUD, self.rate, self.duration)
            != UnitHitResult::NoUnit
    }
}
struct Cloud {
    flight: UnitFlight,
    ray: Arc<Ray>,
    seed: D2Seed,
}
impl Drop for Cloud {
    fn drop(&mut self) {
        self.ray.stop();
    }
}
struct Clouds {
    source: Arc<Source>,
    grid: Arc<CollisionGrid>,
    at: [f32; 3],
    facing: f32,
    born: u64,
    step: u64,
    rate: [i32; 2],
    duration: i32,
    clouds: Vec<Cloud>,
}
fn commit(
    reg: &mut UnitRegistry,
    source: Arc<Source>,
    grid: Arc<CollisionGrid>,
    h: CorpseHandle,
    rank: i32,
    born: u64,
    spend: impl FnOnce(i32) -> bool,
) -> Option<Clouds> {
    let body = corpse::resolve(reg, ID, h)?;
    let mut at = body.pos;
    let facing = body.facing;
    let seed = body.corpse_seed;
    let center = cell_of(world_to_q16(at[0], at[2]));
    at[0] = (2 * center[0] + 1) as f32;
    at[2] = (2 * center[1] + 1) as f32;
    let tables = reg.damage_tables()?;
    let row = tables.skill(NAME)?;
    if row.etype != "pois" || tables.missile(CLOUD)?.skill != NAME {
        return None;
    }
    let rate = row.elem_range256(rank);
    let duration = elem_length(rank, row.e_len, row.e_lev_len);
    if duration <= 0 || rate[0] <= 0 || rate[1] < rate[0] {
        return None;
    }
    if !corpse::consume_if(reg, ID, h, |_| spend(source.mana.cost256(rank))) {
        return None;
    }
    let clouds = HEADINGS
        .into_iter()
        .enumerate()
        .map(|(i, heading)| {
            let dir = direction(heading);
            Cloud {
                flight: UnitFlight::straight(
                    source.missile.clone(),
                    grid.clone(),
                    at,
                    dir,
                    NAME,
                    ID,
                ),
                ray: Arc::new(Ray::new(
                    dir,
                    source.cloud.rotation,
                    at,
                    source.cloud.hard_kill,
                    false,
                )),
                seed: D2Seed::for_unit(
                    (u64::from(seed.hi) << 32) | u64::from(seed.lo),
                    i as u64 + 1,
                ),
            }
        })
        .collect();
    Some(Clouds {
        source,
        grid,
        at,
        facing,
        born,
        step: 0,
        rate,
        duration,
        clouds,
    })
}

struct MovingLayer {
    path: Straight,
    rotation: [f32; 4],
}
impl MovingLayer {
    fn new(layer: &Layer, dir: [f32; 3], speed: f32) -> Self {
        let [_, s, _, c] = heading_quat(dir);
        let [_, y, _, w] = layer.rotation;
        Self {
            path: Straight {
                dir,
                speed,
                range_s: layer.plan.range_s(),
            },
            rotation: [0., s * w + c * y, 0., c * w - s * y],
        }
    }
}
impl EffectMotion for MovingLayer {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        self.path.path(t)
    }
    fn speed_at(&self, t: f32) -> f32 {
        self.path.speed_at(t)
    }
    fn rotation_at(&self, _: f32) -> Option<[f32; 4]> {
        Some(self.rotation)
    }
}
fn show(
    layer: &Layer,
    name: &'static str,
    at: [f32; 3],
    motion: Arc<dyn EffectMotion>,
    frame: u64,
    target: Option<u64>,
) {
    let plan = &layer.plan;
    if matches!(name, CLOUD | PUFF) {
        api::push_life(api::LifeEvent {
            skill: ID,
            missile: name.into(),
            world: at,
            life_s: plan.range_s(),
            after_cast_s: 0.,
            program: plan.program.clone(),
            live_end: name == CLOUD,
        });
    }
    let unit = EffectUnit {
        missile: None,
        program: plan.program.clone(),
        anchor: at,
        delay_s: 0.,
        life_s: plan.range_s(),
        offset: plan.offset,
        track: None,
        missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
        motion,
        running_for_life: true,
        hide_at_end: layer.hard_kill,
        light: true,
        label: name.into(),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    };
    ring_presentation::enqueue(Presentation {
        skill: ID,
        name: NAME,
        missile: Some(name),
        event: "poison explosion",
        clock: frame,
        target,
        units: vec![unit],
    });
}

pub fn tick(playing: bool) {
    if !playing {
        cancel();
        return;
    }
    let now = cast::clock(0.);
    let pending = PENDING
        .lock()
        .ok()
        .and_then(|mut p| p.take_if(|(_, _, due)| now >= *due));
    let Some((h, rank, _)) = pending else { return };
    let (Some(source), Some(grid)) = (source(), api::collision()) else {
        return;
    };
    let cloud = with_units(|reg| {
        commit(reg, source, grid, h, rank, reg.frame, |cost| {
            spend_player_mana(cost).is_some_and(|(_, _, spent)| spent)
        })
    });
    let Some(cloud) = cloud else { return };
    let facing = [cloud.facing.cos(), 0., cloud.facing.sin()];
    show(
        &cloud.source.burst,
        BURST,
        cloud.at,
        Arc::new(MovingLayer::new(&cloud.source.burst, facing, 0.)),
        cloud.born,
        Some(h.id),
    );
    for path in &cloud.clouds {
        show(
            &cloud.source.cloud,
            CLOUD,
            cloud.at,
            path.ray.clone(),
            cloud.born,
            None,
        );
    }
    ring_presentation::queue_state_sound((ID, h.id, cloud.at, SOUND));
    println!(
        "906 Poison Explosion consumed {h:?} rank {rank} at {:?}, eight clouds, rate256 {:?}, {} frames",
        cloud.at, cloud.rate, cloud.duration
    );
    CLOUDS.lock().unwrap_or_else(|e| e.into_inner()).push(cloud);
}

impl Clouds {
    fn advance(
        &mut self,
        reg: &mut UnitRegistry,
        mut puff: impl FnMut(&Layer, [f32; 3], [f32; 3], f32, u64),
    ) {
        let due = reg.frame.saturating_sub(self.born);
        let mut targets = Targets {
            reg,
            rate: self.rate,
            duration: self.duration,
        };
        while self.step < due && !self.clouds.is_empty() {
            self.step += 1;
            self.clouds.retain_mut(|cloud| {
                let age = self.step as f32 / CLASSIC_HZ;
                cloud
                    .flight
                    .advance(age, self.born, &mut targets, &|_| self.at);
                if let Some(pos) = cloud.flight.tracer_position() {
                    cloud.ray.update(pos, cloud.flight.done);
                    // Client missile do 4 rolls once against CltParam1 while the remaining
                    // frame is nonzero. Its terminal callback skips the probability check.
                    if (!cloud.flight.done || self.step == self.source.missile.range as u64)
                        && (self.step == self.source.missile.range as u64
                            || cloud.seed.roll_limited(self.source.puff_odds) == 0)
                    {
                        let radius = self.source.puff_radius;
                        let offset = [0; 2].map(|_| {
                            let n = cloud.seed.roll_limited(2 * radius) as i32 - radius;
                            n + if n < 0 { -radius } else { radius }
                        });
                        let [x, z] = q16_to_world(pos);
                        puff(
                            &self.source.puff,
                            [x, self.at[1], z],
                            direction(offset),
                            self.source.puff_speed,
                            self.born + self.step,
                        );
                    }
                }
                !cloud.flight.done
            });
        }
    }
}

pub fn tick_clouds() {
    let mut clouds = CLOUDS.lock().unwrap_or_else(|e| e.into_inner());
    if clouds.is_empty() {
        return;
    }
    let grid = api::collision();
    with_units(|reg| {
        clouds.retain_mut(|cloud| {
            if !grid.as_ref().is_some_and(|g| Arc::ptr_eq(g, &cloud.grid)) || reg.frame < cloud.born
            {
                return false;
            }
            cloud.advance(reg, |layer, at, dir, speed, frame| {
                show(
                    layer,
                    PUFF,
                    at,
                    Arc::new(MovingLayer::new(layer, dir, speed)),
                    frame,
                    None,
                )
            });
            !cloud.clouds.is_empty()
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_units::UnitKind;

    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn installed_poison_explosion_release_contacts_and_controls() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|e| e.to_string());
        let skills = read(cast::SKILLS_TXT).unwrap();
        let missiles = read(cast::MISSILES_TXT).unwrap();
        let rows = cast::tsv_rows(&skills);
        let skill = rows
            .iter()
            .find(|r| int(r, "*Id") == Some(ID as i32))
            .unwrap();
        let plan = plan(&read, skill, false).unwrap();
        let programs = [&plan, &plan.subs[0].plan, &plan.subs[1].plan];
        for (p, expected) in programs.into_iter().zip([
            "vfx_poison_explosion",
            "fx_poison_sparks",
            "fx_poison_smoke_puff",
        ]) {
            assert!(p.program.ends_with(&format!("/{expected}.particles")));
            let program =
                d2r_particles::pvm::EffectProgram::bind(&read(&p.program).unwrap()).unwrap();
            assert!(!program.layers.is_empty());
            assert!(
                program.unresolved_functions.is_empty(),
                "{expected}: {:?}",
                program.unresolved_functions
            );
            let captures = d2r_particles::pvm::capture::plan(&program).unwrap();
            let lights =
                crate::map_particle_lights::light_renderers(&program, &captures).unwrap();
            let layers = program.layers.len();
            let cfg = d2r_particles::pvm::InstanceConfig {
                missile_frames: Some((p.range_frames, CLASSIC_HZ)),
                native_axes: true,
                ..Default::default()
            };
            let mut instance = cast::new_instance(Arc::new(program), cfg).unwrap();
            let mut peak = 0;
            for _ in 0..(p.range_s() * 60.).ceil() as usize {
                instance.tick_frame(1. / 60.).unwrap();
                let live: usize = instance
                    .pools
                    .iter()
                    .map(|pool| pool.particles.iter().filter(|x| !x.is_dead()).count())
                    .sum();
                peak = peak.max(live);
            }
            assert!(peak > 0, "{expected} emitted no particles");
            println!(
                "{expected}: {layers} original particle layers, {peak} peak live particles, {} HD light renderers",
                lights.len()
            );
        }
        let timeline = cast::json_of(
            &read,
            "data/hd/character/player/necromancer/animation/combined.timelines",
        )
        .unwrap();
        let release = cast::clip_release(&timeline, "hth_cast").unwrap();
        assert!((release.time - 0.30).abs() < 0.001);
        let source = Arc::new(read_source(&read, skill).unwrap());
        assert_eq!(source.missile.stored_vel(), 192);
        assert_eq!(
            [
                source.burst.plan.range_frames,
                source.cloud.plan.range_frames,
                source.puff.plan.range_frames
            ],
            [13., 60., 25.]
        );
        let tables = crate::map_monsters::damage_tables(
            &String::from_utf8_lossy(&skills),
            &String::from_utf8_lossy(&missiles),
            None,
            20,
        )
        .unwrap();
        let damage = tables.skill(NAME).unwrap();
        assert_eq!(damage.elem_range256(1), [128, 384]);
        assert_eq!(damage.elem_range256(20), [1248, 1504]);
        assert_eq!(elem_length(20, damage.e_len, damage.e_lev_len), 240);
        let mut reg = UnitRegistry::new();
        reg.set_damage_tables(Some(tables), D2Seed::for_unit(8, 25));
        let mut kind = UnitKind::blank("fallen1", "fallen");
        kind.corpse.hostile = true;
        kind.corpse.selectable = true;
        let hostile = reg.add_kind(kind.clone());
        kind.monstats = "immune".into();
        kind.resist[5] = 100;
        let immune = reg.add_kind(kind.clone());
        kind.monstats = "friend".into();
        kind.corpse.hostile = false;
        kind.resist[5] = 0;
        let friend = reg.add_kind(kind);
        let at = [51., 0., 51.];
        let body = reg.spawn(hostile, at, 0.);
        assert!(corpse::handle_for(&reg, ID, body).is_none());
        reg.damage(body, 1000, "weapon", None);
        reg.advance(5.);
        let handle = corpse::handle_for(&reg, ID, body).unwrap();
        // A pending cast interrupted at its action boundary must release its pinned death.
        *PENDING.lock().unwrap() = Some((handle, 1, 0.));
        tick(false);
        assert!(PENDING.lock().unwrap().is_none());
        assert_eq!(corpse::handle_for(&reg, ID, body), Some(handle));
        assert_eq!(corpse::with_press(None, || corpse::pressed(ID)), None);
        assert_eq!(
            corpse::with_press(Some((ID, handle)), || corpse::pressed(ID)),
            Some(handle)
        );
        let mut bytes = b"BMCOL151".to_vec();
        bytes.extend(64u32.to_le_bytes());
        bytes.extend(64u32.to_le_bytes());
        bytes.extend([0; 4096]);
        bytes.extend([1; 4096]);
        let grid = Arc::new(CollisionGrid::from_bmcol(&bytes).unwrap());
        let born = reg.frame;
        let mut mana = 7 * 256;
        let pay = |mana: &mut i32, cost: i32| {
            if cost > *mana {
                false
            } else {
                *mana -= cost;
                true
            }
        };
        assert!(
            commit(
                &mut reg,
                source.clone(),
                grid.clone(),
                handle,
                1,
                born,
                |cost| pay(&mut mana, cost)
            )
            .is_none()
        );
        assert_eq!(corpse::handle_for(&reg, ID, body), Some(handle));
        mana = 25 * 256;
        let mut clouds = commit(
            &mut reg,
            source.clone(),
            grid.clone(),
            handle,
            1,
            born,
            |cost| pay(&mut mana, cost),
        )
        .unwrap();
        assert_eq!(
            (mana, clouds.clouds.len(), clouds.duration),
            (17 * 256, 8, 50)
        );
        assert_eq!(reg.unit(body).unwrap().corpse_death, 0);
        assert!(corpse::handle_for(&reg, 70, body).is_none());
        assert!(
            commit(&mut reg, source, grid, handle, 1, born, |_| panic!(
                "spent corpse charged"
            ))
            .is_none()
        );
        let target = reg.spawn(hostile, [55., 0., 51.], 0.);
        let resistant = reg.spawn(immune, [47., 0., 51.], 0.);
        let ally = reg.spawn(friend, [51., 0., 55.], 0.);
        let far = reg.spawn(hostile, [71., 0., 71.], 0.);
        for id in [target, resistant, ally, far] {
            let unit = reg.unit_mut(id).unwrap();
            unit.hp = 300;
            unit.hp_max = 300;
            unit.hp256 = 300 * 256;
        }
        let mut first = None;
        let mut puffs = 0;
        for _ in 0..61 {
            reg.step_frames(0.040001);
            clouds.advance(&mut reg, |_, _, dir, speed, _| {
                assert!(dir[0].is_finite() && dir[2].is_finite() && speed > 0.);
                puffs += 1;
            });
            if let Some(poison) = reg.poison_of(target) {
                first.get_or_insert((reg.frame, reg.unit(target).unwrap().hp256, poison.rate256));
            }
        }
        let (frame, hp, rate) = first.expect("the travelling cloud contacted its target");
        assert!(frame > born && (128..=384).contains(&rate));
        assert!(clouds.clouds.is_empty() && puffs >= 8);
        assert!(reg.unit(target).unwrap().hp256 < hp);
        for id in [resistant, ally, far] {
            assert_eq!(reg.unit(id).unwrap().hp256, 300 * 256);
            assert!(!reg.is_poisoned(id));
        }
        reg.step_frames(2.1);
        assert!(!reg.is_poisoned(target));
        println!(
            "skill 83 paid 8 mana, first cloud contact +{} ticks at {} HP256, poison rate {}, final HP256 {}, {} puffs",
            frame - born,
            hp,
            rate,
            reg.unit(target).unwrap().hp256,
            puffs
        );
    }
}
