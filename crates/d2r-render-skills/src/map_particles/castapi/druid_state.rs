//! druid-recast 1212: the state semantics of Armageddon (249) and Hurricane (250).
//!
//! SOURCE (D2MOO 2eef3a65, public legacy code reconstruction of 1.14d; D2R parity is a HYPOTHESIS):
//! - `SKILLS_SrvDo124_Armageddon_Hurricane` (`D2Game/src/SKILLS/SkillDruid.cpp`): a cast looks up the caster's stat
//!   list of the skill's `aurastate`. Only when there is none does it allocate one and set the state; otherwise it
//!   keeps the list. Either way it moves the list's end to `now + auralencalc`, deletes the caster's active-state event
//!   of the skill and sets a new one at `now + Param4`, and rolls a new Param1 seed. A recast therefore refreshes the
//!   one state of the caster (new end, new tick phase, new seed); it never adds a second one.
//! - `SKILLS_SrvDo146_PeriodicRandomMissile` (Armageddon, state 145 `srvactivefunc`): every Param4 frames while the
//!   state is up, one point within aurarange of the caster (up to five tries), the server missile and
//!   `SUNITMSG_QueueSkillEvent(caster, 0, skill, level, x, y, 0)`: the clients get one `0xA3` per meteor. The skill's
//!   client function is `cltprgfunc1` 92 (DualMissileWithZ): the classic client draws the meteor from that event.
//!   states.txt row 145 has no `cltactivefunc`, so the client has no meteor clock of its own.
//! - Hurricane (state 144): `srvactivefunc` 145 (damage only, no message) and `cltactivefunc` 90: the client makes the
//!   wind and debris every client frame while the state is on the unit. One state, one emitter.
//!
//! Host:
//! - Offline [`refresh_on`] (default on; `D2R_DRUID_STATE_REFRESH=0` = the former stacking): a recast of 249 / 250
//!   ends the caster's running ticker of that skill before the new one starts (cast `start_ticker`), so one
//!   ticker runs per caster and skill. Units already made keep flying (the classic missiles are independent units).
//! - Connected play publishes a complete frame before processing casts. Only a
//!   confirmed state starts a ticker. A pose, request, recast or a gap between
//!   meteors leaves it alone. The offline stage and viewer publish no frame.
//! - One queue per (caster, activation) keeps every 249 point in receipt order.
//!   The host converts act coordinates to plan coordinates before publication.

use crate::world_frame::DruidState;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

pub const ARMAGEDDON: u32 = 249;
pub const HURRICANE: u32 = 250;
pub const REFRESH_ENV: &str = "D2R_DRUID_STATE_REFRESH";
pub const SERVER_ENV: &str = "D2R_CLIENT_SERVER_DRUID";
/// Whether a recast of `skill` refreshes the caster's one state (249 / 250; default on, `=0` off).
pub fn refresh_on(skill: u32) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::skill_identity::retail(skill)
        && matches!(skill, ARMAGEDDON | HURRICANE)
        && *ON.get_or_init(|| refresh_switch(std::env::var(REFRESH_ENV).ok().as_deref()))
}

/// The refresh switch value: on unless `0`.
pub fn refresh_switch(v: Option<&str>) -> bool {
    v.map_or(true, |v| v.trim() != "0")
}

static SERVER: AtomicBool = AtomicBool::new(false);
static CONNECTED: AtomicBool = AtomicBool::new(false);
static LOCAL: Mutex<Option<u32>> = Mutex::new(None);
static HELD: Mutex<Vec<DruidState>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn trace_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_DRUID_TRACE").is_ok_and(|v| v.trim() == "1"))
}

pub fn trace(state: &DruidState, event: &str, detail: std::fmt::Arguments<'_>) {
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    if trace_on() && COUNT.fetch_add(1, Ordering::Relaxed) < 4096 {
        eprintln!(
            "druid {event} player={} skill={} activation={} generation={} {detail}",
            state.player,
            state.skill,
            state.activation,
            state.remote_generation.unwrap_or(0)
        );
    }
}

pub fn trace_active(player: u32, skill: u32, event: &str, detail: std::fmt::Arguments<'_>) {
    if trace_on()
        && let Some(state) = lock(&HELD).iter().find(|a| a.player == player && a.skill == skill)
    {
        trace(state, event, detail);
    }
}

pub fn set_server(on: bool) {
    SERVER.store(on, Ordering::Relaxed);
}

pub fn server_on() -> bool {
    SERVER.load(Ordering::Relaxed)
}

pub fn set_local(id: Option<u32>) {
    *lock(&LOCAL) = id;
}

pub fn local() -> Option<u32> {
    *lock(&LOCAL)
}

pub fn state_skill(skill: u32) -> bool {
    crate::skill_identity::retail(skill) && matches!(skill, ARMAGEDDON | HURRICANE)
}

/// The connected feed is authoritative even when empty, before the first cast.
/// The stage and frame bench use the same host without publishing this feed.
pub fn connected() -> bool {
    server_on() && CONNECTED.load(Ordering::Relaxed)
}

pub fn server_driven(caster: Option<u32>) -> bool {
    caster.is_some() && connected()
}

/// Reconcile on the frame thread. Report retired owners even when their GUID and
/// skill reappear between frames. Do not lose points between 25 Hz ticker steps.
pub fn replace(mut next: Vec<DruidState>) -> Vec<(u32, u32)> {
    if !server_on() {
        return Vec::new();
    }
    CONNECTED.store(true, Ordering::Relaxed);
    next.retain(|a| crate::skill_identity::retail(a.skill));
    let mut held = lock(&HELD);
    let mut ended = Vec::new();
    for mut old in held.drain(..) {
        if let Some(new) =
            next.iter_mut().find(|n| (n.player, n.skill, n.remote_generation, n.activation) == (old.player, old.skill, old.remote_generation, old.activation))
        {
            old.meteors_xz.append(&mut new.meteors_xz);
            new.meteors_xz = old.meteors_xz;
        } else {
            let replaced = next.iter().any(|a| a.player == old.player && a.skill == old.skill);
            trace(&old, "end", format_args!("cause={}", if replaced { "replacement" } else { "absent" }));
            ended.push((old.player, old.skill));
        }
    }
    *held = next;
    ended
}

/// Called after the current generation of drawn actors has been sampled.
pub fn owners() -> Vec<(u32, u32, Option<u32>)> {
    lock(&HELD).iter().map(|a| (a.player, a.skill, a.remote_generation)).collect()
}

/// Only for the initial bind of a confirmed ticker, before any drain.
/// Unknown or contended state has no speculative lead.
#[cfg(feature = "map-viewer")]
pub(in crate::map_particles) fn no_pending_rock(player: u32) -> bool {
    connected() && HELD.try_lock().is_ok_and(|held| {
        // Every caster uses the same scene model. Another owner's point
        // can also demand that model immediately.
        held.iter().any(|a| a.player == player && a.skill == ARMAGEDDON && a.remote_generation.is_none())
            && held.iter().filter(|a| a.skill == ARMAGEDDON).all(|a| a.meteors_xz.is_empty())
    })
}

pub fn take_meteors(player: u32) -> Vec<[f32; 2]> {
    if !crate::skill_identity::retail(ARMAGEDDON) {
        return Vec::new();
    }
    lock(&HELD).iter_mut().find(|a| a.player == player && a.skill == ARMAGEDDON).map(|a| std::mem::take(&mut a.meteors_xz)).unwrap_or_default()
}

pub fn held(player: u32, skill: u32) -> bool {
    lock(&HELD).iter().any(|a| a.player == player && a.skill == skill)
}

pub fn ticker_done(skill: u32, caster: Option<u32>, frame: u32, end: u32) -> bool {
    if let Some(player) = caster.filter(|_| connected()) { !held(player, skill) } else { frame >= end }
}

pub fn reset() {
    for old in lock(&HELD).drain(..) {
        trace(&old, "end", format_args!("cause=reset"));
    }
    set_local(None);
    CONNECTED.store(false, Ordering::Relaxed);
}

thread_local! {
    static TICK_CASTER: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// cast `tick_one` sets it before each ticker frame: the running ticker's `other` caster.
pub fn set_tick_caster(other: Option<u32>) {
    TICK_CASTER.with(|c| c.set(other));
}

pub fn tick_caster() -> Option<u32> {
    TICK_CASTER.with(|c| c.get())
}

#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_switch_is_on_unless_zero() {
        assert!(refresh_switch(None));
        assert!(refresh_switch(Some("1")));
        assert!(!refresh_switch(Some("0")));
        assert!(!refresh_switch(Some(" 0 ")));
    }

    fn state(player: u32, skill: u32, activation: u64) -> DruidState {
        DruidState { player, skill, activation, remote_generation: (player != 3).then_some(1), meteors_xz: Vec::new() }
    }

    #[test]
    fn druid_server_membership_precedes_cast_and_outlives_the_table() {
        let _g = lock(&TEST_LOCK);
        reset();
        set_server(true);
        set_local(Some(3));
        assert!(!server_driven(Some(3)), "offline stage");
        assert!(ticker_done(250, Some(7), 260, 260));
        replace(vec![]);
        for caster in [3, 7] {
            assert!(server_driven(Some(caster)), "no local picks before confirmation");
            assert!(ticker_done(249, Some(caster), 1, 260), "refused cast");
        }
        let both = vec![state(3, 250, 1), state(7, 250, 2), state(7, 249, 3)];
        assert!(replace(both.clone()).is_empty());
        assert!(replace(both).is_empty(), "recast preserves one activation");
        assert_eq!(owners().len(), 3);
        assert_eq!(replace(vec![state(7, 250, 2)]), vec![(3, 250), (7, 249)]);
        assert!(ticker_done(250, Some(3), 5, 260));
        assert!(ticker_done(249, Some(7), 5, 260));
        assert!(!ticker_done(250, Some(7), 1600, 260));
        assert!(ticker_done(250, None, 260, 260));
        reset();
        assert!(owners().is_empty());
        set_server(false);
    }

    #[cfg(feature = "map-viewer")]
    #[test]
    fn rock_lead_needs_an_active_assignment_without_any_queued_points() {
        let _g = lock(&TEST_LOCK);
        reset();
        set_server(true);
        set_local(Some(3));
        assert!(!no_pending_rock(3));
        replace(vec![state(3, 250, 1)]);
        assert!(!no_pending_rock(3));
        let a = state(3, 249, 2);
        let mut other = state(7, 249, 4);
        replace(vec![a.clone(), other.clone()]);
        assert!(no_pending_rock(3));
        assert!(!no_pending_rock(7), "remote reveal");
        other.meteors_xz.push([3., 4.]);
        replace(vec![a.clone(), other]);
        assert!(!no_pending_rock(3), "another owner has an immediate draw");
        let mut batch = a.clone();
        batch.meteors_xz.push([1., 2.]);
        replace(vec![batch]);
        replace(vec![a]);
        assert!(!no_pending_rock(3), "previous frame still has a queued event");
        assert_eq!(take_meteors(3), vec![[1., 2.]], "cue consumed a point");
        reset();
        set_server(false);
    }

    #[test]
    fn druid_server_points_survive_frame_batches_and_only_their_own_activation() {
        let _g = lock(&TEST_LOCK);
        reset();
        set_server(true);
        let mut a = state(3, 249, 1);
        let mut b = state(7, 249, 2);
        a.meteors_xz = vec![[1., 2.]];
        b.meteors_xz = vec![[3., 4.]; 40];
        replace(vec![a, b]);
        let mut next = state(7, 249, 2);
        next.meteors_xz.push([5., 6.]);
        assert_eq!(replace(vec![next]), vec![(3, 249)]);
        assert!(take_meteors(3).is_empty());
        let points = take_meteors(7);
        assert_eq!(points.len(), 41);
        assert_eq!(points[..40], [[3., 4.]; 40]);
        assert_eq!(points[40], [5., 6.]);
        assert!(take_meteors(7).is_empty());
        for (generation, activation) in [(3, 2), (2, 3)] {
            let mut active = state(7, 249, 2);
            active.remote_generation = Some(2);
            active.meteors_xz.push([7., 8.]);
            replace(vec![active]);
            let mut replaced = state(7, 249, activation);
            replaced.remote_generation = Some(generation);
            assert_eq!(replace(vec![replaced]), vec![(7, 249)]);
            assert!(take_meteors(7).is_empty());
        }
        set_server(false);
        reset();
    }
}
