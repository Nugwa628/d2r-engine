//! The Paladin's timed shield enchantment and its contribution to Smite.
use super::ring_presentation::Row;
use super::transformed_melee::ManaCost;
use super::{Read, cast, clip_plan, int};
use crate::map_particles::cast::MissilePlan;
use crate::map_particles::castapi::diabskills::{
    ANIMDATA, read_animdata, event_tick,
};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_player_hit::{can_afford_cast_mana, player_life, spend_player_mana};
use crate::map_units::level_bonus;
use std::collections::BTreeSet;
use std::sync::Mutex;

pub const ID: u32 = 117;
/// `states.txt` `*ID` of `holyshield`.
pub const STATE_ID: u16 = 101;
#[cfg(feature = "map-viewer")]
pub mod visual;
const CLIP: &str = "1hs_cast";

/// Server-confirmed player unit IDs currently holding the `holyshield` state (101) in the connected client.
static CONFIRMED_PLAYERS: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

/// Publish the complete latest set of server-confirmed player unit IDs holding `holyshield` (state 101).
pub fn set_confirmed_players(ids: impl IntoIterator<Item = u32>) {
    *CONFIRMED_PLAYERS.lock().unwrap_or_else(|e| e.into_inner()) = ids.into_iter().collect();
}

pub(crate) fn is_confirmed(id: u32) -> bool {
    CONFIRMED_PLAYERS.lock().unwrap_or_else(|e| e.into_inner()).contains(&id)
}

struct Source {
    release_s: f32,
    duration_frames: [i32; 2],
    damage: [i32; 2],
    tiers: [[i32; 5]; 2],
    mana: ManaCost,
}

pub struct Cast {
    rank: i32,
    release_s: f32,
    duration_s: f64,
    damage: [i32; 2],
    mana256: i32,
}

#[derive(Clone, Copy)]
struct Active {
    rank: i32,
    expires: f64,
    damage: [i32; 2],
}

#[derive(Default)]
struct State {
    pending: Option<Cast>,
    active: Option<Active>,
}

static SOURCE: Mutex<Option<Source>> = Mutex::new(None);
static STATE: Mutex<State> = Mutex::new(State {
    pending: None,
    active: None,
});

pub(super) fn load(
    read: Read,
    row: &Row,
    states: &[Row],
    install: bool,
) -> Result<MissilePlan, String> {
    for (key, value) in [
        ("skill", "Holy Shield"),
        ("charclass", "pal"),
        ("srvstfunc", "36"),
        ("srvdofunc", "18"),
        ("aurastate", "holyshield"),
        ("auralencalc", "ln12"),
        ("itypea1", "shld"),
        ("anim", "SC"),
        ("HitShift", "8"),
    ] {
        if !row.get(key).is_some_and(|v| v == value) {
            return Err(format!("Holy Shield {key} differs"));
        }
    }
    if !states
        .iter()
        .any(|r| int(r, "*ID") == Some(101) && r.get("state").is_some_and(|v| v == "holyshield"))
    {
        return Err("Holy Shield state 101 missing".into());
    }
    let anim = read_animdata(&read(ANIMDATA)?, "PASC1HS")?;
    let mut actions = anim
        .events
        .iter()
        .filter(|&&(f, e)| f < anim.frames && e == 2);
    let &(frame, _) = actions.next().ok_or("Holy Shield cast marker missing")?;
    if actions.next().is_some() {
        return Err("ambiguous Holy Shield cast marker".into());
    }
    let number = |key: &str| int(row, key).ok_or_else(|| format!("Holy Shield {key} missing"));
    let mut tiers = [[0; 5]; 2];
    for (tier, prefix) in tiers.iter_mut().zip(["MinLevDam", "MaxLevDam"]) {
        for (i, value) in tier.iter_mut().enumerate() {
            *value = number(&format!("{prefix}{}", i + 1))?;
        }
    }
    let source = Source {
        release_s: event_tick(frame, anim.speed).ok_or("invalid Holy Shield cast speed")?
            as f32
            / CLASSIC_HZ,
        duration_frames: [number("Param1")?, number("Param2")?],
        damage: [number("MinDam")?, number("MaxDam")?],
        tiers,
        mana: ManaCost::parse(row)?,
    };
    if install {
        *SOURCE.lock().unwrap() = Some(source);
    }
    Ok(clip_plan(ID, "Holy Shield", "", 0.))
}

/// Called only after ordinary skill selection. The resolver supplies the actual draw readiness.
pub fn prepare(shield_drawn: bool, clip: &str, duration: f32) -> Result<Cast, &'static str> {
    if !shield_drawn || clip != CLIP {
        return Err("Holy Shield requires its mounted shield and cast clip");
    }
    if player_life().is_none_or(|p| p.life256 <= 0) {
        return Err("Holy Shield requires a living caster");
    }
    let rank = super::necro_curse::active_rank()
        .filter(|r| *r > 0)
        .ok_or("Holy Shield rank unavailable")?;
    let guard = SOURCE.lock().unwrap();
    let s = guard.as_ref().ok_or("Holy Shield source unavailable")?;
    if !(0.0..=duration).contains(&s.release_s) {
        return Err("Holy Shield action outside clip");
    }
    let mana256 = s.mana.cost256(rank);
    if can_afford_cast_mana(mana256) != Some(true) {
        return Err("insufficient Holy Shield mana");
    }
    let frames = s.duration_frames[0] + (rank - 1) * s.duration_frames[1];
    Ok(Cast {
        rank,
        release_s: s.release_s,
        duration_s: f64::from(frames) / f64::from(CLASSIC_HZ),
        damage: std::array::from_fn(|i| s.damage[i] + level_bonus(rank, s.tiers[i])),
        mana256,
    })
}

pub fn begin(cast: Cast) {
    STATE.lock().unwrap().pending = Some(cast);
}
pub(super) fn cancel() {
    STATE.lock().unwrap().pending = None;
}
pub(super) fn clear() {
    *STATE.lock().unwrap() = State::default();
}

/// Class teardown clears the owner. Changing the selected skill or temporarily stowing a
/// shield leaves an existing enchantment's original expiry intact.
pub fn tick(paladin: bool, shield_drawn: impl FnOnce() -> bool, action: Option<&str>, age: f32) {
    let mut state = STATE.lock().unwrap();
    if state.pending.is_none() && state.active.is_none() {
        return;
    }
    if !paladin || player_life().is_none_or(|p| p.life256 <= 0) {
        *state = State::default();
        return;
    }
    let now = cast::clock(0.);
    state.active.take_if(|a| now >= a.expires);
    if state.pending.is_none() {
        return;
    }
    if action != Some(CLIP) || !shield_drawn() {
        state.pending = None;
        return;
    }
    let Some(cast) = state.pending.take_if(|c| age >= c.release_s) else {
        return;
    };
    if !spend_player_mana(cast.mana256).is_some_and(|(_, _, accepted)| accepted) {
        return;
    }
    if state
        .active
        .as_ref()
        .is_some_and(|active| active.rank > cast.rank)
    {
        return;
    }
    let expires = now - f64::from(age - cast.release_s) + cast.duration_s;
    state.active = Some(Active {
        rank: cast.rank,
        expires,
        damage: cast.damage,
    });
}

fn current() -> Option<Active> {
    let now = cast::clock(0.);
    STATE.lock().unwrap().active.filter(|v| now < v.expires)
}

/// Smite calls this only after its own live equipped shield and target checks.
pub(super) fn smite_damage() -> [i32; 2] {
    current().map_or([0; 2], |v| v.damage)
}
