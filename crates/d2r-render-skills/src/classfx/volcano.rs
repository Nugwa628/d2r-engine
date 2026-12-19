//! The installed Volcano field and its legacy-clock debris and aftermath.
use super::{Read, cast, int, json_of, tsv_rows};
use crate::map_particles::cast::{Creation, MissilePlan, SubPlan, SubRole};
use crate::map_particles::castapi::{
    CastInput, CastTicker, EffectMotion, EffectUnit, Fixed, LifeEvent, TickCtx, TickOut,
    push_life,
};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_units::D2Seed;
use d2r_game::missile_collision::{
    MissileRow, MissileTracer, TickOutcome, UnknownPolicy, aim_to_cell_q12, q16_to_world,
    world_to_q16,
};
use d2r_game::path::{PathGrid, cell_of, mask};
use d2r_game::{skills::Tsv, walkability::CollisionGrid};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

pub(super) const ID: u32 = 244;
const MISSILE: &str = "volcano";
const FIRE: &str = "volcano overlay fire";
const DEBRIS: &str = "volcano debris 2";
const IMPACT: &str = "volcano explosion";
const POOL: &str = "volcano small fire";
/// The installed `volcano small fire` HD program is this layerless dummy. Packing
/// it fails with "no bound layers" and that withholds the whole Volcano cast (GPU b1-Volcano, 2026-11-29), so the
/// pool is neither packed nor spawned, as with the shatter smoke (`shatter`). It draws nothing in either case.
const DUMMY_PROGRAM: &str = "/vfx_dummy_suppress2doverlay.particles";
const PLACEMENT_BLOCKERS: u16 = mask::WALL | mask::MISSILE_BARRIER;
const CHILD_POLICY: &str = "Installed Volcano parent, overlay fire, debris and aftermath. Classic child scheduler and planar movement. Target uses the viewer aim height. Retail seed, lob height and contact damage pending.";
static CAST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(super) struct Volcano {
    pub plan: MissilePlan,
    size: i64,
    hard_kill: bool,
    children: Option<Arc<Children>>,
    children_withheld: Option<String>,
}

struct Layer {
    plan: MissilePlan,
    hard_kill: bool,
}

struct Children {
    fire: Layer,
    debris: Layer,
    impact: Layer,
    pool: Layer,
    flight: MissileRow,
    schedule: Schedule,
    /// druid: the parent's CltParam5 "Lob Start for CltSubMissile1" (0 = the default 30).
    lob: i32,
}

/// druid: `D2R_VOLCANO_LOB=0` keeps the former planar debris flight.
pub const VOLCANO_LOB_OFF_ENV: &str = "D2R_VOLCANO_LOB";

fn lob_on() -> bool {
    std::env::var(VOLCANO_LOB_OFF_ENV).map_or(true, |v| v.trim() != "0")
}

/// The classic client lob of a Volcano debris rock (redivivus 44edd320, legacy code reconstruction):
/// `MISSILE_CltDoFn50_Volcano` creates CltSubMissile1 through `MISSILE_CreateFromUnitWithOffset` with
/// CltParam5 (0 = 0x1e) and flags 0x521. `MakeMissile` flag 0x400 sets the total frames from the distance, flag 0x100
/// calls `PARTICLE_InitProjectile(unit, height, total frames)` and one `PARTICLE_UpdatePosition`:
/// z = height x 0x800, gravity -0x1000 per frame, vz = (-z - gravity x n x n / 2) / n; every update adds vz to z,
/// then the gravity to vz. Returns the height after each tick k = 0 ..= ticks in the particle's z units (2048 per
/// screen pixel); the update count is the creation update plus k.
pub fn lob_heights(height: i32, frames: u32, ticks: usize) -> Vec<i64> {
    let n = i64::from(frames.max(1));
    let gravity: i64 = -0x1000;
    let mut z = i64::from(if height == 0 { 0x1e } else { height }) * 0x800;
    let mut vz = (-z - gravity * n * n / 2) / n;
    let mut bounces = n;
    let mut out = Vec::with_capacity(ticks + 1);
    for _ in 0..=ticks {
        // PARTICLE_UpdatePosition: position, then velocity; the bounce counter stops the particle at 0 (z kept).
        if bounces > 0 {
            z += vz;
            vz += gravity;
            bounces -= 1;
        }
        out.push(z.max(0));
    }
    out
}

#[derive(Clone, Copy)]
struct Schedule {
    min_remaining: i32,
    max_remaining: i32,
    interval: i32,
    radius: i32,
}

impl Schedule {
    fn erupts(self, remaining: i32) -> bool {
        remaining > self.min_remaining
            && remaining < self.max_remaining
            && remaining % self.interval == 0
    }

    fn offset(self, seed: &mut D2Seed) -> [i64; 2] {
        // The parent stores only the low word between eruptions. Legacy SEED_InitLowSeed restores hi.
        seed.hi = crate::map_particles::castapi::blizzard::SEED_HIGH;
        std::array::from_fn(|_| {
            i64::from(seed.roll_limited(2 * self.radius + 1)) - i64::from(self.radius)
        })
    }
}

fn source_lifetime(read: Read, plan: &MissilePlan) -> Result<bool, String> {
    let path = format!("data/hd/missiles/{}.json", plan.entity);
    let definition = json_of(read, &path)?;
    let components = || {
        definition["entities"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|entity| entity["components"].as_array().into_iter().flatten())
    };
    let root = components()
        .find(|component| component["type"] == "UnitRootComponent")
        .ok_or("missing Volcano unit root")?;
    if root["doNotInheritRotation"] != false || plan.track_transition.is_some() {
        return Err(format!(
            "{} has an unsupported mounted rotation",
            plan.missile
        ));
    }
    components()
        .find(|component| {
            component["type"] == "VfxDefinitionComponent"
                && component["filename"] == plan.program.as_str()
        })
        .and_then(|component| component["hardKillOnDestroy"].as_bool())
        .ok_or_else(|| format!("missing lifetime for {}", plan.missile))
}

impl Children {
    fn read(
        read: Read,
        skill: &BTreeMap<String, String>,
        missiles: &[BTreeMap<String, String>],
        parent: &BTreeMap<String, String>,
        map: &serde_json::Value,
        table: &Tsv,
    ) -> Result<Self, String> {
        let row = |name| {
            missiles
                .iter()
                .find(|row| row.get("Missile").is_some_and(|m| m == name))
                .ok_or_else(|| format!("missing Volcano child {name}"))
        };
        let clt_a = parent.get("CltSubMissile1").map(String::as_str);
        let srv_a = parent.get("SubMissile1").map(String::as_str);
        if clt_a != Some(DEBRIS)
            || srv_a != Some(DEBRIS)
            || skill.get("cltmissileb").map(String::as_str) != Some(FIRE)
        {
            return Err("Volcano child routing differs".into());
        }
        for i in 1..=5 {
            if int(parent, &format!("Param{i}")) != int(parent, &format!("CltParam{i}")) {
                return Err("Volcano server/client child timing differs".into());
            }
        }
        let param = |name| int(parent, name).ok_or_else(|| format!("missing {name} for Volcano"));
        // The installed rows use calc4=par2 for interval and aurarangecalc=par1 for radius.
        if skill.get("calc4").map(String::as_str) != Some("par2")
            || skill.get("aurarangecalc").map(String::as_str) != Some("par1")
        {
            return Err("Volcano child formulas are unsupported".into());
        }
        let interval = param("Param1")?;
        let radius = param("Param2")?;
        let schedule = Schedule {
            interval: if interval > 0 {
                interval
            } else {
                int(skill, "Param2").ok_or("missing Volcano interval")?
            },
            radius: if radius > 0 {
                radius
            } else {
                int(skill, "Param1").ok_or("missing Volcano radius")?
            },
            min_remaining: param("Param3")?,
            max_remaining: param("Param4")?,
        };
        if !(1..=99).contains(&schedule.radius)
            || schedule.interval <= 0
            || schedule.min_remaining < 0
            || schedule.min_remaining >= schedule.max_remaining
        {
            return Err("Volcano child scheduling parameters are invalid".into());
        }
        let debris_row = row(DEBRIS)?;
        let route = |key| debris_row.get(key).map(String::as_str);
        let flight = MissileRow::find(table, DEBRIS).ok_or("missing Volcano debris missile row")?;
        if flight.id != 481
            || flight.srv_do_func != 1
            || flight.srv_hit_func != 51
            || flight.clt_hit_func != 55
            || !flight.always_explode
            || flight.collide_type != 0
            || flight.stored_vel() <= 0
            || route("HitSubMissile1") != Some(POOL)
            || route("CltHitSubMissile1") != Some(IMPACT)
            || route("CltHitSubMissile2") != Some(POOL)
        {
            return Err("Volcano debris or aftermath callbacks differ".into());
        }
        let stationary = |name, id| {
            let row = row(name)?;
            if int(row, "*ID") != Some(id)
                || int(row, "Vel").unwrap_or(0) != 0
                || int(row, "Range").is_none_or(|frames| frames <= 0)
            {
                return Err(format!("invalid stationary Volcano child {name}"));
            }
            let plan = cast::explosion_plan(read, map, missiles, name, ID, "Volcano")?;
            let hard_kill = source_lifetime(read, &plan)?;
            Ok(Layer { plan, hard_kill })
        };
        let plan = cast::missile_unit_plan(
            read,
            map,
            debris_row,
            ID,
            "Volcano",
            Creation::Single,
            0,
        )?;
        let hard_kill = source_lifetime(read, &plan)?;
        Ok(Self {
            fire: stationary(FIRE, 480)?,
            debris: Layer { plan, hard_kill },
            impact: stationary(IMPACT, 482)?,
            pool: stationary(POOL, 483)?,
            flight,
            schedule,
            lob: int(parent, "CltParam5").unwrap_or(0),
        })
    }

    fn pool_is_dummy(&self) -> bool {
        self.pool.plan.program.ends_with(DUMMY_PROGRAM)
    }

    fn eruption(&self, target: [f32; 3], grid: Option<&CollisionGrid>, offset: [i64; 2]) -> Vec<EffectUnit> {
        let from = world_to_q16(target[0], target[2]);
        let cell = cell_of([target[0], target[2]]).map(i64::from);
        let flight = debris_flight(&self.flight, grid, from, cell, offset);
        let [x, z] = flight.landing;
        let dir = flight.motion.dir;
        let mut rock = still(&self.debris.plan, self.debris.hard_kill, target, dir, 0.);
        let land_s = flight.ticks as f32 / CLASSIC_HZ;
        let mut flight = flight;
        if lob_on() {
            // HYPOTHESIS: the HD rock rises by the classic particle height (z units -> world as the Meteor fall).
            flight.motion.heights = lob_heights(self.lob, flight.frames, flight.motion.delta.len().saturating_sub(1))
                .into_iter()
                .map(|z| crate::map_particles::castapi::meteor::legacy3d_world([0, 0, z])[1])
                .collect();
        }
        rock.life_s = land_s;
        rock.missile_frames = Some((flight.ticks as f32, CLASSIC_HZ));
        rock.motion = Arc::new(flight.motion);
        let mut units = vec![rock];
        if grid.map_or(true, |g| g.mask(cell_of([x, z])) & mask::BLANK == 0) {
            let ground = [x, target[1], z];
            units.push(still(
                &self.impact.plan,
                self.impact.hard_kill,
                ground,
                dir,
                land_s,
            ));
            if !self.pool_is_dummy() {
                units.push(still(
                    &self.pool.plan,
                    self.pool.hard_kill,
                    ground,
                    dir,
                    land_s,
                ));
            } else {
                // `volcano small fire` uses a layerless dummy particle program, so no visual unit
                // is spawned, but missiles.txt still assigns TravelSound (`andariel_fire_loop`) to it.
                push_life(LifeEvent {
                    skill: ID,
                    missile: POOL.into(),
                    program: String::new(),
                    after_cast_s: land_s,
                    life_s: self.pool.plan.range_s(),
                    world: ground,
                    live_end: false,
                });
            }
        }
        units
    }
}

struct Eruptions {
    children: Arc<Children>,
    total_frames: i32,
    seed: D2Seed,
}

impl CastTicker for Eruptions {
    fn frame(&mut self, frame: u32, ctx: &TickCtx) -> TickOut {
        let release = (ctx.cast.release.time.max(0.) * CLASSIC_HZ - 1e-6).ceil() as i32;
        let elapsed = frame as i32 - release;
        let remaining = self.total_frames - elapsed;
        if remaining <= self.children.schedule.min_remaining {
            return TickOut {
                done: true,
                ..Default::default()
            };
        }
        if elapsed < 0 || !self.children.schedule.erupts(remaining) {
            return TickOut::default();
        }
        let offset = self.children.schedule.offset(&mut self.seed);
        TickOut {
            units: self.children.eruption(ctx.cast.target, ctx.cast.grid.as_deref(), offset),
            done: false,
        }
    }
}

struct Debris {
    motion: DebrisMotion,
    landing: [f32; 2],
    ticks: u32,
    /// The 0x400 total frames (the lob's frame count).
    frames: u32,
}

struct DebrisMotion {
    delta: Vec<[f32; 2]>,
    dir: [f32; 3],
    /// druid: world height per tick (empty = planar).
    heights: Vec<f32>,
}

impl EffectMotion for DebrisMotion {
    fn path(&self, time: f32) -> ([f32; 3], [f32; 3]) {
        let last = self.delta.len() - 1;
        let moment = (time * CLASSIC_HZ).clamp(0., last as f32);
        let first = moment.floor() as usize;
        let progress = moment.fract();
        let [x, z] = std::array::from_fn(|i| {
            let start = self.delta[first][i];
            start + progress * (self.delta[(first + 1).min(last)][i] - start)
        });
        let y = match self.heights.len() {
            0 => 0.,
            n => {
                let h0 = self.heights[first.min(n - 1)];
                h0 + progress * (self.heights[(first + 1).min(n - 1)] - h0)
            }
        };
        ([x, y, z], self.dir)
    }

    fn speed_at(&self, time: f32) -> f32 {
        let first = (time * CLASSIC_HZ).max(0.) as usize;
        self.delta
            .get(first..first.saturating_add(2))
            .map_or(0., |pair| {
                (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]) * CLASSIC_HZ
            })
    }
}

fn debris_flight(
    row: &MissileRow,
    grid: Option<&CollisionGrid>,
    from: [i64; 2],
    cell: [i64; 2],
    offset: [i64; 2],
) -> Debris {
    // The nonzero-velocity classic missile constructor moves a coincident aim one cell on both axes.
    let offset = if offset == [0; 2] { [1; 2] } else { offset };
    let aim = std::array::from_fn(|i| cell[i] + offset[i]);
    let [x, z] = offset.map(i64::abs);
    let distance = x.max(z) + x.min(z) / 2;
    // SrvDo28 requests distance-limited travel. The original constructor's 0x400 flag
    // sets currentFrame from the subtile distance and fixed-point velocity.
    let duration = ((distance << 16) / (16 * row.stored_vel())).max(1) as i32;
    let ray = aim_to_cell_q12(from, aim);
    let [x, z] = ray.map(|component| component as f32 / 4096.);
    let dir = [x, 0., z];
    let mut tracer = MissileTracer::new(row, from, ray, Some(duration), UnknownPolicy::Block);
    let origin = q16_to_world(from);
    let mut delta = vec![[0.; 2]];
    loop {
        let ended = matches!(super::amazon::tick_guided(&mut tracer, grid, None), TickOutcome::Ended(_));
        let position = q16_to_world(tracer.pos);
        delta.push([position[0] - origin[0], position[1] - origin[1]]);
        if ended {
            return Debris {
                motion: DebrisMotion { delta, dir, heights: Vec::new() },
                landing: position,
                ticks: tracer.tick,
                frames: duration.max(1) as u32,
            };
        }
    }
}

fn still(
    plan: &MissilePlan,
    hard_kill: bool,
    anchor: [f32; 3],
    dir: [f32; 3],
    delay_s: f32,
) -> EffectUnit {
    EffectUnit {
        missile: None,
        program: plan.program.clone(),
        anchor,
        delay_s,
        life_s: plan.range_s(),
        offset: plan.offset,
        track: None,
        missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
        motion: Arc::new(Fixed { dir }),
        running_for_life: true,
        hide_at_end: hard_kill,
        light: true,
        label: plan.missile.clone(),
        host_ints: Vec::new(),
        seed: None,
        policies: vec![CHILD_POLICY.into()],
        model_missile: false,
    }
}

impl Volcano {
    pub(super) fn read(read: Read, skill: &BTreeMap<String, String>) -> Result<Self, String> {
        let field = |key| skill.get(key).map(String::as_str);
        if field("charclass") != Some("dru")
            || field("anim") != Some("SC")
            || int(skill, "srvdofunc") != Some(123)
            || int(skill, "cltdofunc") != Some(97)
            || field("srvmissilea") != Some(MISSILE)
            || field("cltmissilea") != Some(MISSILE)
        {
            return Err("Volcano has a different installed placement route".into());
        }
        let bytes = read(cast::MISSILES_TXT)?;
        let missiles = tsv_rows(&bytes);
        let missile = missiles
            .iter()
            .find(|row| row.get("Missile").is_some_and(|name| name == MISSILE))
            .ok_or("missing Volcano parent missile")?;
        if int(missile, "*ID") != Some(479)
            || int(missile, "Vel").unwrap_or(0) != 0
            || int(missile, "pSrvDoFunc") != Some(28)
            || int(missile, "pCltDoFunc") != Some(50)
            || int(missile, "Range").is_none_or(|frames| frames <= 0)
        {
            return Err("Volcano parent is not an installed stationary field".into());
        }
        let size = int(missile, "Size")
            .filter(|size| (1..=255).contains(size))
            .ok_or("invalid Volcano placement size")?;
        let map = json_of(read, cast::MISSILES_JSON)?;
        let mut plan = cast::explosion_plan(read, &map, &missiles, MISSILE, ID, "Volcano")?;
        let hard_kill = source_lifetime(read, &plan)?;
        let children = Children::read(read, skill, &missiles, missile, &map, &Tsv::parse(&bytes));
        if let Ok(children) = &children {
            plan.subs.extend(
                [
                    &children.fire,
                    &children.debris,
                    &children.impact,
                    &children.pool,
                ]
                .into_iter()
                .filter(|layer| !layer.plan.program.ends_with(DUMMY_PROGRAM))
                .map(|layer| SubPlan {
                    role: SubRole::Unit,
                    plan: layer.plan.clone(),
                }),
            );
        }
        let children_withheld = children.as_ref().err().cloned();
        Ok(Self {
            plan,
            size: i64::from(size),
            hard_kill,
            children: children.ok().map(Arc::new),
            children_withheld,
        })
    }

    pub(super) fn summary(&self) -> String {
        self.children_withheld.as_ref().map_or_else(
            || {
                format!(
                    "{} for {} s; installed overlay, debris, impacts and landed pools",
                    self.plan.program,
                    self.plan.range_s()
                )
            },
            |reason| {
                format!(
                    "{} for {} s; children WITHHELD ({reason})",
                    self.plan.program,
                    self.plan.range_s()
                )
            },
        )
    }

    pub(super) fn units(&self, cast: &CastInput) -> Result<Vec<EffectUnit>, String> {
        if !cast.target.into_iter().all(f32::is_finite)
            || cast.grid.as_deref().is_some_and(|grid| !clear_footprint(grid, cast.target, self.size))
        {
            return Err("Volcano target footprint is blocked or outside the loaded ground".into());
        }
        let mut units = vec![still(
            &self.plan,
            self.hard_kill,
            cast.target,
            cast.facing,
            cast.release.time,
        )];
        if let Some(children) = &self.children {
            units.push(still(
                &children.fire.plan,
                children.fire.hard_kill,
                cast.target,
                cast.facing,
                cast.release.time,
            ));
        }
        Ok(units)
    }

    pub(super) fn ticker(&self, cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        let children = self.children.as_ref()?.clone();
        let [x, z] = cell_of([cast.target[0], cast.target[2]]).map(i64::from);
        // A reproducible viewer seed for the field. The classic player seed is not available here.
        let serial = CAST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let key = (x as u64).rotate_left(32) ^ z as u64;
        Some(Box::new(Eruptions {
            children,
            total_frames: self.plan.range_frames as i32,
            seed: D2Seed::for_unit(key, serial),
        }))
    }
}

fn clear_footprint(grid: &impl PathGrid, target: [f32; 3], size: i64) -> bool {
    // The classic target check uses the missile's Size for both axes of its ground footprint.
    let [x, z] = cell_of([target[0], target[2]]).map(i64::from);
    let (left, bottom) = (x - size / 2, z - size / 2);
    (bottom..bottom + size).all(|z| {
        (left..left + size).all(|x| {
            i32::try_from(x)
                .ok()
                .zip(i32::try_from(z).ok())
                .is_some_and(|(x, z)| grid.mask([x, z]) & PLACEMENT_BLOCKERS == 0)
        })
    })
}

#[cfg(test)]
mod lob_tests {
    /// The classic lob starts at the CltParam5 height, rises, and stops after the 0x400 frames.
    #[test]
    fn volcano_lob_lands_after_its_frames() {
        let h = super::lob_heights(30, 8, 9);
        assert_eq!(h.len(), 10);
        // z0 61440, vz (-61440 + 4096 x 64 / 2) / 8 = 8704; the discrete sum leaves gravity x n / 2 (8 px) at the stop.
        assert_eq!(h, [70144, 74752, 75264, 71680, 64000, 52224, 36352, 16384, 16384, 16384], "classic lob");
        assert_eq!(super::lob_heights(0, 8, 2), super::lob_heights(30, 8, 2), "0 = the default 0x1e");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_game::walkability::CollisionGrid;

    #[test]
    fn volcano_rejects_a_block_in_the_parent_footprint() {
        let mut grid = CollisionGrid {
            width: 5,
            height: 5,
            flags: vec![0; 25],
            known: vec![1; 25],
            sha256: String::new(),
        };
        assert!(clear_footprint(&grid, [4., 0., 4.], 3));
        assert!(grid.or_bits(3, 3, mask::MISSILE_BARRIER));
        assert!(!clear_footprint(&grid, [4., 0., 4.], 3));
        assert!(!clear_footprint(&grid, [0., 0., 0.], 3));
    }

    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn installed_volcano_erupts_and_lands_on_the_source_clock() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let skill = skills
            .iter()
            .find(|skill| int(skill, "*Id") == Some(ID as i32))
            .unwrap();
        let field = Volcano::read(&read, skill).unwrap();
        assert_eq!(field.plan.range_s(), 6.0);
        assert_eq!(field.plan.speed_world_per_s, 0.0);
        assert_eq!(field.plan.offset, [0.; 3]);
        assert_eq!(field.size, 3);
        assert!(!field.hard_kill);
        assert!(
            field
                .plan
                .program
                .ends_with("/vfx_expansion_volcano_base.particles")
        );
        let map = json_of(&read, cast::MISSILES_JSON).unwrap();
        for (missile, entity) in [
            ("volcano overlay fire", "expansion_volcano_fire"),
            ("volcano debris 2", "expansion_volcano_rock"),
            ("volcano explosion", "expansion_rock_lava_explosion"),
            ("volcano small fire", "expansion_rock_lava_pool"),
        ] {
            assert_eq!(cast::hd_missile(&map, missile).as_deref(), Some(entity));
            let path = format!("data/hd/missiles/{entity}.json");
            assert!(read(&path).is_ok(), "installed Volcano entity {path}");
        }
        super::super::timing::load(&read, &skills);
        let (release, source) = super::super::ring_action(ID, "hth_cast", 0.70000005)
            .expect("installed Druid standing cast action");
        println!("classes Volcano release {release:?} from {source}");
        assert_eq!(release.time, 0.4);
        let children = field.children.as_ref().unwrap_or_else(|| {
            panic!(
                "installed Volcano child routes: {:?}",
                field.children_withheld
            );
        });
        assert!(super::super::unsupported_hit(ID, 0));
        let grid = CollisionGrid {
            width: 64,
            height: 64,
            flags: vec![0; 4096],
            known: vec![1; 4096],
            sha256: String::new(),
        };
        let mut cast = CastInput {
            origin: [60., 2.5, 60.],
            target: [65., 2.5, 65.],
            facing: [0., 0., 1.],
            release,
            release_rel: None,
            clip: "hth_cast".into(),
            clip_s: 0.70000005,
            caster: None,
            grid: Some(Arc::new(grid.clone())),
        };
        let units = field.units(&cast).unwrap();
        assert_eq!(units.len(), 2);
        assert_eq!(field.plan.subs.len(), 3);
        assert!(
            units[0]
                .program
                .ends_with("/vfx_expansion_volcano_base.particles")
        );
        assert_eq!(units[0].life_s, 6.);
        assert_eq!(units[0].anchor, cast.target);
        assert_eq!(units[1].label, FIRE);
        assert_eq!(units[1].anchor, cast.target);
        assert_eq!(units[1].delay_s, cast.release.time);
        assert_eq!(units[1].life_s, 6.);
        let ctx = TickCtx {
            plan: &field.plan,
            cast: &cast,
            t_s: 0.,
            caster_pos: cast.origin,
            caster_active: true,
            held: false,
            held_s: 0.,
            input_present: true,
        };
        let mut ticker = field.ticker(&cast).unwrap();
        let mut scheduled = Vec::new();
        let mut retired = false;
        for frame in 1..=160 {
            let out = ticker.frame(frame, &ctx);
            if out.done {
                assert_eq!(frame, 158);
                assert!(out.units.is_empty());
                retired = true;
                break;
            }
            if out.units.is_empty() {
                continue;
            }
            scheduled.push(frame - 10);
            let [rock, impact] = out.units.as_slice() else {
                panic!("expected one flight and one aftermath unit (the dummy pool is not spawned)");
            };
            assert_eq!(rock.label, DEBRIS);
            assert_eq!(rock.delay_s, 0.);
            assert_eq!(rock.anchor, cast.target);
            assert!(rock.life_s > 0.);
            let (displacement, _) = rock.motion.path(rock.life_s);
            assert_ne!(displacement, [0.; 3]);
            for (landed, expected) in [(impact, IMPACT)] {
                assert_eq!(landed.label, expected);
                assert_eq!(landed.delay_s, rock.life_s);
                // The rock's last height stays above the ground (the classic discrete lob stops
                // there); the impact lands on the ground under it.
                assert_eq!(
                    landed.anchor,
                    std::array::from_fn(|i| cast.target[i] + if i == 1 { 0. } else { displacement[i] })
                );
                assert_eq!(landed.life_s, 18. / CLASSIC_HZ);
            }
        }
        assert!(retired);
        assert_eq!(scheduled, (24..=146).step_by(2).collect::<Vec<_>>());
        assert!(
            children
                .pool
                .plan
                .program
                .ends_with("/vfx_dummy_suppress2doverlay.particles")
        );
        for layer in [&children.fire, &children.debris, &children.impact] {
            assert_emits(&read, &layer.plan);
        }
        println!(
            "{} debris flights and {} visible impact bindings; the installed pool is a dummy",
            scheduled.len(),
            scheduled.len()
        );

        let mut blocked = grid;
        assert!(blocked.or_bits(33, 33, mask::MISSILE_BARRIER));
        cast.grid = Some(Arc::new(blocked));
        assert!(matches!(field.units(&cast), Err(reason) if reason.contains("footprint")));
    }

    fn assert_emits(read: Read, plan: &MissilePlan) {
        use d2r_particles::pvm::{EffectProgram, InstanceConfig, SeedPolicy, SlotRule};
        let program = EffectProgram::bind(&read(&plan.program).unwrap()).unwrap();
        let mut instance = cast::new_instance(
            Arc::new(program),
            InstanceConfig {
                native_axes: true,
                seed: SeedPolicy::Native { root_word: 7 },
                slot_rule: SlotRule::Native,
                missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                ..Default::default()
            },
        )
        .unwrap();
        instance.set_owner_velocity([0., 0., plan.speed_world_per_s]);
        let mut emitted = false;
        for _ in 0..(plan.range_s() * 60.).ceil() as u32 {
            instance.tick_frame(1. / 60.).unwrap();
            emitted |= (1..instance.layer_count()).any(|i| instance.alive(i) != 0);
        }
        assert!(
            emitted,
            "installed program emitted no particles: {}",
            plan.program
        );
    }
}
