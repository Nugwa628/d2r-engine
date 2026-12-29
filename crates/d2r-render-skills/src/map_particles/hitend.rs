//! hitend: how a cast missile ends when it hits, and the host profile of hit effects.
//!
//! - Missile end at a hit (wall now, units later). Every admitted missile's HD definition binds its program with
//!   `hardKillOnDestroy:false`, so the soft stop applies: at the hit tick the unit is gone and its effect gets
//!   `effect.isRunning` false at once, under the missile clock too (`EffectInstance::stop_effect`). The program's
//!   own rules then end it: the Ice Bolt mesh dies and starts its owner-stop flash/smoke/snow/light (the approved
//!   collision62 ending), and trails stop emitting. Sources: wiki Technical "Missile movement and effect termination", approved
//!   developer-update43/ice-bolt60 collision62 (owner-stop children plus the collision iceexplode). With
//!   `hardKillOnDestroy:true` the effect is removed at once (no installed missile of the admitted skills has it).
//! - Hit effect host profile ([`impact_host`]): the program inputs under which the approved impact was
//!   captured and rendered.
//! - Missile vs unit ([`UnitFlight`]): the classic 25 Hz unit test of a cast missile against the viewer's
//!   monsters (monster registry). Straight table missiles step the collide tracer on the plan grid (the
//!   same path as the wall trace); other moving units (orb bolts, skill units) test the cells of their drawn path.
//!   Each hit runs the classic handler (`d2r_game::missile_unit_hit`: CollideType, LastCollide, NextHit /
//!   NextDelay, Pierce, CollideKill, pSrvHitFunc returns) and deals 1 damage (AUTHORED user order 2026-11-20
//!   02:50) when the handler applies the missile's damage. A hit that removes the missile ends it exactly like a
//!   wall hit: soft stop at the hit tick, the client hit effect (ExplosionMissile, client hit sub-missiles) at the
//!   contact and the HitSound event (`wall: false`).
use d2r_game::missile_collision::{cell_of, hit_result, world_to_q16, End, EndKind, HitResult, MissileRow, MissileTracer, TickOutcome, UnitQuery, UnknownPolicy};
use d2r_game::missile_unit_hit::{AlwaysHit, ColdOutcome, ColdTarget, HitRolls, TargetUnit, UnitContact, UnitRef, UnitType, FRAMES_PER_SECOND};
use d2r_game::walkability::CollisionGrid;
use d2r_particles::pvm::InstanceConfig;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// One hit-effect host profile: programs whose path ends with `program`, the int host attribute values set before
/// the first tick, and whether `scene.intersect` reports no hit.
pub struct ImpactHost {
    pub program: &'static str,
    pub host_ints: &'static [(&'static str, i32)],
    pub no_scene_hit: bool,
    pub source: &'static str,
}

/// PORT. `vfx_fire_arrow_explode_2` (missiles.txt fireexplode -> HD fire_arrow_explode_2: Fire Bolt, Fire Ball,
/// Hydra, Fire Arrow, Exploding Arrow, Flame Wave). Its layer 1 fires the `__e_Spawn` of the burst layers
/// (2/3/5/7/13) only when `__a_WeaponState` is outside {3, 7..8, 10..15, 20..22, 24, 26..27} (layer 1 init, read
/// from the program); the declared default 8 is inside, so with the default nothing but the root layer lives
/// (the "no renderable samples" refusal). The approved Fire Bolt impact (riverbank49: impact light of layer 2)
/// and the hydra-worker impact capture run it with WeaponState 0 (no integer defaults) and
/// D2R_NOVA_NO_SCENE_HIT; 0 is also the original setter's value for a class-1 player with no queried states when
/// the missile binding is on (wiki Glacial Spike "Original WeaponState binding gate"; the binding-enable bit of
/// fireexplode is UNRESOLVED). Without the no-hit scene, the reference `scene.intersect` stub (a hit at distance 0)
/// kills the sparks of layers 12/14 after two ticks; the capture keeps them.
pub const IMPACT_HOSTS: &[ImpactHost] = &[ImpactHost {
    program: "vfx_fire_arrow_explode_2.particles",
    host_ints: &[("__a_WeaponState", 0)],
    no_scene_hit: true,
    source: "impact (flags without D2R_SOURCE_INTEGER_DEFAULTS, with D2R_NOVA_NO_SCENE_HIT); developer showcase capture assembly46 Fire49 impact layer2 light",
}];

pub fn impact_host_of(program: &str) -> Option<&'static ImpactHost> {
    let p = program.to_ascii_lowercase().replace('\\', "/");
    IMPACT_HOSTS.iter().find(|h| p.ends_with(&h.program.to_ascii_lowercase()))
}

/// `D2R_CAST_WEAPONSTATE0=0` turns the live hit-effect host profile off (the declared defaults stay: WeaponState 8,
/// the reference scene-hit stub). ON by default. The pack simulation keeps the profile (prepared records only).
pub fn impact_host_on() -> bool {
    std::env::var("D2R_CAST_WEAPONSTATE0").map_or(true, |v| v != "0")
}

/// Live instance: applies the hit-effect host profile of `program` (if it has one and the switch is on) to `cfg`.
pub fn impact_host(program: &str, cfg: &mut InstanceConfig) {
    if impact_host_on() {
        impact_host_pack(program, cfg);
    }
}

/// The policy text of `program`'s profile for the cast console line ("" without a profile).
pub fn impact_policy(program: &str) -> String {
    match impact_host_of(program) {
        Some(h) if impact_host_on() => format!("; hit-effect host profile (hitend) {:?}, no scene hit {} (PORT of the impact capture inputs; WeaponState 0 = missile WeaponState binding with no active states, HYPOTHESIS: the producer of missile data bit 0x20000 is UNRESOLVED, wiki Technical/Glacial Spike flight and impact; D2R_CAST_WEAPONSTATE0=0 off)", h.host_ints, h.no_scene_hit),
        Some(_) => "; hit-effect host profile OFF (D2R_CAST_WEAPONSTATE0=0: declared WeaponState 8, only the root layer lives)".to_string(),
        None => String::new(),
    }
}

/// Programs that receive a real horizontal terrain ground-plane `scene.intersect` collider.
pub fn ground_contact_program(program: &str) -> bool {
    // Without a ground every shard of a burst potion hits at once and stays in the middle: 75 white quads on one spot.
    super::castapi::monfx::ground_contact_clip_program(program) || program.eq_ignore_ascii_case(crate::prepared::packaging::POTION_SHARDS)
}

/// Configures the simulation-space ground plane `y = world_ground_y - anchor_y` for programs
/// that use world-contact `scene.intersect` collision.
pub fn apply_ground_contact(
    program: &str,
    cfg: &mut InstanceConfig,
    anchor_y: f32,
    world_ground_y: Option<f32>,
) {
    if impact_host_on() && ground_contact_program(program) {
        let ground_y = world_ground_y.unwrap_or(anchor_y) - anchor_y;
        cfg.no_scene_hit = false;
        cfg.scene_collider = Some(d2r_particles::pvm::SceneCollider::GroundPlane { ground_y });
    }
}

/// Pack simulation (and the live instance when on): the profile's inputs into `cfg`, so both run the same program.
pub fn impact_host_pack(program: &str, cfg: &mut InstanceConfig) {
    if let Some(h) = impact_host_of(program) {
        for (k, v) in h.host_ints {
            if !cfg.host_ints.iter().any(|(n, _)| n == k) {
                cfg.host_ints.push(((*k).to_owned(), *v));
            }
        }
        cfg.no_scene_hit |= h.no_scene_hit;
    }
    super::castapi::state::ice_impact_host(program, cfg); // Ice Bolt impact no-hit scene (D2R_ICEBOLT_NOHIT=0 off)
    if ground_contact_program(program) {
        cfg.no_scene_hit = false;
        cfg.scene_collider = Some(d2r_particles::pvm::SceneCollider::GroundPlane { ground_y: 0.0 });
    } else if super::castapi::monfx::no_scene_hit_clip_program(program) {
        cfg.no_scene_hit = true;
    }
}

/// What a missile can hit (the viewer's monsters; a test list in the CPU tests).
pub trait Units {
    /// The live units now, as the classic find sees them (cell of the position, monstats2 SizeX).
    fn targets(&self) -> Vec<TargetUnit>;
    /// The dead units still lying where the server killed them (`alive` false).
    fn fallen(&self) -> Vec<TargetUnit> {
        Vec::new()
    }
    /// This bolt uses its own monster classification before collision response.
    fn holy_bolt_targets(&self) -> Vec<TargetUnit> {
        Vec::new()
    }
    /// One damage point to unit `id` from `skill` / `missile`; false when the unit was already gone.
    fn damage(&mut self, id: u32, skill: &str, missile: &str) -> bool;
    fn cold_resist(&self, _id: u32, _skill: &str) -> Option<i32> { None }
    /// The monstats.txt `Id` of unit `id` (for the cold columns); None when unknown.
    fn monstats(&self, _id: u32) -> Option<String> {
        None
    }
}

/// monster registry as missile targets: every live unit is a hostile monster (Hell Bovines), at the sub-tile
/// cell of its position (1 sub-tile = 2 HD), size monstats2 `SizeX` (classic `UNITS_GetUnitSizeX`; the find
/// clamps it to 3). Registry ids above `u32::MAX` wrap (ids count from 1; HOST).
impl Units for crate::map_units::UnitRegistry {
    fn targets(&self) -> Vec<TargetUnit> {
        self.units()
            .iter()
            .filter(|u| u.live())
            .map(|u| TargetUnit::monster(u.id as u32, cell_of(world_to_q16(u.pos[0], u.pos[2])), u.size[0].min(255) as u8))
            .collect()
    }
    fn holy_bolt_targets(&self) -> Vec<TargetUnit> {
        self.units().iter().filter(|u| crate::classfx::holy_bolt::eligible(self, u))
            .map(|u| TargetUnit::monster(u.id as u32, cell_of(world_to_q16(u.pos[0], u.pos[2])), u.size[0].min(255) as u8))
            .collect()
    }
    fn damage(&mut self, id: u32, skill: &str, missile: &str) -> bool {
        let Some(full) = self.units().iter().find(|u| u.id as u32 == id && u.live()).map(|u| u.id) else { return false };
        if (skill, missile) == ("Holy Bolt", "holybolt") && crate::skill_identity::retail(crate::classfx::holy_bolt::ID) {
            return crate::classfx::holy_bolt::damage(self, full);
        }
        if let Some(dealt) = crate::classfx::physical_stun_unit_hit(self, full, skill, missile) { return dealt; }
        crate::map_units::UnitRegistry::damage(self, full, crate::map_units::SKILL_DAMAGE, skill, Some(missile)) != crate::map_units::UnitHitResult::NoUnit
    }
    fn cold_resist(&self, id: u32, skill: &str) -> Option<i32> {
        self.sorceress_cold_resist(u64::from(id), skill)
    }
    fn monstats(&self, id: u32) -> Option<String> {
        self.units().iter().find(|u| u.id as u32 == id).map(|u| u.monstats.clone())
    }
}

/// `STATE_JUSTHIT` of the units (unit state shared by every missile: Frost Nova's NextHit / NextDelay), by unit
/// id: the server frame it ends.
static JUST_HIT: Mutex<BTreeMap<u32, u64>> = Mutex::new(BTreeMap::new());

/// How long a kill still stops a missile in flight, in 25 Hz ticks (AUTHORED).
const FALLEN_TICKS: u32 = 10;
/// How long before its release a missile already watches its targets: at close range the server's kill comes first.
pub(crate) const WATCH_S: f32 = FALLEN_TICKS as f32 / FRAMES_PER_SECOND as f32;

/// One unit contact the classic handler ran on (the find took the unit).
#[derive(Clone, Debug, PartialEq)]
pub struct Strike {
    /// 25 Hz missile tick of the contact (tick 1 = the first step) and its age in seconds (tick / 25).
    pub tick: u32,
    pub age_s: f32,
    /// World position of the tested cell centre (the contact point; y = the missile's floor height).
    pub world: [f32; 3],
    pub cell: [i64; 2],
    pub unit: u32,
    /// The handler applied the missile's damage (result bit 2): one point was dealt.
    pub damaged: bool,
    /// The unit took it (it was still live).
    pub dealt: bool,
    /// The missile is removed here (CollideKill / hit function return, not pierced).
    pub removed: bool,
    /// The client side of a unit hit (`hit_result(row, Unit)`): explosion, client hit sub-missiles, HitSound.
    /// An area strike carries no client dispatch (the one explosion belongs to the contact).
    pub hit: HitResult,
    /// The unit was in the radius of the server hit function's area damage (Fire Ball `SrvHit01` ->
    /// `SKILLS_ApplyAreaDamage`), not the missile's own damage.
    pub area: bool,
    /// The freeze / cold state the area hit function's damage gives this unit (Glacial Spike: states.txt
    /// `freeze`), see [`FreezeEvent`]; None for damage without a length.
    pub cold: Option<ColdOutcome>,
}

/// How the flight moves.
enum Mode {
    /// Straight table missile: the collide tracer on the plan grid (classic step; barrier / range end are the
    /// cast's own precomputed wall trace).
    Tracer { tracer: MissileTracer, grid: Arc<CollisionGrid> },
    /// A unit with its own drawn path (orb bolts, skill units): the cells of the path between two 25 Hz ticks
    /// (HYPOTHESIS: the drawn path stands in for the server path; cells by sampling at half-cell spacing).
    Path { last: Option<[i64; 2]>, frame: i32, activate_frame: i32 },
    /// A path unit with committed Q16 path updates (Charged Bolt 38): the classic per-update unit
    /// test ([`UnitSteps`]); `applied` path updates were processed.
    Steps { steps: UnitSteps, applied: u32 },
}

/// The committed path updates of one path unit and how they map
/// onto the 25 Hz ticks, for the classic per-update unit test (SOURCE classic, D2MOO 2eef3a65):
/// - MissMode.cpp `MISSMODE_HandleMissileCollision`, once per path update: the path step, then frame - 1; a frame
///   <= 0 ends the missile (the expiry runs before any unit test); path flags & 5 (a wall / missile-barrier stop)
///   remove it before the unit test; `frame > activate frame` and an update with no collided bit test no unit; else
///   each saved step, in order, runs the mask-gated unit find.
/// - Step.cpp cell traversal: the saved steps are the cells the update newly enters (none for a zero step or a step
///   inside the start cell), [`d2r_game::missile_collision::entered_cells`].
/// - PathMisc.cpp `PATH_ComputePathChargedBolt`: point 0 is the start cell, so update 1 is a zero step (no cell).
///
/// The walls are already in `positions` (classes `charged_bolt_path::wall_stop` truncates the path and sets
/// `life` to the stopped update), so update `life` is the expiry or the wall stop and tests no unit.
/// HYPOTHESIS: D2R runs the same per-update test (not observed in the client). `lead` maps the updates onto the
/// drawn ticks: from tick 1 on, `tick + lead` updates are done (the local-owner startup of the approved motion:
/// update 1 and 2 in the first outer call); so the unit
/// test of an update runs on the tick its position is first drawn (the server frame of that update is UNRESOLVED
/// against the drawn clock; visual hit playback stays with the player).
#[derive(Clone, Debug)]
pub struct UnitSteps {
    /// Committed Q16 positions after 0 ..= n path updates (index 0 = the start, the creator's cell centre).
    pub positions: Arc<[[i64; 2]]>,
    /// Missile lifetime in path updates (the stopped update after a wall stop).
    pub life: u32,
    /// Updates done ahead of the tick count from tick 1 on (0 = one update per tick).
    pub lead: u32,
}

impl UnitSteps {
    /// Path updates done after `tick` ticks: none at tick 0, then min(life, tick + lead).
    pub fn due_after(&self, tick: u32) -> u32 {
        if tick == 0 { 0 } else { (tick + self.lead).min(self.life) }
    }
    /// Q16 position after `k` updates (the last committed one past the end).
    pub fn position(&self, k: u32) -> [i64; 2] {
        self.positions[(k as usize).min(self.positions.len().saturating_sub(1))]
    }
    /// The cells update `k` newly enters, in order (none for update 0 and past the committed positions).
    pub fn entered(&self, k: u32) -> Vec<[i64; 2]> {
        let k = k as usize;
        if k == 0 || k >= self.positions.len() {
            return Vec::new();
        }
        let (a, b) = (self.positions[k - 1], self.positions[k]);
        d2r_game::missile_collision::entered_cells(a, [b[0] - a[0], b[1] - a[1]])
    }
}

/// The unit side of one flying cast missile.
pub struct UnitFlight {
    pub row: Arc<MissileRow>,
    pub skill: String,
    /// skills.txt `*Id` of the cast (the plan of the hit effects).
    pub skill_id: u32,
    contact_state: d2r_game::missile_unit_hit::MissileUnitState,
    mode: Mode,
    /// Server frame of the spawn (tick t runs at frame0 + t); set by the first `advance`.
    frame0: Option<u64>,
    pub ticks: u32,
    pub done: bool,
    /// Units seen alive during this flight, with the last tick they were.
    seen_alive: BTreeMap<u32, u32>,
    pub strikes: Vec<Strike>,
    /// Area-damage rows (`pSrvHitFunc` 1 Fire Ball, 13 Glacial Spike): the radius in sub-tiles
    /// ([`area_radius`]), `Err` when it cannot be computed (the area damage is then not dealt, and the reason
    /// is printed once).
    pub area_radius: Option<Result<i32, String>>,
    /// The mod cast this missile belongs to: its contact places that cast's own hit effects.
    pub(crate) cast: Option<Arc<super::castapi::HitCast>>,
    outcome: Option<super::outcomes::FlightHandle>,
}

impl Drop for UnitFlight {
    fn drop(&mut self) {
        if let Some(handle) = self.outcome.take() {
            super::outcomes::unregister_flight(handle);
        }
    }
}

/// Area-damage radius per skill id, noted by cast `plan` from the installed skills.txt row
/// (`d2r_game::missile_unit_hit::srv_hit_area_radius`).
static AREA_RADIUS: Mutex<BTreeMap<u32, Result<i32, String>>> = Mutex::new(BTreeMap::new());
pub fn note_area_radius(skill_id: u32, radius: Result<i32, String>) {
    if let Ok(mut m) = AREA_RADIUS.lock() {
        m.insert(skill_id, radius);
    }
}
/// The noted area-damage radius of `skill_id`'s missile.
pub fn area_radius(skill_id: u32) -> Result<i32, String> {
    AREA_RADIUS.lock().ok().and_then(|m| m.get(&skill_id).cloned()).unwrap_or_else(|| Err(format!("no area-damage radius noted for skill {skill_id}")))
}

/// The freeze / cold length an area hit function puts into each unit's damage (SOURCE, D2MOO 2eef3a65
/// `MISSMODE_SrvHit13_GlacialSpike_HellMeteorDown`: `sHitPar2`, else skills.txt `auralencalc`; the missiles.txt
/// `EType` `frze` gives `dwFrzLen`, `cold` gives `dwColdLen`). Noted per skill by cast `plan`.
#[derive(Clone, Debug, PartialEq)]
pub struct AreaLength {
    /// `frze` (freeze) rather than `cold`.
    pub freeze: bool,
    /// The length in 25 Hz frames before the defender's resist, or why it is not known.
    pub length: Result<i32, String>,
}
static AREA_LENGTH: Mutex<BTreeMap<u32, AreaLength>> = Mutex::new(BTreeMap::new());
pub fn note_area_length(skill_id: u32, length: AreaLength) {
    if let Ok(mut m) = AREA_LENGTH.lock() {
        m.insert(skill_id, length);
    }
}
pub fn area_length(skill_id: u32) -> Option<AreaLength> {
    AREA_LENGTH.lock().ok().and_then(|m| m.get(&skill_id).cloned())
}

/// The installed cold columns: monstats.txt `Id` -> Normal `coldeffect` / `ResCo` / `boss`, and the Normal
/// `MonsterFreezeDivisor` / `MonsterColdDivisor` of difficultylevels.txt. The viewer plays Normal (HOST).
#[derive(Clone, Debug, Default)]
pub struct ColdTables {
    pub targets: BTreeMap<String, ColdTarget>,
    pub freeze_div: i32,
    pub cold_div: i32,
}
static COLD_TABLES: Mutex<Option<Result<ColdTables, String>>> = Mutex::new(None);
impl ColdTables {
    pub fn parse(monstats: &[u8], difficultylevels: &[u8]) -> Result<Self, String> {
        use d2r_game::skills::Tsv;
        let (ms, dl) = (Tsv::parse(monstats), Tsv::parse(difficultylevels));
        let int = |t: &Tsv, r: &[String], c: &str| t.get(r, c).trim().parse::<i32>().unwrap_or(0);
        let normal = dl.rows.iter().find(|r| dl.get(r, "Name") == "Normal").ok_or("difficultylevels.txt has no Normal row")?;
        let targets = ms
            .rows
            .iter()
            .filter(|r| !ms.get(r, "Id").is_empty())
            .map(|r| {
                let t = ColdTarget { cold_effect: int(&ms, r, "coldeffect"), res_cold: int(&ms, r, "ResCo"), boss: int(&ms, r, "boss") == 1, uninterruptable: false };
                (ms.get(r, "Id").to_ascii_lowercase(), t)
            })
            .collect();
        Ok(Self { targets, freeze_div: int(&dl, normal, "MonsterFreezeDivisor"), cold_div: int(&dl, normal, "MonsterColdDivisor") })
    }
}
/// Called by cast `plan` (once per load).
pub fn note_cold_tables(t: Result<ColdTables, String>) {
    if let Ok(mut g) = COLD_TABLES.lock() {
        *g = Some(t);
    }
}
fn cold_tables() -> Result<ColdTables, String> {
    COLD_TABLES.lock().ok().and_then(|g| g.clone()).unwrap_or_else(|| Err("cold tables not loaded".into()))
}

/// One freeze / cold state given by an area hit: the event for the frozen look, the state sound
/// (states.txt `freeze` / `cold` onsound `impact_bluemotize_1`, sound) and the unit's stop (monster).
/// states.txt `freeze` (row 1) has `monstaydeath` 1 and `shatter` 1: a monster that dies frozen keeps the state
/// and shatters (the client death look is UNRESOLVED here).
#[derive(Clone, Debug, PartialEq)]
pub struct FreezeEvent {
    pub seq: u64,
    /// The missile tick of the hit and the unit.
    pub tick: u32,
    pub unit: u32,
    pub skill: String,
    pub world: [f32; 3],
    pub outcome: ColdOutcome,
    /// The hit killed the unit (it left the live targets).
    pub died: bool,
}
const FREEZE_RING: usize = 1024;
static FREEZE_EVENTS: Mutex<(u64, Vec<FreezeEvent>)> = Mutex::new((0, Vec::new()));
fn push_freeze(mut e: FreezeEvent) {
    if let Ok(mut g) = FREEZE_EVENTS.lock() {
        g.0 += 1;
        e.seq = g.0;
        g.1.push(e);
        if g.1.len() > FREEZE_RING {
            let cut = g.1.len() - FREEZE_RING;
            g.1.drain(..cut);
        }
    }
}
/// The freeze events after `cursor` (a seq); moves the cursor to the last one returned.
pub fn freeze_events_since(cursor: &mut u64) -> Vec<FreezeEvent> {
    let Ok(g) = FREEZE_EVENTS.lock() else { return Vec::new() };
    let out: Vec<_> = g.1.iter().filter(|e| e.seq > *cursor).cloned().collect();
    if let Some(e) = out.last() {
        *cursor = e.seq;
    }
    out
}

/// skills.txt damage columns of every skill at the viewer's skill level (`SkillCold`), noted by cast
/// `plan` once per load: the cold / freeze length of a missile hit.
static SKILL_COLD: Mutex<Option<Result<BTreeMap<String, d2r_game::missile_unit_hit::SkillCold>, String>>> = Mutex::new(None);
/// The installed missiles.txt for [`cold_hit_now`] (its callers run under cast's state lock).
static MISSILES: Mutex<Option<Arc<d2r_game::skills::Tsv>>> = Mutex::new(None);
/// Called by cast `plan` with the installed skills.txt and missiles.txt (once per load).
pub fn note_skill_cold(skills: Result<BTreeMap<String, d2r_game::missile_unit_hit::SkillCold>, String>, missiles: Option<d2r_game::skills::Tsv>) {
    if let Ok(mut g) = SKILL_COLD.lock() {
        *g = Some(skills);
    }
    if let (Ok(mut g), Some(m)) = (MISSILES.lock(), missiles) {
        *g = Some(Arc::new(m));
    }
}
/// The skill table and the monster tables are noted (cast notes them once).
pub fn cold_noted() -> bool {
    SKILL_COLD.lock().map_or(false, |g| g.is_some()) && COLD_TABLES.lock().map_or(false, |g| g.is_some())
}

/// What happened to the chill (states.txt `cold`, row 11) of a unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChillKind {
    /// The unit had no cold state: `SUNITDMG_ApplyColdState` toggles `STATE_COLD` on with a new stat list.
    Start,
    /// The unit was already cold and this hit ends later: the source moves the stat list's expire frame.
    Extend,
    /// The state left the unit: at its expire frame (`died` false), or the unit died (states.txt `cold` has no
    /// `monstaydeath`, so the dead monster loses it; HYPOTHESIS: at the death frame).
    End,
}

/// One chill event (cold state of a monster). The consumers: sound (states.txt `cold` onsound
/// `impact_bluemotize_1` at Start), sorccold (the blue tint, states.txt colorshift 108 / light 150,215,255,
/// while it lasts), monster (velocity / attack rate / animation rate `cold_effect` %, `SUNITDMG_ApplyColdState`
/// sets STAT_VELOCITYPERCENT, STAT_ATTACKRATE and STAT_OTHER_ANIMRATE to it).
#[derive(Clone, Debug, PartialEq)]
pub struct ChillEvent {
    pub seq: u64,
    pub kind: ChillKind,
    /// The 25 Hz game frame of the event (viewer seconds x 25, the clock of the cast spawn frames).
    pub frame: u64,
    /// monster registry id (low 32 bits).
    pub unit: u32,
    /// The skill of the hit that started / extended it (End: the last one).
    pub skill: String,
    /// The contact cell centre (Start / Extend) or the unit position (End), HD.
    pub world: [f32; 3],
    /// Chill length of this hit after the resist and `MonsterColdDivisor` (0 for End).
    pub frames: i32,
    /// The frame the state ends (End: the frame it ended).
    pub end_frame: u64,
    /// monstats.txt `coldeffect`: the velocity / attack / animation rate percent while cold (-50 = half speed).
    pub cold_effect: i32,
    /// The unit died (the hit killed it, or End by death).
    pub died: bool,
}

#[derive(Clone, Debug)]
struct Chill {
    end_frame: u64,
    cold_effect: i32,
    skill: String,
    world: [f32; 3],
}
const CHILL_RING: usize = 4096;
/// (last seq, ring of events, live chills by unit, the current game frame).
static CHILL: Mutex<(u64, Vec<ChillEvent>, BTreeMap<u32, Chill>, u64)> = Mutex::new((0, Vec::new(), BTreeMap::new(), 0));

fn push_chill(g: &mut (u64, Vec<ChillEvent>, BTreeMap<u32, Chill>, u64), mut e: ChillEvent) {
    g.0 += 1;
    e.seq = g.0;
    println!(
        "906 hitend chill {:?}: frame {} unit {} {} ({} frames, ends at frame {}, coldeffect {}%){}",
        e.kind,
        e.frame,
        e.unit,
        e.skill,
        e.frames,
        e.end_frame,
        e.cold_effect,
        if e.died { ", died" } else { "" }
    );
    g.1.push(e);
    if g.1.len() > CHILL_RING {
        let cut = g.1.len() - CHILL_RING;
        g.1.drain(..cut);
    }
}

/// `SUNITDMG_ApplyColdState` (SOURCE, D2MOO 2eef3a65 `SUnitDmg.cpp`) on the chill registry: a unit without the
/// state gets it until `frame + frames` (Start); a cold unit gets the later of its expire frame and
/// `frame + frames` (Extend only when later). A hit that killed the unit ends the state at once (End, died).
fn apply_chill(frame: u64, unit: u32, skill: &str, world: [f32; 3], frames: i32, cold_effect: i32, died: bool) {
    let Ok(mut g) = CHILL.lock() else { return };
    let end = frame + frames.max(1) as u64;
    let kind = match g.2.get_mut(&unit) {
        None => {
            g.2.insert(unit, Chill { end_frame: end, cold_effect, skill: skill.to_owned(), world });
            Some(ChillKind::Start)
        }
        Some(c) if c.end_frame < end => {
            c.end_frame = end;
            c.skill = skill.to_owned();
            c.world = world;
            Some(ChillKind::Extend)
        }
        Some(_) => None,
    };
    if let Some(kind) = kind {
        let ev = ChillEvent { seq: 0, kind, frame, unit, skill: skill.to_owned(), world, frames, end_frame: end, cold_effect, died };
        push_chill(&mut g, ev);
    }
    if died {
        if let Some(c) = g.2.remove(&unit) {
            let ev = ChillEvent { seq: 0, kind: ChillKind::End, frame, unit, skill: c.skill, world: c.world, frames: 0, end_frame: frame, cold_effect: c.cold_effect, died: true };
            push_chill(&mut g, ev);
        }
    }
}

/// Once per viewer frame (cast `select`): the game frame of `now_s` (viewer seconds x 25); every chill
/// whose expire frame is reached ends (End), and so does the chill of a unit `live(unit)` no longer reports
/// (End, died).
pub fn chill_tick(now_s: f64, live: &dyn Fn(u32) -> Option<[f32; 3]>) {
    let frame = (now_s.max(0.0) * FRAMES_PER_SECOND as f64).floor() as u64;
    // The registry is asked without the chill lock (a hit takes the registry lock first, then this one).
    let units: Vec<u32> = match CHILL.lock() {
        Ok(mut g) => {
            g.3 = g.3.max(frame);
            g.2.keys().copied().collect()
        }
        Err(_) => return,
    };
    let seen: Vec<(u32, Option<[f32; 3]>)> = units.into_iter().map(|u| (u, live(u))).collect();
    let Ok(mut g) = CHILL.lock() else { return };
    for (unit, pos) in seen {
        let Some(c) = g.2.get(&unit).cloned() else { continue };
        let (ended, died) = match pos {
            None => (true, true),
            Some(_) => (c.end_frame <= frame, false),
        };
        if ended {
            g.2.remove(&unit);
            let at = if died { frame } else { c.end_frame };
            let ev = ChillEvent { seq: 0, kind: ChillKind::End, frame: at, unit, skill: c.skill, world: pos.unwrap_or(c.world), frames: 0, end_frame: at, cold_effect: c.cold_effect, died };
            push_chill(&mut g, ev);
        }
    }
}

/// The chill events after `cursor` (a seq); moves the cursor to the last one returned.
pub fn chill_events_since(cursor: &mut u64) -> Vec<ChillEvent> {
    let Ok(g) = CHILL.lock() else { return Vec::new() };
    let out: Vec<_> = g.1.iter().filter(|e| e.seq > *cursor).cloned().collect();
    if let Some(e) = out.last() {
        *cursor = e.seq;
    }
    out
}

/// The chill of unit `unit` now: (`cold_effect` %, end frame), None when it is not cold. monster's slowed walk
/// and clip rate: speed x (100 + cold_effect) / 100.
pub fn chill_of(unit: u64) -> Option<(i32, u64)> {
    let g = CHILL.lock().ok()?;
    g.2.get(&(unit as u32)).map(|c| (c.cold_effect, c.end_frame))
}

/// The game frame of the last [`chill_tick`].
pub fn chill_frame() -> u64 {
    CHILL.lock().map_or(0, |g| g.3)
}

/// The cold / freeze state of one missile hit on a unit (SOURCE, D2MOO 2eef3a65):
/// `MISSILE_CalculateDamageData` + the missiles.txt damage function (`row_cold_lengths`), the cold resist of
/// `SUNITDMG_CalculateTotalDamage`, then `SUNITDMG_ApplyFreezeState` (freeze length) and `SUNITDMG_ApplyColdState`
/// (cold length), before the death test. Freeze -> [`FreezeEvent`]; cold -> the chill registry
/// ([`ChillEvent`]). Returns the outcomes (empty when the hit carries no length). `frame` = the game frame of
/// the hit, `tick` = its missile tick (0 when not a missile tick).
pub fn missile_hit_cold(frame: u64, tick: u32, unit: u32, monstats: Option<&str>, died: bool, skill: &str, row: &MissileRow, world: [f32; 3]) -> Vec<ColdOutcome> {
    let resist = crate::map_units::with_units(|reg| reg.sorceress_cold_resist(u64::from(unit), skill));
    missile_hit_cold_with_resist(frame, tick, unit, monstats, resist, died, skill, row, world)
}

fn missile_hit_cold_with_resist(frame: u64, tick: u32, unit: u32, monstats: Option<&str>, cold_resist: Option<i32>, died: bool, skill: &str, row: &MissileRow, world: [f32; 3]) -> Vec<ColdOutcome> {
    use d2r_game::missile_unit_hit::{cold_outcome, freeze_outcome, length_after_cold_resist, row_cold_lengths};
    // Ice Bolt's / Frost Nova's chill and Ice Blast's freeze length at their damage rank (the table below is level 1).
    let lengths = match crate::classfx::cold_lengths(skill, row) { Some(own) => Ok(own), None => match SKILL_COLD.lock().ok().and_then(|g| g.clone()) {
        Some(Ok(t)) => row_cold_lengths(row, &t, super::cast::SKILL_LEVEL),
        Some(Err(e)) => Err(e),
        None => Err("skills.txt cold columns not loaded".into()),
    } };
    let (cold, frz) = match lengths {
        Ok((0, 0)) => return Vec::new(),
        Ok(l) => l,
        Err(e) => {
            println!("906 hitend {skill} ({}): unit {unit} cold state WITHHELD ({e})", row.name);
            return Vec::new();
        }
    };
    let target = match (cold_tables(), monstats) {
        (Err(e), _) => Err(e),
        (_, None) => Err("unit without a monstats row".into()),
        (Ok(t), Some(m)) => t.targets.get(&m.to_ascii_lowercase()).cloned().map(|x| (x, t.freeze_div, t.cold_div)).ok_or(format!("monstats.txt has no row {m}")),
    };
    let (t, freeze_div, cold_div) = match target {
        Ok(x) => x,
        Err(e) => {
            println!("906 hitend {skill} ({}): unit {unit} cold state WITHHELD ({e})", row.name);
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    if frz > 0 {
        out.push(freeze_outcome(length_after_cold_resist(frz, cold_resist.unwrap_or(t.res_cold)), &t, freeze_div, cold_div));
    }
    if cold > 0 {
        out.push(cold_outcome(length_after_cold_resist(cold, cold_resist.unwrap_or(t.res_cold)), &t, cold_div));
    }
    for o in &out {
        match o {
            ColdOutcome::Freeze { .. } => {
                println!("906 hitend {skill} ({}): tick {tick} unit {unit} {o:?}{} (missile damage, SOURCE MISSILE_CalculateDamageData / SUnitDmg; skill level HYPOTHESIS)", row.name, if died { ", died frozen" } else { "" });
                push_freeze(FreezeEvent { seq: 0, tick, unit, skill: skill.to_owned(), world, outcome: o.clone(), died });
            }
            ColdOutcome::Cold { frames, cold_effect } => apply_chill(frame, unit, skill, world, *frames, *cold_effect, died),
            ColdOutcome::None(why) => println!("906 hitend {skill} ({}): unit {unit} no cold state ({why})", row.name),
        }
    }
    out
}

/// [`missile_hit_cold`] for a hit dealt outside the unit flights (sorccold Blizzard shards): call it right
/// after `damage` (not while holding `with_units`), with the missiles.txt row name. Frame = the current
/// game frame ([`chill_frame`]); monstats, position and death from the monster registry.
pub fn cold_hit_now(unit: u64, skill: &str, missile: &str) -> Vec<ColdOutcome> {
    let tsv = MISSILES.lock().ok().and_then(|g| g.clone());
    let Some(row) = tsv.and_then(|t| MissileRow::find(&t, missile)) else {
        println!("906 hitend {skill}: unit {unit} cold state WITHHELD (missiles.txt row {missile} not loaded)");
        return Vec::new();
    };
    let u = crate::map_units::unit(unit);
    let (monstats, world, died) = match &u {
        Some(u) => (Some(u.monstats.as_str()), u.pos, !u.live()),
        None => (None, [0.0; 3], true),
    };
    missile_hit_cold(chill_frame(), 0, unit as u32, monstats, died, skill, &row, world)
}

/// A cold state dealt without a missile (Shiver Armor's `SKILLS_EventFunc03_ShiverArmor`
/// on a melee attacker): [`apply_chill`] at the current game frame ([`chill_frame`]) with `frames` /
/// `cold_effect` after the cold resist and `MonsterColdDivisor` (the caller's `cold_outcome`). Position and death
/// from the monster registry; call it outside `with_units`.
pub fn skill_chill_now(unit: u64, skill: &str, frames: i32, cold_effect: i32) {
    let (world, died) = crate::map_units::unit(unit).map_or(([0.0; 3], true), |u| (u.pos, !u.live()));
    apply_chill(chill_frame(), unit as u32, skill, world, frames, cold_effect, died);
}

/// The caster as the missile owner (`LastCollide` holds it from creation; never a monster of the registry).
pub const CASTER: UnitRef = UnitRef { kind: UnitType::Player, id: 0 };

#[derive(Clone, Copy)]
struct FlightHitRolls {
    battle_cry: bool,
    holy_bolt: bool,
}

impl HitRolls for FlightHitRolls {
    fn to_hit(&mut self, stat: i32, target: &TargetUnit) -> bool {
        AlwaysHit.to_hit(stat, target)
    }

    fn srv_hit(&mut self, func: u16, unit: Option<&TargetUnit>, frames_left: i32) -> Option<u32> {
        if self.holy_bolt && func == crate::classfx::holy_bolt::HIT {
            // The validated row permits full damage and keeps the bolt on a unit contact.
            return Some(if unit.is_some() { 2 } else { 1 });
        }
        if self.battle_cry && func == crate::classfx::BATTLE_CRY_HIT {
            // Classic SrvHit21 returns zero after the target check, even when the curse fails to apply.
            return Some(u32::from(!unit.is_some_and(|unit| unit.kind == UnitType::Monster
                && unit.alive && unit.attackable && unit.hostile_to_owner)));
        }
        AlwaysHit.srv_hit(func, unit, frames_left)
    }
}

/// Skills whose unit hits sorclight deals itself (its `units::OWNED_SKILLS`: 42 Static Field,
/// 43 Telekinesis, 53 Chain Lightning, 57 Thunder Storm: its SrvDo029 strikes deal the damage on the one target):
/// skipped here so nothing is damaged twice. 38 Charged Bolt is tested here (sorclight request 2026-11-20:
/// live per-update unit test on the bolt's drawn ChargedMotion path; its own snapshot solve runs only while
/// this list holds 38, branch storm_f).
pub const OWNED_ELSEWHERE: &[u32] = &[42, 43, 53, 57];

/// The cold / freeze state of missile hits: ON unless `D2R_COLD_STATE=0`.
pub fn cold_on() -> bool {
    std::env::var("D2R_COLD_STATE").map_or(true, |v| v != "0")
}

/// Missile vs unit for skill `skill_id`: ON unless `D2R_CAST_UNITS=0` or the skill's hits are owned elsewhere.
pub fn units_on(skill_id: u32) -> bool {
    !(crate::skill_identity::retail(skill_id) && OWNED_ELSEWHERE.contains(&skill_id))
        && std::env::var("D2R_CAST_UNITS").map_or(true, |v| v != "0")
}

pub(crate) fn tracks_missile_row(row: &MissileRow) -> bool {
    row.vel != 0 && row.collide_type != 0 && (row.collide_kill || row.to_hit || row.srv_hit_func > 0)
}

impl UnitFlight {
    /// A straight missile from `origin` along the floor direction `dir` (the start and aim of `trace_dirs`).
    pub fn straight(row: Arc<MissileRow>, grid: Arc<CollisionGrid>, origin: [f32; 3], dir: [f32; 3], skill: &str, skill_id: u32) -> Self {
        let start = world_to_q16(origin[0], origin[2]);
        let aim = [(dir[0] as f64 * 4096.0).trunc() as i64, (dir[2] as f64 * 4096.0).trunc() as i64];
        let tracer = MissileTracer::new(&row, start, aim, None, UnknownPolicy::Block);
        Self::new(row, Mode::Tracer { tracer, grid }, skill, skill_id)
    }
    /// A nova that follows its caster moves its
    /// live tracer by the caster's Q16 displacement before the next test (Path mode reads `pos_at`).
    pub fn shift_q16(&mut self, d: [i64; 2]) {
        if let Mode::Tracer { tracer, .. } = &mut self.mode {
            tracer.pos = [tracer.pos[0] + d[0], tracer.pos[1] + d[1]];
        }
    }
    /// The tracer's end (tick, remaining life) once it stopped (Tracer mode).
    pub fn tracer_end(&self) -> Option<(u32, i32)> {
        match &self.mode {
            Mode::Tracer { tracer, .. } if self.done => Some((tracer.tick, tracer.frame)),
            _ => None,
        }
    }
    pub(crate) fn tracer_position(&self) -> Option<[i64; 2]> {
        match &self.mode {
            Mode::Tracer { tracer, .. } => Some(tracer.pos),
            Mode::Path { .. } | Mode::Steps { .. } => None,
        }
    }
    /// A unit with its own path and a lifetime of `life_frames` 25 Hz ticks.
    pub fn path(row: Arc<MissileRow>, life_frames: i32, skill: &str, skill_id: u32) -> Self {
        let activate_frame = life_frames - row.activate;
        Self::new(row, Mode::Path { last: None, frame: life_frames, activate_frame }, skill, skill_id)
    }
    /// The monster contact of a thrown weapon or arrow that flies `life_s` (None: hits off, or a row without one).
    pub(crate) fn weapon(row: &MissileRow, life_s: f32, skill: &str, skill_id: u32, pierce: i32) -> Option<Box<Self>> {
        let frames = (life_s * FRAMES_PER_SECOND as f32).round() as i32;
        (units_on(skill_id) && row.collide_type != 0).then(|| {
            let mut flight = Self::path(Arc::new(row.clone()), frames, skill, skill_id);
            flight.set_pierce(pierce);
            Box::new(flight)
        })
    }
    /// Rolls how many monsters the missile passes at the owner's `chance` percent. The server's own seed is not sent.
    pub(crate) fn set_pierce(&mut self, chance: i32) {
        static SEED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        let seed = SEED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.contact_state.owner_has_pierce = chance > 0;
        self.contact_state.pierce_index = d2r_game::missile_unit_hit::roll_pierce_index(chance.max(0), seed);
    }
    /// [`Self::set_pierce`] at the known chance of the casting player (`Caster::other`).
    pub(crate) fn set_caster_pierce(&mut self, caster: Option<u32>) {
        use crate::classfx::{double_throw, throw};
        if self.row.pierce {
            let thrown = matches!(self.skill_id, double_throw::ID | throw::ID)
                && crate::skill_identity::retail(self.skill_id);
            self.set_pierce(double_throw::pierce_of(caster, thrown));
        }
    }

    pub(crate) fn bind_outcome(&mut self, meta: super::outcomes::FlightMeta) {
        if let Some(old) = self.outcome.take() {
            super::outcomes::unregister_flight(old);
        }
        if !tracks_missile_row(&self.row) {
            return;
        }
        self.outcome = super::outcomes::register_flight(meta);
    }

    pub(crate) fn update_outcome_born(&self, born_s: f64) {
        if let Some(handle) = self.outcome {
            super::outcomes::update_born(handle, born_s);
        }
    }

    pub(crate) fn has_outcome(&self) -> bool {
        self.outcome.is_some()
    }
    /// A path flight not yet advanced switches to the classic per-update
    /// unit test on `steps` (see [`UnitSteps`]). `D2R_CHARGED_CELLS=0` keeps the drawn-path sampling.
    /// Returns whether it switched.
    pub fn use_steps(&mut self, steps: UnitSteps) -> bool {
        if std::env::var("D2R_CHARGED_CELLS").is_ok_and(|v| v.trim() == "0") {
            return false;
        }
        if self.ticks != 0 || !matches!(self.mode, Mode::Path { .. }) || steps.positions.is_empty() {
            return false;
        }
        self.mode = Mode::Steps { steps, applied: 0 };
        true
    }
    fn new(row: Arc<MissileRow>, mode: Mode, skill: &str, skill_id: u32) -> Self {
        let contact_state = d2r_game::missile_unit_hit::MissileUnitState::new(&row, Some(CASTER));
        // Glacial Spike's SrvHit13 radius at the cast rank (the shared note is level 1).
        let area = d2r_game::missile_unit_hit::is_area_hit_func(row.srv_hit_func) && (crate::skill_identity::retail(skill_id) || !super::cast::connected_hits());
        let area_radius = area.then(|| crate::classfx::area_radius(skill_id).unwrap_or_else(|| area_radius(skill_id)));
        if let Some(Err(e)) = &area_radius {
            println!("906 hitend {skill}: pSrvHitFunc {} area damage WITHHELD ({e})", row.srv_hit_func);
        }
        Self { row, skill: skill.to_owned(), skill_id, contact_state, mode, frame0: None, ticks: 0, done: false, seen_alive: BTreeMap::new(), strikes: Vec::new(), area_radius, cast: None, outcome: None }
    }

    /// Notes the living units shortly before the release ([`WATCH_S`]).
    pub(crate) fn watch(&mut self, units: &dyn Units) {
        if self.outcome.is_none() && self.row.collide_kill {
            self.seen_alive.extend(units.targets().iter().map(|u| (u.id, 0)));
        }
    }

    /// The server's kill arrives before the drawn missile does: a unit seen alive by this missile that died at most
    /// [`FALLEN_TICKS`] ago still stops it. A body that lay there before never does.
    fn add_fallen(&mut self, list: &mut Vec<TargetUnit>, units: &dyn Units) {
        for u in list.iter() {
            self.seen_alive.insert(u.id, self.ticks);
        }
        list.extend(units.fallen().into_iter().filter(|u| self.seen_alive.get(&u.id).is_some_and(|&t| self.ticks - t <= FALLEN_TICKS)).map(|u| TargetUnit { alive: true, ..u }));
    }

    /// `MISSMODE_SrvHit01_Fireball_ExplodingArrow_FreezingArrowExplosion` / `MISSMODE_SrvHit13_GlacialSpike_HellMeteorDown`
    /// (SOURCE): `SKILLS_ApplyAreaDamage` at the missile's cell `centre`; one damage point (AUTHORED) to every unit of
    /// `d2r_game::missile_unit_hit::area_damage_targets`.
    fn area_damage(&mut self, centre: [i64; 2], y: f32, units: &mut dyn Units, out: &mut Vec<Strike>) {
        let Some(Ok(radius)) = self.area_radius else { return };
        let list = units.targets();
        for u in d2r_game::missile_unit_hit::area_damage_targets(centre, radius, &list, Some(CASTER)) {
            let cell = list.iter().find(|t| t.unit_ref() == u).map_or(centre, |t| t.cell);
            let monstats = units.monstats(u.id);
            let cold_resist = units.cold_resist(u.id, &self.skill);
            let dealt = units.damage(u.id, &self.skill, &self.row.name);
            let mut hit = hit_result(&self.row, EndKind::Unit);
            hit.client_dispatch = false;
            let world = [(2 * cell[0] + 1) as f32, y, (2 * cell[1] + 1) as f32];
            let cold = if dealt { self.cold_state(u.id, monstats.as_deref(), cold_resist, world, units) } else { None };
            let s = Strike {
                tick: self.ticks,
                age_s: self.ticks as f32 / FRAMES_PER_SECOND as f32,
                world: [(2 * cell[0] + 1) as f32, y, (2 * cell[1] + 1) as f32],
                cell,
                unit: u.id,
                damaged: true,
                dealt,
                removed: false,
                hit,
                area: true,
                cold,
            };
            self.strikes.push(s.clone());
            out.push(s);
        }
    }

    /// The freeze / cold state of an area hit on unit `id` (SOURCE, D2MOO 2eef3a65 `SUnitDmg.cpp`: the cold resist
    /// of `SUNITDMG_CalculateTotalDamage`, then `SUNITDMG_ApplyFreezeState` / `SUNITDMG_ApplyColdState`, applied
    /// before the death test, so a unit the hit kills gets it too). Prints one line and queues a
    /// [`FreezeEvent`]. None when the skill puts no length into the damage.
    fn cold_state(&self, id: u32, monstats: Option<&str>, cold_resist: Option<i32>, world: [f32; 3], units: &dyn Units) -> Option<ColdOutcome> {
        use d2r_game::missile_unit_hit::{cold_outcome, freeze_outcome, length_after_cold_resist};
        // Glacial Spike's SrvHit13 freeze length at the cast rank (the shared note is level 1).
        let a = crate::classfx::area_length(self.skill_id).or_else(|| area_length(self.skill_id))?;
        let outcome = match (&a.length, cold_tables(), monstats) {
            (Err(e), _, _) => Err(format!("length: {e}")),
            (_, Err(e), _) => Err(e),
            (_, _, None) => Err("unit without a monstats row".into()),
            (Ok(len), Ok(t), Some(m)) => match t.targets.get(&m.to_ascii_lowercase()) {
                None => Err(format!("monstats.txt has no row {m}")),
                Some(target) => {
                    let resist = cold_resist.unwrap_or(target.res_cold);
                    let len = length_after_cold_resist(*len, resist);
                    Ok(if a.freeze { freeze_outcome(len, target, t.freeze_div, t.cold_div) } else { cold_outcome(len, target, t.cold_div) })
                }
            },
        };
        let outcome = match outcome {
            Ok(o) => o,
            Err(e) => {
                println!("906 hitend {}: unit {id} freeze state WITHHELD ({e})", self.skill);
                return None;
            }
        };
        let died = !units.targets().iter().any(|t| t.id == id);
        if let ColdOutcome::Cold { frames, cold_effect } = outcome {
            // A boss (or MonType flag 8) gets the cold state instead of the freeze: the chill registry.
            apply_chill(self.frame0.unwrap_or(0) + self.ticks as u64, id, &self.skill, world, frames, cold_effect, died);
            return Some(outcome);
        }
        println!(
            "906 hitend {}: tick {} unit {id} {:?}{} (states.txt freeze: monstaydeath 1, shatter 1; length SOURCE SrvHit13 / SUnitDmg, skill levels HYPOTHESIS)",
            self.skill,
            self.ticks,
            outcome,
            if died { ", died frozen" } else { "" }
        );
        push_freeze(FreezeEvent { seq: 0, tick: self.ticks, unit: id, skill: self.skill.clone(), world, outcome: outcome.clone(), died });
        Some(outcome)
    }

    /// Runs every 25 Hz tick due at missile age `age_s` (tick k at k / 25 s) against `units`. `spawn_frame` is the
    /// server frame of the spawn (the shared just-hit clock); `pos_at(age)` is the world position of the missile.
    /// Returns the contacts of these ticks; the first one with `removed` ends the flight.
    pub fn advance(&mut self, age_s: f32, spawn_frame: u64, units: &mut dyn Units, pos_at: &dyn Fn(f32) -> [f32; 3]) -> Vec<Strike> {
        self.advance_observed(age_s, spawn_frame, units, pos_at, None)
    }

    /// The optional capture receives only the actual ordered saved cells tested by the straight tracer.
    pub(crate) fn advance_observed(
        &mut self, age_s: f32, spawn_frame: u64, units: &mut dyn Units,
        pos_at: &dyn Fn(f32) -> [f32; 3], mut observed: Option<&mut Vec<UnitQuery>>,
    ) -> Vec<Strike> {
        let frame0 = *self.frame0.get_or_insert(spawn_frame);
        let due = (age_s.max(0.0) * FRAMES_PER_SECOND as f32 + 1e-4).floor() as u32;
        if let Some(handle) = self.outcome {
            if self.done {
                return Vec::new();
            }
            let mut out = Vec::new();
            for d in super::outcomes::poll(handle, age_s, pos_at) {
                let pos_hd = resolve_outcome_pos(&d, units);
                let y = pos_at(d.age_s)[1];
                let world = [pos_hd[0], y, pos_hd[1]];
                let cell = cell_of(world_to_q16(pos_hd[0], pos_hd[1]));
                let tick = (d.age_s.max(0.0) * FRAMES_PER_SECOND as f32).round() as u32;
                let mut hit = if d.wall {
                    let mut h = hit_result(
                        &self.row,
                        if !self.row.client_col && self.row.always_explode {
                            EndKind::RangeEnd
                        } else {
                            EndKind::Barrier
                        },
                    );
                    h.kind = EndKind::Barrier;
                    h.server_hit_func = None;
                    h.server_hit_sub_missiles.clear();
                    h
                } else {
                    hit_result(&self.row, EndKind::Unit)
                };
                let dispatch = if d.wall { hit.client_dispatch } else { d.landed || d.explode };
                hit.removed = d.stopped;
                hit.owner_stop_end_event = d.stopped;
                hit.client_dispatch = dispatch;
                if !dispatch {
                    hit.client_hit_func = None;
                    hit.client_hit_sub_missiles.clear();
                    hit.explosion = None;
                    hit.hit_sound = None;
                }
                let s = Strike {
                    tick,
                    age_s: d.age_s,
                    world,
                    cell,
                    unit: d.target.map_or(0, |t| t.id),
                    damaged: d.landed,
                    dealt: false,
                    removed: d.stopped,
                    hit,
                    area: false,
                    cold: None,
                };
                self.strikes.push(s.clone());
                out.push(s);
                if d.stopped {
                    self.done = true;
                    break;
                }
            }
            if !self.done && due > self.ticks {
                let step = (due - self.ticks) as i32;
                self.ticks = due;
                let (ended, range_end) = match &mut self.mode {
                    Mode::Tracer { tracer, .. } => {
                        tracer.tick = due;
                        tracer.frame -= step;
                        let done = tracer.frame <= 0;
                        (done, done)
                    }
                    Mode::Path { frame, .. } => {
                        *frame -= step;
                        let done = *frame <= 0;
                        (done, done)
                    }
                    Mode::Steps { steps, .. } => (steps.due_after(due) >= steps.life, false),
                };
                if range_end
                    && self.row.always_explode
                    && crate::skill_identity::retail(self.skill_id)
                    && matches!(self.skill_id, 16 | 27 | 31)
                {
                    let hit = hit_result(&self.row, EndKind::RangeEnd);
                    if hit.client_dispatch {
                        let end_pos = pos_at(age_s.max(0.0));
                        let at_cell = cell_of(world_to_q16(end_pos[0], end_pos[2]));
                        let world = [(2 * at_cell[0] + 1) as f32, end_pos[1], (2 * at_cell[1] + 1) as f32];
                        let s = Strike {
                            tick: self.ticks,
                            age_s: self.ticks as f32 / FRAMES_PER_SECOND as f32,
                            world,
                            cell: at_cell,
                            unit: 0,
                            damaged: false,
                            dealt: false,
                            removed: true,
                            hit,
                            area: false,
                            cold: None,
                        };
                        self.strikes.push(s.clone());
                        out.push(s);
                    }
                }
                self.done |= ended;
            }
            return out;
        }
        let mut out = Vec::new();
        let holy_bolt = crate::skill_identity::retail(self.skill_id)
            && crate::classfx::holy_bolt::bolt_flight(self.skill_id, &self.row);
        while !self.done && self.ticks < due {
            let mut list = if holy_bolt { units.holy_bolt_targets() } else { units.targets() };
            if self.row.collide_kill {
                self.add_fallen(&mut list, units);
            }
            if let Ok(j) = JUST_HIT.lock() {
                for u in &mut list {
                    u.just_hit_until = j.get(&u.id).copied();
                }
            }
            let row = self.row.clone();
            let battle_cry = crate::classfx::battle_cry_contact(self.skill_id, row.id);
            let mut contact = UnitContact::new(&row, &mut list, Some(CASTER), FlightHitRolls { battle_cry, holy_bolt });
            contact.state = self.contact_state.clone();
            contact.frame0 = frame0;
            // The missile cell after this tick (`CLIENTS_GetUnitX/Y` of the hit function) and the end of the flight.
            let at_cell: [i64; 2];
            let (ended, range_end) = match &mut self.mode {
                Mode::Tracer { tracer, grid } => {
                    contact.frames_left = tracer.frame - 1;
                    let r = {
                        let mut p = |q: UnitQuery| {
                            if let Some(cells) = observed.as_deref_mut() {
                                cells.push(q);
                            }
                            contact.probe(q)
                        };
                        tracer.tick(grid, Some(&mut p))
                    };
                    self.ticks = tracer.tick;
                    at_cell = cell_of(tracer.pos);
                    match r {
                        TickOutcome::Ended(c) => (!matches!(c.end, End::Unit(_)), matches!(c.end, End::RangeEnd { .. })),
                        TickOutcome::Moving(_) => (false, false),
                    }
                }
                Mode::Path { last, frame, activate_frame } => {
                    self.ticks += 1;
                    *frame -= 1;
                    contact.frames_left = *frame;
                    let at = pos_at(self.ticks as f32 / FRAMES_PER_SECOND as f32);
                    let here = cell_of(world_to_q16(at[0], at[2]));
                    let mut cells = match *last {
                        Some(l) => path_cells(l, at),
                        None => Vec::new(),
                    };
                    if cells.is_empty() {
                        cells.push(here);
                    }
                    *last = Some(here);
                    at_cell = here;
                    if *frame <= *activate_frame {
                        let (tick, size, mode_mask) = (self.ticks, row.size, row.move_test_mask());
                        for cell in cells {
                            if contact.probe(UnitQuery { tick, cell, size, mode_mask }).is_some() {
                                break;
                            }
                        }
                    }
                    let done = *frame <= 0;
                    (done, done)
                }
                Mode::Steps { steps, applied } => {
                    self.ticks += 1;
                    let due = steps.due_after(self.ticks);
                    let (tick, size, mode_mask) = (self.ticks, row.size, row.move_test_mask());
                    let activate_frame = steps.life as i32 - row.activate;
                    let mut ended = false;
                    while *applied < due {
                        *applied += 1;
                        let k = *applied;
                        let frame = steps.life as i32 - k as i32;
                        contact.frames_left = frame;
                        // Expiry first; the wall-stopped update is the last (`life`), so it ends here too.
                        if frame <= 0 {
                            ended = true;
                            break;
                        }
                        if frame > activate_frame {
                            continue;
                        }
                        // No entered cell: no collided bit, no unit test (the zero first update included).
                        for cell in steps.entered(k) {
                            if contact.probe(UnitQuery { tick, cell, size, mode_mask }).is_some() {
                                break;
                            }
                        }
                        if contact.outcomes.iter().any(|o| o.removed) {
                            break;
                        }
                    }
                    at_cell = cell_of(steps.position(*applied));
                    (ended, false)
                }
            };
            self.contact_state = contact.state.clone();
            let outcomes = std::mem::take(&mut contact.outcomes);
            drop(contact);
            if let Ok(mut j) = JUST_HIT.lock() {
                for u in &list {
                    if let Some(t) = u.just_hit_until {
                        j.insert(u.id, t);
                    }
                }
            }
            let y = pos_at(self.ticks as f32 / FRAMES_PER_SECOND as f32)[1];
            let mut hit_func_ran = false;
            for o in outcomes.into_iter().filter(|o| o.guard.is_none()) {
                let monstats = if o.damage { units.monstats(o.unit.id) } else { None };
                let resist = units.cold_resist(o.unit.id, &self.skill);
                let dealt = o.damage && units.damage(o.unit.id, &self.skill, &self.row.name);
                hit_func_ran |= o.srv_hit_func.is_some_and(d2r_game::missile_unit_hit::is_area_hit_func);
                let world = [(2 * o.cell[0] + 1) as f32, y, (2 * o.cell[1] + 1) as f32];
                // The missile's own damage carries the skill's cold length (Ice Bolt, Frost Nova, Ice Blast, Frozen
                // Orb bolts): the chill / freeze state of the hit.
                let cold = if dealt && !holy_bolt && cold_on() {
                    let died = !units.targets().iter().any(|t| t.id == o.unit.id);
                    missile_hit_cold_with_resist(frame0 + self.ticks as u64, self.ticks, o.unit.id, monstats.as_deref(), resist, died, &self.skill, &self.row, world).into_iter().next()
                } else {
                    None
                };
                let s = Strike {
                    tick: self.ticks,
                    age_s: self.ticks as f32 / FRAMES_PER_SECOND as f32,
                    world: [(2 * o.cell[0] + 1) as f32, y, (2 * o.cell[1] + 1) as f32],
                    cell: o.cell,
                    unit: o.unit.id,
                    damaged: o.damage,
                    dealt,
                    removed: o.removed,
                    hit: hit_result(&self.row, EndKind::Unit),
                    area: false,
                    cold,
                };
                self.done |= s.removed;
                self.strikes.push(s.clone());
                out.push(s);
            }
            // SrvHit01 / 13 run at a unit hit (above), at a missile barrier and at the range end: the server calls
            // `MISSMODE_SrvDmgHitHandler(missile, NULL, bForceCollision 1)` there, which runs the hit function too
            // (SOURCE `MISSMODE_HandleMissileCollision`, `MissMode.cpp`).
            // Amazon AlwaysExplode arrows (Exploding Arrow 16, Immolation Arrow 27, Freezing Arrow 31)
            // detonate at range expiry when no unit or barrier stopped them earlier.
            if range_end
                && !self.done
                && self.row.always_explode
                && crate::skill_identity::retail(self.skill_id)
                && matches!(self.skill_id, 16 | 27 | 31)
            {
                let hit = hit_result(&self.row, EndKind::RangeEnd);
                if hit.client_dispatch {
                    let world = [(2 * at_cell[0] + 1) as f32, y, (2 * at_cell[1] + 1) as f32];
                    let s = Strike {
                        tick: self.ticks,
                        age_s: self.ticks as f32 / FRAMES_PER_SECOND as f32,
                        world,
                        cell: at_cell,
                        unit: 0,
                        damaged: false,
                        dealt: false,
                        removed: true,
                        hit,
                        area: false,
                        cold: None,
                    };
                    self.strikes.push(s.clone());
                    out.push(s);
                }
            }
            if hit_func_ran || (ended && d2r_game::missile_unit_hit::is_area_hit_func(self.row.srv_hit_func)) {
                self.area_damage(at_cell, y, units, &mut out);
            }
            self.done |= ended;
        }
        out
    }
}

fn resolve_outcome_pos(due: &super::outcomes::DueOutcome, units: &dyn Units) -> [f32; 2] {
    let Some(target) = due.target else {
        return due.pos_hd;
    };
    if target.kind == super::outcomes::OWNER_MONSTER {
        let ext = crate::map_external_units::with_external_units(|store| {
            store.iter().find_map(|(key, u)| {
                ((key & 0xFFFF_FFFF) as u32 == target.id
                    && u.pos[0].is_finite()
                    && u.pos[2].is_finite())
                    .then_some([u.pos[0], u.pos[2]])
            })
        });
        if let Some(pos) = ext {
            return pos;
        }
    }
    let want_kind = if target.kind == super::outcomes::OWNER_PLAYER {
        UnitType::Player
    } else {
        UnitType::Monster
    };
    for u in units.targets().into_iter().chain(units.fallen()) {
        if u.kind == want_kind
            && (u.id == target.id
                || (want_kind == UnitType::Player && (u.id & 0x7FFF_FFFF) == target.id))
        {
            return [(2 * u.cell[0] + 1) as f32, (2 * u.cell[1] + 1) as f32];
        }
    }
    due.pos_hd
}

/// A ring of straight table missiles from `origin` (diablo DiabFire 195: 64 `diabfire` missiles of
/// `SKILLS_CreateMissileRing`), one [`UnitFlight::straight`] per floor direction on the plan grid. The row is
/// the installed missiles.txt row of `skill_id`'s ring missile (diabfire: CollideType 3, NextHit 1 / NextDelay 4,
/// no CollideKill, no pSrvHitFunc, so a hit deals the damage and the missile flies on, SOURCE generic handler).
/// Returns no flights (and why) without the plan grid, the row or with `D2R_CAST_UNITS=0`.
pub fn ring_flights(origin: [f32; 3], dirs: impl Iterator<Item = [f32; 3]>, skill: &str, skill_id: u32) -> (Vec<UnitFlight>, String) {
    const MISSILE: &str = "diabfire";
    if !units_on(skill_id) {
        return (Vec::new(), "missile vs unit: off (D2R_CAST_UNITS=0)".into());
    }
    let Some(grid) = super::castapi::collision() else {
        return (Vec::new(), "missile vs unit WITHHELD: no plan collision grid".into());
    };
    let Some(row) = super::cast::missile_row(MISSILE) else {
        return (Vec::new(), format!("missile vs unit WITHHELD: missiles.txt row {MISSILE} not loaded"));
    };
    let row = Arc::new(row);
    let flights: Vec<_> = dirs.map(|d| UnitFlight::straight(row.clone(), grid.clone(), origin, d, skill, skill_id)).collect();
    let why = format!("missile vs unit (collide): {} {MISSILE} flights from the caster on the plan grid (aim trunc(4096 x ring direction), HYPOTHESIS vs the offset-table target); classic unit find + SrvDmgHitHandler, 1 damage AUTHORED", flights.len());
    (flights, why)
}

/// The sub-tile cells from cell `from` to world point `to`, in order, without `from` (half-cell sampling, no
/// roots: the step count is twice the larger axis distance in HD).
pub fn path_cells(from: [i64; 2], to: [f32; 3]) -> Vec<[i64; 2]> {
    let a = [(2 * from[0] + 1) as f32, (2 * from[1] + 1) as f32];
    let (dx, dz) = (to[0] - a[0], to[2] - a[1]);
    let n = ((dx.abs().max(dz.abs()) * 2.0).ceil() as usize).max(1);
    let mut out: Vec<[i64; 2]> = Vec::new();
    for k in 1..=n {
        let f = k as f32 / n as f32;
        let c = cell_of(world_to_q16(a[0] + dx * f, a[1] + dz * f));
        if c != from && out.last() != Some(&c) {
            out.push(c);
        }
    }
    out
}

/// A unit hit for the cast host (drained each frame by cast `select`, which places the hit effect).
#[derive(Clone, Debug)]
pub struct UnitHitEvent {
    pub skill_id: u32,
    pub skill: String,
    /// missiles.txt row of the hitting missile.
    pub missile: String,
    pub strike: Strike,
    /// Facing of the hit effect (the missile direction).
    pub dir: [f32; 3],
    /// The mod cast whose hit effects the contact places; None for the retail plans.
    pub(crate) cast: Option<Arc<super::castapi::HitCast>>,
}

impl UnitHitEvent {
    pub fn cast(&self) -> Option<&Arc<super::castapi::HitCast>> {
        self.cast.as_ref()
    }
}
static UNIT_HITS: Mutex<Vec<UnitHitEvent>> = Mutex::new(Vec::new());
pub fn push_unit_hit(e: UnitHitEvent) {
    if let Ok(mut q) = UNIT_HITS.lock() {
        q.push(e);
    }
}
pub fn take_unit_hits() -> Vec<UnitHitEvent> {
    UNIT_HITS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_particles::pvm::{EffectInstance, EffectProgram, SeedPolicy, SlotRule};
    use std::path::{Path, PathBuf};

    fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    fn program(rel: &str) -> Arc<EffectProgram> {
        let b = d2r_assets::gamefiles::require().read_io(rel).unwrap_or_else(|e| panic!("{rel}: {e}"));
        Arc::new(EffectProgram::bind(&b).expect(rel))
    }
    fn cfg(missile: Option<(f32, f32)>) -> InstanceConfig {
        InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, missile_frames: missile, native_axes: true, ..Default::default() }
    }
    fn alive(i: &EffectInstance) -> Vec<usize> {
        (0..i.layer_count()).map(|l| i.alive(l)).collect()
    }

    // ---- hitend missile vs unit (synthetic rows: the installed values of the columns the guards read, see
    // d2r-game tests/missile_collision_rows.rs; AUTHORED test geometry) ----
    use d2r_game::missile_collision::MissileRow;
    use d2r_game::missile_unit_hit::TargetUnit;
    use d2r_game::walkability::CollisionGrid;

    /// Fire Bolt columns (3.3 missiles.txt): Vel 20, Range 50, CollideType 3, CollideKill, LastCollide, Size 1,
    /// ClientCol, ExplosionMissile fireexplode, HitSound.
    fn bolt_row() -> MissileRow {
        MissileRow { name: "firebolt".into(), vel: 20, max_vel: 20, range: 50, collide_type: 3, collide_kill: true, last_collide: true, client_col: true, size: 1, hit_sound: "sorceress_firebolt_impact_1".into(), explosion_missile: "fireexplode".into(), ..Default::default() }
    }
    /// Frost Nova columns: NextHit 1, NextDelay 4, no CollideKill (passes through units).
    fn nova_row() -> MissileRow {
        MissileRow { name: "frostnova".into(), vel: 24, max_vel: 24, range: 14, collide_type: 3, last_collide: true, next_hit: true, next_delay: 4, size: 1, ..Default::default() }
    }
    fn open_grid(w: u32, h: u32) -> Arc<CollisionGrid> {
        let n = (w * h) as usize;
        let mut b = b"BMCOL151".to_vec();
        b.extend(w.to_le_bytes());
        b.extend(h.to_le_bytes());
        b.extend(vec![0u8; n]);
        b.extend(vec![1u8; n]);
        Arc::new(CollisionGrid::from_bmcol(&b).unwrap())
    }
    /// A plain unit list with a damage log (the Units contract without the registry).
    struct List(Vec<TargetUnit>, Vec<u32>, bool);
    impl Units for List {
        fn targets(&self) -> Vec<TargetUnit> {
            self.0.iter().filter(|u| u.alive).cloned().collect()
        }
        fn damage(&mut self, id: u32, _: &str, _: &str) -> bool {
            self.1.push(id);
            match self.0.iter_mut().find(|u| u.id == id && u.alive) {
                Some(u) => {
                    u.alive = self.2; // 1 hp unless immortal
                    true
                }
                None => false,
            }
        }
        fn monstats(&self, _: u32) -> Option<String> {
            Some("hellbovine".into())
        }
    }
    fn floor(_: f32) -> [f32; 3] {
        [0.0; 3]
    }

    #[test]
    fn classfx_battle_cry_callback_zero_continues_and_keeps_shared_next_delay() {
        use d2r_game::missile_unit_hit::{hit_unit, MissileUnitState};
        let row = MissileRow { srv_hit_func: crate::classfx::BATTLE_CRY_HIT,
            collide_type: 3, next_hit: true, next_delay: 4, last_collide: true,
            ..MissileRow::default() };
        let mut target = TargetUnit::monster(9001, [1, 1], 1);
        let mut rolls = FlightHitRolls { battle_cry: true, holy_bolt: false };
        assert_eq!(rolls.srv_hit(row.srv_hit_func, None, 8), Some(1));
        let mut contact = MissileUnitState::new(&row, Some(CASTER));
        let strike = hit_unit(&row, &mut contact, &mut target, [1, 1], 50, 8, &mut rolls);
        assert_eq!(strike.srv_hit_return, Some(0));
        assert!(strike.hit_event && !strike.damage && !strike.removed);
        assert_eq!(strike.just_hit_until, Some(54));
        let mut second = MissileUnitState::new(&row, Some(CASTER));
        let guarded = hit_unit(&row, &mut second, &mut target, [1, 1], 53, 8, &mut rolls);
        assert!(guarded.guard.is_some());
        assert_eq!(FlightHitRolls { battle_cry: false, holy_bolt: false }.srv_hit(row.srv_hit_func, Some(&target), 8), None);
    }

    /// A bolt along +x meets a size-2 monster: removed at the first tick whose entered cell touches the footprint
    /// (plus shape: |dx| + |dy| <= 1), one damage, the explosion and HitSound of the row; the ticks before stay
    /// clear; same inputs give the same strikes (determinism).
    #[test]
    fn fire_bolt_visual_contact_preserves_server_life_with_or_without_observation() {
        use crate::map_external_units::{ExternalUnit, ExternalUnits};
        use crate::map_units::UnitMode;
        use crate::world_frame::server_key;

        let mut store = ExternalUnits::default();
        for (id, x, kind, mode, life) in [
            (7102, 21., "roguehire", UnitMode::Neutral, 1.),
            (7103, 25., "quillrat1", UnitMode::Dead, 1.),
            (7104, 29., "quillrat1", UnitMode::Neutral, 0.),
            (7105, 41., "quillrat1", UnitMode::Neutral, 0.75),
            (7106, 51., "quillrat1", UnitMode::Neutral, 1.),
        ] {
            assert!(store.set(server_key(9, id).unwrap(), ExternalUnit {
                monstats: kind.into(), pos: [x, 0., 11.], facing: Some(0.), mode, clip_t: 0., life,
                rh: None, sh: None, ghostly_mode: None, parts: None, color_shift: None,
            }));
        }
        let run = |observe: bool| {
            let mut units = crate::map_particles::cast::visual_units_for_test(&store);
            let mut f = UnitFlight::straight(Arc::new(bolt_row()), open_grid(64, 64),
                [11., 0., 11.], [1., 0., 0.], "Fire Bolt", 36);
            let mut steps = Vec::new();
            let hits = f.advance_observed(1., 0, &mut units, &floor, observe.then_some(&mut steps));
            let [hit] = hits.as_slice() else { panic!("expected one visual contact: {hits:?}") };
            assert_eq!(hit.unit, 7105);
            assert!(hit.removed && hit.hit.client_dispatch && !hit.dealt);
            assert_eq!(hit.hit.explosion.as_ref().map(|e| e.name.as_str()), Some("fireexplode"));
            assert_eq!(f.tracer_end().map(|end| end.0), Some(hit.tick));
            assert!(f.advance(2., 0, &mut units, &floor).is_empty());
            if observe {
                assert_eq!(steps.last().map(|q| (q.tick, q.cell)), Some((hit.tick, hit.cell)));
            } else {
                assert!(steps.is_empty());
            }
            hits
        };
        assert_eq!(run(true), run(false));
        assert_eq!(store.get(server_key(9, 7105).unwrap()).unwrap().life, 0.75);
    }

    #[test]
    fn thrown_weapon_ends_on_a_monster() {
        let mut units = List(vec![TargetUnit::monster(7101, [20, 5], 2)], Vec::new(), false);
        let mut f = UnitFlight::weapon(&bolt_row(), 2., "Throw", 2, 0).expect("contact flight");
        let hits = f.advance(2., 0, &mut units, &|age| [11. + 45. * age, 0., 11.]);
        assert_eq!(hits.iter().map(|h| (h.unit, h.removed)).collect::<Vec<_>>(), [(7101, true)]);
        assert!(hits[0].age_s < 1., "{}", hits[0].age_s);
        let row = MissileRow { collide_type: 0, ..bolt_row() };
        assert!(UnitFlight::weapon(&row, 2., "Throw", 2, 0).is_none());
    }

    /// A sure pierce passes four monsters; a row without `Pierce` ignores the owner's chance.
    #[test]
    fn pierce_carries_an_arrow_past_monsters() {
        let hits = |pierce_row: bool, chance: i32| {
            let monsters = (0..6).map(|k| TargetUnit::monster(7201 + k, [12 + 6 * i64::from(k), 5], 2)).collect();
            let mut units = List(monsters, Vec::new(), true);
            let row = MissileRow { pierce: pierce_row, last_collide: true, ..bolt_row() };
            let mut f = UnitFlight::weapon(&row, 4., "Attack", 0, chance).expect("contact flight");
            f.advance(4., 0, &mut units, &|age| [11. + 45. * age, 0., 11.]).iter().map(|h| (h.unit, h.removed)).collect::<Vec<_>>()
        };
        assert_eq!(hits(true, 0), [(7201, true)]);
        assert_eq!(hits(false, 100), [(7201, true)]);
        assert_eq!(hits(true, 100), [(7201, false), (7202, false), (7203, false), (7204, false), (7205, true)]);
        let passed = (0..1000).filter(|_| !hits(true, 30)[0].1).count();
        assert!((200..400).contains(&passed), "{passed} of 1000 passed at 30%");
    }

    /// The server kills the target before the drawn arrow reaches it: the arrow ends at the body. The body does not
    /// stop an arrow shot later, nor one that arrives long after the kill.
    #[test]
    fn a_kill_in_flight_stops_that_arrow_only() {
        use crate::map_external_units::{ExternalUnit, ExternalUnits};
        use crate::map_units::UnitMode;
        use crate::world_frame::server_key;
        let store = |mode, life| {
            let mut store = ExternalUnits::default();
            store.set(server_key(9, 7301).unwrap(), ExternalUnit {
                monstats: "zombie1".into(), pos: [41., 0., 11.], facing: Some(0.), mode, clip_t: 0., life,
                rh: None, sh: None, ghostly_mode: None, parts: None, color_shift: None,
            });
            store
        };
        let (living, body) = (store(UnitMode::Neutral, 1.), store(UnitMode::Death, 0.));
        let mut alive = crate::map_particles::cast::visual_units_for_test(&living);
        let mut dead = crate::map_particles::cast::visual_units_for_test(&body);
        let row = MissileRow { last_collide: true, ..bolt_row() };
        let at = |age: f32| [11. + 45. * age, 0., 11.];
        // The arrow reaches the monster after 0.64 s.
        for (name, dies_at, expected) in [("just before", 0.5, vec![(7301, true)]), ("long before", 0.1, vec![])] {
            let mut f = UnitFlight::weapon(&row, 2., "Attack", 0, 0).unwrap();
            let mut hits = f.advance(dies_at, 0, &mut alive, &at);
            assert!(hits.is_empty(), "{name}");
            for k in 1..=50 {
                hits.extend(f.advance(dies_at + k as f32 / 25., 0, &mut dead, &at));
            }
            assert_eq!(hits.iter().map(|h| (h.unit, h.removed)).collect::<Vec<_>>(), expected, "{name}");
            let mut close = UnitFlight::weapon(&row, 2., "Attack", 0, 0).unwrap();
            close.watch(&alive);
            assert_eq!(close.advance(2., 0, &mut dead, &|_| [39., 0., 11.]).len(), 1, "killed before the release");
            let mut later = UnitFlight::weapon(&row, 2., "Attack", 0, 0).unwrap();
            assert!(later.advance(2., 0, &mut dead, &at).is_empty(), "a body on the ground");
        }
    }

    #[test]
    fn a_skill_arrow_takes_the_known_pierce_chance_of_its_caster() {
        let hits = |pierce: bool, chance: i32| {
            crate::classfx::double_throw::set_pierce(Some(93_001), chance, 0);
            let mut units = List(vec![TargetUnit::monster(9301, [20, 5], 2), TargetUnit::monster(9302, [30, 5], 2)], Vec::new(), false);
            let row = MissileRow { name: "firearrow".into(), pierce, ..bolt_row() };
            let mut f = UnitFlight::straight(Arc::new(row), open_grid(64, 64), [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "Fire Arrow", 7);
            f.set_caster_pierce(Some(93_001));
            (1..=60).flat_map(|k| f.advance(k as f32 / 25.0, 0, &mut units, &floor)).map(|h| (h.unit, h.removed)).collect::<Vec<_>>()
        };
        assert_eq!(hits(true, 0), [(9301, true)]);
        assert_eq!(hits(true, 100), [(9301, false), (9302, false)]);
        assert_eq!(hits(false, 100), [(9301, true)], "the row allows no pierce");
    }

    #[test]
    fn bolt_ends_on_a_monster() {
        let run = || {
            let mut units = List(vec![TargetUnit::monster(7101, [20, 5], 2)], Vec::new(), false);
            let mut f = UnitFlight::straight(Arc::new(bolt_row()), open_grid(64, 64), [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "Fire Bolt", 36);
            let mut all = Vec::new();
            for k in 1..=60 {
                all.extend(f.advance(k as f32 / 25.0, 0, &mut units, &floor));
            }
            (all, units.1, f.done)
        };
        let (strikes, dealt, done) = run();
        assert_eq!(strikes.len(), 1, "{strikes:?}");
        let s = &strikes[0];
        assert!(s.removed && s.damaged && s.dealt && done);
        assert_eq!(dealt, vec![7101]);
        assert_eq!(s.cell, [19, 5], "first cell touching the plus footprint of [20, 5]");
        assert_eq!(s.world, [39.0, 0.0, 11.0]);
        // Vel 20 -> stored 3840 per tick = 0.9375 cells; start cell 5 centre (5.5): x after t ticks 5.5 + 0.9375 t.
        assert_eq!(s.tick, 15, "5.5 + 0.9375 * 15 = 19.56 is the first position in cell 19");
        assert_eq!(s.hit.explosion.as_ref().map(|e| e.name.as_str()), Some("fireexplode"));
        assert_eq!(s.hit.hit_sound.as_deref(), Some("sorceress_firebolt_impact_1"));
        assert!(s.hit.client_dispatch);
        assert_eq!(run().0, strikes, "deterministic");
    }

    // ---- Fire Ball 47 (USER BUG zip -18): SrvHit01 area damage ----
    /// Fire Ball columns (3.3 missiles.txt): Vel 20, Range 50, CollideType 3, CollideKill, LastCollide, Size 1,
    /// pSrvHitFunc 1, sHitPar1 0. Skill 47's radius (calc1 `par1`, Param1 4) is noted as plan does.
    fn fireball_row() -> MissileRow {
        MissileRow { name: "fireball".into(), vel: 20, max_vel: 20, range: 50, collide_type: 3, collide_kill: true, last_collide: true, client_col: true, size: 1, srv_hit_func: 1, explosion_missile: "explodingarrowexp".into(), ..Default::default() }
    }
    fn fireball(grid: Arc<CollisionGrid>) -> UnitFlight {
        note_area_radius(47, Ok(4));
        UnitFlight::straight(Arc::new(fireball_row()), grid, [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "Fire Ball", 47)
    }

    /// The direct hit removes the ball with no damage of its own (hit function 1 returns 1); the area damage at
    /// the ball's cell then hits the hit unit and every unit with dx^2 + dy^2 <= 16; one just outside is spared.
    #[test]
    fn fireball_direct_hit_explodes_on_units_in_radius() {
        let mut units = List(
            vec![
                TargetUnit::monster(8101, [20, 5], 2), // on the line: the direct hit
                TargetUnit::monster(8102, [23, 5], 3), // 4 cells past the ball's cell 19
                TargetUnit::monster(8103, [19, 9], 3), // 4 cells beside it
                TargetUnit::monster(8104, [22, 8], 3), // 3^2 + 3^2 = 18 > 16: outside
            ],
            Vec::new(),
            false,
        );
        let mut f = fireball(open_grid(64, 64));
        let mut all = Vec::new();
        for k in 1..=60 {
            all.extend(f.advance(k as f32 / 25.0, 0, &mut units, &floor));
        }
        assert!(f.done);
        let direct: Vec<_> = all.iter().filter(|s| !s.area).collect();
        assert_eq!(direct.len(), 1, "{all:?}");
        assert!(direct[0].removed && !direct[0].damaged && direct[0].unit == 8101 && direct[0].tick == 15, "{:?}", direct[0]);
        assert!(direct[0].hit.client_dispatch, "the one explosion at the contact");
        let area: Vec<u32> = all.iter().filter(|s| s.area).map(|s| s.unit).collect();
        assert_eq!(area, vec![8101, 8102, 8103]);
        assert!(all.iter().filter(|s| s.area).all(|s| s.dealt && !s.removed && !s.hit.client_dispatch && s.tick == 15));
        assert_eq!(units.1, vec![8101, 8102, 8103]);
        assert!(units.0.iter().find(|u| u.id == 8104).unwrap().alive);
    }

    /// No unit on the line: the ball reaches its Range (50 ticks: 5.5 + 0.9375 x 50 = 52.4, cell 52) and the
    /// hit function still runs there (`bForceCollision` 1), so units near the end point take the damage.
    #[test]
    fn fireball_explodes_at_its_range_end() {
        let mut units = List(vec![TargetUnit::monster(8201, [54, 8], 3), TargetUnit::monster(8202, [57, 5], 3)], Vec::new(), false);
        let mut f = fireball(open_grid(128, 64));
        let s = f.advance(10.0, 0, &mut units, &floor);
        assert!(f.done && f.ticks == 50, "ticks {}", f.ticks);
        assert_eq!(s.iter().map(|s| (s.unit, s.area, s.tick)).collect::<Vec<_>>(), vec![(8201, true, 50)], "{s:?}");
        assert_eq!(units.1, vec![8201]);
    }

    /// A wall (WALL | MISSILE_BARRIER) stops the ball: the area damage runs at the last free cell.
    #[test]
    fn fireball_explodes_at_a_wall() {
        let (w, h) = (64u32, 64u32);
        let n = (w * h) as usize;
        let mut flags = vec![0u8; n];
        for z in 0..h as usize {
            flags[z * w as usize + 30] = 0x05;
        }
        let mut b = b"BMCOL151".to_vec();
        b.extend(w.to_le_bytes());
        b.extend(h.to_le_bytes());
        b.extend(flags);
        b.extend(vec![1u8; n]);
        let grid = Arc::new(CollisionGrid::from_bmcol(&b).unwrap());
        let mut units = List(vec![TargetUnit::monster(8301, [27, 7], 3), TargetUnit::monster(8302, [20, 9], 3)], Vec::new(), false);
        let mut f = fireball(grid);
        let s = f.advance(10.0, 0, &mut units, &floor);
        assert!(f.done && f.ticks < 50, "stopped by the wall at tick {}", f.ticks);
        assert_eq!(s.iter().map(|s| (s.unit, s.area)).collect::<Vec<_>>(), vec![(8301, true)], "{s:?}");
    }

    /// Glacial Spike 55 (hit function 13, radius aurarangecalc `ln12` = 4): the same area damage at its hit.
    #[test]
    fn glacial_spike_direct_hit_explodes_on_units_in_radius() {
        note_area_radius(55, Ok(4));
        let row = MissileRow { name: "glacialspike".into(), vel: 16, max_vel: 16, range: 40, collide_type: 3, collide_kill: true, last_collide: true, client_col: true, size: 1, srv_hit_func: 13, ..Default::default() };
        let mut units = List(vec![TargetUnit::monster(8601, [20, 5], 2), TargetUnit::monster(8602, [21, 8], 3), TargetUnit::monster(8603, [26, 5], 3)], Vec::new(), false);
        let mut f = UnitFlight::straight(Arc::new(row), open_grid(64, 64), [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "Glacial Spike", 55);
        let s = f.advance(10.0, 0, &mut units, &floor);
        assert!(f.done);
        assert!(s.iter().any(|s| !s.area && s.removed && !s.damaged && s.unit == 8601), "{s:?}");
        assert_eq!(s.iter().filter(|s| s.area).map(|s| s.unit).collect::<Vec<_>>(), vec![8601, 8602]);
        assert_eq!(units.1, vec![8601, 8602]);
    }

    /// Glacial Spike's SrvHit13 freeze (skill id 9055 here, so the shared tables of the other tests stay apart):
    /// every unit of the area gets states.txt `freeze` for the length after its cold resist. Hell Bovine, Normal
    /// (installed: coldeffect -50, ResCo empty, MonsterFreezeDivisor 1): 51 frames at level 1. The 1-hp units
    /// die frozen; one event per unit is queued.
    #[test]
    fn glacial_spike_freezes_units_in_radius() {
        note_area_radius(9055, Ok(4));
        note_area_length(9055, AreaLength { freeze: true, length: Ok(51) });
        let ms = b"Id	coldeffect	ResCo	boss
hellbovine	-50		
";
        let dl = b"Name	MonsterFreezeDivisor	MonsterColdDivisor
Normal	1	1
Nightmare	2	2
";
        let tables = ColdTables::parse(ms, dl);
        assert_eq!(tables.as_ref().map(|t| (t.freeze_div, t.cold_div, t.targets.get("hellbovine").map(|c| c.cold_effect))), Ok((1, 1, Some(-50))));
        note_cold_tables(tables);
        let row = MissileRow { name: "glacialspike".into(), vel: 16, max_vel: 16, range: 40, collide_type: 3, collide_kill: true, last_collide: true, client_col: true, size: 1, srv_hit_func: 13, ..Default::default() };
        let mut units = List(vec![TargetUnit::monster(8701, [20, 5], 2), TargetUnit::monster(8702, [21, 8], 3), TargetUnit::monster(8703, [26, 5], 3)], Vec::new(), false);
        let mut f = UnitFlight::straight(Arc::new(row), open_grid(64, 64), [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "Glacial Spike 9055", 9055);
        let s = f.advance(10.0, 0, &mut units, &floor);
        let area: Vec<_> = s.iter().filter(|s| s.area).map(|s| (s.unit, s.cold.clone())).collect();
        let frozen = Some(ColdOutcome::Freeze { frames: 51 });
        assert_eq!(area, vec![(8701, frozen.clone()), (8702, frozen)]);
        let mut cursor = 0;
        let ev: Vec<_> = freeze_events_since(&mut cursor).into_iter().filter(|e| e.skill == "Glacial Spike 9055").map(|e| (e.unit, e.died, e.outcome)).collect();
        assert_eq!(ev, vec![(8701, true, ColdOutcome::Freeze { frames: 51 }), (8702, true, ColdOutcome::Freeze { frames: 51 })]);
        assert!(cursor > 0);
    }

    /// The generic chill: an Ice Bolt hit carries the skill's cold length (skills.txt ELen 150 at level 1; skill name
    /// "Ice Bolt 9039" here, so the shared tables of the other tests stay apart). An immortal Hell Bovine (Normal:
    /// coldeffect -50, MonsterColdDivisor 1) gets the chill at spawn frame + hit tick for 150 frames (Start); a later
    /// bolt moves the end (Extend); a bolt whose end is not later changes nothing; the chill tick ends it at its expire
    /// frame (End). A 1-hp unit: Start then End at once (died: states.txt `cold` has no monstaydeath).
    #[test]
    fn ice_bolt_hit_chills_the_unit() {
        let ms = b"Id	coldeffect	ResCo	boss
hellbovine	-50
";
        let dl = b"Name	MonsterFreezeDivisor	MonsterColdDivisor
Normal	1	1
";
        note_cold_tables(ColdTables::parse(ms, dl));
        let mut t = BTreeMap::new();
        t.insert("ice bolt 9039".to_owned(), d2r_game::missile_unit_hit::SkillCold { etype: "cold".into(), length: Ok(150), src_dam: 0 });
        t.insert("ice blast 9045".to_owned(), d2r_game::missile_unit_hit::SkillCold { etype: "cold".into(), length: Ok(82), src_dam: 0 });
        note_skill_cold(Ok(t), None);
        let row = Arc::new(MissileRow { skill: "Ice Bolt 9039".into(), name: "icebolt".into(), ..bolt_row() });
        let bolt = |spawn: u64, units: &mut List| {
            // The installed rank hook matches the flight's skill name, not the row's skill column.
            let mut f = UnitFlight::straight(row.clone(), open_grid(64, 64), [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], &row.skill, 9039);
            let s = f.advance(10.0, spawn, units, &floor);
            assert_eq!(s.len(), 1);
            (s[0].tick as u64, s[0].cold.clone())
        };
        let mut units = List(vec![TargetUnit::monster(9301, [20, 5], 2)], Vec::new(), true);
        let (tick, cold) = bolt(1000, &mut units);
        assert_eq!(cold, Some(ColdOutcome::Cold { frames: 150, cold_effect: -50 }));
        assert_eq!(chill_of(9301), Some((-50, 1000 + tick + 150)));
        bolt(1050, &mut units);
        bolt(1010, &mut units);
        let end = 1050 + tick + 150;
        assert_eq!(chill_of(9301), Some((-50, end)));
        chill_tick((end - 1) as f64 / 25.0, &|_| Some([41.0, 0.0, 11.0]));
        assert!(chill_of(9301).is_some());
        chill_tick(end as f64 / 25.0 + 0.001, &|_| Some([41.0, 0.0, 11.0]));
        assert_eq!(chill_of(9301), None);
        let mut dead = List(vec![TargetUnit::monster(9302, [20, 5], 2)], Vec::new(), false);
        bolt(2000, &mut dead);
        // Ice Blast (pSrvDmgFunc 4): the cold length becomes a freeze length.
        let blast = Arc::new(MissileRow { skill: "Ice Blast 9045".into(), name: "iceblast".into(), srv_dmg_func: 4, ..bolt_row() });
        let mut f = UnitFlight::straight(blast.clone(), open_grid(64, 64), [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], &blast.skill, 9045);
        let s = f.advance(10.0, 3000, &mut List(vec![TargetUnit::monster(9303, [20, 5], 2)], Vec::new(), true), &floor);
        assert_eq!(s[0].cold, Some(ColdOutcome::Freeze { frames: 82 }));
        assert_eq!(chill_of(9303), None);
        let mut cursor = 0;
        let ev: Vec<_> = chill_events_since(&mut cursor).into_iter().filter(|e| (9301..=9303).contains(&e.unit)).map(|e| (e.unit, e.kind, e.frame, e.end_frame, e.died)).collect();
        assert_eq!(
            ev,
            vec![
                (9301, ChillKind::Start, 1000 + tick, 1000 + tick + 150, false),
                (9301, ChillKind::Extend, 1050 + tick, end, false),
                (9301, ChillKind::End, end, end, false),
                (9302, ChillKind::Start, 2000 + tick, 2000 + tick + 150, true),
                (9302, ChillKind::End, 2000 + tick, 2000 + tick, true),
            ]
        );
    }

    /// Without a radius (a calc1 the port cannot evaluate) no area damage is dealt.
    #[test]
    fn fireball_without_radius_deals_nothing() {
        note_area_radius(9047, Err("calc1 ln12 not ported".into()));
        let mut units = List(vec![TargetUnit::monster(8401, [20, 5], 2)], Vec::new(), false);
        let mut f = UnitFlight::straight(Arc::new(fireball_row()), open_grid(64, 64), [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "x", 9047);
        let s = f.advance(10.0, 0, &mut units, &floor);
        assert!(matches!(f.area_radius, Some(Err(_))));
        assert_eq!(s.len(), 1);
        assert!(!s[0].area && !s[0].damaged && units.1.is_empty());
    }

    // ---- DiabFire 195 (USER BUG zip -18): the 64 ring missiles hit units ----
    /// diabfire columns (3.3 missiles.txt): Vel 30, Range 50, CollideType 3, NextHit 1, NextDelay 4, Size 2, no
    /// CollideKill, no pSrvHitFunc.
    fn diabfire_row() -> MissileRow {
        MissileRow { name: "diabfire".into(), vel: 30, max_vel: 30, range: 50, collide_type: 3, next_hit: true, next_delay: 4, size: 2, ..Default::default() }
    }

    /// A ring of 64 straight diabfire flights around Diablo: cows in eight directions and one further out all take
    /// the damage point; no flight is removed by a hit (no CollideKill).
    #[test]
    fn diabfire_ring_hits_units_all_around() {
        let c = [32i64, 32];
        let around: Vec<[i64; 2]> = vec![[42, 32], [22, 32], [32, 42], [32, 22], [39, 39], [25, 25], [39, 25], [25, 39], [48, 32]];
        let mut units = List(around.iter().enumerate().map(|(i, &p)| TargetUnit::monster(8500 + i as u32, p, 3)).collect(), Vec::new(), false);
        let row = Arc::new(diabfire_row());
        let grid = open_grid(64, 64);
        let origin = [(2 * c[0] + 1) as f32, 0.0, (2 * c[1] + 1) as f32];
        let mut ring: Vec<_> = (0..64).map(|i| UnitFlight::straight(row.clone(), grid.clone(), origin, crate::map_particles::diablo::ring_dir(i), "DiabFire", 195)).collect();
        let mut strikes = Vec::new();
        for k in 1..=50 {
            for f in &mut ring {
                strikes.extend(f.advance(k as f32 / 25.0, 5000, &mut units, &floor));
            }
        }
        assert!(strikes.iter().all(|s| !s.removed && s.damaged && !s.area), "{strikes:?}");
        let mut dead: Vec<u32> = units.0.iter().filter(|u| !u.alive).map(|u| u.id).collect();
        dead.sort();
        assert_eq!(dead, (8500..8500 + around.len() as u32).collect::<Vec<_>>(), "every cow around Diablo dies");
    }

    /// The installed diabfire and fireball rows have the columns the two tests above use.
    #[test]
    #[ignore = "reads the installed tables"]
    fn installed_fireball_and_diabfire_rows() {
        use crate::map_particles::cast::MISSILES_TXT;
        use d2r_game::skills::Tsv;
        let b = d2r_assets::gamefiles::require().read_io(MISSILES_TXT).expect("missiles.txt");
        let t = Tsv::parse(&b);
        let fb = MissileRow::find(&t, "fireball").expect("fireball");
        let want = fireball_row();
        assert_eq!((fb.vel, fb.range, fb.collide_type, fb.collide_kill, fb.size, fb.srv_hit_func, fb.srv_hit_par[0]), (want.vel, want.range, want.collide_type, want.collide_kill, want.size, 1, 0));
        let df = MissileRow::find(&t, "diabfire").expect("diabfire");
        let want = diabfire_row();
        assert_eq!((df.vel, df.range, df.collide_type, df.collide_kill, df.next_hit, df.next_delay, df.size, df.srv_hit_func), (want.vel, want.range, want.collide_type, false, true, 4, want.size, 0));
        assert!(units_on(47) && units_on(195));
    }

    /// A missile flying past (two cells off a size-1 unit) never hits; the flight runs to its Range.
    #[test]
    fn bolt_passes_a_unit_off_its_line() {
        let mut units = List(vec![TargetUnit::monster(7201, [20, 7], 1)], Vec::new(), false);
        let mut f = UnitFlight::straight(Arc::new(bolt_row()), open_grid(128, 64), [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "Fire Bolt", 36);
        let s = f.advance(10.0, 0, &mut units, &floor);
        assert!(s.is_empty() && units.1.is_empty() && f.done && f.ticks == 50, "{s:?} ticks {}", f.ticks);
    }

    /// Frost Nova (NextHit / NextDelay 4, no CollideKill) is not removed by a hit; a second nova missile in the
    /// same frames meets the just-hit state (one handler run per unit per 4 frames, shared unit state).
    #[test]
    fn nova_passes_through_and_respects_next_delay() {
        // An unkillable unit, so the second missile meets the just-hit state, not a dead unit.
        let mut units = List(vec![TargetUnit::monster(7301, [12, 5], 3)], Vec::new(), true);
        let row = Arc::new(nova_row());
        let grid = open_grid(64, 64);
        let mut a = UnitFlight::straight(row.clone(), grid.clone(), [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "Frost Nova", 44);
        let mut b = UnitFlight::straight(row, grid, [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "Frost Nova", 44);
        let mut sa = Vec::new();
        let mut sb = Vec::new();
        for k in 1..=14 {
            sa.extend(a.advance(k as f32 / 25.0, 1000, &mut units, &floor));
            sb.extend(b.advance(k as f32 / 25.0, 1000, &mut units, &floor));
        }
        assert!(!sa.is_empty() && sa.iter().all(|s| !s.removed && s.damaged), "{sa:?}");
        assert!(sb.is_empty(), "missile b meets the just-hit state set by a in the same frame: {sb:?}");
        assert_eq!(sa.len(), 1, "cells 12 and 13 at frames 1006 / 1007 are inside NextDelay 4 (until 1009): {sa:?}");
        assert_eq!(units.1, vec![7301]);
    }

    /// A path unit (orb bolt, skill unit) tests the cells between two 25 Hz positions: a fast path unit
    /// crossing a unit's cell between ticks still hits.
    #[test]
    fn path_unit_hits_between_ticks() {
        let mut units = List(vec![TargetUnit::monster(7401, [10, 5], 1)], Vec::new(), false);
        let mut f = UnitFlight::path(Arc::new(bolt_row()), 50, "Frozen Orb", 64);
        // 3 cells (6 HD) per tick along +x from world (11, 11).
        let pos = |a: f32| [11.0 + 6.0 * 25.0 * a, 0.0, 11.0];
        let s = f.advance(1.0, 0, &mut units, &pos);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!((s[0].cell, s[0].tick), ([10, 5], 2), "tick 1 at cell 8, tick 2 at cell 11: cell 10 crossed in between");
        assert_eq!(path_cells([5, 5], [23.0, 0.0, 11.0]), vec![[6, 5], [7, 5], [8, 5], [9, 5], [10, 5], [11, 5]]);
    }

    /// Hydra 62 bolts (hydra shot units, matched to the plan row `hydra` by cast `skill_unit`): the
    /// installed row (3.3: Vel 16, Range 30, CollideType 3, CollideKill, LastCollide, Size 1) on a path unit whose
    /// life is the travel to its target (the owner stop). A size-1 monster standing exactly at the end of the path
    /// is hit on the last tick: one damage, the bolt removed; a monster beside the path is passed.
    #[test]
    fn hydra_bolt_hits_the_monster_it_flies_at() {
        let row = MissileRow { name: "hydra".into(), vel: 16, max_vel: 16, range: 30, collide_type: 3, collide_kill: true, last_collide: true, client_col: true, size: 1, explosion_missile: "fireexplode".into(), ..Default::default() };
        let mut units = List(vec![TargetUnit::monster(7601, [20, 5], 1), TargetUnit::monster(7602, [12, 8], 1)], Vec::new(), false);
        // From the head at world (11, 11) (cell 5, 5) to the monster at cell (20, 5): one cell (2 HD) per tick, so
        // the travel is 15 ticks and the life ends on the monster's cell.
        let mut f = UnitFlight::path(Arc::new(row), 15, "Hydra", 62);
        let pos = |a: f32| [11.0 + 2.0 * 25.0 * a.min(15.0 / 25.0), 0.0, 11.0];
        let s = f.advance(2.0, 0, &mut units, &pos);
        assert_eq!(s.iter().map(|s| (s.unit, s.tick, s.damaged, s.removed, s.area)).collect::<Vec<_>>(), vec![(7601, 15, true, true, false)], "{s:?}");
        assert_eq!(units.1, vec![7601]);
        assert!(f.done);
    }

    /// Charged Bolt (38) is tested here: the installed chargedbolt row (Size 1, CollideKill) on a wandering path unit
    /// ends on the first unit its drawn path crosses, one damage; the second unit behind it is not hit.
    #[test]
    #[ignore = "reads the installed tables"]
    fn charged_bolt_path_unit_hits_once() {
        use crate::map_particles::cast::MISSILES_TXT;
        use d2r_game::skills::Tsv;
        assert!(units_on(38) || std::env::var("D2R_CAST_UNITS").is_ok_and(|v| v == "0"));
        assert!(!units_on(53) && !units_on(57));
        let b = d2r_assets::gamefiles::require().read_io(MISSILES_TXT).expect("missiles.txt");
        let row = MissileRow::find(&Tsv::parse(&b), "chargedbolt").expect("chargedbolt row");
        assert!(row.collide_kill && row.collide_type != 0, "{row:?}");
        println!("chargedbolt: Vel {} Range {} Size {} CollideType {} CollideKill {}", row.vel, row.range, row.size, row.collide_type, row.collide_kill);
        let mut units = List(vec![TargetUnit::monster(7501, [20, 6], 2), TargetUnit::monster(7502, [30, 5], 2)], Vec::new(), false);
        let life = row.range.min(77);
        let mut f = UnitFlight::path(Arc::new(row), life, "Charged Bolt", 38);
        // A zig-zag along +x, one cell per tick, +-1 cell sideways every 2 ticks (a ChargedMotion-like wander).
        let pos = |a: f32| {
            let t = a * 25.0;
            [11.0 + 2.0 * t, 0.0, 11.0 + if (t as i32 / 2) % 2 == 0 { 0.0 } else { 2.0 }]
        };
        let s = f.advance(life as f32 / 25.0, 0, &mut units, &pos);
        assert_eq!(s.len(), 1, "{s:?}");
        assert!(s[0].removed && s[0].damaged && f.done);
        assert_eq!(units.1, vec![7501]);
    }

    /// The classic per-update unit test on committed path updates. Update 1 is
    /// the zero step (the start cell is never tested), only newly entered cells are tested, the update is tested on
    /// the tick it is drawn (lead 1), and the last update (expiry / wall stop) tests no unit.
    #[test]
    fn steps_test_entered_cells_per_update() {
        let c = |x: i64, y: i64| [x * 65536 + 0x8000, y * 65536 + 0x8000];
        // Update 1 zero, then 36864 Q16 (0.5625 cell) along +x per update from the cell centre x = 10.5: after
        // update k the bolt is at 10.5 + (k - 1) * 0.5625, so updates 2 / 4 / 6 enter cells 11 / 12 / 13 and the
        // odd updates stay in their cell (Step.cpp saved steps). Cell 13 is entered by update 6.
        let positions: Arc<[[i64; 2]]> = (0..=12i64).map(|k| { let p = c(10, 10); [p[0] + (k - 1).max(0) * 36864, p[1]] }).collect::<Vec<_>>().into();
        let steps = |life| UnitSteps { positions: positions.clone(), life, lead: 1 };
        assert_eq!(steps(12).entered(1), Vec::<[i64; 2]>::new());
        assert_eq!((2..=6).map(|k| steps(12).entered(k)).collect::<Vec<_>>(), vec![vec![[11, 10]], vec![], vec![[12, 10]], vec![], vec![[13, 10]]]);
        assert_eq!((0..4).map(|t| steps(12).due_after(t)).collect::<Vec<_>>(), vec![0, 2, 3, 4]);
        let units = || List(vec![TargetUnit::monster(7601, [10, 10], 1), TargetUnit::monster(7602, [13, 10], 1)], Vec::new(), false);
        // Life 12: the unit in the start cell is never tested; the one in cell 13 is hit by update 6 at tick 5.
        let mut list = units();
        let mut f = UnitFlight::path(Arc::new(bolt_row()), 11, "Charged Bolt", 38);
        assert!(f.use_steps(steps(12)) || std::env::var("D2R_CHARGED_CELLS").is_ok_and(|v| v.trim() == "0"));
        let s = f.advance(1.0, 0, &mut list, &floor);
        assert_eq!(s.iter().map(|s| (s.tick, s.unit, s.cell, s.removed)).collect::<Vec<_>>(), vec![(5, 7602, [13, 10], true)]);
        assert_eq!(list.1, vec![7602]);
        // Life 6: update 6 is the expiry, so the unit in cell 13 is not tested; the flight ends at tick 5.
        let mut list = units();
        let mut f = UnitFlight::path(Arc::new(bolt_row()), 5, "Charged Bolt", 38);
        assert!(f.use_steps(steps(6)));
        let s = f.advance(1.0, 0, &mut list, &floor);
        assert!(s.is_empty() && f.done && f.ticks == 5, "{s:?}");
        assert!(list.1.is_empty());
    }

    /// The monster registry as targets: a bolt kills a 1-hp Hell Bovine (death event from the registry).
    #[test]
    fn bolt_kills_a_registry_cow() {
        use crate::map_units::{UnitEventKind, UnitKind, UnitRegistry};
        let mut reg = UnitRegistry::new();
        let k = reg.add_kind(UnitKind::hell_bovine());
        let id = reg.spawn(k, [41.0, 0.0, 11.0], 0.0);
        let mut f = UnitFlight::straight(Arc::new(bolt_row()), open_grid(64, 64), [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "Fire Bolt", 36);
        let s = f.advance(2.0, 0, &mut reg, &floor);
        assert_eq!(s.len(), 1);
        assert!(s[0].dealt && s[0].removed && s[0].unit as u64 == id);
        let mut cur = 0;
        let ev = reg.events_since(&mut cur);
        assert!(ev.iter().any(|e| e.id == id && matches!(e.kind, UnitEventKind::Died { .. })), "{ev:?}");
        assert!(reg.targets().is_empty(), "dead units are not targets");
    }

    const EXPLODE: &str = "data/hd/vfx/particles/missiles/fire_arrow_explode_2/vfx_fire_arrow_explode_2.particles";

    /// The Fire Bolt explosion spawns its burst under the impact profile (counts of the native capture's first
    /// frames: layers 2/4/6/10/12/14 alive) and only the root without it.
    #[test]
    #[ignore = "needs the extracted game files (D2R_ROOT)"]
    fn fire_explosion_bursts_under_the_impact_profile() {
        let p = program(EXPLODE);
        let mut c = cfg(Some((1.0, 25.0)));
        let mut plain = super::super::cast::new_instance(p.clone(), c.clone()).unwrap();
        impact_host(EXPLODE, &mut c);
        assert_eq!(c.host_ints, vec![("__a_WeaponState".to_string(), 0)]);
        assert!(c.no_scene_hit);
        let mut hit = super::super::cast::new_instance(p, c).unwrap();
        for _ in 0..3 {
            plain.tick_frame(1.0 / 60.0).unwrap();
            hit.tick_frame(1.0 / 60.0).unwrap();
        }
        assert_eq!(alive(&plain).iter().sum::<usize>(), 1, "default WeaponState 8: root only {:?}", alive(&plain));
        let a = alive(&hit);
        for l in [2, 4, 6, 10, 12, 14] {
            assert!(a[l] > 0, "layer {l} dead under the impact profile: {a:?}");
        }
        assert_eq!((a[12], a[14]), (10, 8), "{a:?}");
    }

    /// Soft stop at the hit tick: `stop_effect` holds `effect.isRunning` false under the missile clock.
    #[test]
    #[ignore = "needs the extracted game files (D2R_ROOT)"]
    fn missile_programs_end_after_a_stop() {
        for (rel, range) in [
            ("data/hd/vfx/particles/missiles/firebolt/vfx_firebolt_trail.particles", 50.0),
            ("data/hd/vfx/particles/missiles/ice_bolt/fx_ice_projectile_bolt_fr_a.particles", 50.0),
            ("data/hd/vfx/particles/missiles/fireball/vfx_fireball_trail.particles", 50.0),
            ("data/hd/vfx/particles/missiles/ice_glacial_spike/fx_ice_glacial_spike.particles", 50.0),
            ("data/hd/vfx/particles/missiles/charged_bolt/chragedbolt.particles", 50.0),
            ("data/hd/vfx/particles/missiles/ice_blast/fx_ice_projectile_blast.particles", 50.0),
        ] {
            let p = program(rel);
            let mut inst = super::super::cast::new_instance(p, cfg(Some((range, 25.0)))).unwrap();
            let hit = 20;
            let mut log = Vec::new();
            for k in 0..240 {
                let t = k as f32 / 60.0;
                let z = 28.0 * t.min(hit as f32 / 60.0);
                inst.set_owner_pose([0.0, 0.0, z], [0.0, 0.0, 0.0, 1.0]);
                inst.set_owner_velocity(if k < hit { [0.0, 0.0, 28.0] } else { [0.0; 3] });
                if k == hit {
                    inst.stop_effect();
                }
                inst.tick_frame(1.0 / 60.0).unwrap();
                if k + 1 == hit || k == hit || k == hit + 1 || k == hit + 5 || k == hit + 30 || k == hit + 90 || k == 239 {
                    log.push((k, alive(&inst)));
                }
            }
            println!("{rel}");
            for (k, a) in &log {
                println!("  tick {k}: {a:?}");
            }
        }
    }

    /// End to end on CPU (root 06:14): monster's spawner places Hell Bovines (installed monstats / monstats2
    /// numbers) while the character walks; they chase the standing character; then Fire Bolt, Ice Bolt and Frost
    /// Nova (installed missiles.txt rows, the cast's own start and aim, the 64 Frost Nova ring directions) fly against
    /// the spawner's own registry as `step_at` drives them. Every contact deals 1 damage, each 1-hp cow dies once
    /// (registry Died event with the missile row), a bolt ends at its first cow, Frost Nova hits each cow once.
    /// The first GPU frame with cows then only confirms this. Test geometry and spawn rule numbers are AUTHORED.
    #[test]
    #[ignore = "reads the installed tables"]
    fn skills_kill_spawned_cows_end_to_end() {
        use crate::map_monsters::{kind_from_tables, Frame, MonsterSim, SpawnRules};
        use crate::map_units::{UnitEventKind, UnitKind, UnitMode, UnitRegistry};
        use crate::map_particles::cast::MISSILES_TXT;
        use d2r_game::skills::Tsv;
        let read = |rel: &str| d2r_assets::gamefiles::require().read_io(rel).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let text = |rel: &str| String::from_utf8_lossy(&read(rel)).into_owned();
        let (kind, notes) = kind_from_tables(UnitKind::hell_bovine(), &text("data/global/excel/monstats.txt"), &text("data/global/excel/monstats2.txt"));
        assert!(notes.is_empty(), "{notes:?}");
        println!("kind {} size {:?} radius {} HD", kind.monstats, kind.size, kind.radius_hd);
        let t = Tsv::parse(&read(MISSILES_TXT));
        let row = |n: &str| Arc::new(MissileRow::find(&t, n).unwrap_or_else(|| panic!("missiles.txt row {n}")));
        let grid = open_grid(256, 256);
        let player = [200.0f32, 0.0, 200.0];
        let mut units = UnitRegistry::new();
        // The chill and NextHit registries still key by unit id across simulations.
        units.start_ids_at(1_150_001);
        let mut sim = MonsterSim::with_kind(units.add_kind(kind), 3101, SpawnRules { max_alive: 3, every_walk_s: 0.1, ..Default::default() });
        let floor_at = |_: f32, _: f32| Some(0.0);
        let hidden = move |p: [f32; 3]| ((p[0] - player[0]).powi(2) + (p[2] - player[2]).powi(2)).sqrt() > 60.0;
        let mut cur = 0;
        let live = |r: &UnitRegistry| r.units().iter().filter(|u| u.live()).map(|u| (u.id, u.pos)).collect::<Vec<_>>();
        let dist = |p: [f32; 3]| ((p[0] - player[0]).powi(2) + (p[2] - player[2]).powi(2)).sqrt();
        for _ in 0..200 {
            if live(&units).len() >= 3 {
                break;
            }
            sim.tick_on(&mut units, grid.as_ref(), &Frame { player, walking: true, dt: 0.05, floor: &floor_at, hidden: &hidden });
        }
        assert_eq!(live(&units).len(), 3, "three cows spawned");
        // Stand: the cows chase to melee reach.
        for _ in 0..1200 {
            if live(&units).iter().all(|(_, p)| dist(*p) < 12.0) {
                break;
            }
            sim.tick_on(&mut units, grid.as_ref(), &Frame { player, walking: false, dt: 0.05, floor: &floor_at, hidden: &hidden });
        }
        println!("cows at {:?}", live(&units).iter().map(|(_, p)| dist(*p)).collect::<Vec<_>>());
        assert!(live(&units).iter().all(|(_, p)| dist(*p) < 12.0), "cows reach the character: {:?}", live(&units));
        let fly = |r: &mut UnitRegistry, flights: &mut Vec<UnitFlight>, frame0: u64| {
            let mut all = Vec::new();
            for k in 1..=200u32 {
                for f in flights.iter_mut() {
                    all.extend(f.advance(k as f32 / 25.0, frame0, r, &floor));
                }
                if flights.iter().all(|f| f.done) {
                    break;
                }
            }
            all
        };
        let died = |r: &UnitRegistry, cur: &mut u64| r.events_since(cur).into_iter().filter_map(|e| match e.kind { UnitEventKind::Died { missile, .. } => Some((e.id, missile)), _ => None }).collect::<Vec<_>>();
        died(&units, &mut cur);
        // Fire Bolt (36) and Ice Bolt (39): one missile from the character toward the nearest cow.
        for (n, (skill, id, missile, explosion)) in [("Fire Bolt", 36, "firebolt", "fireexplode"), ("Ice Bolt", 39, "icebolt", "iceexplode")].into_iter().enumerate() {
            let before = live(&units);
            let (_, target) = *before.iter().min_by(|a, b| dist(a.1).total_cmp(&dist(b.1))).unwrap();
            let (dx, dz) = (target[0] - player[0], target[2] - player[2]);
            let l = (dx * dx + dz * dz).sqrt();
            let mut flights = vec![UnitFlight::straight(row(missile), grid.clone(), player, [dx / l, 0.0, dz / l], skill, id)];
            let s = fly(&mut units, &mut flights, 10_000 * (n as u64 + 1));
            assert_eq!(s.len(), 1, "{skill}: {s:?}");
            assert!(s[0].removed && s[0].damaged && s[0].dealt && flights[0].done, "{skill}: {s:?}");
            assert_eq!(s[0].hit.explosion.as_ref().map(|e| e.name.as_str()), Some(explosion), "{skill}");
            assert!(s[0].hit.hit_sound.is_some() && s[0].hit.client_dispatch, "{skill}: {:?}", s[0].hit);
            let d = died(&units, &mut cur);
            assert_eq!(d.len(), 1, "{skill}: {d:?}");
            assert_eq!((d[0].0 as u32, d[0].1.as_deref()), (s[0].unit, Some(missile)), "{skill}");
            let mode = units.unit(d[0].0).map(|u| u.mode);
            assert!(matches!(mode, Some(UnitMode::Death | UnitMode::Dead) | None), "{skill}: {mode:?}");
            assert_eq!(live(&units).len(), before.len() - 1, "{skill}");
            println!("{skill}: tick {} cow {} at {:.1} HD, explosion {explosion}, hit sound {:?}", s[0].tick, s[0].unit, dist(target), s[0].hit.hit_sound);
        }
        // Frost Nova (44): the 64 ring missiles; every cow in reach is hit once (NextHit / just-hit shared).
        let before = live(&units);
        let mut flights: Vec<UnitFlight> = (0..super::super::diablo::RING_X.len()).map(|i| UnitFlight::straight(row("frostnova"), grid.clone(), player, super::super::diablo::ring_dir(i), "Frost Nova", 44)).collect();
        let s = fly(&mut units, &mut flights, 30_000);
        let d = died(&units, &mut cur);
        println!("Frost Nova: {} contacts, killed {:?}", s.len(), d);
        assert!(!before.is_empty() && live(&units).is_empty(), "Frost Nova kills the cows in reach: left {:?}", live(&units));
        assert_eq!(d.len(), before.len());
        assert!(s.iter().all(|x| !x.removed), "Frost Nova passes through");
        assert_eq!(s.iter().filter(|x| x.dealt).count(), before.len(), "one damage per cow: {s:?}");
        assert!(d.iter().all(|(_, m)| m.as_deref() == Some("frostnova")));
    }

    #[test]
    fn ground_contact_hookup_configures_world_clip_programs() {
        use super::super::castapi::monfx;
        use d2r_particles::pvm::SceneCollider;

        for prog in [
            monfx::FALLEN_BLOODSPRAY,
            monfx::MAGGOTBABY_ATTACK2,
            monfx::DURIEL_DEATH,
            monfx::DURIEL_DEATH_GUSH,
        ] {
            let mut c = InstanceConfig::default();
            impact_host_pack(prog, &mut c);
            assert!(!c.no_scene_hit, "{prog} must not suppress scene.intersect");
            assert_eq!(
                c.scene_collider,
                Some(SceneCollider::GroundPlane { ground_y: 0.0 }),
                "{prog} pack default ground plane"
            );

            // Live elevated bone anchor at y = 2.4 over ground at y = 0.5 -> sim ground_y = -1.9.
            apply_ground_contact(prog, &mut c, 2.4, Some(0.5));
            assert!(!c.no_scene_hit);
            match c.scene_collider {
                Some(SceneCollider::GroundPlane { ground_y }) => {
                    assert!((ground_y - (-1.9)).abs() < 1e-6, "{prog}: got {ground_y}");
                }
                other => panic!("{prog}: unexpected collider {other:?}"),
            }
        }

        // Non-ground-contact programs keep their existing host policies.
        let mut fire_cfg = InstanceConfig::default();
        impact_host_pack(EXPLODE, &mut fire_cfg);
        assert!(fire_cfg.no_scene_hit);
        assert_eq!(fire_cfg.scene_collider, None);

        let mut arc_cfg = InstanceConfig::default();
        impact_host_pack(monfx::FALLEN_BLOODARC, &mut arc_cfg);
        assert!(arc_cfg.no_scene_hit);
        assert_eq!(arc_cfg.scene_collider, None);
    }

    #[test]
    fn outcome_bound_pierce_flight_never_stops_locally_when_server_pierces() {
        use super::super::outcomes::{
            self, ClientOutcomeEvent, FlightMeta, OwnerRef, FLAG_LANDED, FLAG_PIERCED, FLAG_STOPPED, OWNER_MONSTER,
            OWNER_PLAYER,
        };
        let _lock = outcomes::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        outcomes::set_active(true);
        let origin = [11.0f32, 11.0];
        let dir = [1.0f32, 0.0];
        let speed = 40.0f32;
        let row = MissileRow { pierce: true, last_collide: true, ..bolt_row() };
        let mut units = List(
            vec![TargetUnit::monster(9801, [15, 5], 2), TargetUnit::monster(9802, [25, 5], 2)],
            Vec::new(),
            true,
        );
        let pos = |age: f32| [origin[0] + dir[0] * speed * age, 2.0, origin[1] + dir[1] * speed * age];
        for trial in 0..8u32 {
            let t0 = 100.0 + f64::from(trial) * 2.0;
            let guid = 8800 + trial;
            let mut f = UnitFlight::weapon(&row, 2.0, "Attack", 0, 50).unwrap();
            f.bind_outcome(FlightMeta {
                owner: OwnerRef { kind: OWNER_PLAYER, id: 5 },
                skill_id: 0,
                missile_id: 6,
                origin_hd: origin,
                dir_hd: dir,
                speed_hd_per_s: speed,
                born_s: t0,
                life_s: 2.0,
            });
            assert!(f.has_outcome());
            outcomes::push_events_at(
                t0,
                &[
                    ClientOutcomeEvent::Launch {
                        guid,
                        owner: OwnerRef { kind: OWNER_PLAYER, id: 5 },
                        skill_id: 0,
                        missile_id: 6,
                        origin_hd: origin,
                        dir_hd: dir,
                        pierce_budget: 2,
                    },
                    ClientOutcomeEvent::Contact {
                        guid,
                        target: OwnerRef { kind: OWNER_MONSTER, id: 9801 },
                        cell_hd: [31.0, 11.0],
                        flags: FLAG_LANDED | FLAG_PIERCED,
                    },
                    ClientOutcomeEvent::Contact {
                        guid,
                        target: OwnerRef { kind: OWNER_MONSTER, id: 9802 },
                        cell_hd: [51.0, 11.0],
                        flags: FLAG_STOPPED | FLAG_LANDED,
                    },
                ],
            );
            let mid = f.advance(0.60, 0, &mut units, &pos);
            assert_eq!(mid.len(), 1, "trial {trial}: {mid:?}");
            assert!(!mid[0].removed && mid[0].damaged && mid[0].hit.client_dispatch && !f.done);
            let end = f.advance(1.10, 0, &mut units, &pos);
            assert_eq!(end.len(), 1, "trial {trial}: {end:?}");
            assert!(end[0].removed && end[0].damaged && end[0].hit.client_dispatch && f.done);
        }
        outcomes::set_active(false);
    }

    #[test]
    fn outcome_bound_flight_honors_drifted_hit_silent_miss_and_always_explode_miss() {
        use super::super::outcomes::{
            self, ClientOutcomeEvent, FlightMeta, OwnerRef, FLAG_EXPLODE, FLAG_LANDED, FLAG_STOPPED, OWNER_MONSTER,
            OWNER_PLAYER,
        };
        let _lock = outcomes::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        outcomes::set_active(true);
        let origin = [11.0f32, 11.0];
        let dir = [1.0f32, 0.0];
        let speed = 40.0f32;
        let pos = |age: f32| [origin[0] + dir[0] * speed * age, 2.0, origin[1] + dir[1] * speed * age];
        let mut drifted = List(vec![TargetUnit::monster(9901, [20, 18], 2)], Vec::new(), true);
        let mut f_hit = UnitFlight::weapon(&bolt_row(), 2.0, "Attack", 0, 0).unwrap();
        f_hit.bind_outcome(FlightMeta {
            owner: OwnerRef { kind: OWNER_PLAYER, id: 1 },
            skill_id: 0,
            missile_id: 6,
            origin_hd: origin,
            dir_hd: dir,
            speed_hd_per_s: speed,
            born_s: 200.0,
            life_s: 2.0,
        });
        outcomes::push_events_at(
            200.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 9901,
                    owner: OwnerRef { kind: OWNER_PLAYER, id: 1 },
                    skill_id: 0,
                    missile_id: 6,
                    origin_hd: origin,
                    dir_hd: dir,
                    pierce_budget: 0,
                },
                ClientOutcomeEvent::Contact {
                    guid: 9901,
                    target: OwnerRef { kind: OWNER_MONSTER, id: 9901 },
                    cell_hd: [41.0, 11.0],
                    flags: FLAG_STOPPED | FLAG_LANDED,
                },
            ],
        );
        let s_hit = f_hit.advance(0.80, 0, &mut drifted, &pos);
        assert_eq!(s_hit.len(), 1);
        assert!(s_hit[0].removed && s_hit[0].damaged && s_hit[0].hit.client_dispatch && f_hit.done);
        assert_eq!(s_hit[0].world, [41.0, 2.0, 37.0]);

        let mut f_miss = UnitFlight::weapon(&bolt_row(), 2.0, "Attack", 0, 0).unwrap();
        f_miss.bind_outcome(FlightMeta {
            owner: OwnerRef { kind: OWNER_PLAYER, id: 1 },
            skill_id: 0,
            missile_id: 6,
            origin_hd: origin,
            dir_hd: dir,
            speed_hd_per_s: speed,
            born_s: 205.0,
            life_s: 2.0,
        });
        outcomes::push_events_at(
            205.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 9902,
                    owner: OwnerRef { kind: OWNER_PLAYER, id: 1 },
                    skill_id: 0,
                    missile_id: 6,
                    origin_hd: origin,
                    dir_hd: dir,
                    pierce_budget: 0,
                },
                ClientOutcomeEvent::Contact {
                    guid: 9902,
                    target: OwnerRef { kind: OWNER_MONSTER, id: 9901 },
                    cell_hd: [41.0, 11.0],
                    flags: FLAG_STOPPED,
                },
            ],
        );
        let s_miss = f_miss.advance(0.80, 0, &mut drifted, &pos);
        assert_eq!(s_miss.len(), 1);
        assert!(s_miss[0].removed && !s_miss[0].damaged && !s_miss[0].hit.client_dispatch && f_miss.done);
        assert!(s_miss[0].hit.explosion.is_none() && s_miss[0].hit.hit_sound.is_none());

        let exp_row = MissileRow { always_explode: true, ..bolt_row() };
        let mut f_exp = UnitFlight::weapon(&exp_row, 2.0, "Exploding Arrow", 16, 0).unwrap();
        f_exp.bind_outcome(FlightMeta {
            owner: OwnerRef { kind: OWNER_PLAYER, id: 1 },
            skill_id: 16,
            missile_id: 6,
            origin_hd: origin,
            dir_hd: dir,
            speed_hd_per_s: speed,
            born_s: 210.0,
            life_s: 2.0,
        });
        outcomes::push_events_at(
            210.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 9903,
                    owner: OwnerRef { kind: OWNER_PLAYER, id: 1 },
                    skill_id: 16,
                    missile_id: 6,
                    origin_hd: origin,
                    dir_hd: dir,
                    pierce_budget: 0,
                },
                ClientOutcomeEvent::Contact {
                    guid: 9903,
                    target: OwnerRef { kind: OWNER_MONSTER, id: 9901 },
                    cell_hd: [41.0, 11.0],
                    flags: FLAG_STOPPED | FLAG_EXPLODE,
                },
            ],
        );
        let s_exp = f_exp.advance(0.80, 0, &mut drifted, &pos);
        assert_eq!(s_exp.len(), 1);
        assert!(s_exp[0].removed && !s_exp[0].damaged && s_exp[0].hit.client_dispatch && f_exp.done);
        assert!(s_exp[0].hit.explosion.is_some());

        let mut f_range = UnitFlight::weapon(&exp_row, 1.0, "Exploding Arrow", 16, 0).unwrap();
        f_range.bind_outcome(FlightMeta {
            owner: OwnerRef { kind: OWNER_PLAYER, id: 1 },
            skill_id: 16,
            missile_id: 6,
            origin_hd: origin,
            dir_hd: dir,
            speed_hd_per_s: speed,
            born_s: 215.0,
            life_s: 1.0,
        });
        let s_range = f_range.advance(1.0, 0, &mut drifted, &pos);
        assert_eq!(s_range.len(), 1);
        assert!(s_range[0].removed && s_range[0].hit.client_dispatch && s_range[0].hit.kind == EndKind::RangeEnd && f_range.done);

        let plain_arrow = MissileRow { client_col: false, always_explode: false, ..bolt_row() };
        let mut f_wall = UnitFlight::weapon(&plain_arrow, 2.0, "Attack", 0, 0).unwrap();
        f_wall.bind_outcome(FlightMeta {
            owner: OwnerRef { kind: OWNER_PLAYER, id: 1 },
            skill_id: 0,
            missile_id: 6,
            origin_hd: origin,
            dir_hd: dir,
            speed_hd_per_s: speed,
            born_s: 220.0,
            life_s: 2.0,
        });
        outcomes::push_events_at(
            220.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 9904,
                    owner: OwnerRef { kind: OWNER_PLAYER, id: 1 },
                    skill_id: 0,
                    missile_id: 6,
                    origin_hd: origin,
                    dir_hd: dir,
                    pierce_budget: 0,
                },
                ClientOutcomeEvent::RetireWall { guid: 9904, cell_hd: [31.0, 11.0] },
            ],
        );
        let s_wall = f_wall.advance(0.60, 0, &mut drifted, &pos);
        assert_eq!(s_wall.len(), 1);
        assert!(s_wall[0].removed && !s_wall[0].damaged && !s_wall[0].hit.client_dispatch && f_wall.done);
        outcomes::set_active(false);
    }

    #[test]
    fn untracked_stationary_and_passthrough_rows_do_not_bind_outcomes_and_keep_local_hits() {
        use super::super::outcomes::{self, FlightMeta, OwnerRef, OWNER_PLAYER};
        let _lock = outcomes::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        outcomes::set_active(true);
        let meta = FlightMeta {
            owner: OwnerRef { kind: OWNER_PLAYER, id: 2 },
            skill_id: 44,
            missile_id: 12,
            origin_hd: [11.0, 11.0],
            dir_hd: [1.0, 0.0],
            speed_hd_per_s: 40.0,
            born_s: 240.0,
            life_s: 1.0,
        };
        let stationary = MissileRow { vel: 0, max_vel: 0, ..bolt_row() };
        assert!(!tracks_missile_row(&stationary));
        let mut f_stat = UnitFlight::weapon(&stationary, 1.0, "Fire Wall", 51, 0).unwrap();
        f_stat.bind_outcome(meta);
        assert!(!f_stat.has_outcome());

        let passthrough = nova_row();
        assert!(!tracks_missile_row(&passthrough));
        let mut f_nova = UnitFlight::straight(Arc::new(passthrough), open_grid(64, 64), [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "Frost Nova", 44);
        f_nova.bind_outcome(meta);
        assert!(!f_nova.has_outcome());
        let mut units = List(vec![TargetUnit::monster(9501, [12, 5], 2)], Vec::new(), true);
        let hits = f_nova.advance(0.6, 0, &mut units, &floor);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].hit.client_dispatch && !hits[0].removed);

        let to_hit_only = MissileRow { collide_kill: false, to_hit: true, srv_hit_func: 0, ..bolt_row() };
        let srv_hit_only = MissileRow { collide_kill: false, to_hit: false, srv_hit_func: 1, ..bolt_row() };
        assert!(tracks_missile_row(&to_hit_only));
        assert!(tracks_missile_row(&srv_hit_only));
        let mut f_th = UnitFlight::weapon(&to_hit_only, 1.0, "Attack", 0, 0).unwrap();
        f_th.bind_outcome(meta);
        assert!(f_th.has_outcome());
        outcomes::set_active(false);
    }

    #[test]
    fn retire_wall_dispatches_vfx_for_client_col_or_always_explode_only() {
        use super::super::outcomes::{self, ClientOutcomeEvent, FlightMeta, OwnerRef, OWNER_PLAYER};
        let _lock = outcomes::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        outcomes::set_active(true);
        let origin = [11.0f32, 11.0];
        let dir = [1.0f32, 0.0];
        let speed = 40.0f32;
        let pos = |age: f32| [origin[0] + dir[0] * speed * age, 2.0, origin[1] + dir[1] * speed * age];
        let mut units = List(Vec::new(), Vec::new(), true);
        let cases = [
            (9951u32, 260.0, MissileRow { client_col: true, always_explode: false, ..bolt_row() }, true),
            (9952u32, 262.0, MissileRow { client_col: false, always_explode: true, ..bolt_row() }, true),
            (9953u32, 264.0, MissileRow { client_col: false, always_explode: false, ..bolt_row() }, false),
        ];
        for (guid, t0, row, expect_vfx) in cases {
            let mut f = UnitFlight::weapon(&row, 2.0, "Test", 36, 0).unwrap();
            f.bind_outcome(FlightMeta {
                owner: OwnerRef { kind: OWNER_PLAYER, id: 3 },
                skill_id: 36,
                missile_id: 10,
                origin_hd: origin,
                dir_hd: dir,
                speed_hd_per_s: speed,
                born_s: t0,
                life_s: 2.0,
            });
            outcomes::push_events_at(
                t0,
                &[
                    ClientOutcomeEvent::Launch {
                        guid,
                        owner: OwnerRef { kind: OWNER_PLAYER, id: 3 },
                        skill_id: 36,
                        missile_id: 10,
                        origin_hd: origin,
                        dir_hd: dir,
                        pierce_budget: 0,
                    },
                    ClientOutcomeEvent::RetireWall { guid, cell_hd: [31.0, 11.0] },
                ],
            );
            let s = f.advance(0.60, 0, &mut units, &pos);
            assert_eq!(s.len(), 1);
            assert!(s[0].removed && s[0].hit.kind == EndKind::Barrier && f.done);
            assert_eq!(s[0].hit.client_dispatch, expect_vfx);
            assert_eq!(s[0].hit.explosion.is_some(), expect_vfx);
            assert_eq!(s[0].hit.hit_sound.is_some(), expect_vfx);
        }
        outcomes::set_active(false);
    }

    #[test]
    fn set_caster_pierce_applies_thrown_mastery_for_throw_skill_2() {
        crate::classfx::double_throw::set_pierce(Some(93_002), 0, 100);
        let mut units = List(
            vec![TargetUnit::monster(9401, [20, 5], 2), TargetUnit::monster(9402, [30, 5], 2)],
            Vec::new(),
            false,
        );
        let row = MissileRow { name: "throwaxe".into(), pierce: true, ..bolt_row() };
        let mut f = UnitFlight::straight(
            Arc::new(row),
            open_grid(64, 64),
            [11.0, 0.0, 11.0],
            [1.0, 0.0, 0.0],
            "Throw",
            crate::classfx::throw::ID,
        );
        f.set_caster_pierce(Some(93_002));
        let hits: Vec<_> = (1..=60)
            .flat_map(|k| f.advance(k as f32 / 25.0, 0, &mut units, &floor))
            .map(|h| (h.unit, h.removed))
            .collect();
        assert_eq!(hits, [(9401, false), (9402, false)]);
    }
}
