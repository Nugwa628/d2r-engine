//! units: monster targets of the sorclight casts (Chain Lightning 53, Charged Bolt 38, Static Field 42,
//! Telekinesis 43) through the monster unit registry (`crate::map_units`).
//!
//! The cast framework schedules every unit when the cast starts (cast `attach`). The target work here
//! follows that model. At the cast start it takes a snapshot of the live units, solves the hits on that snapshot
//! (unit positions frozen for the cast: HYPOTHESIS) and schedules them:
//! - the program units (legs, impacts) go out through `spawn`;
//! - damage goes into a timed queue. [`apply_due`] hands each entry to `damage` when the cast clock reaches
//!   its contact time (hooked once per stepped frame from castapi `publish_missiles`).
//!
//! Damage rule: 1 per hit, AUTHORED (`map_units::SKILL_DAMAGE`).
//! Ownership with collide: these skills (42, 43, 53, 57) deal their own unit hits here ([`OWNED_SKILLS`]). The generic
//! missile-vs-unit path skips them, so no hit is counted twice. Charged Bolt 38 goes back to the generic per-tick
//! path (hitend_d: live registry, the bolt's drawn path); its own snapshot solve here runs only while hitend
//! still lists 38 ([`charged_owned_here`]), so any merge order gives exactly one hit path.
//!
//! Chain Lightning runs live on the castapi tick ([`ChainRun`]): chainlive traces the flying leg again
//! every game frame, each tick on the units of its own frame (SOURCE: the missile tests the units on the entered
//! cells every tick), and the next target is picked from the live units at the hit frame (SOURCE: the hit function
//! runs at the contact). `D2R_CHAIN_LIVE=0`: each leg on the units of its start frame (units standing still).
//!
//! Sources:
//! - SOURCE (D2MOO 2eef3a65, MIT):
//!   - Chain target rule: MissMode.cpp:2579-2644 `MISSMODE_SrvHit12_ChainLightning_LightningStrike`.
//!   - Skills.cpp `SKILLS_FindNextAuraTarget` / `SKILLS_AuraCallback_FindNextTarget` / `SKILLS_IterateAuraTargets`
//!     (squared sub-tile distance, owner excluded).
//!   - SkillSor.cpp:418-500 Static Field: aura filter 0x8783 (line of sight: D2Collision.cpp `COLLISION_RayTrace`
//!     mask 4), the difficulty floor `StaticFieldMin` (Hell by default), then 25 % of the
//!     current life under the HP - 1 cap through monster.
//!   - SkillSor.cpp `SKILLS_SrvDo021_Telekinesis` (the target unit).
//! - Footprint test: d2r-game `missile_unit_hit::footprints_touch` (collide SOURCE port).
//! - Flight: d2r-game `missile_collision::trace` with a unit probe.
//! - Wiki: Technical/Chain Lightning targeting and timing. Next target = smallest unit id above the previous hit,
//!   else the smallest id at or below it. Equality stops the chain. The client draws a segment from the previous
//!   hit unit toward the next target.
//! - Approved lightning impact: ShockhitSm_overlay.particles on a stationary identity host, seeds 0xC0FFEE00..03.
//! - In the three-target comparison, impacts occur on the target floor at contact with seed 0xC0FFEE01 + hit index.
//! - Static Field uses the same program at release (0.333 s).
use super::{CastInput, Fixed, EffectMotion, Straight, EffectUnit};
use crate::map_particles::cast::{self, json_of, Creation, MissilePlan, Read};
use d2r_game::missile_collision::{aim_q12, cell_of, fit_to_center, trace, world_to_q16, Contact, End, MissileRow, UnitHit, UnitQuery, UnknownPolicy};
use d2r_game::missile_unit_hit::footprints_touch;
use d2r_game::walkability::CollisionGrid;
use std::sync::{Arc, Mutex};

/// Skills whose unit hits this module deals (collide's generic missile-vs-unit path must skip them).
pub const OWNED_SKILLS: &[u32] = &[42, 43, 53, 57];

/// Whether this module still solves Charged Bolt 38 hits itself: only while hitend skips 38.
pub fn charged_owned_here() -> bool {
    super::super::hitend::OWNED_ELSEWHERE.contains(&38)
}

/// Classic 25 Hz server frame.
const HZ: f32 = 25.0;

/// One live unit at the cast start (registry snapshot).
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// Registry id. HYPOTHESIS: its order (spawn order) stands for the classic unit GUID order of the chain rule.
    pub id: u64,
    /// Ground position (HD world, y = floor).
    pub pos: [f32; 3],
    /// monstats2 `SizeX` footprint (sub-tiles; 1 point, 2 plus, 3 box).
    pub size: u8,
    pub hp: i32,
}
impl Target {
    /// Sub-tile of the unit (2 HD per sub-tile, origin world (0, 0)).
    pub fn cell(&self) -> [i64; 2] {
        cell_of(world_to_q16(self.pos[0], self.pos[2]))
    }
}

/// The live units of the monster registry, ascending id.
pub fn live_targets() -> Vec<Target> {
    let mut v: Vec<Target> = crate::map_units::live_units()
        .into_iter()
        .map(|u| Target { id: u.id, pos: u.pos, size: u.size[0].clamp(1, 255) as u8, hp: u.hp })
        .collect();
    v.sort_by_key(|t| t.id);
    v
}

/// Connected Chain Lightning targets confirmed by the client
/// (external-unit key `server_key(spawn, server id)`, monstats2 `SizeX`). None outside a connected world.
/// The client publishes the living monsters that are not a player's pet, summon, decoy or a town NPC; the drawn
/// position comes from the external unit store, so the leg meets the unit where it is drawn.
static CONNECTED: Mutex<Option<Vec<(u64, u8)>>> = Mutex::new(None);

/// Hit points of a connected target: the server owns damage and death, so no client hit may kill it here; a unit
/// leaves the candidates when the server's DEATH / DEAD mode reaches the external store, except as a kept unit of the
/// cast's press set ([`kept_targets`]).
pub const CONNECTED_HP: i32 = 1 << 24;

/// Publish (or clear with None) the connected chain targets (client play loop, every network tick).
pub fn set_connected_targets(targets: Option<Vec<(u64, u8)>>) {
    if let Ok(mut c) = CONNECTED.lock() {
        *c = targets;
    }
}

/// The connected targets as chain units: id = external bit | server unit id, so ascending id is the server GUID
/// order that hit12 walks (SOURCE: `SKILLS_AuraCallback_FindNextTarget` compares unit GUIDs; the connected client
/// has the real GUIDs). Units missing from the external store or not live there are left out.
pub fn connected_targets(targets: &[(u64, u8)], store: &crate::map_external_units::ExternalUnits) -> Vec<Target> {
    let mut v: Vec<Target> = targets
        .iter()
        .filter_map(|&(key, size)| {
            let u = store.get(key).filter(|u| u.mode.live())?;
            let (server_id, _) = crate::world_frame::server_unit(key)?;
            Some(Target { id: crate::map_external_units::EXTERNAL_BIT | u64::from(server_id), pos: u.pos, size: size.clamp(1, 3), hp: CONNECTED_HP })
        })
        .collect();
    v.sort_by_key(|t| t.id);
    v.dedup_by_key(|t| t.id);
    v
}

/// Whether `id` is a connected target ([`connected_targets`]): the server deals its damage.
pub fn connected_id(id: u64) -> bool {
    id & crate::map_external_units::EXTERNAL_BIT != 0
}

/// How many connected targets the client published last (diagnostics of the chain leg log).
pub fn published_count() -> usize {
    CONNECTED.lock().ok().and_then(|c| c.as_ref().map(Vec::len)).unwrap_or(0)
}

/// The connected targets the client published last (diagnostics).
pub fn published() -> Vec<(u64, u8)> {
    CONNECTED.lock().ok().and_then(|c| c.clone()).unwrap_or_default()
}

/// Chain Lightning candidates: the monster registry units, then the connected targets (empty offline).
pub fn chain_targets() -> Vec<Target> {
    chain_targets_kept(&[])
}

/// Connected targets published at the last Chain Lightning press ([`note_press`]). In a GPU observation,
/// the server killed the first target 246 ms after the press (about 250 ms, near release), before the
/// drawn leg scanned for candidates. Keep targets from that press that enter DEATH / DEAD as candidates
/// for this cast ([`kept_targets`]) so the drawn chain can start on the first server hit and jump onward.
static PRESS: Mutex<Option<Vec<(u64, u8)>>> = Mutex::new(None);

/// Hit points of a kept target (a press-set unit now dying or dead): one drawn hit left. The server owns the death;
/// after this chain draws its hit on the unit, the unit is no candidate of the chain any more (the server's chain
/// does not pick a dead unit again).
pub const KEPT_HP: i32 = 1;

/// Remember the connected targets published now.
pub fn note_press() {
    let published = published();
    if let Ok(mut p) = PRESS.lock() {
        *p = Some(published);
    }
}

/// The connected targets of the last Chain Lightning press (empty offline or before any press).
pub fn press_targets() -> Vec<(u64, u8)> {
    PRESS.lock().ok().and_then(|p| p.clone()).unwrap_or_default()
}

/// The press-set units that are no longer live in the external store (the server's DEATH / DEAD mode reached them
/// after the press) and are not among `live`: chain units at their drawn position with [`KEPT_HP`]. A unit the
/// store no longer holds (removed) is left out.
pub fn kept_targets(press: &[(u64, u8)], live: &[Target], store: &crate::map_external_units::ExternalUnits) -> Vec<Target> {
    let mut v: Vec<Target> = press
        .iter()
        .filter_map(|&(key, size)| {
            let u = store.get(key).filter(|u| !u.mode.live())?;
            let (server_id, _) = crate::world_frame::server_unit(key)?;
            let id = crate::map_external_units::EXTERNAL_BIT | u64::from(server_id);
            (!live.iter().any(|t| t.id == id)).then(|| Target { id, pos: u.pos, size: size.clamp(1, 3), hp: KEPT_HP })
        })
        .collect();
    v.sort_by_key(|t| t.id);
    v.dedup_by_key(|t| t.id);
    v
}

/// [`chain_targets`] plus the kept units of the cast's press set `press` ([`kept_targets`]), ascending id
/// within each part (the registry units, then the external ones in server GUID order).
pub fn chain_targets_kept(press: &[(u64, u8)]) -> Vec<Target> {
    let mut v = live_targets();
    let connected = CONNECTED.lock().ok().and_then(|c| c.clone()).unwrap_or_default();
    if connected.is_empty() && press.is_empty() {
        return v;
    }
    v.extend(crate::map_external_units::with_external_units(|store| external_targets(&connected, press, store)));
    v
}

/// The external chain units: the published live targets ([`connected_targets`]) and the kept units of the press
/// set ([`kept_targets`]), ascending server GUID.
pub fn external_targets(connected: &[(u64, u8)], press: &[(u64, u8)], store: &crate::map_external_units::ExternalUnits) -> Vec<Target> {
    let mut e = connected_targets(connected, store);
    let kept = kept_targets(press, &e, store);
    e.extend(kept);
    e.sort_by_key(|t| t.id);
    e
}

/// One scheduled hit.
#[derive(Clone, Debug, PartialEq)]
pub struct Due {
    /// Cast clock time of the contact (s).
    pub at: f64,
    pub unit: u64,
    /// skills.txt skill name and missiles.txt row (monster events, sound).
    pub skill: String,
    pub missile: Option<String>,
    /// The hit's damage flags and the attacker position (Telekinesis; None for the other skills).
    pub flags: Option<(HitFlags, [f32; 3])>,
}

static DUE: Mutex<Vec<Due>> = Mutex::new(Vec::new());

/// tkhit SOURCE (D2MOO 2eef3a65 D2Game SUnitDmg.h `DAMAGERESULTFLAG_*`).
pub const SUCCESSFULHIT: u16 = 0x1;
pub const GETHIT: u16 = 0x4;
pub const KNOCKBACK: u16 = 0x8;

/// What one hit carries into the damage (`D2DamageStrc` wResultFlags, dwHitFlags, dwHitClass).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HitFlags {
    pub result: u16,
    pub hit: u32,
    pub hit_class: u32,
}

/// A surviving `unit` received KNOCKBACK from an attacker at `from`. Dead or dying monsters return early
/// and a killing hit resolves before knockback (SOURCE: SUnitDmg.cpp 2085-2114). collide checks the
/// monstats2 knockback mode and handles the mode change and movement away from `from`.
#[derive(Clone, Debug, PartialEq)]
pub struct Knockback {
    pub unit: u64,
    pub from: [f32; 3],
    pub skill: String,
    pub flags: HitFlags,
}

static KNOCKBACK_QUEUE: Mutex<Vec<Knockback>> = Mutex::new(Vec::new());

/// The knockbacks handed over since the last call, oldest first.
pub fn take_knockbacks() -> Vec<Knockback> {
    KNOCKBACK_QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

fn hand_over(k: Knockback) {
    println!("906 sorclight knockback handed over: unit {} from [{:.1}, {:.1}] by {} (flags 0x{:x}, HitClass {}; collide seam take_knockbacks)", k.unit, k.from[0], k.from[2], k.skill, k.flags.result, k.flags.hit_class);
    if let Ok(mut q) = KNOCKBACK_QUEUE.lock() {
        if q.len() >= 256 {
            q.remove(0); // AUTHORED bound while no consumer drains the queue
        }
        q.push(k);
    }
}

/// The cast clock (cast `clock`); None before the viewer advances it (headless proofs: hits apply at once).
fn now() -> Option<f64> {
    let t = cast::clock(f64::NAN);
    t.is_finite().then_some(t)
}

/// Schedule 1 damage on `unit`, `after_cast_s` after the cast start (now).
pub fn schedule_damage(after_cast_s: f32, unit: u64, skill: &str, missile: Option<&str>) {
    schedule_hit(after_cast_s, unit, skill, missile, None);
}

/// [`schedule_damage`] with the hit's damage flags and the attacker position.
pub fn schedule_hit(after_cast_s: f32, unit: u64, skill: &str, missile: Option<&str>, flags: Option<(HitFlags, [f32; 3])>) {
    let at = now().map_or(f64::NEG_INFINITY, |t| t + after_cast_s.max(0.0) as f64);
    if let Ok(mut q) = DUE.lock() {
        if q.len() >= 4096 {
            q.remove(0); // AUTHORED bound
        }
        q.push(Due { at, unit, skill: skill.to_string(), missile: missile.map(str::to_string), flags });
    }
    apply_due();
}

/// The scheduled hits whose time has come (taken from the queue), oldest first.
pub fn take_due(now: Option<f64>) -> Vec<Due> {
    let Ok(mut q) = DUE.lock() else { return Vec::new() };
    let (due, keep): (Vec<Due>, Vec<Due>) = std::mem::take(&mut *q).into_iter().partition(|d| now.map_or(true, |t| d.at <= t));
    *q = keep;
    due
}

/// Deal the hits whose time has come
/// (`damage`, 1 damage each). A unit that died or left in the meantime is skipped by the registry (NoUnit).
pub fn apply_due() {
    for d in take_due(now()) {
        // LEGACY SrvDo021 rechecks the locked Telekinesis unit at the do frame
        // (identity, alive, hostile, town; no range); Some(false) skips the damage and the knockback.
        if crate::classfx::telekinesis::release_admits(d.unit, &d.skill) == Some(false) {
            continue;
        }
        let r = crate::map_units::damage(d.unit, crate::map_units::SKILL_DAMAGE, &d.skill, d.missile.as_deref());
        if let Some(k) = knockback_of(&d, r) {
            hand_over(k);
        }
    }
}

/// The knockback a dealt hit hands over: the KNOCKBACK flag on a unit that survived (SOURCE
/// SUnitDmg.cpp 2085-2114; `UnitHitResult::Hit`). The get-hit itself stays on the monster route
/// (`damage`, GETHIT through `get_hit_flag` for a hit without a missile row).
pub fn knockback_of(d: &Due, r: crate::map_units::UnitHitResult) -> Option<Knockback> {
    let (flags, from) = d.flags?;
    (flags.result & KNOCKBACK != 0 && matches!(r, crate::map_units::UnitHitResult::Hit { .. })).then(|| Knockback { unit: d.unit, from, skill: d.skill.clone(), flags })
}

/// `SKILLS_AuraCallback_FindNextTarget` over the candidates in visit order (SOURCE): the smallest id above
/// `previous`, else the smallest id at or below it (wrap ties keep the last visited, above ties the first).
pub fn next_target(candidates: &[&Target], previous: u64) -> Option<usize> {
    let (mut first_id, mut first) = (previous, None);
    let (mut next_id, mut next) = (u64::MAX, None);
    for (i, u) in candidates.iter().enumerate() {
        if u.id <= previous || u.id >= next_id {
            if u.id <= first_id {
                first_id = u.id;
                first = Some(i);
            }
        } else {
            next_id = u.id;
            next = Some(i);
        }
    }
    next.or(first)
}

/// `SKILLS_IterateAuraTargets` radius test (SOURCE): range^2 >= squared sub-tile distance.
pub fn in_aura_range(centre: [i64; 2], cell: [i64; 2], range: i64) -> bool {
    let (dx, dy) = (cell[0] - centre[0], cell[1] - centre[1]);
    range * range >= dx * dx + dy * dy
}

/// Collision grid of a flight. The plan grid when there is one. Otherwise (collision off, no plan grid) an
/// AUTHORED open grid of +-`margin` sub-tiles around `centre`; Q16 positions are shifted by `shift` into it.
pub struct FlightGrid {
    pub grid: Arc<CollisionGrid>,
    pub shift: [i64; 2],
}
impl FlightGrid {
    pub fn new(plan_grid: Option<Arc<CollisionGrid>>, centre: [i64; 2], margin: i64) -> Self {
        if let Some(grid) = plan_grid {
            return Self { grid, shift: [0, 0] };
        }
        let side = (2 * margin + 1) as u32;
        let n = side as usize * side as usize;
        let grid = CollisionGrid { width: side, height: side, flags: vec![0; n], known: vec![1; n], sha256: String::new() };
        Self { grid: Arc::new(grid), shift: [margin - centre[0], margin - centre[1]] }
    }
    fn q16_in(&self, p: [i64; 2]) -> [i64; 2] {
        [p[0] + (self.shift[0] << 16), p[1] + (self.shift[1] << 16)]
    }
    fn q16_out(&self, p: [i64; 2]) -> [i64; 2] {
        [p[0] - (self.shift[0] << 16), p[1] - (self.shift[1] << 16)]
    }
    fn cell_out(&self, c: [i64; 2]) -> [i64; 2] {
        [c[0] - self.shift[0], c[1] - self.shift[1]]
    }
}

/// One flight of a missile row from `start` (Q16) along `dir_q12` against the live units (`hp > 0`, not immune
/// at the frame). The probe takes the first listed unit whose footprint touches the entered cell (SOURCE
/// footprint table; HYPOTHESIS: the room list order = ascending id). `frame0` is the absolute frame of the spawn.
pub fn fly(fg: &FlightGrid, row: &MissileRow, start: [i64; 2], dir_q12: [i64; 2], units: &[Target], hp: &[i32], immune_until: &[u64], frame0: u64) -> Contact {
    let msize = row.size.clamp(1, 3);
    let mut probe = |q: UnitQuery| -> Option<UnitHit> {
        let cell = fg.cell_out(q.cell);
        units
            .iter()
            .enumerate()
            .find(|(i, u)| hp[*i] > 0 && immune_until[*i] <= frame0 + q.tick as u64 && footprints_touch(msize, cell, u.size, u.cell()))
            .map(|(i, _)| UnitHit { cell: q.cell, unit: i as u32 })
    };
    let mut c = trace(&fg.grid, row, fg.q16_in(start), dir_q12, UnknownPolicy::Block, Some(&mut probe));
    c.pos_q16 = fg.q16_out(c.pos_q16);
    if let End::Unit(h) = &mut c.end {
        h.cell = fg.cell_out(h.cell);
    }
    c
}

/// One Chain Lightning hit.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainHit {
    /// Index into the snapshot.
    pub unit: usize,
    pub id: u64,
    /// Hit number in the chain (0 = the first missile's hit).
    pub index: usize,
    /// Seconds after the release.
    pub at_s: f32,
    /// Contact position (Q16).
    pub contact_q16: [i64; 2],
}

/// One Chain Lightning segment (one missile).
#[derive(Clone, Debug, PartialEq)]
pub struct ChainLeg {
    /// Display start (world): the caster for the first missile, else the previous hit unit (client rule).
    pub anchor: [f32; 3],
    /// Display direction (floor plane, unit): the cast facing, else toward the next target.
    pub dir: [f32; 3],
    /// Start after the release (s): the absolute frame of the previous contact / 25.
    pub start_s: f32,
    /// Moving time (s): contact tick / 25 (unit, wall) or the Range.
    pub life_s: f32,
    pub hit: Option<ChainHit>,
    pub end: End,
}

/// The whole chain on a unit snapshot (SOURCE hit12 rule, see the module doc):
/// - the first missile from `origin` along `facing` (trunc(4096 x facing), the cast aim);
/// - on a unit contact the hit function runs first: with `budget > 1` it searches `radius` sub-tiles around the
///   missile cell for the next target (the hit unit still alive). Then the hit deals 1 damage. The unit is
///   immune for `NextDelay` frames (`NextHit`, shared by every missile). CollideKill ends the missile;
/// - a new missile starts at the contact cell centre (HYPOTHESIS: the classic integer sub-tile position), aims at
///   the target's cell centre and carries budget - 1;
/// - the chain stops at a wall, the Range end, budget <= 1, no candidate, or the same unit again.
pub fn chain_legs(fg: &FlightGrid, row: &MissileRow, origin: [f32; 3], facing: [f32; 3], units: &[Target], budget: i32, radius: i64) -> Vec<ChainLeg> {
    let mut hp: Vec<i32> = units.iter().map(|u| u.hp).collect();
    let mut immune = vec![0u64; units.len()];
    let mut legs = Vec::new();
    let mut start = world_to_q16(origin[0], origin[2]);
    let mut dir_q12 = [(facing[0] as f64 * 4096.0).trunc() as i64, (facing[2] as f64 * 4096.0).trunc() as i64];
    let (mut anchor, mut dir) = (origin, facing);
    let (mut frame0, mut budget, mut index) = (0u64, budget, 0usize);
    loop {
        let c = fly(fg, row, start, dir_q12, units, &hp, &immune, frame0);
        let start_s = frame0 as f32 / HZ;
        let life_s = c.tick as f32 / HZ;
        let End::Unit(h) = c.end else {
            legs.push(ChainLeg { anchor, dir, start_s, life_s, hit: None, end: c.end });
            return legs;
        };
        let i = h.unit as usize;
        let at = frame0 + c.tick as u64;
        let hit = ChainHit { unit: i, id: units[i].id, index, at_s: at as f32 / HZ, contact_q16: c.pos_q16 };
        legs.push(ChainLeg { anchor, dir, start_s, life_s, hit: Some(hit), end: c.end });
        // hit function 12 (before the damage): next target around the missile cell.
        let next = if budget > 1 {
            let centre = cell_of(c.pos_q16);
            let cands: Vec<(usize, &Target)> = units.iter().enumerate().filter(|(j, u)| hp[*j] > 0 && in_aura_range(centre, u.cell(), radius)).collect();
            let refs: Vec<&Target> = cands.iter().map(|(_, u)| *u).collect();
            next_target(&refs, units[i].id).map(|k| cands[k].0)
        } else {
            None
        };
        // The hit itself: NextHit immunity, then 1 damage (AUTHORED amount).
        if row.next_hit {
            immune[i] = at + row.next_delay.max(0) as u64;
        }
        hp[i] -= 1;
        match next {
            Some(j) if j != i => {
                let from = cell_of(c.pos_q16).map(|v| fit_to_center(v << 16));
                let to = units[j].cell().map(|v| fit_to_center(v << 16));
                start = from;
                dir_q12 = aim_q12(from, to);
                anchor = [units[i].pos[0], origin[1], units[i].pos[2]];
                let (dx, dz) = (units[j].pos[0] - units[i].pos[0], units[j].pos[2] - units[i].pos[2]);
                let l = (dx * dx + dz * dz).sqrt();
                dir = if l > 1e-6 { [dx / l, 0.0, dz / l] } else { facing };
                frame0 = at;
                budget -= 1;
                index += 1;
            }
            _ => return legs,
        }
    }
}

/// The live moving life (s) of one Chain Lightning leg, shared by the leg's re-trace ([`ChainRun::frame`], set
/// every game frame) and its drawn missile ([`LiveLegMotion`]).
#[derive(Clone, Debug, Default)]
pub struct LiveLife(Arc<std::sync::atomic::AtomicU32>);
impl LiveLife {
    pub fn new(s: f32) -> Self {
        let l = Self::default();
        l.set(s);
        l
    }
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(std::sync::atomic::Ordering::Relaxed))
    }
    pub fn set(&self, s: f32) {
        self.0.store(s.to_bits(), std::sync::atomic::Ordering::Relaxed)
    }
}
impl PartialEq for LiveLife {
    fn eq(&self, o: &Self) -> bool {
        self.get() == o.get()
    }
}

/// Straight leg motion up to the leg's live moving life (the re-trace of every game frame), then at
/// rest. Its `live_range_s` (castapi EffectMotion, chainlive HOOK) gives cast the same life, so the
/// drawn missile ends at the contact that the re-trace finds.
#[derive(Clone, Debug)]
pub struct LiveLegMotion {
    pub dir: [f32; 3],
    pub speed: f32,
    pub life: LiveLife,
}
impl LiveLegMotion {
    fn now(&self) -> Straight {
        Straight { dir: self.dir, speed: self.speed, range_s: self.life.get() }
    }
}
impl EffectMotion for LiveLegMotion {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        self.now().path(t)
    }
    fn speed_at(&self, t: f32) -> f32 {
        self.now().speed_at(t)
    }
    fn live_range_s(&self) -> Option<f32> {
        Some(self.life.get())
    }
}

/// Off switch of the per-tick re-trace: `D2R_CHAIN_LIVE=0` traces each leg on the units of its start frame
/// only (the d2f1041b rule).
pub const CHAIN_LIVE_ENV: &str = "D2R_CHAIN_LIVE";
pub fn chain_live_on() -> bool {
    env_on(CHAIN_LIVE_ENV)
}

/// One leg started by [`ChainRun::frame`].
#[derive(Clone, Debug, PartialEq)]
pub struct LiveLeg {
    /// Leg number (0 = the first missile).
    pub index: usize,
    /// Display start and direction (client rule: the caster, else the previous hit unit toward the next target).
    pub anchor: [f32; 3],
    pub dir: [f32; 3],
    /// Moving time (s) traced at the leg start: contact tick / 25 (unit, wall) or the Range.
    pub life_s: f32,
    pub end: End,
    /// The moving time the re-trace keeps up to date while the leg flies (starts at `life_s`).
    pub live: LiveLife,
}

/// One hit dealt by [`ChainRun::frame`] at its contact frame.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveHit {
    pub id: u64,
    /// Hit number in the chain.
    pub index: usize,
    /// The unit's live floor position at the contact frame.
    pub pos: [f32; 3],
}

/// What one game frame of the chain produced.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChainStep {
    pub legs: Vec<LiveLeg>,
    pub hits: Vec<LiveHit>,
    pub done: bool,
}

/// One flying leg: its start and the units of every game frame since (`snaps[k]` = frame `start_frame + k`).
#[derive(Clone, Debug)]
struct Flight {
    start_frame: u32,
    start: [i64; 2],
    dir_q12: [i64; 2],
    snaps: Vec<Vec<Target>>,
    live: LiveLife,
}

#[derive(Clone, Debug)]
enum Pending {
    Release,
    Flight(Flight),
    Done,
}

/// Chain Lightning on the live registry, one 25 Hz game frame at a time (the chain_legs rules, see there):
/// - the first missile starts at `release_frame` from `origin` along `facing`;
/// - chainlive: every game frame the flying leg is traced again from its start. Tick k tests the units of
///   game frame `start + k` (SOURCE: the missile steps and tests the units on the entered cells every 25 Hz tick,
///   wiki Technical/Missile collision, MissMode.cpp `HandleMissileCollision`); ticks after the current frame
///   use the current units (a prediction, replaced as the frames arrive). HYPOTHESIS: the missile of frame f sees
///   the units as the registry shows them at that ticker frame (the order of the monster and missile updates
///   inside one game frame is not established). So a unit that walks into the leg is hit, a target that walks
///   away is missed, and a unit that died before the contact is no contact (the missile flies on);
/// - at the contact frame hit12 picks the next target among the units alive at that frame around the missile cell
///   (SOURCE), NextHit immunity, 1 damage, and the next leg starts at once from the contact cell centre toward the
///   target's cell centre.
/// Units' hit points: the registry value, lowered by the hits this chain dealt that the registry does not show yet.
/// `D2R_CHAIN_LIVE=0`: each leg uses the units of its start frame only, and a contact unit missing or dead at
/// the contact frame ends the chain (the d2f1041b rule).
pub struct ChainRun {
    row: MissileRow,
    budget: i32,
    radius: i64,
    origin: [f32; 3],
    facing: [f32; 3],
    release_frame: u32,
    live: bool,
    pending: Pending,
    hp0: std::collections::BTreeMap<u64, i32>,
    dealt: std::collections::BTreeMap<u64, i32>,
    immune: std::collections::BTreeMap<u64, u64>,
    legs: usize,
    hits: usize,
}

impl ChainRun {
    pub fn new(row: MissileRow, budget: i32, radius: i64, origin: [f32; 3], facing: [f32; 3], release_frame: u32) -> Self {
        Self::with_live(row, budget, radius, origin, facing, release_frame, chain_live_on())
    }
    /// [`new`](Self::new) with the re-trace switch given (tests).
    pub fn with_live(row: MissileRow, budget: i32, radius: i64, origin: [f32; 3], facing: [f32; 3], release_frame: u32, live: bool) -> Self {
        Self { row, budget, radius, origin, facing, release_frame, live, pending: Pending::Release, hp0: Default::default(), dealt: Default::default(), immune: Default::default(), legs: 0, hits: 0 }
    }
    pub fn hits(&self) -> usize {
        self.hits
    }
    fn hp_now(&self, u: &Target) -> i32 {
        let dealt = self.dealt.get(&u.id).copied().unwrap_or(0);
        // A connected unit's hp never shows this chain's hits (the server owns the damage): a
        // live one ([`CONNECTED_HP`]) stays a candidate, a kept dying one ([`KEPT_HP`]) takes one drawn hit.
        if connected_id(u.id) {
            return u.hp - dealt;
        }
        let h0 = self.hp0.get(&u.id).copied().unwrap_or(u.hp);
        u.hp.min(h0 - dealt)
    }
    fn seen(&mut self, units: &[Target]) {
        for u in units {
            self.hp0.entry(u.id).or_insert(u.hp);
        }
    }
    /// The leg traced from its start on the units of each tick's frame: the contact and the contact unit's id.
    fn retrace(&self, fg: &FlightGrid, fl: &Flight) -> (Contact, Option<u64>) {
        let msize = self.row.size.clamp(1, 3);
        let last = fl.snaps.len() - 1;
        let mut found: Vec<(u32, u32, u64)> = Vec::new();
        let mut probe = |q: UnitQuery| -> Option<UnitHit> {
            let units = &fl.snaps[(q.tick as usize).min(last)];
            let at = fl.start_frame as u64 + q.tick as u64;
            let cell = fg.cell_out(q.cell);
            let (i, u) = units.iter().enumerate().find(|(_, u)| self.hp_now(u) > 0 && self.immune.get(&u.id).copied().unwrap_or(0) <= at && footprints_touch(msize, cell, u.size, u.cell()))?;
            found.push((q.tick, i as u32, u.id));
            Some(UnitHit { cell: q.cell, unit: i as u32 })
        };
        let mut c = trace(&fg.grid, &self.row, fg.q16_in(fl.start), fl.dir_q12, UnknownPolicy::Block, Some(&mut probe));
        c.pos_q16 = fg.q16_out(c.pos_q16);
        let mut id = None;
        if let End::Unit(h) = &mut c.end {
            id = found.iter().rev().find(|(t, i, _)| *t == c.tick && *i == h.unit).map(|f| f.2);
            h.cell = fg.cell_out(h.cell);
        }
        (c, id)
    }
    fn start_leg(&mut self, fg: &FlightGrid, frame: u32, start: [i64; 2], dir_q12: [i64; 2], anchor: [f32; 3], dir: [f32; 3], units: &[Target], out: &mut ChainStep) {
        self.seen(units);
        let fl = Flight { start_frame: frame, start, dir_q12, snaps: vec![units.to_vec()], live: LiveLife::default() };
        let (c, _) = self.retrace(fg, &fl);
        let life_s = c.tick as f32 / HZ;
        fl.live.set(life_s);
        out.legs.push(LiveLeg { index: self.legs, anchor, dir, life_s, end: c.end, live: fl.live.clone() });
        self.legs += 1;
        self.pending = Pending::Flight(fl);
    }
    /// Game frame `frame` (from the cast start) with the units alive now (ascending id).
    pub fn frame(&mut self, fg: &FlightGrid, frame: u32, units: &[Target]) -> ChainStep {
        let mut out = ChainStep::default();
        loop {
            match std::mem::replace(&mut self.pending, Pending::Done) {
                Pending::Release if frame >= self.release_frame => {
                    let start = world_to_q16(self.origin[0], self.origin[2]);
                    let aim = [(self.facing[0] as f64 * 4096.0).trunc() as i64, (self.facing[2] as f64 * 4096.0).trunc() as i64];
                    self.start_leg(fg, frame, start, aim, self.origin, self.facing, units, &mut out);
                }
                Pending::Release => {
                    self.pending = Pending::Release;
                    return out;
                }
                Pending::Flight(mut fl) => {
                    if self.live {
                        self.seen(units);
                        while fl.start_frame as usize + fl.snaps.len() <= frame as usize {
                            fl.snaps.push(units.to_vec());
                        }
                    }
                    let (c, unit) = self.retrace(fg, &fl);
                    fl.live.set(c.tick as f32 / HZ);
                    let at = fl.start_frame + c.tick;
                    if at > frame {
                        self.pending = Pending::Flight(fl);
                        return out;
                    }
                    let (End::Unit(_), Some(unit)) = (&c.end, unit) else {
                        continue; // a wall or the Range end: the chain is over
                    };
                    let Some(i) = units.iter().position(|u| u.id == unit) else {
                        continue;
                    };
                    if self.hp_now(&units[i]) <= 0 {
                        continue;
                    }
                    // hit function 12 first (the hit unit still alive), on the units of this frame.
                    let next = if self.budget > 1 {
                        let centre = cell_of(c.pos_q16);
                        let alive: Vec<usize> = (0..units.len()).filter(|&j| self.hp_now(&units[j]) > 0 && in_aura_range(centre, units[j].cell(), self.radius)).collect();
                        let refs: Vec<&Target> = alive.iter().map(|&j| &units[j]).collect();
                        next_target(&refs, unit).map(|k| alive[k])
                    } else {
                        None
                    };
                    if self.row.next_hit {
                        self.immune.insert(unit, at as u64 + self.row.next_delay.max(0) as u64);
                    }
                    *self.dealt.entry(unit).or_insert(0) += 1;
                    out.hits.push(LiveHit { id: unit, index: self.hits, pos: units[i].pos });
                    self.hits += 1;
                    if let Some(j) = next.filter(|&j| j != i) {
                        let from = cell_of(c.pos_q16).map(|v| fit_to_center(v << 16));
                        let to = units[j].cell().map(|v| fit_to_center(v << 16));
                        let anchor = [units[i].pos[0], self.origin[1], units[i].pos[2]];
                        let (dx, dz) = (units[j].pos[0] - units[i].pos[0], units[j].pos[2] - units[i].pos[2]);
                        let l = (dx * dx + dz * dz).sqrt();
                        let dir = if l > 1e-6 { [dx / l, 0.0, dz / l] } else { self.facing };
                        self.budget -= 1;
                        self.start_leg(fg, at, from, aim_q12(from, to), anchor, dir, units, &mut out);
                    }
                }
                Pending::Done => {
                    out.done = true;
                    return out;
                }
            }
        }
    }
}

/// The program of an overlay definition `data/hd/overlays/common/<name>.json` (its VfxDefinitionComponent).
pub fn overlay_program(read: Read, name: &str) -> Result<String, String> {
    let path = format!("data/hd/overlays/common/{name}.json");
    let v = json_of(read, &path)?;
    v["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|e| e["components"].as_array().into_iter().flatten())
        .find(|c| c["type"] == "VfxDefinitionComponent")
        .and_then(|c| c["filename"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or(format!("{path}: no VfxDefinitionComponent filename"))
}

/// Overlay `lightning`: the target effect of Chain Lightning (client hit16 TgtOverlay) and Static Field.
pub const TARGET_OVERLAY: &str = "lightning";
/// AUTHORED: impact unit window = the approved impact capture length (120 frames at 60 fps); the program's own
/// streams end inside it (hardKillOnDestroy false).
pub const IMPACT_LIFE_S: f32 = 2.0;
/// Approved impact seeds: 0xC0FFEE00 through 0xC0FFEE03.
pub const IMPACT_SEED_BASE: u32 = 0xC0FF_EE00;

/// Native seed of hit `index`: 0xC0FFEE01 + index for the first three hits (three-target comparison). After
/// that, AUTHORED: the four approved seeds cycle.
pub fn impact_seed(index: usize) -> u32 {
    IMPACT_SEED_BASE + ((index + 1) % 4) as u32
}

/// The unit sub-plan of the target overlay program (packed and bound at viewer start; stationary host).
pub fn impact_plan(skill: u32, skill_name: &str, program: &str) -> MissilePlan {
    MissilePlan {
        skill,
        skill_name: skill_name.to_string(),
        creation: Creation::Single,
        missile: String::new(),
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames: IMPACT_LIFE_S * HZ,
        accel: 0,
        light: None,
        explosion: None,
        always_explode: false,
        entity: TARGET_OVERLAY.to_string(),
        program: program.to_string(),
        offset: [0.0; 3],
        programs: Vec::new(),
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    }
}

/// Program of the `lightning` overlay (overlays/common/lightning.json -> ShockhitSm), matched by path suffix.
pub const HIT_PROGRAM_SUFFIX: &str = "overlays/common/lightning/shockhitsm_overlay.particles";
/// Off switch of the hit update context (launcher pass-through, pack).
pub const HIT_CONTEXT_ENV: &str = "D2R_HIT_CONTEXT";

/// The lightning hit overlay defaults to the occupied update context. With `D2R_HIT_CONTEXT=0`,
/// the comparison reapplied the spawn pose on each update and stretched branch arcs to about twice
/// the approved height.
pub fn hit_context_on() -> bool {
    std::env::var(HIT_CONTEXT_ENV).map_or(true, |v| v.trim() != "0")
}

/// `program` is the lightning hit overlay (ShockhitSm).
pub fn is_hit_program(program: &str) -> bool {
    program.replace('\\', "/").to_ascii_lowercase().ends_with(HIT_PROGRAM_SUFFIX)
}

/// After `new_instance`, cast `fx_of_unit` applies the approved occupied update context only
/// to ShockhitSm (Chain Lightning, Thunder Storm strikes, Static Field targets and other hits using
/// this program). Outside layer initialization, masked local-to-world uses the owner transform instead
/// of the spawn payload, as observed with `D2R_DIAGNOSTIC_UPDATE_NO_PAYLOAD18`. The general default
/// is separate (`D2R_PVM_UPDATE_CONTEXT=all`). Newborn first updates count as occupied in the comparison
/// and here. Their native behavior remains UNRESOLVED.
pub fn hit_context(program: &str, inst: &mut d2r_particles::pvm::EffectInstance) -> bool {
    let on = is_hit_program(program) && hit_context_on();
    if on {
        inst.set_update_context(d2r_particles::pvm::UpdateContext::Update);
    }
    if is_hit_program(program) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            println!("906 hitfx lightning hit overlay (ShockhitSm) update context {}", if on { "ON: occupied context, outside init the masked local-to-world takes the owner transform (D2R_HIT_CONTEXT=0 off)" } else { "OFF (D2R_HIT_CONTEXT=0): no overlay-specific override" });
        });
    }
    on
}

/// Pack host of the target overlay: identity owner at the origin, effect.isRunning always true (the approved
/// impact capture: stationary identity host, no stop), with the hit update context (`hit_context`).
pub fn impact_pack_host() -> crate::prepared::packaging::SimulationHost {
    let sim = d2r_particles::pvm::InstanceConfig {
        seed: d2r_particles::pvm::SeedPolicy::Reference,
        slot_rule: d2r_particles::pvm::SlotRule::ReferenceAddsSlot,
        allow_reference_stubs: true,
        ..Default::default()
    };
    crate::prepared::packaging::SimulationHost(Arc::new(HitStill { still: super::blizzard::Still { sim }, context: hit_context_on() }))
}

/// `Still` plus the hit update context (the pack runs the same program path as the live instance).
#[derive(Clone, Debug)]
pub struct HitStill {
    pub still: super::blizzard::Still,
    pub context: bool,
}
impl crate::prepared::packaging::EffectSimulation for HitStill {
    fn instance(&self, program: Arc<d2r_particles::pvm::EffectProgram>) -> std::result::Result<d2r_particles::pvm::EffectInstance, String> {
        use crate::prepared::packaging::EffectSimulation as _;
        let mut inst = self.still.instance(program)?;
        if self.context {
            inst.set_update_context(d2r_particles::pvm::UpdateContext::Update);
        }
        Ok(inst)
    }
    fn before_frame(&self, inst: &mut d2r_particles::pvm::EffectInstance, frame: usize) {
        use crate::prepared::packaging::EffectSimulation as _;
        self.still.before_frame(inst, frame);
    }
    fn label(&self) -> String {
        use crate::prepared::packaging::EffectSimulation as _;
        format!("{}, hit update context {}", self.still.label(), if self.context { "on (hitfx)" } else { "off" })
    }
    fn complete_label(&self) -> bool {
        true // `still` and `context` are both in `label()`
    }
    // The same simulation under the native seed rule with this root word (the pack's
    // seed-variant sampling covers the impact overlays; was the static floor only).
    fn reseeded(&self, root_word: u32) -> Option<crate::prepared::packaging::SimulationHost> {
        let sim = d2r_particles::pvm::InstanceConfig { seed: d2r_particles::pvm::SeedPolicy::Native { root_word }, ..self.still.sim.clone() };
        Some(crate::prepared::packaging::SimulationHost(Arc::new(Self { still: super::blizzard::Still { sim }, context: self.context })))
    }
}

/// One target overlay instance on the floor under `pos`, `after_release_s` after the release.
pub fn impact_unit(program: &str, cast: &CastInput, pos: [f32; 3], after_release_s: f32, index: usize, label: &str) -> EffectUnit {
    EffectUnit {
        missile: None,
        program: program.to_string(),
        anchor: [pos[0], cast.origin[1], pos[2]],
        delay_s: cast.release.time.max(0.0) + after_release_s,
        life_s: IMPACT_LIFE_S,
        offset: [0.0; 3],
        track: None,
        missile_frames: None,
        motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }) as Arc<dyn EffectMotion>,
        running_for_life: false,
        hide_at_end: false,
        light: true,
        label: format!("{label} {index}"),
        host_ints: Vec::new(),
        seed: Some(impact_seed(index)),
        policies: Vec::new(),
        model_missile: false,
    }
}

/// Straight leg motion that stops at `life_s` (owner frozen at the contact).
pub fn leg_motion(dir: [f32; 3], speed: f32, life_s: f32) -> Arc<dyn EffectMotion> {
    Arc::new(Straight { dir, speed, range_s: life_s })
}

/// static: skills.txt 42 `aurafilter` 34691 = 0x8783 (installed table). SOURCE (D2MOO 2eef3a65 Skills.cpp
/// aura target filter): 0x1 players, 0x2 monsters, 0x80 attackable, 0x100 not in town, 0x200 line of sight,
/// 0x400 valid target, 0x8000 hostile. The native D2R filter takes the same branches for this mask.
pub const STATIC_AURA_FILTER: u32 = 0x8783;
/// The line-of-sight bit of the aura filter: `COLLISION_RayTrace(attacker room, attacker, target, 4)`.
pub const AURA_LOS_BIT: u32 = 0x200;
/// The ray mask of the aura filter (4 = `MISSILE_BARRIER`, d2r-game path / missile_collision).
pub const AURA_LOS_MASK: u16 = 0x4;
/// Static Field defaults to the Hell row of difficultylevels.txt.
pub const STATIC_DIFFICULTY: &str = "Hell";
/// Off switch of the Hell floor: D2R_STATIC_HELL=0 = the floor of the monster damage tables (Normal 0).
pub const STATIC_HELL_ENV: &str = "D2R_STATIC_HELL";
/// Off switch of the line-of-sight test: D2R_STATIC_LOS=0 = every unit in the radius is a target.
pub const STATIC_LOS_ENV: &str = "D2R_STATIC_LOS";
fn env_on(k: &str) -> bool {
    std::env::var(k).map_or(true, |v| v.trim() != "0")
}
pub fn static_hell_on() -> bool {
    env_on(STATIC_HELL_ENV)
}
pub fn static_los_on() -> bool {
    env_on(STATIC_LOS_ENV)
}

/// difficultylevels.txt `StaticFieldMin` of row `name` (installed: Normal 0, Nightmare 33, Hell 50).
pub fn static_field_min_of(difficultylevels: &[u8], name: &str) -> Result<i32, String> {
    let rows = cast::tsv_rows(difficultylevels);
    let r = rows.iter().find(|r| r.get("Name").is_some_and(|n| n.eq_ignore_ascii_case(name))).ok_or(format!("difficultylevels.txt has no row {name}"))?;
    cast::int(r, "StaticFieldMin").ok_or(format!("difficultylevels.txt {name}: no StaticFieldMin"))
}

/// PORT of `COLLISION_RayTrace` (D2MOO 2eef3a65 D2Common D2Collision.cpp 1295-1600, Bresenham over rooms) on the
/// viewer's one flattened grid: true = blocked (the filter drops the target). Cells from `from` to `to`
/// inclusive (sub-tiles, the `cell_of` frame; `fg.shift` maps them into the grid):
/// - the start cell must lie in a room (else blocked);
/// - same cell: blocked when its mask has `mask`;
/// - straight lines walk |delta| + 1 cells; otherwise the major axis steps every cell (dx == dy: x major) and the
///   deviation adds the minor delta, stepping the minor axis when it reaches the major delta; the walk ends
///   (clear) when the major coordinate reaches end + direction;
/// - a cell with `mask` set blocks.
/// HYPOTHESIS: a cell outside the grid or not `known` stands for "no room / not a game room" (blocked); the room
/// list walk itself has no counterpart in the flattened grid.
pub fn ray_blocked(fg: &FlightGrid, from: [i64; 2], to: [i64; 2], mask: u16) -> bool {
    let g = &fg.grid;
    let blocked = |x: i64, y: i64| -> bool {
        let (gx, gy) = (x + fg.shift[0], y + fg.shift[1]);
        if gx < 0 || gy < 0 || gx >= g.width as i64 || gy >= g.height as i64 {
            return true;
        }
        let i = gy as usize * g.width as usize + gx as usize;
        g.known.get(i).map_or(true, |k| *k == 0) || g.flags[i] & mask != 0
    };
    let (mut x, mut y) = (from[0], from[1]);
    let (xd, dx) = if to[0] - x < 0 { (-1, x - to[0]) } else { (1, to[0] - x) };
    let (yd, dy) = if to[1] - y < 0 { (-1, y - to[1]) } else { (1, to[1] - y) };
    if dx == 0 && dy == 0 {
        return blocked(x, y);
    }
    let mut dev = 0;
    if dx < dy {
        // y major (includes the vertical line: dx 0 never steps x)
        let stop = to[1] + yd;
        loop {
            if blocked(x, y) {
                return true;
            }
            y += yd;
            dev += dx;
            if dev >= dy {
                dev -= dy;
                x += xd;
            }
            if y == stop {
                return false;
            }
        }
    }
    // x major (the horizontal line and dx == dy)
    let stop = to[0] + xd;
    loop {
        if blocked(x, y) {
            return true;
        }
        x += xd;
        dev += dy;
        if dev >= dx {
            dev -= dx;
            y += yd;
        }
        if x == stop {
            return false;
        }
    }
}

/// What the Static Field callback does with one unit the aura filter let through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaticOutcome {
    /// Damage event: 25 % of the current life (monster `static_field_damage256`), overlay `lightning`.
    Hit,
    /// At or under the floor (`StaticFieldMin` % of max life): the callback returns 0, no damage event.
    Floor,
}

/// One Static Field target.
#[derive(Clone, Debug, PartialEq)]
pub struct StaticPick {
    pub id: u64,
    pub pos: [f32; 3],
    pub hp: i32,
    pub outcome: StaticOutcome,
}

/// SOURCE `SKILLS_AuraCallback_StaticField` (SkillSor.cpp 451-475) first tests, on whole hit points
/// (`STAT_HITPOINTS >> 8`): below 1 no hit; with `StaticFieldMin` != 0 (expansion game), hp <=
/// `CalculatePercentage(max life >> 8, StaticFieldMin, 100)` no hit.
pub fn static_gate(hp: i32, hp_max: i32, floor_pct: i32) -> Option<StaticOutcome> {
    if hp < 1 {
        return None;
    }
    if floor_pct != 0 && hp <= crate::map_units::apply_ratio(hp_max, floor_pct, 100) {
        return Some(StaticOutcome::Floor);
    }
    Some(StaticOutcome::Hit)
}

/// static: the units one Static Field cast reaches. SOURCE `SKILLS_SrvDo020_StaticField` ->
/// `SKILLS_IterateAuraTargets` around the caster (radius `range` sub-tiles, squared distance) with filter
/// [`STATIC_AURA_FILTER`]: live monsters (the registry holds hostile, attackable monsters only: HOST POLICY
/// for 0x1 / 0x80 / 0x400 / 0x8000; the viewer has no town flag for 0x100: UNRESOLVED, not tested) and, with
/// `los`, a clear [`ray_blocked`] line from the caster cell to the unit cell (0x200). Then the callback gate
/// ([`static_gate`]) with `floor_pct`. Ascending id (damage is independent per unit).
pub fn static_picks(units: &[crate::map_units::Unit], caster_cell: [i64; 2], range: i64, floor_pct: i32, los: Option<&FlightGrid>) -> Vec<StaticPick> {
    let mut v: Vec<StaticPick> = units
        .iter()
        .filter(|u| u.live())
        .filter_map(|u| {
            let cell = cell_of(world_to_q16(u.pos[0], u.pos[2]));
            if !in_aura_range(caster_cell, cell, range) {
                return None;
            }
            if los.is_some_and(|fg| ray_blocked(fg, caster_cell, cell, AURA_LOS_MASK)) {
                return None;
            }
            static_gate(u.hp, u.hp_max, floor_pct).map(|outcome| StaticPick { id: u.id, pos: u.pos, hp: u.hp, outcome })
        })
        .collect();
    v.sort_by_key(|p| p.id);
    v
}

/// Whether the registry deals a Static Field hit on a unit of `hp` whole points. With the damage tables the
/// registry computes the source damage (25 % of the current life, at most hp - 1, at least calc2 = 0, resist);
/// without them every hit is the AUTHORED 1, so the HP - 1 cap of the source skips a 1 hp unit (it would die).
pub fn static_deals(tables: bool, hp: i32) -> bool {
    tables || hp >= 2
}

/// static: one Static Field cast on `reg` at once (all picks in the same server frame, SOURCE: one
/// IterateAuraTargets pass in the do function). Returns the picks and each hit's result.
pub fn static_cast_on(reg: &mut crate::map_units::UnitRegistry, skill: &str, caster_cell: [i64; 2], range: i64, floor_pct: i32, los: Option<&FlightGrid>) -> Vec<(StaticPick, Option<crate::map_units::UnitHitResult>)> {
    let tables = reg.damage_tables().is_some();
    let picks = static_picks(reg.units(), caster_cell, range, floor_pct, los);
    picks
        .into_iter()
        .map(|p| {
            let r = (p.outcome == StaticOutcome::Hit && static_deals(tables, p.hp)).then(|| reg.damage(p.id, crate::map_units::SKILL_DAMAGE, skill, None));
            (p, r)
        })
        .collect()
}

/// Telekinesis target (`SUNIT_GetTargetUnit`): the unit under the cursor. HYPOTHESIS: the lowest-id live unit
/// whose footprint touches the cursor sub-tile (point cursor). It must lie within `range` sub-tiles of the
/// caster (skills.txt 43 aurarangecalc par1 = 25 as the reach: HYPOTHESIS).
pub fn telekinesis_target(units: &[Target], caster_cell: [i64; 2], cursor_cell: [i64; 2], range: i64) -> Option<usize> {
    units.iter().position(|u| u.hp >= 1 && footprints_touch(1, cursor_cell, u.size, u.cell()) && in_aura_range(caster_cell, u.cell(), range))
}

/// Thunder Storm 57 strike period at level 1 in 25 Hz game frames: the original period helper gives L1 = 110,
/// L20 = 41, L99 = 25 counter units (wiki Thunder Storm activation and circle).
/// Counter unit = one 25 Hz game frame: HYPOTHESIS. The phase: since stormclock the strikes stand on the game
/// counter ([`storm_next_event`], SOURCE); `D2R_STORM_CLOCK=0` keeps the former AUTHORED frames P, 2P, ...
/// after the cast ([`storm_strike_frame`]).
pub const STORM_PERIOD_L1: u32 = 110;

/// Thunder Storm strike target (SkillSor.cpp:944-1003 SrvDo029 -> FindNextAuraTarget, SOURCE): a live unit
/// within `radius` sub-tiles (Param7) of the caster's current cell, chosen by the same id rule as Chain
/// Lightning from the previous strike's target (`None` = the skill's param1 -1 after the cast). Unlike the
/// chain, the same unit may be struck again (the only unit in range).
pub fn storm_target(units: &[Target], caster_cell: [i64; 2], radius: i64, previous: Option<u64>) -> Option<usize> {
    let cands: Vec<usize> = (0..units.len()).filter(|&i| units[i].hp >= 1 && in_aura_range(caster_cell, units[i].cell(), radius)).collect();
    let refs: Vec<&Target> = cands.iter().map(|&i| &units[i]).collect();
    next_target(&refs, previous.unwrap_or(u64::MAX)).map(|k| cands[k])
}

/// Thunder Storm: is game frame `frame` (0 = the cast frame) a strike frame while the state of
/// `duration` frames (auralencalc) lasts?
pub fn storm_strike_frame(frame: u32, period: u32, duration: u32) -> bool {
    period > 0 && frame > 0 && frame < duration && frame % period == 0
}

/// stormclock off switch: `D2R_STORM_CLOCK=0` keeps the former AUTHORED clock (state from the cast start,
/// strikes P, 2P, ... frames after it, a recast restarts both).
pub const STORM_CLOCK_ENV: &str = "D2R_STORM_CLOCK";

/// The classic periodic clock is on (default).
pub fn storm_clock_on() -> bool {
    std::env::var(STORM_CLOCK_ENV).map_or(true, |v| v != "0")
}

/// The next periodic skill event after game counter `now` (SOURCE: D2MOO 2eef3a65 Skills.cpp
/// `SKILL_ComputePeriodicRate`: the perdelay at least 5, then `(now + d - 1) / d * d + 1`). The native D2R period
/// helper takes the same form and gives next 1 at now 0 and 1101 at now 1000 for level 1. So the strikes stand on the game counter, not after the
/// cast.
pub fn storm_next_event(now: u64, period: u32) -> u64 {
    let d = period.max(5) as u64;
    (now + d - 1) / d * d + 1
}

/// The running Thunder Storm state on the game counter: state 38's expiry frame and the next
/// periodic skill event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StormClock {
    pub expire: u64,
    pub next: u64,
}

/// What one game frame of a Thunder Storm cast does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StormStep {
    /// Nothing this frame.
    Wait,
    /// The state is set or its expiry refreshed (SrvDo029 activation / refresh branch, no strike).
    Refresh,
    /// SrvDo029 strike branch.
    Strike,
    /// The state has ended (or was never set): the cast is over.
    Ended,
}

/// One Thunder Storm cast on the game counter. SOURCE (D2MOO 2eef3a65):
/// - SkillSor.cpp 227-243 `SrvSt13` at the cast start: skill param1 = -1 (the strike target cycle restarts),
///   param2 = 1 (the next SrvDo029 call sets the state).
/// - SkillSor.cpp 944-1003 `SrvDo029`: without the state, or with param2 set, it applies the state (no strike);
///   otherwise it strikes; then param2 = 0. The native D2R handler takes the same two branches (wiki 057 "Server
///   activation and periodic branches", native-instruction test).
/// - Skills.cpp `SKILLS_ApplyStateEffect`: a running state of the same skill and level only gets the new expiry
///   now + duration (`STATLIST_SetExpireFrame`).
/// - Skills.cpp `SKILLS_ExecuteUsedSkill`: the do frame runs SrvDo029 and then `SKILLS_SchedulePeriodicSkill`
///   (the skill's periodic event is deleted and set again at [`storm_next_event`]).
/// - Skills.cpp `SKILLS_EventCallback_PeriodicSkillAura`: a periodic event with the state on runs SrvDo029 and
///   schedules the next one; without the state it ends.
/// So a recast neither strikes nor shifts the strike grid; it refreshes the expiry at its do frame. A periodic
/// event inside the recast's windup (param2 still set) refreshes instead of striking, and then the do frame
/// strikes. HYPOTHESIS: in one game frame the state removal comes before a periodic event, and the do frame before
/// an old periodic event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StormCast {
    /// Cast-relative game frame of SrvDo029 (the release, `casteronly::release_frame`).
    pub do_frame: u32,
    /// Skill param2 (set by SrvSt13 at the cast start).
    pub pending: bool,
    /// The state of an earlier cast still running, or this cast's state.
    pub clock: Option<StormClock>,
}

impl StormCast {
    pub fn new(do_frame: u32, carried: Option<StormClock>) -> Self {
        Self { do_frame, pending: true, clock: carried }
    }

    /// Cast-relative game frame `frame` at game counter `now`, for a state of `duration` frames and a strike
    /// period of `period` frames.
    pub fn step(&mut self, frame: u32, now: u64, duration: u32, period: u32) -> StormStep {
        if self.clock.is_some_and(|c| now >= c.expire) {
            self.clock = None;
        }
        if frame == self.do_frame {
            let strike = self.clock.is_some() && !self.pending;
            let expire = match self.clock {
                Some(c) if strike => c.expire,
                _ => now + duration as u64,
            };
            self.pending = false;
            self.clock = Some(StormClock { expire, next: storm_next_event(now, period) });
            return if strike { StormStep::Strike } else { StormStep::Refresh };
        }
        let pending = self.pending;
        let Some(c) = self.clock.as_mut() else {
            return if frame > self.do_frame { StormStep::Ended } else { StormStep::Wait };
        };
        if now < c.next {
            return StormStep::Wait;
        }
        c.next = storm_next_event(now, period);
        if pending {
            c.expire = now + duration as u64;
            self.pending = false;
            StormStep::Refresh
        } else {
            StormStep::Strike
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One hit path per skill in any merge order: every skill this module owns is skipped by hitend, and Charged
    /// Bolt 38 is solved here exactly when hitend skips it.
    #[test]
    fn one_hit_path_per_skill() {
        use super::super::super::hitend::OWNED_ELSEWHERE;
        assert!(OWNED_SKILLS.iter().all(|s| OWNED_ELSEWHERE.contains(s)));
        assert_eq!(charged_owned_here(), OWNED_ELSEWHERE.contains(&38));
        assert!(!OWNED_SKILLS.contains(&38));
    }

    fn unit(id: u64, x: f32, z: f32) -> Target {
        Target { id, pos: [x, 0.0, z], size: 2, hp: 1 }
    }
    fn chain_row() -> MissileRow {
        // missiles.txt chainlightning (installed values used by the port: Vel 30, Range 25, Size 2, CollideType 3,
        // CollideKill, LastCollide, NextHit, NextDelay 4).
        let t = d2r_game::skills::Tsv::parse(b"Missile\t*ID\tVel\tMaxVel\tAccel\tRange\tActivate\tCollideType\tCollideKill\tCollideFriend\tLastCollide\tCollision\tClientCol\tSize\tNextHit\tNextDelay\tpSrvDoFunc\tpSrvHitFunc\nchainlightning\t93\t30\t0\t0\t25\t0\t3\t1\t0\t1\t0\t0\t2\t1\t4\t1\t12\n");
        MissileRow::find(&t, "chainlightning").unwrap()
    }

    /// Connected server monsters are chain targets. A GPU run using only the empty monster
    /// registry reported zero live units and zero hits beside a living target.
    #[test]
    fn connected_targets_jump_in_server_guid_order() {
        use crate::map_external_units::{ExternalUnit, ExternalUnits, EXTERNAL_BIT};
        use crate::map_units::UnitMode;
        use crate::world_frame::server_key;
        let ext = |x: f32, z: f32, mode| ExternalUnit { monstats: "zombie1".into(), pos: [x, 0.0, z], facing: Some(0.0), mode, clip_t: 0.0, life: 1.0, rh: None, sh: None, ghostly_mode: None, parts: None, color_shift: None };
        let mut store = ExternalUnits::default();
        // Server ids 40 (on the aim line), 12 and 41 near it; 30 is dying; 50 is not published (a pet).
        store.set(server_key(1, 40).unwrap(), ext(1.0, 21.0, UnitMode::Neutral));
        store.set(server_key(3, 12).unwrap(), ext(21.0, 21.0, UnitMode::Walk));
        store.set(server_key(1, 41).unwrap(), ext(21.0, 41.0, UnitMode::Neutral));
        store.set(server_key(1, 30).unwrap(), ext(11.0, 21.0, UnitMode::Death));
        store.set(server_key(1, 50).unwrap(), ext(1.0, 11.0, UnitMode::Neutral));
        let published = [(server_key(1, 40).unwrap(), 2), (server_key(3, 12).unwrap(), 2), (server_key(1, 41).unwrap(), 9), (server_key(1, 30).unwrap(), 2)];
        let units = connected_targets(&published, &store);
        // Ascending GUID (the spawn generation does not reorder), the dying unit left out, size clamped to 1..=3.
        assert_eq!(units.iter().map(|u| u.id & !EXTERNAL_BIT).collect::<Vec<_>>(), vec![12, 40, 41]);
        assert!(units.iter().all(|u| connected_id(u.id) && u.hp == CONNECTED_HP));
        assert_eq!(units[2].size, 3);
        let row = chain_row();
        let origin = [1.0, 0.0, 1.0];
        let fg = FlightGrid::new(None, cell_of(world_to_q16(origin[0], origin[2])), 200);
        let mut run = ChainRun::with_live(row, 5, 20, origin, [0.0, 0.0, 1.0], 8, true);
        let (legs, hits) = run_live(&mut run, &fg, |_| units.clone());
        // 40 first (on the line), then the smallest GUID above it (41), then wrap to 12, then 40 again (alive: the
        // server owns its death), budget 5 = five hits.
        assert_eq!(hits.iter().map(|(_, h)| h.id & !EXTERNAL_BIT).collect::<Vec<_>>(), vec![40, 41, 12, 40, 41]);
        assert_eq!(legs.len(), 5);
    }

    /// Only press-set units that the server's DEATH / DEAD reached
    /// since are kept; a live one stays a live target, a removed one and a unit dead before the press are left out.
    #[test]
    fn kept_targets_are_the_press_set_units_now_dying() {
        use crate::map_external_units::{ExternalUnit, ExternalUnits, EXTERNAL_BIT};
        use crate::map_units::UnitMode;
        use crate::world_frame::server_key;
        let ext = |x: f32, mode| ExternalUnit { monstats: "zombie1".into(), pos: [x, 0.0, 5.0], facing: Some(0.0), mode, clip_t: 0.0, life: 1.0, rh: None, sh: None, ghostly_mode: None, parts: None, color_shift: None };
        let k = |id| server_key(1, id).unwrap();
        let mut store = ExternalUnits::default();
        store.set(k(10), ext(1.0, UnitMode::Neutral)); // alive: a live target
        store.set(k(11), ext(2.0, UnitMode::Death)); // killed after the press: kept
        store.set(k(12), ext(3.0, UnitMode::Dead)); // dead after the press: kept
        store.set(k(14), ext(5.0, UnitMode::Death)); // dying, but not in the press set: left out
        // 13 was in the press set and the store removed it: left out.
        let press = [(k(10), 2), (k(11), 9), (k(12), 1), (k(13), 2)];
        let published = [(k(10), 2)];
        let all = external_targets(&published, &press, &store);
        assert_eq!(all.iter().map(|u| (u.id & !EXTERNAL_BIT, u.hp, u.size)).collect::<Vec<_>>(), vec![(10, CONNECTED_HP, 2), (11, KEPT_HP, 3), (12, KEPT_HP, 1)]);
        assert_eq!(all[1].pos, [2.0, 0.0, 5.0], "drawn where the store shows the dying unit");
        // No press set: the live targets alone (the sorc-skills2 rule).
        assert_eq!(external_targets(&published, &[], &store).len(), 1);
    }

    /// In the observed GPU case, the server
    /// kills the first target (17, on the aim line) before the drawn leg scans its candidates, and kills 18 in its
    /// chain before our leg reaches it. Before: 17 dropped out, the first leg flew past it (no hit on 17). Now 17 and
    /// 18 stay drawn candidates for one hit each; the chain jumps on in server GUID order through the group.
    #[test]
    fn kept_units_carry_the_chain_through_the_server_kills() {
        use crate::map_external_units::{ExternalUnit, ExternalUnits, EXTERNAL_BIT};
        use crate::map_units::UnitMode;
        use crate::world_frame::server_key;
        let k = |id| server_key(1, id).unwrap();
        // (server id, world x, world z, first frame of the server's DEATH)
        // Sub-tiles: 17 (0, 3) on the aim line, the group 16 (-6, 10), 18 (6, 8), 19 (6, 14), 20 (0, 16): every pair
        // within the radius 20, no unit on another leg's line.
        let units = [(17u32, 1.0f32, 7.0f32, Some(5u32)), (16, -11.0, 21.0, None), (18, 13.0, 17.0, Some(7)), (19, 13.0, 29.0, None), (20, 1.0, 33.0, None)];
        let at = |f: u32, press: &[(u64, u8)]| {
            let mut store = ExternalUnits::default();
            let mut published = Vec::new();
            for &(id, x, z, death) in &units {
                let dying = death.is_some_and(|d| f >= d);
                let mode = if dying { UnitMode::Death } else { UnitMode::Neutral };
                store.set(k(id), ExternalUnit { monstats: "zombie1".into(), pos: [x, 0.0, z], facing: Some(0.0), mode, clip_t: 0.0, life: 1.0, rh: None, sh: None, ghostly_mode: None, parts: None, color_shift: None });
                if !dying {
                    published.push((k(id), 2u8)); // the client publishes the living monsters only
                }
            }
            external_targets(&published, press, &store)
        };
        let press: Vec<(u64, u8)> = units.iter().map(|u| (k(u.0), 2)).collect();
        let row = chain_row();
        let origin = [1.0, 0.0, 1.0];
        let fg = FlightGrid::new(None, cell_of(world_to_q16(origin[0], origin[2])), 200);
        let ids = |hits: &[(u32, LiveHit)]| hits.iter().map(|(_, h)| h.id & !EXTERNAL_BIT).collect::<Vec<_>>();
        // Before (no press set): 17 is dying when leg 0 starts at the release frame 5, the leg flies past it.
        let mut before = ChainRun::with_live(row.clone(), 9, 20, origin, [0.0, 0.0, 1.0], 5, true);
        let (_, hits) = run_live(&mut before, &fg, |f| at(f, &[]));
        assert!(!ids(&hits).contains(&17), "{:?}", ids(&hits));
        // Now: 17 first, then the smallest GUID above (18, dying, kept), 19, 20, wrap to 16; then 19 again (alive;
        // 17 and 18 had their one drawn hit).
        let mut now = ChainRun::with_live(row, 9, 20, origin, [0.0, 0.0, 1.0], 5, true);
        let (legs, hits) = run_live(&mut now, &fg, |f| at(f, &press));
        let got = ids(&hits);
        assert_eq!(got[..6], [17, 18, 19, 20, 16, 19], "{got:?}");
        assert_eq!(got.iter().filter(|&&i| i == 17).count(), 1, "{got:?}");
        assert_eq!(got.iter().filter(|&&i| i == 18).count(), 1, "{got:?}");
        assert_eq!(got.len(), 9, "budget 9: {got:?}");
        assert_eq!(hits[0].1.pos, [1.0, 0.0, 7.0], "the first impact on the killed target");
        // Leg 1 is drawn from the killed first target toward 18.
        assert_eq!(legs[1].1.anchor, [1.0, 0.0, 7.0]);
    }

    #[test]
    fn next_target_rule_of_the_source() {
        let us: Vec<Target> = [7, 3, 9, 5].iter().map(|&i| unit(i, 0.0, 0.0)).collect();
        let r: Vec<&Target> = us.iter().collect();
        // above 5: smallest above = 7
        assert_eq!(r[next_target(&r, 5).unwrap()].id, 7);
        // above 9: none, wrap to the smallest at or below = 3
        assert_eq!(r[next_target(&r, 9).unwrap()].id, 3);
        // single candidate = the previous unit itself: returned (the caller stops on equality)
        let one = [unit(4, 0.0, 0.0)];
        let r1: Vec<&Target> = one.iter().collect();
        assert_eq!(next_target(&r1, 4), Some(0));
        assert_eq!(next_target(&[], 4), None);
    }

    #[test]
    fn aura_range_is_squared_subtiles() {
        assert!(in_aura_range([0, 0], [12, 16], 20));
        assert!(!in_aura_range([0, 0], [12, 17], 20));
    }

    #[test]
    fn three_targets_in_a_row_chain_and_stop() {
        // Caster at world (1, 1) facing +Z; three 1 hp units 20 HD (10 sub-tiles) apart in a line, then two to the side.
        let row = chain_row();
        let origin = [1.0, 0.0, 1.0];
        let us = vec![unit(1, 1.0, 21.0), unit(2, 21.0, 21.0), unit(3, 21.0, 41.0)];
        let fg = FlightGrid::new(None, cell_of(world_to_q16(origin[0], origin[2])), 200);
        let legs = chain_legs(&fg, &row, origin, [0.0, 0.0, 1.0], &us, 5, 20);
        let hits: Vec<u64> = legs.iter().filter_map(|l| l.hit.as_ref().map(|h| h.id)).collect();
        // 1 first (on the aim line), then id order 2, 3; after 3 every other unit is dead: no candidate but 3
        // itself -> equality stop.
        assert_eq!(hits, vec![1, 2, 3]);
        assert_eq!(legs.len(), 3);
        // Contact times rise; each later leg starts at the previous contact.
        for w in legs.windows(2) {
            let (a, b) = (w[0].hit.as_ref().unwrap(), w[1].hit.as_ref().unwrap());
            assert!(b.at_s > a.at_s);
            assert!((w[1].start_s - a.at_s).abs() < 1e-6);
        }
        // Display: the second leg starts at unit 1 and heads +X toward unit 2.
        assert_eq!(legs[1].anchor, [1.0, 0.0, 21.0]);
        assert!((legs[1].dir[0] - 1.0).abs() < 1e-6);
        // First contact: the plus footprint (size 2) vs a size-2 unit touches within 2 sub-tiles (Manhattan), so
        // at about 8-9 sub-tiles = 6 ticks at 1.40625 sub-tiles per tick.
        let h0 = legs[0].hit.as_ref().unwrap();
        assert!((5..=7).contains(&(((h0.at_s * 25.0).round()) as i32)), "{}", h0.at_s);
    }

    #[test]
    fn budget_limits_the_hits_and_dead_units_are_skipped() {
        let row = chain_row();
        let origin = [1.0, 0.0, 1.0];
        // Eight units in a ring 8 sub-tiles around (1, 31) world; the first missile hits the nearest on the aim.
        let mut us = vec![unit(1, 1.0, 21.0)];
        for k in 0..7u64 {
            let a = k as f32 * 0.8;
            us.push(unit(10 + k, 1.0 + 16.0 * a.sin(), 37.0 + 16.0 * a.cos()));
        }
        let fg = FlightGrid::new(None, cell_of(world_to_q16(origin[0], origin[2])), 200);
        let legs = chain_legs(&fg, &row, origin, [0.0, 0.0, 1.0], &us, 5, 20);
        let hits: Vec<u64> = legs.iter().filter_map(|l| l.hit.as_ref().map(|h| h.id)).collect();
        // Level 1 budget 5: at most 5 hits, every hit a different 1 hp unit.
        assert!(hits.len() <= 5 && !hits.is_empty(), "{hits:?}");
        let mut d = hits.clone();
        d.sort_unstable();
        d.dedup();
        assert_eq!(d.len(), hits.len(), "{hits:?}");
        assert_eq!(hits[0], 1);
    }

    /// Runs the live chain frame by frame; `units_at(frame)` gives the registry of that frame.
    fn run_live(run: &mut ChainRun, fg: &FlightGrid, units_at: impl Fn(u32) -> Vec<Target>) -> (Vec<(u32, LiveLeg)>, Vec<(u32, LiveHit)>) {
        let (mut legs, mut hits) = (Vec::new(), Vec::new());
        for f in 1..400u32 {
            let s = run.frame(fg, f, &units_at(f));
            legs.extend(s.legs.into_iter().map(|l| (f, l)));
            hits.extend(s.hits.into_iter().map(|h| (f, h)));
            if s.done {
                break;
            }
        }
        (legs, hits)
    }

    #[test]
    fn live_chain_on_standing_units_equals_the_snapshot_chain() {
        let row = chain_row();
        let origin = [1.0, 0.0, 1.0];
        let us = vec![unit(1, 1.0, 21.0), unit(2, 21.0, 21.0), unit(3, 21.0, 41.0)];
        let fg = FlightGrid::new(None, cell_of(world_to_q16(origin[0], origin[2])), 200);
        let snap = chain_legs(&fg, &row, origin, [0.0, 0.0, 1.0], &us, 5, 20);
        let mut run = ChainRun::new(row.clone(), 5, 20, origin, [0.0, 0.0, 1.0], 8);
        let (legs, hits) = run_live(&mut run, &fg, |_| us.clone());
        assert_eq!(hits.iter().map(|(_, h)| h.id).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(legs.len(), snap.len());
        for ((f, l), s) in legs.iter().zip(&snap) {
            // Same leg: start frame = release frame + the snapshot start, same life, anchor, direction.
            assert_eq!(*f, 8 + (s.start_s * 25.0).round() as u32);
            assert!((l.life_s - s.life_s).abs() < 1e-6);
            assert_eq!((l.anchor, l.dir), (s.anchor, s.dir));
        }
        for ((f, _), s) in hits.iter().zip(snap.iter().filter_map(|l| l.hit.as_ref())) {
            assert_eq!(*f, 8 + (s.at_s * 25.0).round() as u32);
        }
        assert_eq!(run.hits(), 3);
    }

    #[test]
    fn live_chain_follows_the_registry_of_each_frame() {
        let row = chain_row();
        let origin = [1.0, 0.0, 1.0];
        let fg = FlightGrid::new(None, cell_of(world_to_q16(origin[0], origin[2])), 200);
        // Unit 1 on the aim line; unit 2 starts far away (out of the radius 20) and walks next to unit 1 before the
        // first contact: the hit function picks it from the units of the hit frame.
        let mut run = ChainRun::new(row.clone(), 5, 20, origin, [0.0, 0.0, 1.0], 8);
        let (_, hits) = run_live(&mut run, &fg, |f| vec![unit(1, 1.0, 21.0), if f < 10 { unit(2, 121.0, 21.0) } else { unit(2, 21.0, 21.0) }]);
        assert_eq!(hits.iter().map(|(_, h)| h.id).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(hits[1].1.pos, [21.0, 0.0, 21.0]);
        // The target dies (another skill) before the contact: no hit, the chain ends.
        let mut run = ChainRun::new(row.clone(), 5, 20, origin, [0.0, 0.0, 1.0], 8);
        let (legs, hits) = run_live(&mut run, &fg, |f| if f < 10 { vec![unit(1, 1.0, 21.0)] } else { Vec::new() });
        assert_eq!(legs.len(), 1);
        assert!(hits.is_empty());
        // A unit that the chain already hit is not hit again while the registry still shows its old hp.
        let mut run = ChainRun::new(row, 5, 20, origin, [0.0, 0.0, 1.0], 8);
        let (_, hits) = run_live(&mut run, &fg, |_| vec![unit(1, 1.0, 21.0), unit(2, 21.0, 21.0)]);
        assert_eq!(hits.iter().map(|(_, h)| h.id).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn walking_units_meet_the_leg_tick_by_tick() {
        let row = chain_row();
        let origin = [1.0, 0.0, 1.0];
        let fg = FlightGrid::new(None, cell_of(world_to_q16(origin[0], origin[2])), 200);
        // Unit 1 stands far on the aim line; unit 2 walks onto the line in front of it at frame 10, after the
        // first leg started (release frame 8).
        let at = |f: u32| vec![unit(1, 1.0, 41.0), if f < 10 { unit(2, 21.0, 11.0) } else { unit(2, 1.0, 11.0) }];
        let mut on = ChainRun::with_live(row.clone(), 5, 20, origin, [0.0, 0.0, 1.0], 8, true);
        let (legs, hits) = run_live(&mut on, &fg, at);
        assert_eq!(hits.iter().map(|(_, h)| h.id).collect::<Vec<_>>(), vec![2, 1]);
        // The first leg was traced to unit 1 at its start; the re-trace cut it at unit 2.
        let first = &legs[0].1;
        assert!(first.live.get() < first.life_s, "{} {}", first.live.get(), first.life_s);
        assert_eq!(legs[1].0, hits[0].0);
        assert!((8.0 + first.live.get() * 25.0 - hits[0].0 as f32).abs() < 1e-4);
        // The start-frame rule (D2R_CHAIN_LIVE=0): unit 2 is not seen by the leg, unit 1 is hit first.
        let mut off = ChainRun::with_live(row.clone(), 5, 20, origin, [0.0, 0.0, 1.0], 8, false);
        let (_, hits) = run_live(&mut off, &fg, at);
        assert_eq!(hits.iter().map(|(_, h)| h.id).collect::<Vec<_>>(), vec![1, 2]);
        // The target walks off the line before the contact: no hit, the leg flies its Range (25 frames = 1 s).
        let away = |f: u32| vec![if f < 10 { unit(1, 1.0, 21.0) } else { unit(1, 41.0, 21.0) }];
        let mut on = ChainRun::with_live(row.clone(), 5, 20, origin, [0.0, 0.0, 1.0], 8, true);
        let (legs, hits) = run_live(&mut on, &fg, away);
        assert!(hits.is_empty());
        assert_eq!(legs.len(), 1);
        assert!(legs[0].1.life_s < 1.0);
        assert_eq!(legs[0].1.live.get(), 1.0);
        // The drawn motion follows the live life.
        let m = LiveLegMotion { dir: [0.0, 0.0, 1.0], speed: 10.0, life: legs[0].1.live.clone() };
        assert_eq!(m.live_range_s(), Some(1.0));
        assert_eq!(m.path(2.0).0, [0.0, 0.0, 10.0]);
        // The start-frame rule hits the unit where it stands at the contact frame (the d2f1041b behaviour).
        let mut off = ChainRun::with_live(row, 5, 20, origin, [0.0, 0.0, 1.0], 8, false);
        let (_, hits) = run_live(&mut off, &fg, away);
        assert_eq!(hits.iter().map(|(_, h)| h.id).collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn no_unit_on_the_line_flies_the_range() {
        let row = chain_row();
        let origin = [1.0, 0.0, 1.0];
        let us = vec![unit(1, 60.0, 1.0)];
        let fg = FlightGrid::new(None, cell_of(world_to_q16(origin[0], origin[2])), 200);
        let legs = chain_legs(&fg, &row, origin, [0.0, 0.0, 1.0], &us, 5, 20);
        assert_eq!(legs.len(), 1);
        assert!(legs[0].hit.is_none());
        assert_eq!(legs[0].life_s, 1.0);
    }

    /// A local monster registry (public API only) with cows of `hp` at the given floor positions and, with
    /// `tables`, the installed Static Field damage columns (skills.txt 42: EType ltng, calc1 par4, calc2 par3,
    /// Param3 0, Param4 25, HitShift 8) at the Normal floor 0 that monster reads.
    fn cows(tables: bool, hp: i32, at: &[(f32, f32)]) -> (crate::map_units::UnitRegistry, Vec<u64>) {
        use crate::map_units::*;
        let mut reg = UnitRegistry::new();
        let kind = reg.add_kind(UnitKind { hp_range: [hp, hp], ..UnitKind::hell_bovine() });
        if tables {
            let row = SkillDamageRow { skill: "Static Field".into(), etype: "ltng".into(), hit_shift: 8, calc: ["par4".into(), "par3".into()], params: [5, 1, 0, 25, 0, 0, 0, 0], ..Default::default() };
            reg.set_damage_tables(Some(DamageTables { level: 1, skills: vec![row], missiles: Vec::new(), static_field_min: 0 }), D2Seed::for_unit(1, 1));
        }
        let ids = at.iter().map(|&(x, z)| reg.spawn(kind, [x, 0.0, z], 0.0)).collect();
        (reg, ids)
    }
    fn hp_of(reg: &crate::map_units::UnitRegistry, id: u64) -> i32 {
        reg.unit(id).unwrap().hp
    }

    #[test]
    fn hell_floor_and_ray_trace_read_the_tables_and_the_source_walk() {
        let dl = b"Name\tResistPenalty\tStaticFieldMin\nNormal\t0\t0\nNightmare\t-40\t33\nHell\t-100\t50\n";
        assert_eq!(static_field_min_of(dl, STATIC_DIFFICULTY), Ok(50));
        assert_eq!(static_field_min_of(dl, "Normal"), Ok(0));
        assert!(static_field_min_of(dl, "Torment").is_err());
        assert_eq!(STATIC_AURA_FILTER, 34691);
        assert!(STATIC_AURA_FILTER & AURA_LOS_BIT != 0);
        // Open 21 x 21 grid around (0, 0); a missile barrier wall on x = 3 for y = -2 ..= 2.
        let mut fg = FlightGrid::new(None, [0, 0], 10);
        let mut g = (*fg.grid).clone();
        for y in -2..=2 {
            assert!(g.or_bits(3 + fg.shift[0], y + fg.shift[1], AURA_LOS_MASK));
        }
        g.or_bits(-3 + fg.shift[0], fg.shift[1], 0x1); // a walk-only wall bit does not block the ray (mask 4)
        fg.grid = Arc::new(g);
        let c = [0, 0];
        assert!(!ray_blocked(&fg, c, c, 4));
        assert!(ray_blocked(&fg, c, [5, 0], 4)); // through the wall
        assert!(ray_blocked(&fg, c, [3, 0], 4)); // the end cell is tested
        assert!(!ray_blocked(&fg, c, [2, 0], 4));
        assert!(!ray_blocked(&fg, c, [-5, 0], 4));
        assert!(!ray_blocked(&fg, c, [0, 5], 4) && !ray_blocked(&fg, c, [0, -5], 4));
        assert!(ray_blocked(&fg, c, [5, 2], 4)); // x major, crosses x = 3 at y 1
        assert!(!ray_blocked(&fg, c, [5, 5], 4)); // dx == dy: (3, 3) is open
        assert!(ray_blocked(&fg, c, [4, 4], 4) == false && ray_blocked(&fg, [4, 2], [2, 2], 4));
        // y major: from (0, 0) to (4, 8): x steps when the deviation reaches 8; x = 3 is reached at y 6 (open).
        assert!(!ray_blocked(&fg, c, [4, 8], 4));
        // Outside the grid (no room): blocked (HYPOTHESIS).
        assert!(ray_blocked(&fg, c, [12, 0], 4));
        // Unknown cell: blocked (HYPOTHESIS).
        let mut g = (*fg.grid).clone();
        g.known[(fg.shift[1]) as usize * g.width as usize + (fg.shift[0] - 1) as usize] = 0;
        fg.grid = Arc::new(g);
        assert!(ray_blocked(&fg, c, [-4, 0], 4));
    }

    /// With cows inside and outside the radius, one Static Field cast hits every cow in range
    /// with line of sight for the source damage.
    #[test]
    fn static_field_hits_every_cow_in_the_radius_in_one_cast() {
        // Caster at cell (0, 0). Cows at cells (2, 0), (0, 4), (-3, -4) [d2 = 25: on the radius 5], (4, 3) [d2 = 25],
        // (6, 0) [out], (0, -9) [out], (-4, 0) behind a barrier at x = -2.
        let w = |c: i64| c as f32 * 2.0 + 1.0;
        let cells = [(2, 0), (0, 4), (-3, -4), (4, 3), (6, 0), (0, -9), (-4, 0)];
        let at: Vec<(f32, f32)> = cells.iter().map(|&(x, z)| (w(x), w(z))).collect();
        let (mut reg, ids) = cows(true, 1000, &at);
        for (id, &(x, z)) in ids.iter().zip(&cells) {
            assert_eq!(cell_of(world_to_q16(reg.unit(*id).unwrap().pos[0], reg.unit(*id).unwrap().pos[2])), [x, z]);
        }
        let mut fg = FlightGrid::new(None, [0, 0], 20);
        let mut g = (*fg.grid).clone();
        for y in -1..=1 {
            g.or_bits(-2 + fg.shift[0], y + fg.shift[1], AURA_LOS_MASK);
        }
        fg.grid = Arc::new(g);
        let out = static_cast_on(&mut reg, "Static Field", [0, 0], 5, 50, Some(&fg));
        let hit: Vec<u64> = out.iter().map(|(p, _)| p.id).collect();
        assert_eq!(hit, ids[..4].to_vec());
        assert!(out.iter().all(|(p, r)| p.outcome == StaticOutcome::Hit && matches!(r, Some(crate::map_units::UnitHitResult::Hit { hp_left: 750 }))));
        for id in &ids[..4] {
            assert_eq!(hp_of(&reg, *id), 750); // 25 % of 1000
        }
        for id in &ids[4..] {
            assert_eq!(hp_of(&reg, *id), 1000);
        }
        // Without the line test (D2R_STATIC_LOS=0 path) the cow behind the barrier is hit too.
        let (mut reg, ids) = cows(true, 1000, &at);
        let out = static_cast_on(&mut reg, "Static Field", [0, 0], 5, 50, None);
        assert_eq!(out.iter().map(|(p, _)| p.id).collect::<Vec<_>>(), [&ids[..4], &ids[6..]].concat());
        // Soft hits: no get-hit mode (SkillSor.cpp result flags 0x4001).
        assert_eq!((reg.get_hits, reg.soft_hits), (0, 5));
    }

    /// The Hell floor: Static Field never hits a cow at or under 50 % of its max life; from above the floor one hit
    /// takes 25 % of the current life (SOURCE order: the floor test comes before the damage, so the life after the
    /// last hit lies in (37.5 %, 50 %]); a cow at the floor takes no further damage.
    #[test]
    fn static_field_stops_at_the_hell_floor() {
        let (mut reg, ids) = cows(true, 1000, &[(1.0, 1.0)]);
        let mut life = vec![hp_of(&reg, ids[0])];
        for _ in 0..10 {
            let out = static_cast_on(&mut reg, "Static Field", [0, 0], 5, 50, None);
            assert_eq!(out.len(), 1);
            life.push(hp_of(&reg, ids[0]));
        }
        // 1000 -> 750 -> 563 (750 - 187) -> 423 (563 - 140); 423 <= 500: no more hits.
        assert_eq!(&life[..4], &[1000, 750, 563, 423]);
        assert!(life[4..].iter().all(|&h| h == 423), "{life:?}");
        assert!(life.iter().all(|&h| h * 8 > 1000 * 3), "never under 37.5 %: {life:?}");
        let out = static_cast_on(&mut reg, "Static Field", [0, 0], 5, 50, None);
        assert_eq!(out[0].0.outcome, StaticOutcome::Floor);
        assert_eq!(out[0].1, None);
        // Exactly at the floor (500 of 1000): no hit; one above: hit.
        assert_eq!(static_gate(500, 1000, 50), Some(StaticOutcome::Floor));
        assert_eq!(static_gate(501, 1000, 50), Some(StaticOutcome::Hit));
        assert_eq!(static_gate(0, 1000, 50), None);
        // Normal floor 0 (D2R_STATIC_HELL=0 path): the HP - 1 cap only; life falls toward 1, never 0.
        let (mut reg, ids) = cows(true, 1000, &[(1.0, 1.0)]);
        for _ in 0..60 {
            static_cast_on(&mut reg, "Static Field", [0, 0], 5, 0, None);
        }
        assert!(hp_of(&reg, ids[0]) >= 1 && hp_of(&reg, ids[0]) < 10, "{}", hp_of(&reg, ids[0]));
        // Without damage tables (AUTHORED 1 per hit): a 1 hp cow is not dealt the hit (HP - 1 cap).
        let (mut reg, ids) = cows(false, 1, &[(1.0, 1.0)]);
        let out = static_cast_on(&mut reg, "Static Field", [0, 0], 5, 50, None);
        assert_eq!((out[0].0.outcome, out[0].1), (StaticOutcome::Hit, None));
        assert_eq!(hp_of(&reg, ids[0]), 1);
    }

    #[test]
    fn telekinesis_picks_the_cursor_unit() {
        let us = vec![unit(1, 3.0, 1.0), Target { hp: 5, ..unit(2, 1.0, 9.0) }, unit(3, 41.0, 1.0)];
        let c = [0, 0];
        assert_eq!(telekinesis_target(&us, c, [20, 0], 25), Some(2));
        assert_eq!(telekinesis_target(&us, c, [20, 0], 10), None);
        assert_eq!(telekinesis_target(&us, c, [5, 5], 25), None);
    }

    #[test]
    fn thunder_storm_strikes_rotate_over_the_units_in_radius() {
        // Cells (1,0), (2,0), (20,0): radius 17 holds ids 4 and 9; id 30 is out of range.
        let us = vec![unit(9, 2.0, 1.0), unit(4, 4.0, 1.0), unit(30, 41.0, 1.0)];
        let c = [0, 0];
        let first = storm_target(&us, c, 17, None).unwrap();
        assert_eq!(us[first].id, 4);
        let second = storm_target(&us, c, 17, Some(4)).unwrap();
        assert_eq!(us[second].id, 9);
        let third = storm_target(&us, c, 17, Some(9)).unwrap();
        assert_eq!(us[third].id, 4);
        // One unit in range: struck again; dead units and an empty range: none.
        assert_eq!(storm_target(&us[..1], c, 17, Some(9)), Some(0));
        let dead = vec![Target { hp: 0, ..unit(4, 4.0, 1.0) }];
        assert_eq!(storm_target(&dead, c, 17, None), None);
        assert_eq!(storm_target(&us[2..], c, 17, None), None);
        // Strike frames: 110, 220, ... inside the 3600-frame state; never the cast frame or after the end.
        assert!(!storm_strike_frame(0, 110, 3600));
        assert!(storm_strike_frame(110, 110, 3600) && storm_strike_frame(3520, 110, 3600));
        assert!(!storm_strike_frame(111, 110, 3600) && !storm_strike_frame(3630, 110, 3600));
    }

    /// The SOURCE periodic clock of Thunder Storm (SrvSt13 / SrvDo029 / ApplyStateEffect /
    /// ComputePeriodicRate): strikes on the game counter grid, a recast refreshes the expiry at its do frame,
    /// keeps the grid and does not strike, a periodic event in the recast windup refreshes instead of striking.
    #[test]
    fn storm_recast_keeps_the_strike_grid_and_refreshes_the_state() {
        // ComputePeriodicRate: the native helper's controls (now 0 -> 1, now 1000 -> 1101 at period 110).
        assert_eq!((storm_next_event(0, 110), storm_next_event(1000, 110), storm_next_event(1100, 110)), (1, 1101, 1101));
        assert_eq!((storm_next_event(1101, 110), storm_next_event(3, 2)), (1211, 6));
        let run = |c: &mut StormCast, start: u64, frames: std::ops::RangeInclusive<u32>| -> Vec<(u64, StormStep)> {
            frames.filter_map(|f| match c.step(f, start + f as u64, 3600, 110) { StormStep::Wait => None, s => Some((start + f as u64, s)) }).collect()
        };
        // First cast started at counter 1000, do frame 8: the state at 1008 until 4608; strikes at 1101, 1211, ...
        let mut a = StormCast::new(8, None);
        let steps = run(&mut a, 1000, 1..=330);
        assert_eq!(steps, vec![(1008, StormStep::Refresh), (1101, StormStep::Strike), (1211, StormStep::Strike), (1321, StormStep::Strike)]);
        assert_eq!(a.clock, Some(StormClock { expire: 4608, next: 1431 }));
        // Recast started at 1340 (do 1348): no strike at the do frame, the expiry moves to 4948, the grid stays.
        let mut b = StormCast::new(8, a.clock);
        let steps = run(&mut b, 1340, 1..=201);
        assert_eq!(steps, vec![(1348, StormStep::Refresh), (1431, StormStep::Strike), (1541, StormStep::Strike)]);
        assert_eq!(b.clock.unwrap().expire, 4948);
        // Recast whose windup holds the periodic event 1431 (start 1425, do 1433): the event refreshes, the do
        // frame strikes (param2 already cleared), the next event is 1541.
        let mut c = StormCast::new(8, Some(StormClock { expire: 4608, next: 1431 }));
        let steps = run(&mut c, 1425, 1..=120);
        assert_eq!(steps, vec![(1431, StormStep::Refresh), (1433, StormStep::Strike), (1541, StormStep::Strike)]);
        assert_eq!(c.clock.unwrap().expire, 1431 + 3600);
        // The state ends: no strike at or after the expiry, the cast is over.
        let mut d = StormCast::new(1, None);
        let end: Vec<_> = (1..=3700u32).map(|f| d.step(f, f as u64, 3600, 110)).filter(|s| *s != StormStep::Wait).collect();
        assert_eq!(end.first(), Some(&StormStep::Refresh));
        assert_eq!(end.iter().filter(|s| **s == StormStep::Strike).count(), 32, "111 .. 3521 before the expiry 3601");
        assert_eq!(end.last(), Some(&StormStep::Ended));
        // A stale carried state (expired) is a first cast.
        let mut e = StormCast::new(8, Some(StormClock { expire: 100, next: 111 }));
        assert_eq!(e.step(8, 5008, 3600, 110), StormStep::Refresh);
        assert_eq!(e.clock, Some(StormClock { expire: 8608, next: 5061 }));
    }

    #[test]
    fn impact_seeds_follow_the_fixtures() {
        assert_eq!(impact_seed(0), 0xC0FF_EE01);
        assert_eq!(impact_seed(2), 0xC0FF_EE03);
        assert_eq!(impact_seed(3), 0xC0FF_EE00);
    }

    /// A dealt hit hands over a knockback only with the KNOCKBACK flag on a unit that survived; the
    /// Telekinesis hit (no missile row) keeps the monster get-hit flag (GETHIT of row 43).
    #[test]
    fn knockback_is_handed_over_only_for_a_surviving_unit() {
        use crate::map_units::{DamageTables, UnitHitResult};
        let f = HitFlags { result: 5 | 9, hit: 2, hit_class: 109 };
        let d = Due { at: 0.0, unit: 7, skill: "Telekinesis".into(), missile: None, flags: Some((f, [1.0, 0.0, 2.0])) };
        let k = knockback_of(&d, UnitHitResult::Hit { hp_left: 3 }).expect("knockback");
        assert_eq!((k.unit, k.from, k.flags), (7, [1.0, 0.0, 2.0], f));
        assert!(knockback_of(&d, UnitHitResult::Killed).is_none());
        assert!(knockback_of(&d, UnitHitResult::NoUnit).is_none());
        let soft = Due { flags: Some((HitFlags { result: 5, ..f }, [0.0; 3])), ..d.clone() };
        assert!(knockback_of(&soft, UnitHitResult::Hit { hp_left: 3 }).is_none());
        assert!(knockback_of(&Due { flags: None, ..d }, UnitHitResult::Hit { hp_left: 3 }).is_none());
        let t = DamageTables { level: 1, skills: Vec::new(), missiles: Vec::new(), static_field_min: 0 };
        assert!(t.get_hit_flag("Telekinesis", None));
    }

    #[test]
    fn due_damage_waits_for_its_time() {
        // Ids far above any registry id in this process.
        let id = u64::MAX - 77;
        if let Ok(mut q) = DUE.lock() {
            q.push(Due { at: 10.0, unit: id, skill: "Chain Lightning".into(), missile: Some("chainlightning".into()), flags: None });
        }
        assert!(take_due(Some(9.0)).iter().all(|d| d.unit != id));
        assert!(take_due(Some(10.0)).iter().any(|d| d.unit == id));
        assert!(take_due(None).iter().all(|d| d.unit != id));
    }

    /// Static scan of the masked local-to-world calls (`xform_l2w_{f,d}_masked`) per layer and phase,
    /// with the mask constant (or "reg" when the mask is not a constant). Prints only (D2R_HITFX_SCAN=<file list>).
    #[test]
    #[ignore = "lab tool: prints the masked local-to-world calls of the programs in D2R_HITFX_SCAN"]
    fn scan_masked_l2w() {
        let list = std::env::var_os("D2R_HITFX_SCAN").expect("D2R_HITFX_SCAN: the program list to scan");
        let game = d2r_assets::gamefiles::require();
        for rel in list.to_string_lossy().split(';') {
            let bytes = game.read_io(rel).unwrap_or_else(|e| panic!("{rel}: {e}"));
            let prog = d2r_particles::pvm::EffectProgram::bind(&bytes).unwrap();
            println!("SCANFILE {rel} layers {}", prog.layers.len());
            for (li, lp) in prog.layers.iter().enumerate() {
                for (phase, pr) in [("init", &lp.init), ("physics", &lp.physics), ("time_fixed", &lp.time_fixed), ("time_varying", &lp.time_varying)] {
                    for ins in &pr.instructions {
                        if ins.op != 0x53 {
                            continue;
                        }
                        let Some(f) = pr.functions.get(ins.o[2] as usize) else { continue };
                        if !f.symbol.starts_with("xform_l2w_") || !f.symbol.contains("_masked") {
                            continue;
                        }
                        let mask = if ins.o[3] >= 2 {
                            let reg = ins.extra[3];
                            let d = d2r_particles::pvm::vm::decode_reg(reg);
                            let off = d.local as usize * 32;
                            if d.scope == 0 && off + 16 <= pr.constants.len() {
                                format!("{}", u32::from_le_bytes(pr.constants[off..off + 4].try_into().unwrap()))
                            } else {
                                format!("reg{reg:08x}")
                            }
                        } else {
                            "default15".into()
                        };
                        println!("SCAN {rel} layer{li} {} {phase} {} mask {mask}", lp.source_uid, f.symbol);
                    }
                }
            }
        }
    }

    /// Compare ShockhitSm bytes with two decompressed captures in `D2R_HITFX_CAPDIR`: `cap-off.jsonl`
    /// (UpdateContext::Off) and `cap-on.jsonl` (`D2R_DIAGNOSTIC_UPDATE_NO_PAYLOAD18`, the approved
    /// occupied context via `hit_context` and `UpdateContext::Update`). Each spans 120 frames at
    /// 1/60 s with a 1024-particle limit (`--capture-audit 120 1024`). Use reference seed + slot,
    /// D2R_CHAIN_MASK11_HISTORY identity rows from D2R_HITFX_HISTORY, D2R_NOVA_NO_SCENE_HIT,
    /// D2R_ICE_NATIVE_AXIS_SELECTOR=0 and D2R_ICE_SOURCE_IDENTITIES.
    /// Layer 32 (branch_arc) semantic0 Y extent: off -0.7854..16.3830, on 2.0450..8.2160.
    #[test]
    #[ignore = "requires installed game files, D2R_HITFX_CAPDIR and the D2R_HITFX_HISTORY file"]
    fn impact_capture_bytes() {
        use d2r_particles::pvm::{capture, probe_host, EffectInstance, EffectProgram, InstanceConfig, SeedPolicy, SlotRule};
        use std::io::BufRead;
        let history = std::env::var_os("D2R_HITFX_HISTORY").expect("set D2R_HITFX_HISTORY");
        let dir = std::env::var_os("D2R_HITFX_CAPDIR").expect("D2R_HITFX_CAPDIR: the impact probe captures");
        assert!(!dir.is_empty() && !history.is_empty(), "explicit capture directory and history required");
        let rel = "data/hd/vfx/particles/overlays/common/lightning/shockhitsm_overlay.particles";
        assert!(is_hit_program(rel) && is_hit_program("Data\\HD\\vfx\\particles\\overlays\\common\\lightning\\ShockhitSm_overlay.particles"));
        let game = d2r_assets::gamefiles::require();
        let bytes = game.read_io(rel).unwrap();
        assert!(game.holds_bytes(rel, &bytes), "impact program differs from the installed catalogue");
        let program = std::sync::Arc::new(EffectProgram::bind(&bytes).unwrap());
        let plans = capture::plan(&program).unwrap();
        let hb = std::fs::read(history).unwrap();
        assert!(hb.len() >= 12, "truncated impact history header");
        let n = u32::from_le_bytes(hb[8..12].try_into().unwrap()) as usize;
        for (name, on, y_lo, y_hi) in [("cap-off.jsonl", false, -0.7854f32, 16.3830f32), ("cap-on.jsonl", true, 2.0450, 8.2160)] {
            let rows = probe_host::parse_history_d2mtx011(&hb, n).unwrap();
            let host = probe_host::ProbeHost { mask107_history: false, equal_birth: false, source_orientation: false, no_scene_hit: true, native_axis_selector0: true, source_identities: true, rows: Some(rows) };
            let cfg = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() };
            let mut inst = EffectInstance::new_probe_host(program.clone(), cfg, host).unwrap();
            if on {
                assert!(hit_context(rel, &mut inst), "D2R_HIT_CONTEXT must be unset for this test");
            }
            use d2r_particles::pvm::UpdateContext;
            let expected = if on { UpdateContext::Update } else { UpdateContext::Off };
            assert_eq!(inst.update_context(), expected, "check D2R_PVM_UPDATE_CONTEXT for {name}");
            let reader = std::io::BufReader::new(std::fs::File::open(std::path::Path::new(&dir).join(name)).unwrap());
            let (mut k, mut lo, mut hi) = (0u64, f32::INFINITY, f32::NEG_INFINITY);
            for line in reader.lines() {
                let line = line.unwrap();
                if !line.starts_with("{\"kind\":\"frame\"") {
                    continue;
                }
                inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("{name} frame {k}: {}", e.0));
                let mine = inst.frame_json(&plans, k, 1024);
                if mine != line {
                    let o = mine.bytes().zip(line.bytes()).position(|(x, y)| x != y).unwrap_or(mine.len().min(line.len()));
                    panic!("{name} frame {k} differs at byte {o} (capture length {}, replay length {})", line.len(), mine.len());
                }
                let v: serde_json::Value = serde_json::from_str(&mine).unwrap();
                for p in v["layers"][32]["particles"].as_array().into_iter().flatten() {
                    for i in p["inputs"].as_array().into_iter().flatten().filter(|i| i["semantic"] == 0) {
                        let y = f32::from_bits(i["words"][1].as_u64().unwrap() as u32);
                        lo = lo.min(y);
                        hi = hi.max(y);
                    }
                }
                k += 1;
            }
            println!("HITFX {name}: {k} frames byte-equal to the probe capture; layer32 semantic0 Y {lo:.4}..{hi:.4}");
            assert_eq!(k, 120);
            assert!((lo - y_lo).abs() < 1e-3 && (hi - y_hi).abs() < 1e-3, "{name}: Y {lo}..{hi}");
        }
    }
}
