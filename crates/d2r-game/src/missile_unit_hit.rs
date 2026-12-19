//! Missile contact with units, the server guards, run against a plain list of units.
//!
//! The viewer has no monsters yet. This module is the unit side of [`crate::missile_collision`], ready for
//! when targets exist. It does two jobs:
//! * the unit find ([`find_target`]);
//! * the hit handler ([`hit_unit`]).
//!
//! [`UnitContact::probe`] plugs both into the tracer's [`UnitProbe`](crate::missile_collision::UnitProbe)
//! hook. [`fly`] runs one missile through units until it is removed.
//!
//! # Sources and labels
//!
//! SOURCE classic (D2MOO 2eef3a65); the D2R equivalence is HYPOTHESIS throughout:
//! * `MissMode.cpp` `HandleMissileCollision`: the saved steps are tested in order, and the first unit found
//!   ends the tick's unit test, whether or not the missile survives. A step looks for a unit only when
//!   `COLLISION_CheckMaskWithSize` finds a bit of the CollideType move mask in the missile footprint
//!   (unitmask, see [`unit_bits_at`]).
//! * `MissMode.cpp` unit-find callbacks (`gtMissileCollisionModes`): per CollideType, which units count. In
//!   order they then check: valid and attackable, `NextHit` with the just-hit state, the last-collide unit,
//!   and non-hostile without `CollideFriend`.
//! * `Units.cpp` `D2Common_10407_Impl`: the footprint test between the missile `Size` (1-3) and the unit size
//!   (clamped to 3): point, plus or box shapes. See [`footprints_touch`]. Dead and dying units are skipped.
//! * `MissMode.cpp` `SrvDmgHitHandler`: the guards again, then `CollideKill`, `ToHit`, `Pierce`, the server
//!   hit function, damage and removal. See [`hit_unit`].
//! * `Missile.cpp` `MISSILE_SetOwner` / `MISSILE_CheckUnitIfOwner`: the "owner" slot that the guards test is the
//!   last-collide unit, and it is used only for rows with `LastCollide`. `Missiles.cpp` sets it to the caster at
//!   creation, so a `LastCollide` missile never hits its caster. Every hit then moves it to the hit unit.
//! * `Missiles.cpp`: the pierce index is rolled at creation, up to 4. See [`roll_pierce_index`].
//! * Unit sizes (`Units.cpp` `UNITS_GetUnitSizeX`): a player is 2 (the plus shape). A monster has the
//!   `monstats2.txt` `SizeX`.
//!
//! AUTHORED (kept minimal):
//! * The order of the unit list stands in for the classic room unit-list order. The first matching unit wins.
//! * The caller decides hostility (`hostile_to_owner`) and the to-hit roll ([`HitRolls::to_hit`]). The classic
//!   attack-rating formula needs character and monster stats that do not exist in the viewer yet.
//! * The just-hit state counts as active while `now < just_hit_until`. The classic removes it with an event at
//!   frame `now + NextDelay`; whether that event runs before or after the missile update in the same frame is
//!   UNRESOLVED.
//!
//! Server hit-function returns ([`known_srv_hit_return`]) are SOURCE classic for functions 1, 13 and 29. Every
//! other function is UNRESOLVED and keeps the handler's own result. That is the same fallback that
//! [`hit_result`](crate::missile_collision::hit_result) uses for `EndKind::Unit`.
//!
//! Positions are sub-tile cells, the same cells as the tracer: Q16 `>> 16`, 2 HD units per cell.
use crate::missile_collision::{
    Contact, End, MissileRow, MissileTracer, TickOutcome, UnitHit, UnitQuery, cell_of, mask, move_test_mask,
    world_to_q16,
};
use crate::walkability::CollisionGrid;

/// Unit type, as the classic guards compare it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnitType {
    Player,
    Monster,
}

/// Type plus id: the classic compares both (`nOwnerType` and `dwOwnerGUID`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UnitRef {
    pub kind: UnitType,
    pub id: u32,
}

/// Classic player size, `COLLISION_UNIT_SIZE_SMALL` (the plus shape).
pub const PLAYER_SIZE: u8 = 2;

/// Server frames per second; one missile tick is one frame.
pub const FRAMES_PER_SECOND: u64 = 25;

/// One unit a missile can hit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetUnit {
    pub id: u32,
    pub kind: UnitType,
    /// Sub-tile cell of the unit's position.
    pub cell: [i64; 2],
    /// Collision size: 1 point, 2 plus, 3 box. Larger values count as 3; 0 cannot be hit.
    pub size: u8,
    /// False in the death and dead modes (the find skips the unit).
    pub alive: bool,
    /// `UNITFLAG_ISVALIDTARGET` and `UNITFLAG_CANBEATTACKED`.
    pub attackable: bool,
    /// Good alignment (a hireling or summon). Only CollideType 1 reads it: players plus good monsters.
    pub good_alignment: bool,
    /// `SUNIT_AreUnitsHostile(missile owner, unit)`. It is ignored when the missile has no owner.
    pub hostile_to_owner: bool,
    /// The just-hit state (`STATE_JUSTHIT`) is active while the frame is below this value. It is unit state
    /// and shared by every missile.
    pub just_hit_until: Option<u64>,
}

impl TargetUnit {
    /// A living hostile monster with `size` from `monstats2.txt` `SizeX`.
    pub fn monster(id: u32, cell: [i64; 2], size: u8) -> Self {
        TargetUnit {
            id,
            kind: UnitType::Monster,
            cell,
            size,
            alive: true,
            attackable: true,
            good_alignment: false,
            hostile_to_owner: true,
            just_hit_until: None,
        }
    }

    /// A living player (size 2). It is not hostile to the owner; set `hostile_to_owner` for PvP.
    pub fn player(id: u32, cell: [i64; 2]) -> Self {
        TargetUnit {
            kind: UnitType::Player,
            size: PLAYER_SIZE,
            hostile_to_owner: false,
            ..Self::monster(id, cell, PLAYER_SIZE)
        }
    }

    /// The same unit placed at world `(x, z)`.
    pub fn at_world(mut self, x: f32, z: f32) -> Self {
        self.cell = cell_of(world_to_q16(x, z));
        self
    }

    pub fn unit_ref(&self) -> UnitRef {
        UnitRef {
            kind: self.kind,
            id: self.id,
        }
    }

    /// True while the just-hit state is active at `frame`.
    pub fn just_hit(&self, frame: u64) -> bool {
        matches!(self.just_hit_until, Some(t) if frame < t)
    }
}

/// The missile's own unit state (stats and the last-collide slot).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissileUnitState {
    /// The caster (`SUNIT_GetOwner`). `None`: no owner, so hostility is not tested and pierce never applies.
    pub owner: Option<UnitRef>,
    /// The owner has `STAT_SKILL_PIERCE` or `STAT_ITEM_PIERCE`. The handler reads this live at each hit.
    pub owner_has_pierce: bool,
    /// `STAT_PIERCE_IDX` of the missile: hits it may still pass through. See [`roll_pierce_index`].
    pub pierce_index: u32,
    /// The last-collide slot. It is only used for rows with `LastCollide`.
    pub last_collide: Option<UnitRef>,
    /// `STAT_TOHIT` of the missile (the attack bonus), passed to [`HitRolls::to_hit`].
    pub to_hit_stat: i32,
}

impl MissileUnitState {
    /// The state at creation. A `LastCollide` row starts with the caster in its last-collide slot.
    pub fn new(row: &MissileRow, owner: Option<UnitRef>) -> Self {
        MissileUnitState {
            owner,
            owner_has_pierce: false,
            pierce_index: 0,
            last_collide: if row.last_collide { owner } else { None },
            to_hit_stat: 0,
        }
    }

    fn is_last_collide(&self, row: &MissileRow, u: &TargetUnit) -> bool {
        row.last_collide && self.last_collide == Some(u.unit_ref())
    }
}

/// The classic pierce roll at creation (SOURCE `Missiles.cpp`). It needs `pierce_value`, the owner's
/// `STAT_ITEM_PIERCE + STAT_SKILL_PIERCE` in percent, and `seed_low`, the owner's base stat `STAT_PIERCE_IDX`
/// used as the low seed (the high seed is 666). Each roll below `pierce_value` adds one pierce, up to 4. The
/// first roll at or above it stops.
///
/// That the item roll returns the low 32 bits of the classic seed step (`high + 0x6AC690C5 * low`) is
/// HYPOTHESIS: the item roll is not in the local D2MOO copy.
pub fn roll_pierce_index(pierce_value: i32, seed_low: u32) -> u32 {
    if pierce_value == 0 {
        return 0;
    }
    let (mut low, mut high) = (seed_low, 666u32);
    let mut n = 0;
    while n < 4 {
        let s = high as u64 + 0x6AC6_90C5u64 * low as u64;
        (low, high) = (s as u32, (s >> 32) as u32);
        if (low % 100) as i64 >= pierce_value as i64 {
            break;
        }
        n += 1;
    }
    n
}

/// The footprint test of the classic unit find (SOURCE `D2Common_10407_Impl`). It is true when a missile of
/// `missile_size` at cell `at` touches a unit of `unit_size` at cell `unit`. With dx and dy the absolute cell
/// differences:
/// * point and point: the same cell;
/// * point and plus: dx + dy <= 1;
/// * plus and plus: dx + dy <= 2;
/// * point and box: dx, dy <= 1;
/// * plus and box: the 5x3 / 3x5 cross;
/// * box and box: dx, dy <= 2.
///
/// A missile size outside 1-3 or a unit size of 0 never touches.
pub fn footprints_touch(missile_size: u8, at: [i64; 2], unit_size: u8, unit: [i64; 2]) -> bool {
    if !(1..=3).contains(&missile_size) || unit_size == 0 {
        return false;
    }
    let (dx, dy) = ((at[0] - unit[0]).abs(), (at[1] - unit[1]).abs());
    match unit_size.min(3) as i64 + 3 * (missile_size as i64 - 1) {
        1 => dx == 0 && dy == 0,
        2 | 4 => dx + dy <= 1,
        5 => dx + dy <= 2,
        3 | 7 => dx <= 1 && dy <= 1,
        6 | 8 => (dx <= 2 && dy <= 1) || (dy <= 2 && dx <= 1),
        9 => dx <= 2 && dy <= 2,
        _ => false,
    }
}

/// Unit types the find callback of a CollideType accepts (SOURCE `gtMissileCollisionModes`):
/// * 1: players, and monsters with good alignment;
/// * 2 and 5: monsters;
/// * 3 and 8: players and monsters.
///
/// Types 0, 4 and 6 have no callback. Type 7 looks for missiles. None of these four ever hits a unit here.
pub fn collide_type_accepts(collide_type: u8, u: &TargetUnit) -> bool {
    match collide_type {
        1 => u.kind == UnitType::Player || u.good_alignment,
        2 | 5 => u.kind == UnitType::Monster,
        3 | 8 => true,
        _ => false,
    }
}

/// Why the find callback or the handler turned a unit down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Guard {
    /// The CollideType does not take this unit type.
    Mode,
    /// Dead, dying, not a valid target, or not attackable.
    NotTarget,
    /// `NextHit` with the unit in the just-hit state.
    JustHit,
    /// The last-collide unit (the caster at first) of a `LastCollide` row.
    LastCollide,
    /// Not hostile to the owner, and no `CollideFriend`.
    Friend,
}

/// The find callback's verdict on one unit, in the classic order. `Ok` means the unit is taken.
pub fn find_guard(
    row: &MissileRow,
    state: &MissileUnitState,
    u: &TargetUnit,
    frame: u64,
) -> Result<(), Guard> {
    if !collide_type_accepts(row.collide_type, u) {
        return Err(Guard::Mode);
    }
    if !u.alive || !u.attackable {
        return Err(Guard::NotTarget);
    }
    if row.next_hit && u.just_hit(frame) {
        return Err(Guard::JustHit);
    }
    if state.is_last_collide(row, u) {
        return Err(Guard::LastCollide);
    }
    if state.owner.is_some() && !u.hostile_to_owner && !row.collide_friend {
        return Err(Guard::Friend);
    }
    Ok(())
}

/// The collision bit a living unit marks in the room grid (SOURCE classic, D2MOO 2eef3a65
/// `Path.cpp` `PATH_AllocDynamicPath`): players `COLLIDE_PLAYER` 0x80, monsters `COLLIDE_MONSTER` 0x100. Pets and
/// hirelings mark `COLLIDE_MONSTER` too (`PlayerPets.cpp`; town monsters add `COLLIDE_PET` on the centre). A dead
/// unit marks `COLLIDE_CORPSE` instead (`SUnit.cpp`), which no CollideType tests, so it gives 0 here.
pub fn footprint_mask(u: &TargetUnit) -> u16 {
    match (u.alive, u.kind) {
        (false, _) => 0,
        (true, UnitType::Player) => mask::PLAYER,
        (true, UnitType::Monster) => mask::MONSTER,
    }
}

/// The unit bits of `mode_mask` that `COLLISION_CheckMaskWithSize(room, at, missile_size,
/// mode_mask)` finds in the missile footprint (SOURCE classic, D2MOO 2eef3a65 `D2Collision.cpp`):
/// * the missile footprint: size 0 or 1 the point, 2 the plus, 3 the 3x3 box; any other size returns every
///   bit (`COLLIDE_ALL_MASK`; the unit find then refuses that size anyway);
/// * a unit's marks (`Path.cpp` `D2Common_11281_CollisionPatternFromSize`, `COLLISION_SetMaskWithPattern`):
///   size 1 and 2 the plus, 3 the 3x3 box, 0 none, larger sizes the plus. Size 1 marks the plus although the unit
///   find tests it as a point, so a mark can lie one cell outside the unit-find footprint.
///
/// Only the units' bits are returned (the static grid bits are the tracer's job).
pub fn unit_bits_at(mode_mask: u16, units: &[TargetUnit], at: [i64; 2], missile_size: u8) -> u16 {
    if missile_size > 3 {
        return mode_mask;
    }
    units.iter().fold(0, |bits, u| {
        let marks = match u.size {
            0 => 0,
            3 => 3,
            _ => 2,
        };
        let m = footprint_mask(u) & mode_mask;
        if m != 0 && footprints_touch(missile_size.max(1), at, marks, u.cell) { bits | m } else { bits }
    })
}

/// The classic unit find with the row's own move mask ([`move_test_mask`] of its CollideType). See
/// [`find_target_masked`].
pub fn find_target(
    row: &MissileRow,
    state: &MissileUnitState,
    units: &[TargetUnit],
    at: [i64; 2],
    missile_size: u8,
    frame: u64,
) -> Option<usize> {
    find_target_masked(row, state, units, at, missile_size, frame, move_test_mask(row.collide_type))
}

/// The classic unit find at one saved step (SOURCE classic, D2MOO 2eef3a65 `MissMode.cpp`
/// `MISSMODE_HandleMissileCollision`, `Units.cpp` `D2Common_10407_Impl`):
/// 1. unitmask gate: some living unit whose collision bit ([`footprint_mask`]) is in `mode_mask` marks a
///    cell of the missile footprint ([`unit_bits_at`] is not 0). Otherwise no unit is looked for. A mask of 0,
///    or one with no unit bit (CollideType 0, 4, 6), never finds one.
/// 2. The first unit in list order that is alive, touches the missile footprint at `at` ([`footprints_touch`])
///    and passes [`find_guard`]. That unit need not be the one that opened the gate.
///
/// It returns an index into `units`.
pub fn find_target_masked(
    row: &MissileRow,
    state: &MissileUnitState,
    units: &[TargetUnit],
    at: [i64; 2],
    missile_size: u8,
    frame: u64,
    mode_mask: u16,
) -> Option<usize> {
    if unit_bits_at(mode_mask, units, at, missile_size) == 0 {
        return None;
    }
    units.iter().position(|u| {
        u.alive
            && footprints_touch(missile_size, at, u.size, u.cell)
            && find_guard(row, state, u, frame).is_ok()
    })
}

/// Rolls and hit-function results that belong to the rest of the game.
pub trait HitRolls {
    /// `SUNITDMG_IsHitSuccessful(owner, unit, to_hit_stat, missile)`. It is asked only for rows with `ToHit`.
    fn to_hit(&mut self, to_hit_stat: i32, unit: &TargetUnit) -> bool;

    /// The return value of server hit function `func`. Its side effects (area damage, sub-missiles) are the
    /// caller's. `None` means unknown, and the handler keeps its own result. `frames_left` is the missile's
    /// remaining lifetime (`MISSILE_GetCurrentFrame`).
    fn srv_hit(&mut self, func: u16, unit: Option<&TargetUnit>, frames_left: i32) -> Option<u32> {
        let _ = unit;
        known_srv_hit_return(func, frames_left)
    }
}

/// Every to-hit roll succeeds. The hit-function results are [`known_srv_hit_return`].
#[derive(Clone, Copy, Debug, Default)]
pub struct AlwaysHit;

impl HitRolls for AlwaysHit {
    fn to_hit(&mut self, _: i32, _: &TargetUnit) -> bool {
        true
    }
}

/// Classic return values of the server hit functions used by the ported skills (SOURCE `MissMode.cpp`). Bit 1
/// means removed, bit 2 means the missile's own damage applies, and bit 4 means "keep the missile, stop here":
/// * 1 (Fire Ball, area damage) returns 1.
/// * 13 (Glacial Spike) returns 1 when its area damage hits anyone and 3 otherwise. At a unit hit the hit unit
///   stands at the hit point, so 1 is assumed (EMULATED).
/// * 29 (Frozen Orb) returns 2 while frames remain, otherwise 3 after the nova.
/// * Anything else is UNRESOLVED and gives `None`.
pub fn known_srv_hit_return(func: u16, frames_left: i32) -> Option<u32> {
    match func {
        1 | 13 => Some(1),
        29 => Some(if frames_left != 0 { 2 } else { 3 }),
        _ => None,
    }
}

/// What the hit handler did with one unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitHitOutcome {
    pub unit: UnitRef,
    /// The tested cell (missile position) and the server frame.
    pub cell: [i64; 2],
    pub frame: u64,
    /// `Some` when the handler returned early with "no hit". The missile survives with nothing applied.
    pub guard: Option<Guard>,
    /// The to-hit roll failed: the missile is removed unless an `AlwaysExplode` hit function keeps it.
    pub to_hit_failed: bool,
    /// `UNITEVENT_HITBYMISSILE` fired on the unit.
    pub hit_event: bool,
    /// The server hit function that ran and what it returned (`None` if the return is unresolved).
    pub srv_hit_func: Option<u16>,
    pub srv_hit_return: Option<u32>,
    /// The missile's damage function applies to the unit.
    pub damage: bool,
    /// The hit used up one pierce: the missile flies on.
    pub pierced: bool,
    /// The just-hit state was set on the unit until this frame.
    pub just_hit_until: Option<u64>,
    /// The server removes the missile.
    pub removed: bool,
}

/// The classic server hit handler for a unit (SOURCE `SrvDmgHitHandler`, `bForceCollision` 0). It updates
/// `state` (last collide, pierce index) and `unit` (just-hit state).
///
/// Order:
/// 1. `NextHit` and just hit, or the last-collide unit: no hit.
/// 2. The last-collide slot becomes this unit (`LastCollide` rows only).
/// 3. Mode: CollideType 0 never hits; 1 takes players only; 2 takes monsters only.
/// 4. With an owner: a non-hostile unit without `CollideFriend` is no hit. With the `Pierce` flag, an owner
///    pierce stat and a non-zero pierce index, the index drops by one and the hit pierces.
/// 5. The result starts at 2, or 0 for `Explosion` rows. `CollideKill` adds 1.
/// 6. `ToHit` rows roll. On a miss:
///    - `NextHit` sets just-hit for `NextDelay` frames, and the hit event fires;
///    - `AlwaysExplode` runs the hit function, and a return with bit 4 keeps the missile;
///    - otherwise the missile is removed.
/// 7. `NextHit` sets just-hit, the event fires, and the hit function runs and replaces the result (bit 4: keep
///    the missile, nothing else).
/// 8. Damage applies when the result has bit 2.
/// 9. Removed when the result has bit 1 and the hit did not pierce.
pub fn hit_unit<R: HitRolls + ?Sized>(
    row: &MissileRow,
    state: &mut MissileUnitState,
    unit: &mut TargetUnit,
    cell: [i64; 2],
    frame: u64,
    frames_left: i32,
    rolls: &mut R,
) -> UnitHitOutcome {
    let mut out = UnitHitOutcome {
        unit: unit.unit_ref(),
        cell,
        frame,
        guard: None,
        to_hit_failed: false,
        hit_event: false,
        srv_hit_func: None,
        srv_hit_return: None,
        damage: false,
        pierced: false,
        just_hit_until: None,
        removed: false,
    };
    let reject = |mut o: UnitHitOutcome, g: Guard| {
        o.guard = Some(g);
        o
    };
    if row.next_hit && unit.just_hit(frame) {
        return reject(out, Guard::JustHit);
    }
    if state.is_last_collide(row, unit) {
        return reject(out, Guard::LastCollide);
    }
    if row.last_collide {
        state.last_collide = Some(unit.unit_ref());
    }
    let mode_ok = match row.collide_type {
        0 => false,
        1 => unit.kind == UnitType::Player,
        2 => unit.kind == UnitType::Monster,
        _ => true,
    };
    if !mode_ok {
        return reject(out, Guard::Mode);
    }
    let mut pierce_flags = 3u32;
    if state.owner.is_some() {
        if !unit.hostile_to_owner && !row.collide_friend {
            return reject(out, Guard::Friend);
        }
        if row.pierce && state.owner_has_pierce && state.pierce_index != 0 {
            pierce_flags = 2;
            state.pierce_index -= 1;
        }
    }
    let mut result: u32 = if row.explosion { 0 } else { 2 };
    if row.collide_kill {
        result |= 1;
    }
    let set_just_hit = |unit: &mut TargetUnit, out: &mut UnitHitOutcome| {
        if row.next_hit {
            let until = frame + row.next_delay.max(0) as u64;
            unit.just_hit_until = Some(until);
            out.just_hit_until = Some(until);
        }
    };
    if row.to_hit && !rolls.to_hit(state.to_hit_stat, unit) {
        out.to_hit_failed = true;
        set_just_hit(unit, &mut out);
        out.hit_event = true;
        out.removed = true;
        if row.always_explode && row.srv_hit_func > 0 {
            out.srv_hit_func = Some(row.srv_hit_func);
            out.srv_hit_return = rolls.srv_hit(row.srv_hit_func, Some(unit), frames_left);
            if out.srv_hit_return.is_some_and(|r| r & 4 != 0) {
                out.removed = false;
            }
        }
        return out;
    }
    // pierce_flags always has bit 2 here (3 or 2).
    set_just_hit(unit, &mut out);
    out.hit_event = true;
    if row.srv_hit_func > 0 {
        out.srv_hit_func = Some(row.srv_hit_func);
        out.srv_hit_return = rolls.srv_hit(row.srv_hit_func, Some(unit), frames_left);
        if let Some(r) = out.srv_hit_return {
            if r & 4 != 0 {
                return out;
            }
            result = r;
        }
    }
    out.damage = result & 2 != 0;
    out.pierced = pierce_flags & 1 == 0;
    out.removed = result & 1 != 0 && !out.pierced;
    out
}

/// The unit side of one missile, as a tracer probe.
pub struct UnitContact<'a, R: HitRolls> {
    pub row: &'a MissileRow,
    pub units: &'a mut [TargetUnit],
    pub state: MissileUnitState,
    pub rolls: R,
    /// Server frame of the spawn; tick `t` runs at frame `frame0 + t`.
    pub frame0: u64,
    /// The missile's remaining lifetime during the current tick. [`fly`] keeps it up to date.
    pub frames_left: i32,
    /// Every handler call, in order.
    pub outcomes: Vec<UnitHitOutcome>,
}

impl<'a, R: HitRolls> UnitContact<'a, R> {
    pub fn new(
        row: &'a MissileRow,
        units: &'a mut [TargetUnit],
        owner: Option<UnitRef>,
        rolls: R,
    ) -> Self {
        UnitContact {
            row,
            units,
            state: MissileUnitState::new(row, owner),
            rolls,
            frame0: 0,
            frames_left: row.range,
            outcomes: Vec::new(),
        }
    }

    /// The probe for [`MissileTracer::tick`]: the unit find for one cell, then the hit handler. It returns
    /// `Some` whenever the handler ran, so the tracer ends the tick (SOURCE). Whether the missile survives is
    /// in the last entry of `outcomes`.
    pub fn probe(&mut self, q: UnitQuery) -> Option<UnitHit> {
        let frame = self.frame0 + q.tick as u64;
        let i = find_target_masked(self.row, &self.state, self.units, q.cell, q.size, frame, q.mode_mask)?;
        let o = hit_unit(
            self.row,
            &mut self.state,
            &mut self.units[i],
            q.cell,
            frame,
            self.frames_left,
            &mut self.rolls,
        );
        let unit = o.unit.id;
        self.outcomes.push(o);
        Some(UnitHit { cell: q.cell, unit })
    }
}

/// Runs `tracer` with unit contact until the missile is removed: a barrier, the range end, or a unit hit that
/// removes it. Surviving unit hits are in `contact.outcomes`. It returns the final contact.
pub fn fly<R: HitRolls>(
    grid: &CollisionGrid,
    tracer: &mut MissileTracer,
    contact: &mut UnitContact<'_, R>,
) -> Contact {
    loop {
        // The tracer counts the lifetime down before the unit test.
        contact.frames_left = tracer.frame - 1;
        let out = {
            let mut p = |q: UnitQuery| contact.probe(q);
            tracer.tick(grid, Some(&mut p))
        };
        if let TickOutcome::Ended(c) = out {
            match c.end {
                End::Unit(_) if !contact.outcomes.last().is_some_and(|o| o.removed) => continue,
                End::Unit(_) => {
                    tracer.done = true;
                    return c;
                }
                _ => return c,
            }
        }
    }
}

/// Radius in sub-tiles of the area-damage hit functions (SOURCE, D2MOO 2eef3a65 `MissMode.cpp`): `sHitPar1` when
/// it is above 0, else `max(SKILLS_EvaluateSkillFormula(owner, formula, skill, level), 1)`.
/// * 1 `MISSMODE_SrvHit01_Fireball_ExplodingArrow_FreezingArrowExplosion`: the formula is skills.txt `calc1`.
///   Fire Ball 47: `sHitPar1` 0, calc1 `par1`, Param1 4, so the radius is 4.
/// * 13 `MISSMODE_SrvHit13_GlacialSpike_HellMeteorDown`: the formula is skills.txt `aurarangecalc`. Glacial
///   Spike 55: `sHitPar1` 0, `ln12`, Param1 4, Param2 0, so the radius is 4 at every level.
///
/// The formula is evaluated by [`eval_skill_calc`] with no other skill levels known; an expression it does not
/// port is `Err`.
pub fn srv_hit_area_radius(hit_par1: i32, formula: &str, params: &[i32; 8], level: i32) -> Result<i32, String> {
    if hit_par1 > 0 {
        return Ok(hit_par1);
    }
    Ok(eval_skill_calc(formula, params, level, &|_| None)?.max(1))
}

/// External skill levels, stat values (`(name, lower_field)`), and `edmn`/`edmx` for [`eval_skill_calc_env`].
/// Returning `None` for a referenced `skill`, `stat`, `edmn`, or `edmx` fails closed with an error.
pub struct SkillCalcEnv<'a> {
    pub skill: &'a dyn Fn(&str) -> Option<i32>,
    pub stat: &'a dyn Fn(&str, &str) -> Option<i32>,
    pub edmn: Option<i32>,
    pub edmx: Option<i32>,
}

/// Evaluates a D2 `skills.txt` calc formula (`parN`, `lnXY`, `dmXY`, `lvl`/`blvl`/`ulvl`, `min`/`max`, comparisons, ternary, `skill`) with `skill` lookup only; `stat`, `edmn`, and `edmx` fail closed.
pub fn eval_skill_calc(formula: &str, params: &[i32; 8], level: i32, other: &dyn Fn(&str) -> Option<i32>) -> Result<i32, String> {
    let env = SkillCalcEnv { skill: other, stat: &|_, _| None, edmn: None, edmx: None };
    eval_skill_calc_env(formula, params, level, &env)
}

/// Evaluates a D2 `skills.txt` calc formula with separated skill, stat, and elemental damage resolvers.
pub fn eval_skill_calc_env(formula: &str, params: &[i32; 8], level: i32, env: &SkillCalcEnv<'_>) -> Result<i32, String> {
    let c = formula.trim();
    let c = c.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(c).trim();
    if c.is_empty() {
        return Ok(0);
    }
    let mut p = Calc { s: c.as_bytes(), i: 0, depth: 0, params, level, env };
    let v = p.ternary()?;
    p.ws();
    if p.i != p.s.len() {
        return Err(format!("formula {c:?}: not ported from {:?}", &c[p.i..]));
    }
    Ok(v)
}

/// Deepest nesting of ternaries, parentheses, unary minus and min/max arguments one formula may use.
const MAX_EXPR_DEPTH: usize = 64;

fn eval_dm(level: i32, a: i32, b: i32) -> i32 {
    if level <= 0 {
        return 0;
    }
    let lvl = i64::from(level);
    let a64 = i64::from(a);
    let b64 = i64::from(b);
    let factor = ((110 * lvl) / (lvl + 6)).min(100);
    let val = a64 + ((b64 - a64) * factor) / 100;
    val.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Evaluates D2 `edmn`/`edmx` (`(base + level_bonus(lev)) << hit_shift >> 8`) at `level`.
pub fn skill_elem_damage_token(base: i32, lev: [i32; 5], hit_shift: i32, level: i32) -> i32 {
    if level <= 0 {
        return 0;
    }
    let lvl = i128::from(level);
    let l = lev.map(i128::from);
    let bonus = if lvl <= 1 {
        0
    } else if lvl > 28 {
        7 * l[0] + 8 * l[1] + 6 * l[2] + 6 * l[3] + (lvl - 28) * l[4]
    } else if lvl > 22 {
        7 * l[0] + 8 * l[1] + 6 * l[2] + (lvl - 22) * l[3]
    } else if lvl > 16 {
        7 * l[0] + 8 * l[1] + (lvl - 16) * l[2]
    } else if lvl > 8 {
        7 * l[0] + (lvl - 8) * l[1]
    } else {
        (lvl - 1) * l[0]
    };
    let sh = hit_shift.clamp(0, 30);
    let val = ((i128::from(base) + bonus) << sh) >> 8;
    val.clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32
}

struct Calc<'a> {
    s: &'a [u8],
    i: usize,
    depth: usize,
    params: &'a [i32; 8],
    level: i32,
    env: &'a SkillCalcEnv<'a>,
}

impl Calc<'_> {
    fn ws(&mut self) {
        while self.s.get(self.i).is_some_and(|b| b.is_ascii_whitespace()) {
            self.i += 1;
        }
    }
    fn eat(&mut self, b: u8) -> bool {
        self.ws();
        if self.s.get(self.i) == Some(&b) {
            self.i += 1;
            return true;
        }
        false
    }
    fn nested(&mut self, parse: fn(&mut Self) -> Result<i32, String>) -> Result<i32, String> {
        if self.depth >= MAX_EXPR_DEPTH {
            return Err(format!("formula: nested deeper than {MAX_EXPR_DEPTH}"));
        }
        self.depth += 1;
        let v = parse(self);
        self.depth -= 1;
        v
    }
    fn ternary(&mut self) -> Result<i32, String> {
        self.nested(Self::ternary_body)
    }
    fn ternary_body(&mut self) -> Result<i32, String> {
        let cond = self.compare()?;
        if !self.eat(b'?') {
            return Ok(cond);
        }
        let (yes, no) = (self.ternary()?, if self.eat(b':') { self.ternary()? } else { return Err("formula: '?' without ':'".into()) });
        Ok(if cond != 0 { yes } else { no })
    }
    fn compare(&mut self) -> Result<i32, String> {
        let left = self.sum()?;
        self.ws();
        let (a, b) = (self.s.get(self.i).copied(), self.s.get(self.i + 1).copied());
        let (op, len): (fn(i32, i32) -> bool, usize) = match (a, b) {
            (Some(b'>'), Some(b'=')) => (|x, y| x >= y, 2),
            (Some(b'<'), Some(b'=')) => (|x, y| x <= y, 2),
            (Some(b'='), Some(b'=')) => (|x, y| x == y, 2),
            (Some(b'!'), Some(b'=')) => (|x, y| x != y, 2),
            (Some(b'>'), _) => (|x, y| x > y, 1),
            (Some(b'<'), _) => (|x, y| x < y, 1),
            _ => return Ok(left),
        };
        self.i += len;
        Ok(i32::from(op(left, self.sum()?)))
    }
    fn sum(&mut self) -> Result<i32, String> {
        let mut v = self.product()?;
        loop {
            if self.eat(b'+') {
                v = v.wrapping_add(self.product()?);
            } else if self.eat(b'-') {
                v = v.wrapping_sub(self.product()?);
            } else {
                return Ok(v);
            }
        }
    }
    fn product(&mut self) -> Result<i32, String> {
        let mut v = self.unary()?;
        loop {
            if self.eat(b'*') {
                v = v.wrapping_mul(self.unary()?);
            } else if self.eat(b'/') {
                let d = self.unary()?;
                v = if d == 0 { 0 } else { v.wrapping_div(d) };
            } else {
                return Ok(v);
            }
        }
    }
    fn unary(&mut self) -> Result<i32, String> {
        self.nested(Self::unary_body)
    }
    fn unary_body(&mut self) -> Result<i32, String> {
        if self.eat(b'-') {
            return Ok(self.unary()?.wrapping_neg());
        }
        if self.eat(b'(') {
            let v = self.ternary()?;
            return if self.eat(b')') { Ok(v) } else { Err("formula: missing ')'".into()) };
        }
        self.ws();
        let start = self.i;
        while self.s.get(self.i).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
            self.i += 1;
        }
        let word = std::str::from_utf8(&self.s[start..self.i]).unwrap_or("");
        if word.is_empty() {
            return Err(format!("formula: no operand at {}", self.i));
        }
        if let Ok(n) = word.parse::<i32>() {
            return Ok(n);
        }
        let lower = word.to_ascii_lowercase();
        let par = |d: &str| d.parse::<usize>().ok().filter(|k| (1..=8).contains(k)).map(|k| self.params[k - 1]);
        if let Some(v) = lower.strip_prefix("par").and_then(par) {
            return Ok(v);
        }
        if let Some((x, y)) = lower.strip_prefix("ln").filter(|d| d.len() == 2).and_then(|d| Some((par(&d[..1])?, par(&d[1..])?))) {
            let v = i64::from(x) + (i64::from(self.level) - 1) * i64::from(y);
            return Ok(v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
        }
        if let Some((x, y)) = lower.strip_prefix("dm").filter(|d| d.len() == 2).and_then(|d| Some((par(&d[..1])?, par(&d[1..])?))) {
            return Ok(eval_dm(self.level, x, y));
        }
        if lower == "lvl" || lower == "blvl" {
            return Ok(self.level);
        }
        if lower == "ulvl" {
            return Ok(1);
        }
        if lower == "edmn" {
            return self.env.edmn.ok_or_else(|| "formula: no edmn known".to_string());
        }
        if lower == "edmx" {
            return self.env.edmx.ok_or_else(|| "formula: no edmx known".to_string());
        }
        if (lower == "min" || lower == "max") && self.eat(b'(') {
            let x = self.ternary()?;
            if !self.eat(b',') {
                return Err(format!("formula: {word}( without ','"));
            }
            let y = self.ternary()?;
            if !self.eat(b')') {
                return Err(format!("formula: {word}( missing ')'"));
            }
            return Ok(if lower == "min" { x.min(y) } else { x.max(y) });
        }
        if (lower == "skill" || lower == "stat") && self.eat(b'(') && self.eat(b'\'') {
            let n0 = self.i;
            while self.s.get(self.i).is_some_and(|b| *b != b'\'') {
                self.i += 1;
            }
            if self.s.get(self.i) != Some(&b'\'') {
                return Err(format!("formula: {word} missing closing quote"));
            }
            let name = std::str::from_utf8(&self.s[n0..self.i]).unwrap_or("").to_string();
            self.i += 1;
            if name.is_empty() {
                return Err(format!("formula: {word}('') empty name"));
            }
            if !self.eat(b'.') {
                return Err(format!("formula: {word}('{name}') without a field not ported"));
            }
            self.ws();
            let f0 = self.i;
            while self.s.get(self.i).is_some_and(|b| b.is_ascii_alphanumeric()) {
                self.i += 1;
            }
            let field = std::str::from_utf8(&self.s[f0..self.i]).unwrap_or("").to_string();
            if !self.eat(b')') {
                return Err(format!("formula: {word}('{name}'.{field}: missing ')'"));
            }
            let field_lower = field.to_ascii_lowercase();
            if lower == "skill" {
                if field_lower != "blvl" && field_lower != "lvl" {
                    return Err(format!("formula: skill field {field:?} not ported"));
                }
                return (self.env.skill)(&name).ok_or(format!("formula: no level known for skill {name:?}"));
            }
            if !matches!(field_lower.as_str(), "accr" | "base" | "mod") {
                return Err(format!("formula: stat field {field:?} not ported"));
            }
            return (self.env.stat)(&name, &field_lower).ok_or_else(|| format!("formula: no stat known for {name:?}.{field}"));
        }
        Err(format!("formula keyword {word:?} not ported"))
    }
}

/// The freeze / cold length a server hit function puts into the damage (SOURCE, D2MOO 2eef3a65 `MissMode.cpp`
/// `MISSMODE_SrvHit13_GlacialSpike_HellMeteorDown`): `sHitPar2` when above 0, else
/// `SKILLS_EvaluateSkillFormula(skills.txt auralencalc)`. Only a length above 0 is used, and the missile's
/// missiles.txt `EType` picks the field: `cold` -> `dwColdLen`, `frze` -> `dwFrzLen` (pois, stun and burn are
/// not ported here).
pub fn srv_hit13_length(hit_par2: i32, auralencalc: Result<i32, String>) -> Result<i32, String> {
    if hit_par2 > 0 {
        return Ok(hit_par2);
    }
    auralencalc
}

/// The monster columns the cold rules read (monstats.txt for the game difficulty), and the defender state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColdTarget {
    /// monstats.txt `coldeffect` (Normal) / `coldeffect(N)` / `coldeffect(H)`: the velocity percent of the cold
    /// state; 0 = no cold state, >= 0 = never frozen.
    pub cold_effect: i32,
    /// monstats.txt `ResCo` / `ResCo(N)` / `ResCo(H)` (empty = 0).
    pub res_cold: i32,
    /// `MONSTERS_IsBoss`, the MonType flag 8 test or a hireling: freeze becomes cold.
    pub boss: bool,
    /// The defender has `STATE_UNINTERRUPTABLE`.
    pub uninterruptable: bool,
}

/// What a freeze length does to one monster.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColdOutcome {
    /// `STATE_FREEZE` (states.txt row 1 `freeze`) for `frames` 25 Hz frames.
    Freeze { frames: i32 },
    /// `STATE_COLD` (states.txt row 11 `cold`) for `frames`, velocity / attack / animation rate `cold_effect` %.
    Cold { frames: i32, cold_effect: i32 },
    /// No state, and why.
    None(&'static str),
}

/// `SUNITDMG_ApplyResistancesAndAbsorb` for a length row of `SUNITDMG_CalculateTotalDamage` (`Clen` / `Flen`:
/// the cold resist, no damage reduction, no absorb) on a monster defender with no pierce (SOURCE, D2MOO
/// 2eef3a65 `SUnitDmg.cpp`): `len * (100 - min(res, 100)) / 100`; a resist below -100 counts as -100.
pub fn length_after_cold_resist(len: i32, res_cold: i32) -> i32 {
    if len <= 0 {
        return 0;
    }
    let res = res_cold.max(-100).min(100);
    if res == 0 {
        return len;
    }
    ((len as i64) * (100 - res) as i64 / 100) as i32
}

/// `SUNITDMG_ApplyFreezeState` for a monster (SOURCE, D2MOO 2eef3a65 `SUnitDmg.cpp`), from the freeze length
/// after the resist:
/// * length <= 0: nothing;
/// * `STATE_UNINTERRUPTABLE`: nothing;
/// * a boss, MonType flag 8 or a hireling: `SUNITDMG_ApplyColdState` with the same length instead;
/// * `coldeffect` >= 0: nothing (never frozen);
/// * else `STATE_FREEZE` for `len / MonsterFreezeDivisor` frames (difficultylevels.txt; the source asserts it is
///   not 0).
///
/// `SUNITDMG_ApplyColdState` for a monster: nothing when `coldeffect` is 0; a negative effect divides the length
/// by `MonsterColdDivisor` (when not 0); the length is at least 1.
pub fn freeze_outcome(len: i32, t: &ColdTarget, freeze_div: i32, cold_div: i32) -> ColdOutcome {
    if len <= 0 {
        return ColdOutcome::None("no freeze length");
    }
    if t.uninterruptable {
        return ColdOutcome::None("STATE_UNINTERRUPTABLE");
    }
    if t.boss {
        return cold_outcome(len, t, cold_div);
    }
    if t.cold_effect >= 0 {
        return ColdOutcome::None("monstats coldeffect >= 0: never frozen");
    }
    if freeze_div == 0 {
        return ColdOutcome::None("MonsterFreezeDivisor 0 (the source asserts)");
    }
    ColdOutcome::Freeze { frames: len / freeze_div }
}

/// `SUNITDMG_ApplyColdState` for a monster (see [`freeze_outcome`]).
pub fn cold_outcome(len: i32, t: &ColdTarget, cold_div: i32) -> ColdOutcome {
    if len <= 0 {
        return ColdOutcome::None("no cold length");
    }
    if t.cold_effect == 0 {
        return ColdOutcome::None("monstats coldeffect 0: no cold state");
    }
    let mut frames = len;
    if t.cold_effect < 0 && cold_div != 0 {
        frames /= cold_div;
    }
    ColdOutcome::Cold { frames: frames.max(1), cold_effect: t.cold_effect }
}

/// `a * b / c` for the small values of the length rules (SOURCE: the small-value branch of
/// `MONSTERUNIQUE_CalculatePercentage`, D2MOO 2eef3a65 `MonsterUnique.cpp`; HYPOTHESIS: `DATATBLS_ApplyRatio`, whose
/// body is not in the D2MOO tree, is the same for these values). 0 when `c` is 0.
pub fn ratio(a: i32, b: i32, c: i32) -> i32 {
    if c == 0 {
        return 0;
    }
    ((a as i64) * (b as i64) / (c as i64)) as i32
}

/// The level ladder of an elemental length (SOURCE, D2MOO 2eef3a65 `SKILLS_GetElementalLength` in `D2Skills.cpp`
/// and `MISSILE_GetElementalLength` in `Missile.cpp`, identical): `len + levlen1 * (lvl - 1)` up to level 8, then
/// `levlen2` per level up to 16, then `levlen3`.
pub fn elemental_length_ladder(len: i32, lev_len: [i32; 3], level: i32) -> i32 {
    let extra = if level <= 8 {
        lev_len[0] * (level - 1)
    } else if level <= 16 {
        7 * lev_len[0] + (level - 8) * lev_len[1]
    } else {
        7 * lev_len[0] + 8 * lev_len[1] + (level - 16) * lev_len[2]
    };
    len + extra
}

/// `SKILLS_GetElementalLength` (SOURCE, see [`elemental_length_ladder`]): 0 at level 0; skills.txt `ELen` /
/// `ELevLen1..3`, plus `ApplyRatio(len, ELenSymPerCalc, 100)` when the synergy calc is set and not 0.
pub fn skill_elemental_length(len: i32, lev_len: [i32; 3], sym_bonus: i32, level: i32) -> i32 {
    if level <= 0 {
        return 0;
    }
    let n = elemental_length_ladder(len, lev_len, level);
    if sym_bonus != 0 { n + ratio(n, sym_bonus, 100) } else { n }
}

/// `MISSILE_GetElementalLength` (SOURCE): missiles.txt `ELen` at level 0, else the ladder of `ELevLen1..3`.
pub fn missile_elemental_length(len: i32, lev_len: [i32; 3], level: i32) -> i32 {
    if level <= 0 { len } else { elemental_length_ladder(len, lev_len, level) }
}

/// The cold and freeze lengths one missile hit puts into the damage (SOURCE, D2MOO 2eef3a65):
/// * `MISSILE_CalculateDamageData` (`Missile.cpp`): `EType` cold or frze -> `nColdLength` = the elemental length (of
///   the missile's skill when the row has a `Skill`, else of the row), times `SrcDam / 128` when the skill's
///   `SrcDam` is set (`MISSILE_CalculateFinalDamage`); every other `EType` gives no length;
/// * `MISSMODE_FillDamageParams`: `dwColdLen` = that stat;
/// * the missiles.txt damage function (`MissMode.cpp`): `SrvDmg02` (Ice Arrow) `dwFrzLen = ColdLen * max(dParam1, 0) /
///   100`, `dwColdLen = 0`; `SrvDmg04` (Ice Blast) `dwFrzLen = ColdLen`, `dwColdLen = 0`; `SrvDmg10` (Blades of Ice
///   cubes) `dwFrzLen = ColdLen`, the cold length stays.
///
/// Returns (cold, freeze) before the defender's resist.
pub fn missile_cold_lengths(etype: &str, length: i32, src_dam: i32, srv_dmg_func: u16, d_param1: i32) -> (i32, i32) {
    if !matches!(etype, "cold" | "frze") || length <= 0 {
        return (0, 0);
    }
    let cold = if src_dam != 0 { src_dam * length / 128 } else { length };
    match srv_dmg_func {
        2 => (0, ratio(cold, d_param1.max(0), 100)),
        4 => (0, cold),
        10 => (cold, cold),
        _ => (cold, 0),
    }
}

/// The damage columns of one skills.txt row for [`missile_cold_lengths`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillCold {
    /// skills.txt `EType`.
    pub etype: String,
    /// `SKILLS_GetElementalLength` at the level asked for, or why it is not known (an `ELenSymPerCalc` the calc
    /// evaluator does not read).
    pub length: Result<i32, String>,
    /// skills.txt `SrcDam`.
    pub src_dam: i32,
}

/// [`SkillCold`] of every skills.txt row by lower-case `skill` name, at `level`. `blvl(name)` is the level of
/// another skill for the `skill('X'.blvl)` terms of `ELenSymPerCalc`.
pub fn skill_cold_table(skills: &crate::skills::Tsv, level: i32, blvl: &dyn Fn(&str) -> Option<i32>) -> std::collections::BTreeMap<String, SkillCold> {
    let int = |r: &[String], c: &str| skills.get(r, c).trim().parse::<i32>().unwrap_or(0);
    skills
        .rows
        .iter()
        .filter(|r| !skills.get(r, "skill").is_empty())
        .map(|r| {
            let params: [i32; 8] = std::array::from_fn(|k| int(r, &format!("Param{}", k + 1)));
            let sym = skills.get(r, "ELenSymPerCalc").trim();
            let bonus = if sym.is_empty() { Ok(0) } else { eval_skill_calc(sym, &params, level, blvl).map_err(|e| format!("ELenSymPerCalc {sym}: {e}")) };
            let lev = [int(r, "ELevLen1"), int(r, "ELevLen2"), int(r, "ELevLen3")];
            let length = bonus.map(|b| skill_elemental_length(int(r, "ELen"), lev, b, level));
            (skills.get(r, "skill").to_ascii_lowercase(), SkillCold { etype: skills.get(r, "EType").to_owned(), length, src_dam: int(r, "SrcDam") })
        })
        .collect()
}

/// The (cold, freeze) lengths of one hit of missile `row` at `level` (`MISSILE_CalculateDamageData` choice, SOURCE):
/// a row with a `Skill` takes that skill's `EType` / length / `SrcDam` (`SrcDamage` -1 = no source damage); a row
/// without one its own `EType` / `ELen` ladder / `SrcDamage`. Then [`missile_cold_lengths`].
pub fn row_cold_lengths(row: &MissileRow, skills: &std::collections::BTreeMap<String, SkillCold>, level: i32) -> Result<(i32, i32), String> {
    if row.skill.is_empty() {
        let len = missile_elemental_length(row.elem_len, row.elem_lev_len, level);
        return Ok(missile_cold_lengths(&row.etype, len, row.src_damage, row.srv_dmg_func, row.d_param1));
    }
    let s = skills.get(&row.skill.to_ascii_lowercase()).ok_or_else(|| format!("skills.txt has no skill {}", row.skill))?;
    if !matches!(s.etype.as_str(), "cold" | "frze") {
        return Ok((0, 0));
    }
    let len = s.length.clone()?;
    let src = if row.src_damage == -1 || row.src_damage == 255 { 0 } else { s.src_dam };
    Ok(missile_cold_lengths(&s.etype, len, src, row.srv_dmg_func, row.d_param1))
}


/// The server hit functions whose damage is `SKILLS_ApplyAreaDamage` at the missile position (both return 1:
/// `SKILLS_ApplyAreaDamage` always returns 1, so SrvHit13's 3 is never reached).
pub fn is_area_hit_func(func: u16) -> bool {
    matches!(func, 1 | 13)
}

/// The units `SKILLS_ApplyAreaDamage(owner, x, y, radius, damage, 0)` damages (SOURCE, D2MOO 2eef3a65
/// `Skills.cpp`). Filter 0 becomes 0x8583, and `SKILLS_IterateAuraTargets` visits every unit except the owner
/// with `radius^2 >= PATH_ComputeSquaredDistance` (squared sub-tile distance, no root) that passes
/// `SKILLS_CheckAuraTarget(owner, unit, 0x8583)`:
/// * players (1) and monsters (2), not in the death or dead mode;
/// * `UNITFLAG_CANBEATTACKED` (0x80) and `UNITFLAG_ISVALIDTARGET` (0x400);
/// * hostile to the owner (0x8000);
/// * not in a town room (0x100). The targets carry no room, so this test is not applied here (HOST: the viewer
///   lets the player cast in the camp; the classic game has no casting in town).
/// The callback `SKILLS_AuraCallback_ApplyCopiedDamage` gives each one the same copied damage. A missile that hit
/// a unit runs this at the missile position, so the hit unit is in the list (distance 0) unless it moved away.
pub fn area_damage_targets(centre: [i64; 2], radius: i32, units: &[TargetUnit], owner: Option<UnitRef>) -> Vec<UnitRef> {
    if radius <= 0 {
        return Vec::new();
    }
    let r = radius as i64;
    units
        .iter()
        .filter(|u| Some(u.unit_ref()) != owner)
        .filter(|u| {
            let (dx, dy) = (u.cell[0] - centre[0], u.cell[1] - centre[1]);
            r * r >= dx * dx + dy * dy
        })
        .filter(|u| u.alive && u.attackable && u.hostile_to_owner)
        .map(TargetUnit::unit_ref)
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn srv_hit_area_radius_rule() {
        let p = [4, 0, 0, 0, 0, 0, 0, 14];
        assert_eq!(srv_hit_area_radius(0, "par1", &p, 1), Ok(4));
        assert_eq!(srv_hit_area_radius(0, "par8", &p, 1), Ok(14));
        assert_eq!(srv_hit_area_radius(3, "par1", &p, 1), Ok(3));
        assert_eq!(srv_hit_area_radius(0, "", &p, 1), Ok(1));
        assert_eq!(srv_hit_area_radius(0, "0", &p, 1), Ok(1));
        assert_eq!(srv_hit_area_radius(0, "6", &p, 1), Ok(6));
        assert_eq!(srv_hit_area_radius(0, "ln12", &p, 1), Ok(4));
        assert_eq!(srv_hit_area_radius(0, "ln18", &p, 3), Ok(4 + 2 * 14));
        assert_eq!(srv_hit_area_radius(0, "ln34/par5", &p, 1), Ok(1));
        assert_eq!(srv_hit_area_radius(0, "dm12", &p, 1), Ok(4));
        assert!(srv_hit_area_radius(0, "unknown_tok", &p, 1).is_err());
        assert!(srv_hit_area_radius(0, "par9", &p, 1).is_err());
        assert!(is_area_hit_func(1) && is_area_hit_func(13) && !is_area_hit_func(29));
    }

    #[test]
    fn deeply_nested_formulas_fail_bounded_instead_of_overflowing_the_stack() {
        let p = [0; 8];
        let ternaries = format!("{}0{}", "0?".repeat(200), ":0".repeat(200));
        assert!(eval_skill_calc(&ternaries, &p, 1, &|_| None).unwrap_err().contains("nested deeper"));
        let unaries = format!("{}1", "-".repeat(200));
        assert!(eval_skill_calc(&unaries, &p, 1, &|_| None).unwrap_err().contains("nested deeper"));
        let parens = format!("{}1{}", "(".repeat(200), ")".repeat(200));
        assert!(eval_skill_calc(&parens, &p, 1, &|_| None).unwrap_err().contains("nested deeper"));
        assert_eq!(eval_skill_calc(&format!("{}1", "-".repeat(20)), &p, 1, &|_| None), Ok(1));
        assert_eq!(eval_skill_calc("1?2?3:4:5", &p, 1, &|_| None), Ok(3));
    }

    /// Glacial Spike 55 at level 1 (installed skills.txt: auralencalc `ln34 * (100 + skill('Blizzard'.blvl) *
    /// par7) / 100`, Param3 50, Param4 3, Param7 3).
    #[test]
    fn skill_calc_and_glacial_spike_freeze_length() {
        let p = [4, 0, 50, 3, 0, 0, 3, 5];
        let gs = "ln34 * (100 + skill('Blizzard'.blvl) * par7) / 100";
        assert_eq!(eval_skill_calc(gs, &p, 1, &|s| (s == "Blizzard").then_some(0)), Ok(50));
        assert_eq!(eval_skill_calc(gs, &p, 1, &|s| (s == "Blizzard").then_some(1)), Ok(51));
        assert_eq!(eval_skill_calc(gs, &p, 3, &|s| (s == "Blizzard").then_some(10)), Ok(56 * 130 / 100));
        assert!(eval_skill_calc(gs, &p, 1, &|_| None).is_err());
        assert_eq!(eval_skill_calc("-(par1 + 2) * 3 - 7 / 2", &p, 1, &|_| None), Ok(-21));
        assert_eq!(eval_skill_calc("lvl*2", &p, 4, &|_| None), Ok(8));
        assert_eq!(eval_skill_calc("min(1,2)", &p, 1, &|_| None), Ok(1));
        assert_eq!(eval_skill_calc("max(lvl, 2) * 2", &p, 5, &|_| None), Ok(10));
        assert_eq!(eval_skill_calc("min((par1 + lvl -1), 3)", &p, 9, &|_| None), Ok(3));
        assert!(eval_skill_calc("min(1 2)", &p, 1, &|_| None).is_err());
        assert!(eval_skill_calc("par1 +", &p, 1, &|_| None).is_err());
        assert_eq!(srv_hit13_length(0, Ok(51)), Ok(51));
        assert_eq!(srv_hit13_length(40, Ok(51)), Ok(40));
    }

    #[test]
    fn skill_calc_comparisons_ternary_and_level_keywords() {
        let p = [4, 0, 50, 3, 0, 0, 3, 5];
        let miasma = "par4+min(((skill('Enhanced Entropy'.lvl)>0)?(skill('Enhanced Entropy'.lvl)*par5):0),100)";
        assert_eq!(eval_skill_calc(miasma, &p, 1, &|_| Some(0)), Ok(3));
        assert_eq!(eval_skill_calc(miasma, &p, 1, &|_| Some(2)), Ok(3));
        assert_eq!(eval_skill_calc("(lvl>=2)?10:20", &p, 2, &|_| None), Ok(10));
        assert_eq!(eval_skill_calc("(lvl>=2)?10:20", &p, 1, &|_| None), Ok(20));
        assert_eq!(eval_skill_calc("(lvl==1)+(lvl!=1)*5+(lvl<9)", &p, 1, &|_| None), Ok(2));
        assert_eq!(eval_skill_calc("blvl*2+ulvl", &p, 4, &|_| None), Ok(9));
        assert!(eval_skill_calc("lvl?1", &p, 1, &|_| None).is_err());
    }

    #[test]
    fn skill_calc_dm_stat_and_elem_tokens() {
        let p = [50, 500, 10, 90, 200, 25, 5, 80];
        let dm_levels: Vec<i32> = [1, 2, 3, 6, 20, 60, 99]
            .iter()
            .map(|&l| eval_skill_calc("dm12", &p, l, &|_| None).unwrap())
            .collect();
        assert_eq!(dm_levels, vec![117, 171, 212, 297, 428, 500, 500]);
        assert_eq!(eval_skill_calc("dm34", &p, 1, &|_| None), Ok(22));
        assert_eq!(eval_skill_calc("dm56", &p, 1, &|_| None), Ok(174));
        assert_eq!(eval_skill_calc("dm78", &p, 20, &|_| None), Ok(68));
        assert_eq!(eval_skill_calc("dm12", &p, 0, &|_| None), Ok(0));
        assert_eq!(eval_skill_calc("dm12", &p, -6, &|_| None), Ok(0));
        assert_eq!(eval_skill_calc("dm12", &[i32::MIN, i32::MAX, 0, 0, 0, 0, 0, 0], 20, &|_| None), Ok(1_460_288_879));
        assert!(eval_skill_calc("dm19", &p, 1, &|_| None).is_err());

        assert_eq!(eval_skill_calc("200", &p, 1, &|_| None), Ok(200));
        assert_eq!(eval_skill_calc("\"min(max(par3, 15), 200)\"", &p, 1, &|_| None), Ok(15));
        assert_eq!(eval_skill_calc("ln56", &p, 3, &|_| None), Ok(250));
        assert_eq!(eval_skill_calc("ln78", &p, 2, &|_| None), Ok(85));
        assert_eq!(eval_skill_calc("ln12", &[i32::MAX, i32::MAX, 0, 0, 0, 0, 0, 0], 3, &|_| None), Ok(i32::MAX));
        assert_eq!(eval_skill_calc("ln12", &[i32::MIN, i32::MAX, 0, 0, 0, 0, 0, 0], i32::MIN, &|_| None), Ok(i32::MIN));

        let dur = "(ln56*(100+stat('some_duration_mod'.accr)))/100";
        assert!(eval_skill_calc(dur, &p, 1, &|_| None).is_err());
        assert!(eval_skill_calc("edmn", &p, 1, &|_| None).is_err());
        assert!(eval_skill_calc("edmx", &p, 1, &|_| None).is_err());

        let zero_env = SkillCalcEnv {
            skill: &|_| Some(20),
            stat: &|_, _| Some(0),
            edmn: Some(0),
            edmx: Some(0),
        };
        assert_eq!(eval_skill_calc_env(dur, &p, 1, &zero_env), Ok(200));
        assert_eq!(eval_skill_calc_env("skill('Blizzard'.blvl) + stat('x'.accr) + edmx + edmn", &p, 1, &zero_env), Ok(20));

        let env = SkillCalcEnv {
            skill: &|name| (name == "Blizzard").then_some(5),
            stat: &|name, field| match (name, field) {
                ("some_duration_mod", "accr") => Some(50),
                ("x", "base") => Some(10),
                ("x", "mod") => Some(5),
                ("x", "accr") => Some(15),
                _ => None,
            },
            edmn: Some(40),
            edmx: Some(120),
        };
        assert_eq!(eval_skill_calc_env(dur, &p, 1, &env), Ok(300));
        assert_eq!(eval_skill_calc_env("STAT('x'.BASE) + Stat('x'.Mod) + stat('x'.accr)", &p, 1, &env), Ok(30));
        assert_eq!(eval_skill_calc_env("edmx - edmn + skill('Blizzard'.blvl)", &p, 1, &env), Ok(85));
        assert!(eval_skill_calc_env("stat('unknown'.accr)", &p, 1, &env).is_err());
        assert!(eval_skill_calc("stat('x'.bad)", &p, 1, &|_| None).is_err());
        assert!(eval_skill_calc("stat('unclosed", &p, 1, &|_| None).is_err());
        assert!(eval_skill_calc("stat(''.accr)", &p, 1, &|_| None).is_err());
        assert!(eval_skill_calc("skill(''.blvl)", &p, 1, &|_| Some(1)).is_err());

        assert!(eval_skill_calc("edmx + edmn", &p, 1, &|_| None).is_err());
        assert_eq!(eval_skill_calc_env("edmx + edmn", &p, 1, &zero_env), Ok(0));
        assert_eq!(skill_elem_damage_token(40, [25, 45, 60, 80, 100], 8, 0), 0);
        assert_eq!(skill_elem_damage_token(40, [25, 45, 60, 80, 100], 8, 1), 40);
        assert_eq!(skill_elem_damage_token(40, [25, 45, 60, 80, 100], 8, 8), 215);
        assert_eq!(skill_elem_damage_token(40, [25, 45, 60, 80, 100], 8, 9), 260);
        assert_eq!(skill_elem_damage_token(40, [25, 45, 60, 80, 100], 8, 17), 635);
        assert_eq!(skill_elem_damage_token(40, [25, 45, 60, 80, 100], 8, 23), 1015);
        assert_eq!(skill_elem_damage_token(40, [25, 45, 60, 80, 100], 8, 29), 1515);
        assert_eq!(skill_elem_damage_token(100, [0; 5], 7, 1), 50);
        assert_eq!(skill_elem_damage_token(i32::MAX, [i32::MAX, 0, 0, 0, 0], 30, 5), i32::MAX);
        assert_eq!(skill_elem_damage_token(0, [0, 0, 0, 0, i32::MAX], 30, i32::MAX), i32::MAX);
        assert_eq!(skill_elem_damage_token(i32::MIN, [i32::MIN, 0, 0, 0, 0], 30, 5), i32::MIN);
    }

    #[test]
    fn freeze_and_cold_rules() {
        // Hell Bovine, Normal (installed monstats.txt: coldeffect -50, ResCo empty).
        let cow = ColdTarget { cold_effect: -50, res_cold: 0, boss: false, uninterruptable: false };
        assert_eq!(freeze_outcome(length_after_cold_resist(51, cow.res_cold), &cow, 1, 1), ColdOutcome::Freeze { frames: 51 });
        assert_eq!(freeze_outcome(51, &cow, 2, 1), ColdOutcome::Freeze { frames: 25 });
        assert_eq!(length_after_cold_resist(51, 25), 38);
        assert_eq!(length_after_cold_resist(51, 100), 0);
        assert_eq!(length_after_cold_resist(51, 150), 0);
        assert_eq!(length_after_cold_resist(51, -150), 102);
        let boss = ColdTarget { boss: true, ..cow.clone() };
        assert_eq!(freeze_outcome(51, &boss, 1, 2), ColdOutcome::Cold { frames: 25, cold_effect: -50 });
        let immune = ColdTarget { cold_effect: 0, ..cow.clone() };
        assert!(matches!(freeze_outcome(51, &immune, 1, 1), ColdOutcome::None(_)));
        assert!(matches!(cold_outcome(51, &immune, 1), ColdOutcome::None(_)));
        let stiff = ColdTarget { uninterruptable: true, ..cow.clone() };
        assert!(matches!(freeze_outcome(51, &stiff, 1, 1), ColdOutcome::None(_)));
        assert!(matches!(freeze_outcome(0, &cow, 1, 1), ColdOutcome::None(_)));
        assert_eq!(cold_outcome(1, &cow, 4), ColdOutcome::Cold { frames: 1, cold_effect: -50 });
    }

    /// The cold lengths of the generic cold missiles (installed skills.txt columns, level 1; the GameFiles test in
    /// tests/missile_collision_rows.rs reads the real tables).
    #[test]
    fn missile_cold_length_rules() {
        // Ice Bolt: ELen 150, ELevLen 35/35/35.
        assert_eq!(skill_elemental_length(150, [35, 35, 35], 0, 1), 150);
        assert_eq!(skill_elemental_length(150, [35, 35, 35], 0, 0), 0);
        assert_eq!(skill_elemental_length(150, [35, 35, 35], 0, 9), 150 + 7 * 35 + 35);
        assert_eq!(skill_elemental_length(100, [0, 25, 50], 0, 20), 100 + 8 * 25 + 4 * 50);
        // Ice Blast: ELen 75, ELenSymPerCalc (skill('Glacial Spike'.blvl))*par7 = 10 at blvl 1 -> 75 + 7.
        assert_eq!(skill_elemental_length(75, [5, 5, 5], 10, 1), 82);
        assert_eq!(missile_elemental_length(30, [2, 2, 2], 0), 30);
        assert_eq!(missile_elemental_length(30, [2, 2, 2], 3), 34);
        // Generic: all cold; SrvDmg04 (Ice Blast) all freeze; SrvDmg02 dParam1 %; SrvDmg10 both.
        assert_eq!(missile_cold_lengths("cold", 150, 0, 0, 0), (150, 0));
        assert_eq!(missile_cold_lengths("frze", 150, 0, 0, 0), (150, 0));
        assert_eq!(missile_cold_lengths("fire", 150, 0, 0, 0), (0, 0));
        assert_eq!(missile_cold_lengths("cold", 82, 0, 4, 0), (0, 82));
        assert_eq!(missile_cold_lengths("cold", 100, 0, 2, 40), (0, 40));
        assert_eq!(missile_cold_lengths("cold", 100, 0, 10, 0), (100, 100));
        assert_eq!(missile_cold_lengths("cold", 100, 64, 0, 0), (50, 0));
        let mut skills = std::collections::BTreeMap::new();
        skills.insert("ice bolt".to_owned(), SkillCold { etype: "cold".into(), length: Ok(150), src_dam: 0 });
        skills.insert("ice blast".to_owned(), SkillCold { etype: "cold".into(), length: Ok(82), src_dam: 0 });
        skills.insert("fire bolt".to_owned(), SkillCold { etype: "fire".into(), length: Ok(0), src_dam: 0 });
        let row = |skill: &str, f: u16| MissileRow { name: "x".into(), skill: skill.into(), srv_dmg_func: f, ..Default::default() };
        assert_eq!(row_cold_lengths(&row("Ice Bolt", 0), &skills, 1), Ok((150, 0)));
        assert_eq!(row_cold_lengths(&row("Ice Blast", 4), &skills, 1), Ok((0, 82)));
        assert_eq!(row_cold_lengths(&row("Fire Bolt", 0), &skills, 1), Ok((0, 0)));
        assert!(row_cold_lengths(&row("Nope", 0), &skills, 1).is_err());
        let own = MissileRow { etype: "cold".into(), elem_len: 25, elem_lev_len: [5, 5, 5], ..Default::default() };
        assert_eq!(row_cold_lengths(&own, &skills, 2), Ok((30, 0)));
    }

    #[test]
    fn area_damage_targets_rule() {
        let owner = UnitRef { kind: UnitType::Player, id: 0 };
        let mut dead = TargetUnit::monster(4, [10, 10], 3);
        dead.alive = false;
        let mut friend = TargetUnit::monster(5, [10, 11], 3);
        friend.hostile_to_owner = false;
        let units = [
            TargetUnit::monster(1, [10, 10], 3),
            TargetUnit::monster(2, [14, 10], 3),
            TargetUnit::monster(3, [13, 13], 3),
            dead,
            friend,
            TargetUnit::monster(6, [7, 7], 1),
            TargetUnit::player(0, [10, 10]),
        ];
        // 4^2 = 16: (4, 0) is in, (3, 3) = 18 is out, (-3, -3) is out; the owner never.
        let ids: Vec<u32> = area_damage_targets([10, 10], 4, &units, Some(owner)).iter().map(|u| u.id).collect();
        assert_eq!(ids, vec![1, 2]);
        assert!(area_damage_targets([10, 10], 0, &units, Some(owner)).is_empty());
    }

    use super::*;
    use crate::missile_collision::{EndKind, UnknownPolicy, hit_result};
    use crate::skills::Tsv;

    /// Synthetic rows. The first ones carry the 3.3 `missiles.txt` values (SOURCE) that the guards read; the
    /// GameFiles test `tests/missile_collision_rows.rs` checks the installed rows. The `t_` rows are
    /// AUTHORED test rows that switch single flags.
    const HEADER: &str = "Missile\t*ID\tpSrvHitFunc\tVel\tMaxVel\tRange\tCollideType\tCollideKill\tCollideFriend\tLastCollide\tSize\tAlwaysExplode\tExplosion\tNextHit\tNextDelay\tPierce\tToHit";
    const ROWS: &[&str] = &[
        "firebolt\t58\t\t20\t20\t50\t3\t1\t\t1\t1\t\t\t\t\t\t",
        "fireball\t62\t1\t20\t20\t50\t3\t1\t\t1\t1\t\t\t\t\t\t",
        "glacialspike\t96\t13\t16\t16\t40\t3\t1\t\t1\t1\t\t\t\t\t\t",
        "frozenorb\t260\t29\t10\t10\t30\t3\t\t\t1\t1\t1\t\t\t\t\t",
        "t_nova\t9001\t\t24\t24\t14\t3\t\t\t\t1\t\t\t1\t10\t\t",
        "t_friend\t9002\t\t20\t20\t50\t3\t1\t1\t\t1\t\t\t\t\t\t",
        "t_arrow\t9003\t\t24\t24\t50\t3\t1\t\t1\t1\t\t\t1\t4\t1\t1",
        "t_ct1\t9004\t\t20\t20\t50\t1\t1\t\t1\t1\t\t\t\t\t\t",
        "t_ct2\t9005\t\t20\t20\t50\t2\t1\t\t1\t1\t\t\t\t\t\t",
        "t_ae\t9006\t77\t20\t20\t50\t3\t1\t\t1\t1\t1\t\t\t\t\t1",
        "t_expl\t9007\t\t20\t20\t50\t3\t1\t\t1\t1\t\t1\t\t\t\t",
        "t_ct5\t9008\t\t20\t20\t50\t5\t1\t\t1\t1\t\t\t\t\t\t",
        "t_ct6\t9009\t\t20\t20\t50\t6\t1\t\t1\t1\t\t\t\t\t\t",
        "t_ct7\t9010\t\t20\t20\t50\t7\t1\t\t1\t1\t\t\t\t\t\t",
        "t_ct8\t9011\t\t20\t20\t50\t8\t1\t\t1\t1\t\t\t\t\t\t",
    ];

    fn row(name: &str) -> MissileRow {
        let text = std::iter::once(HEADER)
            .chain(ROWS.iter().copied())
            .collect::<Vec<_>>()
            .join("\n");
        MissileRow::find(&Tsv::parse(text.as_bytes()), name).unwrap()
    }

    fn open_grid(w: u32, h: u32) -> CollisionGrid {
        let n = (w * h) as usize;
        let mut b = b"BMCOL151".to_vec();
        b.extend(w.to_le_bytes());
        b.extend(h.to_le_bytes());
        b.extend(vec![0u8; n]);
        b.extend(vec![1u8; n]);
        CollisionGrid::from_bmcol(&b).unwrap()
    }

    const CASTER: UnitRef = UnitRef {
        kind: UnitType::Player,
        id: 1,
    };

    fn centre(x: i64, y: i64) -> [i64; 2] {
        [x * 65536 + 0x8000, y * 65536 + 0x8000]
    }

    /// Fires `row` east from cell (2, 4) through `units` on an open 200x9 grid.
    fn shoot<R: HitRolls>(
        row: &MissileRow,
        units: &mut [TargetUnit],
        owner: Option<UnitRef>,
        rolls: R,
        setup: impl FnOnce(&mut MissileUnitState),
    ) -> (Contact, Vec<UnitHitOutcome>, MissileUnitState) {
        let g = open_grid(200, 9);
        let mut t = MissileTracer::new(row, centre(2, 4), [4096, 0], None, UnknownPolicy::Block);
        let mut c = UnitContact::new(row, units, owner, rolls);
        setup(&mut c.state);
        let end = fly(&g, &mut t, &mut c);
        (end, c.outcomes, c.state)
    }

    #[test]
    fn footprint_table() {
        let o = [10, 10];
        let at = |dx: i64, dy: i64| [10 + dx, 10 + dy];
        // point vs point
        assert!(footprints_touch(1, o, 1, o));
        assert!(!footprints_touch(1, at(1, 0), 1, o));
        // point vs plus, plus vs point
        for (m, u) in [(1, 2), (2, 1)] {
            assert!(footprints_touch(m, at(1, 0), u, o));
            assert!(footprints_touch(m, at(0, -1), u, o));
            assert!(!footprints_touch(m, at(1, 1), u, o));
        }
        // plus vs plus
        assert!(footprints_touch(2, at(1, 1), 2, o));
        assert!(footprints_touch(2, at(2, 0), 2, o));
        assert!(!footprints_touch(2, at(2, 1), 2, o));
        // point vs box, box vs point
        for (m, u) in [(1, 3), (3, 1)] {
            assert!(footprints_touch(m, at(1, 1), u, o));
            assert!(!footprints_touch(m, at(2, 0), u, o));
        }
        // plus vs box
        for (m, u) in [(2, 3), (3, 2)] {
            assert!(footprints_touch(m, at(2, 1), u, o));
            assert!(footprints_touch(m, at(-1, -2), u, o));
            assert!(!footprints_touch(m, at(2, 2), u, o));
        }
        // box vs box; unit sizes above 3 count as 3
        assert!(footprints_touch(3, at(2, -2), 3, o));
        assert!(!footprints_touch(3, at(3, 0), 3, o));
        assert!(footprints_touch(3, at(2, 2), 7, o));
        // size 0 units and missile sizes outside 1-3 never touch
        assert!(!footprints_touch(1, o, 0, o));
        assert!(!footprints_touch(0, o, 1, o));
        assert!(!footprints_touch(4, o, 1, o));
    }

    #[test]
    fn fire_bolt_hits_first_hostile_monster_and_is_removed() {
        let fb = row("firebolt");
        let mut units = [
            TargetUnit::monster(10, [30, 4], 1),
            TargetUnit::monster(11, [20, 4], 1),
        ];
        let (end, hits, state) = shoot(&fb, &mut units, Some(CASTER), AlwaysHit, |_| {});
        // The nearer monster is second in the list; the flight reaches it first (tick 19 at the library's
        // approved Fire Bolt speed).
        assert_eq!(
            end.end,
            End::Unit(UnitHit {
                cell: [20, 4],
                unit: 11
            })
        );
        assert_eq!(end.tick, 19);
        assert_eq!(hits.len(), 1);
        let h = &hits[0];
        assert!(h.guard.is_none() && h.damage && h.removed && h.hit_event && !h.pierced);
        assert_eq!(h.just_hit_until, None, "no NextHit");
        assert_eq!(
            state.last_collide,
            Some(UnitRef {
                kind: UnitType::Monster,
                id: 11
            })
        );
        assert_eq!(h.removed, hit_result(&fb, EndKind::Unit).removed);
    }

    #[test]
    fn caster_friends_dead_and_untargetable_units_are_passed() {
        let fb = row("firebolt");
        let mut caster = TargetUnit::player(1, [6, 4]);
        caster.hostile_to_owner = false;
        let friend = TargetUnit {
            hostile_to_owner: false,
            ..TargetUnit::monster(2, [9, 4], 1)
        };
        let dead = TargetUnit {
            alive: false,
            ..TargetUnit::monster(3, [12, 4], 1)
        };
        let shielded = TargetUnit {
            attackable: false,
            ..TargetUnit::monster(4, [15, 4], 1)
        };
        let mut units = [
            caster,
            friend,
            dead,
            shielded,
            TargetUnit::monster(5, [25, 4], 1),
        ];
        let (end, hits, _) = shoot(&fb, &mut units, Some(CASTER), AlwaysHit, |_| {});
        assert_eq!(hits.len(), 1, "the find skips them; the handler never runs");
        assert_eq!(
            end.end,
            End::Unit(UnitHit {
                cell: [25, 4],
                unit: 5
            })
        );

        let s = MissileUnitState::new(&fb, Some(CASTER));
        assert_eq!(find_guard(&fb, &s, &units[0], 0), Err(Guard::LastCollide));
        assert_eq!(find_guard(&fb, &s, &units[1], 0), Err(Guard::Friend));
        assert_eq!(find_guard(&fb, &s, &units[2], 0), Err(Guard::NotTarget));
        assert_eq!(find_guard(&fb, &s, &units[3], 0), Err(Guard::NotTarget));
    }

    #[test]
    fn collide_friend_hits_friends_and_without_last_collide_even_the_caster() {
        let r = row("t_friend"); // CollideFriend 1, LastCollide 0
        let friend = TargetUnit {
            hostile_to_owner: false,
            ..TargetUnit::monster(2, [12, 4], 1)
        };
        let mut units = [friend.clone()];
        let (end, _, _) = shoot(&r, &mut units, Some(CASTER), AlwaysHit, |_| {});
        assert_eq!(
            end.end,
            End::Unit(UnitHit {
                cell: [12, 4],
                unit: 2
            })
        );
        // SOURCE consequence: only LastCollide protects the caster from a CollideFriend missile. The player is a
        // plus shape, so the point missile touches it from the cell before.
        let mut caster = TargetUnit::player(1, [7, 4]);
        caster.hostile_to_owner = false;
        let mut units = [caster];
        let (end, _, _) = shoot(&r, &mut units, Some(CASTER), AlwaysHit, |_| {});
        assert_eq!(
            end.end,
            End::Unit(UnitHit {
                cell: [6, 4],
                unit: 1
            })
        );
        // No owner: hostility is not tested at all.
        let mut units = [friend];
        let (end, _, _) = shoot(&row("firebolt"), &mut units, None, AlwaysHit, |_| {});
        assert_eq!(
            end.end,
            End::Unit(UnitHit {
                cell: [12, 4],
                unit: 2
            })
        );
    }

    #[test]
    fn collide_type_modes() {
        let p = TargetUnit {
            hostile_to_owner: true,
            ..TargetUnit::player(7, [12, 4])
        };
        let m = TargetUnit::monster(8, [20, 4], 1);
        let good = TargetUnit {
            good_alignment: true,
            ..TargetUnit::monster(9, [12, 4], 1)
        };
        // CollideType 2 passes players and hits the monster.
        let mut units = [p.clone(), m.clone()];
        let (end, _, _) = shoot(&row("t_ct2"), &mut units, Some(CASTER), AlwaysHit, |_| {});
        assert_eq!(
            end.end,
            End::Unit(UnitHit {
                cell: [20, 4],
                unit: 8
            })
        );
        // CollideType 1 passes plain monsters and hits the player (plus shape: one cell early).
        let mut units = [m.clone(), p];
        let (end, _, _) = shoot(&row("t_ct1"), &mut units, Some(CASTER), AlwaysHit, |_| {});
        assert_eq!(
            end.end,
            End::Unit(UnitHit {
                cell: [11, 4],
                unit: 7
            })
        );
        // CollideType 1 tests only the PLAYER bit (and the barrier). A good monster alone marks
        // MONSTER, so no unit is looked for at all: no contact, and the last-collide slot keeps the caster.
        let mut units = [good.clone()];
        let (end, hits, state) = shoot(&row("t_ct1"), &mut units, Some(CASTER), AlwaysHit, |_| {});
        assert!(hits.is_empty(), "{hits:?}");
        assert!(matches!(end.end, End::RangeEnd { .. }));
        assert_eq!(state.last_collide, Some(CASTER));
        // With a player whose plus marks the step, the find runs and takes the first unit in list order that
        // passes the callback: the good monster. The handler refuses it (PLAYERKILL), the missile survives that
        // tick and flies on; the last-collide slot then holds the monster.
        let near = TargetUnit {
            hostile_to_owner: true,
            ..TargetUnit::player(7, [12, 5])
        };
        let mut units = [good, near];
        let (end, hits, state) = shoot(&row("t_ct1"), &mut units, Some(CASTER), AlwaysHit, |_| {});
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!((hits[0].unit.id, hits[0].guard, hits[0].cell), (9, Some(Guard::Mode), [12, 4]));
        assert!(!hits[0].removed && !hits[0].damage);
        assert!(matches!(end.end, End::RangeEnd { .. }));
        assert_eq!(state.last_collide.map(|u| u.id), Some(9));
    }

    /// The CollideType move mask gates the unit find (SOURCE classic `MISSMODE_HandleMissileCollision`
    /// with `COLLISION_CheckMaskWithSize`, `gtMissileCollisionModes`), for types 1, 2, 3, 5, 6, 7 and 8 in one run.
    #[test]
    fn collide_type_mask_gate() {
        let player = || TargetUnit {
            hostile_to_owner: true,
            ..TargetUnit::player(7, [12, 4])
        };
        let monster = || TargetUnit::monster(8, [12, 4], 1);
        let hit = |name: &str, units: &mut [TargetUnit]| {
            let (end, hits, _) = shoot(&row(name), units, Some(CASTER), AlwaysHit, |_| {});
            (end.end, hits.iter().map(|h| (h.unit.id, h.guard)).collect::<Vec<_>>())
        };
        // 2 and 5 (MONSTER | BARRIER): the monster is hit, a player alone is passed.
        for name in ["t_ct2", "t_ct5"] {
            let (end, hits) = hit(name, &mut [monster()]);
            assert_eq!(hits, [(8, None)], "{name}");
            assert!(matches!(end, End::Unit(UnitHit { unit: 8, .. })), "{name}");
            let (end, hits) = hit(name, &mut [player()]);
            assert!(hits.is_empty() && matches!(end, End::RangeEnd { .. }), "{name}: {hits:?}");
        }
        // 3 (firebolt) and 8 (MONSTER | PLAYER | BARRIER, 8 also WALL): both are hit.
        for name in ["firebolt", "t_ct8"] {
            assert_eq!(hit(name, &mut [monster()]).1, [(8, None)], "{name}");
            assert_eq!(hit(name, &mut [player()]).1, [(7, None)], "{name}");
        }
        // 6 (BARRIER only, no callback) and 7 (MISSILE only, the CanMissileDestroy callback): no unit is ever
        // looked for, whatever stands in the path.
        for name in ["t_ct6", "t_ct7"] {
            let (end, hits) = hit(name, &mut [monster(), player(), TargetUnit::monster(9, [20, 4], 3)]);
            assert!(hits.is_empty(), "{name}: {hits:?}");
            assert!(matches!(end, End::RangeEnd { .. }), "{name}: {end:?}");
        }
        // The gate itself: a size-1 unit marks the plus, one cell outside its unit-find footprint (a point).
        let m1 = TargetUnit::monster(1, [10, 10], 1);
        assert_eq!(unit_bits_at(mask::MONSTER, std::slice::from_ref(&m1), [11, 10], 1), mask::MONSTER);
        assert!(!footprints_touch(1, [11, 10], 1, [10, 10]));
        assert_eq!(unit_bits_at(mask::PLAYER, std::slice::from_ref(&m1), [10, 10], 1), 0);
        assert_eq!(unit_bits_at(mask::MONSTER, std::slice::from_ref(&m1), [11, 11], 1), 0);
        // Box missile against a size-3 unit: dx, dy <= 2. Missile size 0 tests the point. Larger sizes: every bit.
        let m3 = TargetUnit::monster(3, [10, 10], 3);
        assert_eq!(unit_bits_at(mask::MONSTER, std::slice::from_ref(&m3), [12, 12], 3), mask::MONSTER);
        assert_eq!(unit_bits_at(mask::MONSTER, std::slice::from_ref(&m3), [13, 12], 3), 0);
        assert_eq!(unit_bits_at(mask::MONSTER, std::slice::from_ref(&m1), [10, 10], 0), mask::MONSTER);
        assert_eq!(unit_bits_at(0x184, &[], [10, 10], 4), 0x184);
        // Dead units mark the corpse bit, which no CollideType tests; size 0 marks nothing.
        let dead = TargetUnit { alive: false, ..m1.clone() };
        assert_eq!(unit_bits_at(0xFFFF, std::slice::from_ref(&dead), [10, 10], 1), 0);
        assert_eq!(unit_bits_at(0xFFFF, &[TargetUnit::monster(4, [10, 10], 0)], [10, 10], 1), 0);
        // A friendly player beside the path opens the gate for a type 3 missile; the find then takes the
        // monster on it. A mask of 0 never finds.
        let side = TargetUnit { hostile_to_owner: false, ..TargetUnit::player(5, [10, 11]) };
        let fb = row("firebolt");
        let state = MissileUnitState::new(&fb, Some(CASTER));
        let units = [side, m1.clone()];
        assert_eq!(find_target(&fb, &state, &units, [10, 10], 1, 0), Some(1));
        assert_eq!(find_target_masked(&fb, &state, &units, [10, 10], 1, 0, 0), None);
        // Types 2, 3, 5 and 8: every unit their callback takes marks a bit of their mask on at least the cells the
        // unit find tests, so the gate never removes a find there. CollideType 1 likewise for players. Exhaustive
        // over missile sizes, unit sizes and offsets.
        let mut checked = 0;
        for name in ["t_ct2", "firebolt", "t_ct5", "t_ct8", "t_ct1"] {
            let r = row(name);
            let st = MissileUnitState::new(&r, Some(CASTER));
            for ms in 1..=3u8 {
                for us in 0..=3u8 {
                    for dx in -3..=3i64 {
                        for dy in -3..=3i64 {
                            let cell = [10 + dx, 10 + dy];
                            let p = TargetUnit { hostile_to_owner: true, size: us, ..TargetUnit::player(7, cell) };
                            for u in [p, TargetUnit::monster(8, cell, us)] {
                                let old = (u.alive
                                    && footprints_touch(ms, [10, 10], u.size, u.cell)
                                    && find_guard(&r, &st, &u, 0).is_ok())
                                .then_some(0);
                                let new = find_target_masked(&r, &st, std::slice::from_ref(&u), [10, 10], ms, 0, r.move_test_mask());
                                assert_eq!(new, old, "{name} ms {ms} {u:?}");
                                checked += 1;
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(checked, 5 * 3 * 4 * 49 * 2);
        // CollideType 1: a good monster that the callback takes is found only with a player's mark at the step.
        let g = TargetUnit { good_alignment: true, ..TargetUnit::monster(9, [10, 10], 2) };
        let r1 = row("t_ct1");
        let s1 = MissileUnitState::new(&r1, Some(CASTER));
        assert!(find_guard(&r1, &s1, &g, 0).is_ok() && footprints_touch(1, [10, 10], 2, [10, 10]));
        assert_eq!(find_target(&r1, &s1, std::slice::from_ref(&g), [10, 10], 1, 0), None);
        let p = TargetUnit { hostile_to_owner: true, ..TargetUnit::player(7, [10, 11]) };
        assert_eq!(find_target(&r1, &s1, &[g, p], [10, 10], 1, 0), Some(0));
    }

    #[test]
    fn next_hit_delay_blocks_repeat_hits_for_next_delay_frames() {
        let nova = row("t_nova"); // CollideKill 0, NextHit 1, NextDelay 10, LastCollide 0
        let mut units = [
            TargetUnit::monster(1, [5, 4], 1),
            TargetUnit::monster(2, [8, 4], 1),
        ];
        let (end, hits, _) = shoot(&nova, &mut units, Some(CASTER), AlwaysHit, |_| {});
        assert!(
            matches!(end.end, End::RangeEnd { .. }),
            "CollideKill 0: it survives every hit"
        );
        let ids: Vec<_> = hits.iter().map(|h| h.unit.id).collect();
        assert_eq!(ids, [1, 2]);
        assert!(
            hits.iter()
                .all(|h| !h.removed && h.damage && h.guard.is_none())
        );
        assert_eq!(hits[0].just_hit_until, Some(hits[0].frame + 10));
        assert_eq!(units[0].just_hit_until, hits[0].just_hit_until);

        // A second nova from the same frame finds both units just hit and passes through them.
        let (_, hits2, _) = shoot(&nova, &mut units, Some(CASTER), AlwaysHit, |_| {});
        assert!(hits2.is_empty());
        // Ten frames later the state is gone.
        let g = open_grid(200, 9);
        let mut t = MissileTracer::new(&nova, centre(2, 4), [4096, 0], None, UnknownPolicy::Block);
        let mut c = UnitContact::new(&nova, &mut units, Some(CASTER), AlwaysHit);
        c.frame0 = 10;
        fly(&g, &mut t, &mut c);
        assert_eq!(c.outcomes.len(), 2);
    }

    #[test]
    fn pierce_passes_through_while_the_index_lasts() {
        let arrow = row("t_arrow"); // Pierce 1, ToHit 1, CollideKill 1, NextHit 1 / 4
        let line = || -> Vec<TargetUnit> {
            (0..4)
                .map(|k| TargetUnit::monster(20 + k, [10 + 6 * k as i64, 4], 1))
                .collect()
        };
        let mut units = line();
        let (end, hits, state) = shoot(&arrow, &mut units, Some(CASTER), AlwaysHit, |s| {
            s.owner_has_pierce = true;
            s.pierce_index = 2;
        });
        assert_eq!(
            hits.iter().map(|h| h.pierced).collect::<Vec<_>>(),
            [true, true, false]
        );
        assert!(hits.iter().all(|h| h.damage));
        assert_eq!(
            end.end,
            End::Unit(UnitHit {
                cell: [22, 4],
                unit: 22
            })
        );
        assert_eq!(state.pierce_index, 0);
        // A pierce index without an owner pierce stat does nothing.
        let mut units = line();
        let (end, hits, _) = shoot(&arrow, &mut units, Some(CASTER), AlwaysHit, |s| {
            s.pierce_index = 2
        });
        assert_eq!((hits.len(), end.end.kind()), (1, EndKind::Unit));
        // Nor without an owner.
        let mut units = line();
        let (_, hits, _) = shoot(&arrow, &mut units, None, AlwaysHit, |s| {
            s.owner_has_pierce = true;
            s.pierce_index = 2;
        });
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn pierce_roll() {
        assert_eq!(roll_pierce_index(0, 1), 0);
        assert_eq!(roll_pierce_index(100, 12345), 4);
        // Seed low 1, high 666: the first roll is (666 + 0x6AC690C5) % 100 = 51.
        assert_eq!((666u64 + 0x6AC6_90C5) % 100, 51);
        assert_eq!(roll_pierce_index(51, 1), 0);
        assert!(roll_pierce_index(52, 1) >= 1);
        for seed in 0..200 {
            let n = roll_pierce_index(40, seed);
            assert!(n <= 4);
            assert_eq!(n, roll_pierce_index(40, seed), "deterministic");
        }
    }

    struct Miss;
    impl HitRolls for Miss {
        fn to_hit(&mut self, _: i32, _: &TargetUnit) -> bool {
            false
        }
    }

    struct MissKeep;
    impl HitRolls for MissKeep {
        fn to_hit(&mut self, _: i32, _: &TargetUnit) -> bool {
            false
        }
        fn srv_hit(&mut self, func: u16, _: Option<&TargetUnit>, _: i32) -> Option<u32> {
            (func == 77).then_some(4)
        }
    }

    #[test]
    fn to_hit_miss_removes_the_missile_without_damage() {
        let arrow = row("t_arrow");
        let mut units = [TargetUnit::monster(30, [12, 4], 1)];
        let (end, hits, state) = shoot(&arrow, &mut units, Some(CASTER), Miss, |s| {
            s.owner_has_pierce = true;
            s.pierce_index = 3;
            s.to_hit_stat = 50;
        });
        let h = &hits[0];
        assert!(h.to_hit_failed && h.removed && !h.damage && h.hit_event);
        assert_eq!(
            h.just_hit_until,
            Some(h.frame + 4),
            "NextHit applies on a miss too"
        );
        assert_eq!(end.end.kind(), EndKind::Unit);
        // SOURCE: the pierce index was already used up before the roll.
        assert_eq!(state.pierce_index, 2);
        // Rows without ToHit never roll.
        let mut units = [TargetUnit::monster(30, [12, 4], 1)];
        let (_, hits, _) = shoot(&row("firebolt"), &mut units, Some(CASTER), Miss, |_| {});
        assert!(!hits[0].to_hit_failed && hits[0].damage);
        // AlwaysExplode with a hit function that returns bit 4 keeps the missile after a miss.
        let mut units = [TargetUnit::monster(30, [12, 4], 1)];
        let (end, hits, _) = shoot(&row("t_ae"), &mut units, Some(CASTER), MissKeep, |_| {});
        assert!(hits[0].to_hit_failed && !hits[0].removed);
        assert_eq!(hits[0].srv_hit_return, Some(4));
        assert!(matches!(end.end, End::RangeEnd { .. }));
    }

    #[test]
    fn hit_functions_set_removal_and_damage() {
        // Fire Ball: function 1 returns 1, removed; its area damage replaces the missile's own damage.
        let mut units = [TargetUnit::monster(40, [12, 4], 1)];
        let (_, hits, _) = shoot(
            &row("fireball"),
            &mut units,
            Some(CASTER),
            AlwaysHit,
            |_| {},
        );
        assert_eq!(
            (hits[0].srv_hit_func, hits[0].srv_hit_return),
            (Some(1), Some(1))
        );
        assert!(hits[0].removed && !hits[0].damage);
        // Glacial Spike: function 13, removed.
        let mut units = [TargetUnit::monster(40, [12, 4], 1)];
        let (_, hits, _) = shoot(
            &row("glacialspike"),
            &mut units,
            Some(CASTER),
            AlwaysHit,
            |_| {},
        );
        assert!(hits[0].removed);
        // Frozen Orb: function 29 returns 2 while frames remain. It survives and damages, LastCollide keeps it
        // off the same unit, and it goes on to the next one.
        let mut units = [
            TargetUnit::monster(41, [5, 4], 1),
            TargetUnit::monster(42, [9, 4], 1),
        ];
        let fo = row("frozenorb");
        let (end, hits, _) = shoot(&fo, &mut units, Some(CASTER), AlwaysHit, |_| {});
        assert_eq!(hits.iter().map(|h| h.unit.id).collect::<Vec<_>>(), [41, 42]);
        assert!(
            hits.iter()
                .all(|h| !h.removed && h.damage && h.srv_hit_return == Some(2))
        );
        assert!(matches!(end.end, End::RangeEnd { .. }));
        // Explosion rows start at 0: CollideKill removes them, but no damage of their own.
        let mut units = [TargetUnit::monster(40, [12, 4], 1)];
        let (_, hits, _) = shoot(&row("t_expl"), &mut units, Some(CASTER), AlwaysHit, |_| {});
        assert!(hits[0].removed && !hits[0].damage);
        // The unit outcome agrees with hit_result for every plain hit.
        for n in [
            "firebolt",
            "fireball",
            "glacialspike",
            "frozenorb",
            "t_nova",
            "t_expl",
        ] {
            let r = row(n);
            let mut units = [TargetUnit::monster(40, [12, 4], 1)];
            let (_, hits, _) = shoot(&r, &mut units, Some(CASTER), AlwaysHit, |_| {});
            assert_eq!(
                hits[0].removed,
                hit_result(&r, EndKind::Unit).removed,
                "{n}"
            );
        }
    }

    #[test]
    fn big_monster_is_hit_one_cell_early_and_off_axis() {
        // A size-3 monster two rows off the flight line: the point missile at y 4 touches its box at y 5.
        let fb = row("firebolt");
        let mut units = [TargetUnit::monster(50, [20, 5], 3)];
        let (end, _, _) = shoot(&fb, &mut units, Some(CASTER), AlwaysHit, |_| {});
        // The box spans x 19-21 and y 4-6.
        assert_eq!(
            end.end,
            End::Unit(UnitHit {
                cell: [19, 4],
                unit: 50
            })
        );
        // Two rows off, it is missed.
        let mut units = [TargetUnit::monster(50, [20, 6], 3)];
        let (end, _, _) = shoot(&fb, &mut units, Some(CASTER), AlwaysHit, |_| {});
        assert!(matches!(end.end, End::RangeEnd { .. }));
    }

    #[test]
    fn world_placement_and_list_order() {
        let fb = row("firebolt");
        let a = TargetUnit::monster(60, [0, 0], 2).at_world(40.5, 8.5); // cell (20, 4)
        assert_eq!(a.cell, [20, 4]);
        let b = TargetUnit::monster(61, [20, 4], 1);
        let mut units = [b.clone(), a.clone()];
        let (end, _, _) = shoot(&fb, &mut units, Some(CASTER), AlwaysHit, |_| {});
        // Unit 61 is a point at (20, 4). Unit 60 (plus) is touched from (19, 4), one cell earlier, so it is hit
        // first although it is second in the list. List order only decides within one tested cell.
        assert_eq!(
            end.end,
            End::Unit(UnitHit {
                cell: [19, 4],
                unit: 60
            })
        );
        // Two units touching the same cell: the first in list order is hit (AUTHORED order).
        let c = TargetUnit::monster(62, [20, 4], 1);
        for (first, second) in [(&b, &c), (&c, &b)] {
            let mut units = [first.clone(), second.clone()];
            let (end, _, _) = shoot(&fb, &mut units, Some(CASTER), AlwaysHit, |_| {});
            assert_eq!(
                end.end,
                End::Unit(UnitHit {
                    cell: [20, 4],
                    unit: first.id
                })
            );
        }
    }
}
