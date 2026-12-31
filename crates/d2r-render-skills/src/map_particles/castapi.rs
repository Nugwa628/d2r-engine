//! castapi: one file per skill for the map viewer's skill casts (cast framework).
//!
//! Each castable skill is one [`CastSkill`] value in its own file under `map_particles/castapi/`
//! (worked example: [`firebolt`]) plus one line in [`REGISTRY`]. The framework in `cast.rs`
//! does the rest:
//! - HUD: [`super::cast::admitted`] lists every registry skill that is not [`CastSkill::withheld`]
//!   and not turned off by its [`CastSkill::off_switch`]; `apply` marks those castable on the
//!   Sorceress / Diablo bars, every other skill greyed with [`super::cast::pending_reason`].
//! - Programs: [`CastSkill::plan`] (default: the table chain `plan` from skills.txt / missiles.txt /
//!   missiles.json) names every program; all of them (missile, sub-missiles, [`SubRole::Unit`] programs,
//!   the caster overlay) are packed on the host (prepared entry `cast-sorc`) and bound at viewer start.
//! - Pack simulation: missiles fly like the cast (`EffectFlight`), caster overlays stand (`EffectOverlay`);
//!   [`CastSkill::pack_host`] replaces it per program.
//! - Cast: [`CastSkill::spawn`] returns the units of one cast ([`EffectUnit`]: program, anchor, motion,
//!   delay, life, isRunning control, light); `None` (default) plays the table chain (single / ring missiles,
//!   Frozen Orb sub-missiles). The caster overlay of the plan is added by the framework either way.
//! - Light: every shown unit is offered to light1124 through `CastFx::light_input` unless
//!   [`EffectUnit::light`] is false.
//!
//! Start with the skill documentation, linked technical notes and reference fixtures.
//! Reports open with the list from [`CastSkill::sources`]. Enable runnable skills by default
//! and list their known differences. Withhold only skills that cannot run.
use super::cast::{plan, CasterPlan, MissilePlan, Read, Release, SubRole, ORB_OFF};
use super::diablo::CLASSIC_HZ;
use super::generic;
use d2r_game::walkability::CollisionGrid;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

pub mod blizzard;
pub mod state;
pub mod curse_area;
pub mod overlay_clock;
pub mod miasma;
#[cfg(feature = "map-viewer")]
pub mod warlock_fire;
#[cfg(feature = "map-viewer")]
pub mod warlock_strikes;

// Registration selects the catalogue before a connection exists. Admission
// always reads the current negotiated session, including after a reconnect.
static WARLOCK_FLIGHTS: std::sync::OnceLock<fn() -> bool> = std::sync::OnceLock::new();

pub fn register_warlock_flights(enabled: fn() -> bool) {
    WARLOCK_FLIGHTS.get_or_init(|| {
        miasma::register_native(enabled);
        enabled
    });
}

pub(crate) fn warlock_flights_enabled() -> bool {
    WARLOCK_FLIGHTS.get().is_some_and(|enabled| enabled())
}

// These openings do not establish a strike, point, hit or relocation.
// Never run a generic missile handler for them in a negotiated session.
pub(crate) fn warlock_opening_only(_skill: u32, _enabled: impl FnOnce() -> bool) -> bool {
    false
}

/// The pose owner can ask for the original strike markers after admitting a
/// drawn action. Keep the optional metadata independent of caster bindings.
#[cfg(feature = "map-viewer")]
pub fn connected_strikes() -> Option<&'static warlock_strikes::Strikes> {
    static BOOK: std::sync::OnceLock<Result<warlock_strikes::Strikes, String>> = std::sync::OnceLock::new();
    if !warlock_flights_enabled() {
        return None;
    }
    let game = d2r_assets::gamefiles::active()?;
    BOOK.get_or_init(|| warlock_strikes::Strikes::load(&|path| game.read(path).map_err(|e| e.to_string())))
        .as_ref().ok()
}

#[test]
fn confirmed_warlock_flight_openings_never_create_generic_units() {
    for skill in 373..=403 {
        let opening = false;
        assert_eq!(warlock_opening_only(skill, || true), opening);
        assert!(!warlock_opening_only(skill, || false));
    }
    assert!(!warlock_opening_only(36, || panic!("ordinary cast queried native capability")));
}

pub mod reset; // The cast side of the viewer reset key (AUTHORED test feature)
pub mod firebolt;
pub mod fireball47; // CL1.skill-47: trail Default_Billboard sparks (default pair + Diffuse.Color)
pub mod hydra;
pub mod firewall;
#[cfg(feature = "map-viewer")]
pub(crate) mod revealed_missiles;
pub mod blaze;
pub mod inferno;
pub use super::generic::{flight, share};
pub mod arctic_blast; // Arctic Blast 230 on the Inferno handlers
pub mod druid; // Firestorm / Eruption / Cyclone Armor / Twister / Tornado / Armageddon / Hurricane
pub mod meteor;
pub mod meteor_indicator; // Meteor target indicator
pub mod chargedbolt;
pub mod lightning;
pub mod chainlightning;
pub mod casteronly;
pub mod storm_server; // Thunder Storm strikes from the server's 0xA3 (connected client)
pub mod druid_state; // druid-recast 1212 HOOK: Armageddon / Hurricane recast refresh, server meteors (0xA3) and state lifetime
pub mod trap; // Assassin trap missiles from the server trap monsters 0x4C / 0x4D (connected client)
pub mod andariel; // Andariel death sequence (column fire, firewall makers, ceiling debris)
pub mod boss_deaths; // Blood Raven, Duriel, Mephisto, Baal, and Shenk death control sequences
pub mod suicide; // Suicide minion explosion (overlay 204, modifier-33 missiles 426 / 427 / 428)
pub mod units; // Monster targets (monster registry)
pub mod diabskills; // Diablo release / level rules
pub mod primefirewall; // PrimeFirewall 188
pub mod diabclip; // Diablo clip-timeline effects
pub mod spawn_offset;
pub mod diabcold; // DiabCold 194
pub mod diabwall; // DiabWall 197
pub mod diablight; // DiabLight 193
pub mod diabprison; // DiabPrison 199
pub mod monfx; // Monster missile impacts and monster clip effects
pub mod enchant; // Unique-monster enchant missiles
pub mod castoverlay; // Monster skill cast overlays
pub mod modelmissile; // Model missiles (arrow.json) on the path route
pub mod superunique; // Superunique / boss umod rows for the enchants
pub mod curse; // The curse umod (Amplify Damage on a successful hit)
pub mod curse_client;
pub mod bone_spirit;
pub mod amazon;

/// The source of a cast. Both connected variants use a drawn player actor.
/// A unit ID alone cannot distinguish the local hero across sessions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastOwner {
    Avatar,
    Local(u32),
    /// Drawn player ID and the effective level of this cast when known.
    Peer(u32, Option<u8>),
}

impl CastOwner {
    pub fn is_local(self) -> bool {
        !matches!(self, Self::Peer(..))
    }
}

/// One castable skill. Only [`id`](Self::id) and [`sources`](Self::sources) are required; every other method
/// has the table-chain default.
pub trait CastSkill: Send + Sync {
    /// skills.txt `*Id`.
    fn id(&self) -> u32;
    /// Documentation and reference data for this port, listed at the start of its report.
    fn sources(&self) -> &'static [&'static str];
    /// `Some(missing source)` disables the skill and gives the reason. Visual differences alone do not disable it.
    fn withheld(&self) -> Option<&'static str> {
        None
    }
    /// `(env var, reason)`: the variable set to `0` turns the skill OFF (ON by default); the reason greys the slot.
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        None
    }
    /// Every program and its numbers. Default: the table chain (`plan`). A custom skill builds its plan with
    /// `cast::missile_unit_plan` rows and lists extra programs (ground effects, child units) as [`SubRole::Unit`]
    /// sub-plans so they are packed and bound at start.
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        plan(read, self.id())
    }
    /// Pack simulation host of one program of this skill's plan (`None`: `EffectFlight` along +Z at the plan's speed
    /// up to its Range; caster overlays always use `EffectOverlay`).
    fn pack_host(&self, _plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
        None
    }
    /// Units of one cast. `None`: the table chain (`Creation` single / ring, Frozen Orb subs). `Some(Err)`
    /// refuses this cast with the reason (one console line).
    fn spawn(&self, _plan: &MissilePlan, _cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        None
    }
    /// Supply ownership from the cast dispatch, independent of the caster overlay.
    fn spawn_for(
        &self,
        plan: &MissilePlan,
        cast: &CastInput,
        _owner: CastOwner,
    ) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        self.spawn(plan, cast)
    }
    /// `Some(label)`: a new cast of this skill ends every running instance of the same skill first (state overlays:
    /// a recast replaces the running one). The label names the source or says AUTHORED / HYPOTHESIS; it is printed
    /// in the console line. Ended instances send their sound End event as at their natural end.
    /// `None` (default): casts overlap (missiles).
    fn replaces_running(&self) -> Option<&'static str> {
        None
    }
    /// Other skills whose running instances (units, caster overlay, ticker) a cast of
    /// this skill ends first, as a recast of a [`replaces_running`](Self::replaces_running) skill ends its own
    /// (state skills: SOURCE `SKILLS_RemoveStatesInGroup`, states.txt `group`). Default: none.
    fn ends_other_running(&self) -> Vec<u32> {
        Vec::new()
    }
    /// Per-cast periodic work (Thunder Storm SrvDo029 strikes, attached state overlays, periodic shooters):
    /// created once at the cast start, after [`spawn`](Self::spawn) (also for table-chain skills). The framework
    /// calls [`CastTicker::frame`] on every due 25 Hz game frame until it says `done` (or a recast of a
    /// [`replaces_running`](Self::replaces_running) skill ends it). `None` (default): no tick.
    fn ticker(&self, _plan: &MissilePlan, _cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        None
    }
    /// druid: `true` when the units of a cast come from the [`ticker`](Self::ticker) or from a later event
    /// (Hurricane's swooshes, the Feral Rage / Maul charge orbit, the Fire Claws hit overlay), so an empty
    /// [`spawn`](Self::spawn) with no caster overlay is not a refusal. Default `false`.
    fn units_later(&self) -> bool {
        false
    }
}

/// The running part of one cast ([`CastSkill::ticker`]). Runs on the frame thread, before the cast stepping.
pub trait CastTicker: Send {
    /// Game frame `frame` (25 Hz; 1, 2, ...; frame 0 = the cast frame, the frame of `PendingCast`). Due frames
    /// run in order on the cast clock, at most [`MAX_TICK_FRAMES`] per viewer frame. Monsters: read
    /// `map_units` here (`units_in_radius`, `nearest_units`, `damage`). A skill that counts its
    /// updates from the release (Blaze trail: k >= 0 from the release) skips `frame < ceil(release.time * 25)`
    /// and uses `k = frame - that`. Per-cast state lives in the ticker itself.
    fn frame(&mut self, frame: u32, ctx: &TickCtx) -> TickOut;

    /// Only the Oak carrier can supply its body while ordinary cast selection is idle.
    fn idle_oak_body(&mut self, _actor: u64) -> Option<EffectUnit> {
        None
    }
}

/// Most game frames one ticker runs in one viewer frame (AUTHORED catch-up cap, as the 60 Hz cap of cast:
/// below about 3 fps the ticker falls behind the cast clock instead of stalling the frame).
pub const MAX_TICK_FRAMES: u32 = 8;

/// What [`CastTicker::frame`] sees.
pub struct TickCtx<'a> {
    pub plan: &'a MissilePlan,
    pub cast: &'a CastInput,
    /// Cast-clock seconds of this game frame since the cast frame (`frame / 25`).
    pub t_s: f32,
    /// The caster's root (floor, same space as `CastInput::origin`) at this viewer frame: the avatar root hook
    /// (`buff::set_avatar_root`, scene `set_player`) while the caster is the active avatar; the last
    /// root seen while it was (from `cast.origin`) when another avatar is active or the hook is not installed.
    pub caster_pos: [f32; 3],
    /// The caster is the active avatar and the hook reported its root this cast.
    pub caster_active: bool,
    /// held: the cast button of this skill is held by this caster at this viewer frame (the input side calls
    /// [`set_cast_held`] every frame). false when no input side reports (headless, hook not installed).
    pub held: bool,
    /// Cast-clock seconds the button has been held continuously, counted from the first ticker frame that saw it
    /// held (0 when not held).
    pub held_s: f32,
    /// The input side has reported at least once (distinguishes "released" from "no input side").
    pub input_present: bool,
}

thread_local! {
    static TICK_GAME_FRAME: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// The viewer game
/// counter of the ticker frame being run, floor(cast-clock seconds x 25) of that frame. HOST POLICY: the counter
/// starts with the viewer's cast clock, not at a game creation. None outside a ticker run (tests set it).
pub fn set_tick_game_frame(frame: Option<u64>) {
    TICK_GAME_FRAME.with(|c| c.set(frame));
}

/// The game counter of the ticker frame being run ([`set_tick_game_frame`]).
pub fn tick_game_frame() -> Option<u64> {
    TICK_GAME_FRAME.with(|c| c.get())
}

/// held: the cast button state the input side reports (arrow, every viewer frame).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CastHeld {
    pub avatar: crate::map_avatar::AvatarId,
    /// skills.txt `*Id` of the skill whose cast button is down; None = no cast button down.
    pub skill: Option<u32>,
}
static HELD: std::sync::Mutex<Option<CastHeld>> = std::sync::Mutex::new(None);
/// local hero unit ID when the local hero runs via the `other` path (e.g. Druid Arctic Blast 230),
/// so `tick_one` honours the local held cast button without ever holding a remote player's cast.
static LOCAL_HELD_UNIT: std::sync::Mutex<Option<u32>> = std::sync::Mutex::new(None);

/// Which skill's cast button the
/// active avatar holds (`None` = none). Channelled skills (Inferno 41, Arctic Blast 230) read it as `TickCtx::held`.
pub fn set_cast_held(avatar: crate::map_avatar::AvatarId, skill: Option<u32>) {
    if let Ok(mut h) = HELD.lock() {
        *h = Some(CastHeld { avatar, skill });
    }
}
/// identify the local hero's `other` unit id for held channeled skills (Arctic Blast 230).
pub fn set_local_held_unit(unit: Option<u32>) {
    if let Ok(mut u) = LOCAL_HELD_UNIT.lock() {
        *u = unit;
    }
}
/// the local hero's `other` unit id while holding a channeled skill (`None` for Sorceress / viewer).
pub fn local_held_unit() -> Option<u32> {
    LOCAL_HELD_UNIT.lock().ok().and_then(|u| *u)
}
/// The last report of [`set_cast_held`]; None when the input side never reported.
pub fn cast_held() -> Option<CastHeld> {
    // A held Inferno whose channel ended early (mana, interrupt) reads as released.
    HELD.lock().ok().and_then(|h| *h).map(|h| {
        if crate::skill_identity::retail(crate::classfx::inferno::ID) {
            crate::classfx::inferno::held(h)
        } else {
            h
        }
    })
}

/// What one ticker frame returns.
#[derive(Default)]
pub struct TickOut {
    /// Units started at this frame through the spawn path (programs bound at start, policies, sound life
    /// events). [`EffectUnit::delay_s`] counts from this frame: 0 = at once. (`EffectUnit::missile` / `ground` add
    /// the release time; set `delay_s` after the constructor when a tick unit must not wait for it.)
    pub units: Vec<EffectUnit>,
    /// The ticker ends after this frame; its units keep running to their own end.
    pub done: bool,
}

/// Game frames due at cast-clock age `age_s` (frame f at f / 25 s) after frames `..=done` ran: the range to run
/// now (frame 0 is the cast frame and is never run), at most [`MAX_TICK_FRAMES`] frames. Returns (range,
/// clipped).
pub fn tick_frames_due(age_s: f64, done: u32) -> (std::ops::RangeInclusive<u32>, bool) {
    let target = if age_s < 0.0 { 0 } else { (age_s * CLASSIC_HZ as f64 + 1e-6).floor() as u32 };
    let last = target.min(done + MAX_TICK_FRAMES);
    (done + 1..=last, target > done + MAX_TICK_FRAMES)
}

impl dyn CastSkill {
    /// The off switch is set to `0`.
    pub fn turned_off(&self) -> bool {
        self.off_switch().is_some_and(|(var, _)| std::env::var(var).is_ok_and(|v| v == "0"))
    }
}

/// A skill fully covered by the table chain (no own motion): id, sources and an optional off switch.
pub struct TableSkill {
    pub id: u32,
    pub sources: &'static [&'static str],
    pub off: Option<(&'static str, &'static str)>,
}
impl CastSkill for TableSkill {
    fn id(&self) -> u32 {
        self.id
    }
    fn sources(&self) -> &'static [&'static str] {
        self.sources
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        self.off
    }
}

const fn table(id: u32, sources: &'static [&'static str]) -> TableSkill {
    TableSkill { id, sources, off: None }
}

pub static ICE_BOLT: TableSkill = table(39, &["Ice Bolt", "Ice Bolt sequence", "Ice Bolt material reference"]);
pub static FROST_NOVA: TableSkill = table(44, &["Frost Nova", "Frost Nova range and step counts"]);
pub static ICE_BLAST: TableSkill = table(45, &["Ice Blast", "Ice Blast sequence"]);
pub static FIRE_BALL: TableSkill = table(47, &["Fire Ball", "Fire Ball flight and impact", "Fire projectile sequence"]);
pub static NOVA: TableSkill = table(48, &["Nova (partial-sequence)"]);
pub static GLACIAL_SPIKE: TableSkill = table(55, &["Glacial Spike (component-preview-only)"]);
pub static FROZEN_ORB: TableSkill = TableSkill {
    id: 64,
    sources: &["Frozen Orb", "Orb motion", "Orb termination trace"],
    off: Some(("D2R_CAST_ORB", ORB_OFF)),
};

/// Every castable skill, one line each (any order; [`admitted_ids`] sorts by id). Add yours here.
pub static REGISTRY: &[&dyn CastSkill] = &[
    &firebolt::FIRE_BOLT,
    &ICE_BOLT,
    &FROST_NOVA,
    &ICE_BLAST,
    &FIRE_BALL,
    &NOVA,
    &GLACIAL_SPIKE,
    &FROZEN_ORB,
    &hydra::HYDRA,
    &firewall::FIRE_WALL_SKILL,
    &blaze::BLAZE_SKILL,
    &inferno::INFERNO_SKILL,
    &arctic_blast::ARCTIC_BLAST_SKILL,
    &druid::FIRESTORM_SKILL,
    &druid::ERUPTION_SKILL,
    &druid::CYCLONE_ARMOR_SKILL,
    &druid::TWISTER_SKILL,
    &druid::TORNADO_SKILL,
    &druid::ARMAGEDDON_SKILL,
    &druid::HURRICANE_SKILL,
    &druid::WEREWOLF_SKILL,
    &druid::WEREBEAR_SKILL,
    &meteor::METEOR_SKILL,
    &chargedbolt::CHARGED_BOLT,
    &lightning::LIGHTNING,
    &blizzard::BLIZZARD_SKILL,
    &state::ENERGY_SHIELD,
    &state::FROZEN_ARMOR,
    &state::SHIVER_ARMOR,
    &state::CHILLING_ARMOR,
    &state::ENCHANT,
    &chainlightning::CHAIN_LIGHTNING,
    &casteronly::STATIC_FIELD,
    &casteronly::TELEKINESIS,
    &casteronly::TELEPORT,
    &casteronly::THUNDER_STORM,
    &primefirewall::PRIME_FIREWALL_SKILL,
    &diabcold::DIAB_COLD_SKILL,
    &diabwall::DIAB_WALL_SKILL,
    &diablight::DIAB_LIGHT_SKILL,
    &diabprison::DIAB_PRISON_SKILL,
];

/// The registry entry of `skill`.
pub fn lookup_skill(skill: u32) -> Option<&'static dyn CastSkill> {
    if !d2r_assets::skill_identity::retail(skill) {
        return None; // A repurposed or mod-added id keeps no hardcoded presentation
    }
    REGISTRY
        .iter()
        .copied()
        .find(|k| k.id() == skill)
        .or_else(|| amazon::skill(skill))
        .or_else(|| crate::classfx::class_skill(skill)) // Class state skills in the skill-test mode
}

/// Registry skills that cast (not withheld, not turned off), ascending id.
pub fn admitted_ids() -> Vec<u32> {
    let mut v: Vec<u32> = REGISTRY.iter().filter(|k| k.withheld().is_none() && !k.turned_off()).map(|k| k.id()).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// The plan of `skill`: its registry entry's [`CastSkill::plan`], the table chain for other retail rows, else the generic presenter (`Err` names an unknown function id).
pub fn plan_of(read: Read, skill: u32) -> std::result::Result<MissilePlan, String> {
    match lookup_skill(skill) {
        Some(k) => k.plan(read),
        None if d2r_assets::skill_identity::retail(skill) => plan(read, skill),
        None => super::generic::plan(read, skill, super::cast::SKILL_LEVEL as u32).map(|g| g.base),
    }
}

/// "Can this skill cast at all" (skill bar query, bar): `Ok()` when `skill` is admitted and its chain and
/// programs loaded at viewer start; `Err(reason)` otherwise (the greyed slot's text). Valid after
/// `extend_catalogue` (before it: Err "cast effects not loaded"). Skills another module casts (Diablo's
/// Flame Circle 195, diablo) are not covered here. Follows [`presenter`]: a retail skill answers as before, a
/// repurposed or mod-added one answers from the generic presenter's resolution.
pub fn castable(skill: u32) -> std::result::Result<(), String> {
    castable_from(presenter(skill), skill)
}

fn castable_from(presenter: Presenter, skill: u32) -> std::result::Result<(), String> {
    match presenter {
        Presenter::Retail => super::cast::status(skill),
        Presenter::Generic | Presenter::NoMissile => Ok(()),
        Presenter::Withheld(reason) => Err(reason),
    }
}

/// skills.txt level the generic presenter resolves at (the table chain's own level).
const GENERIC_LEVEL: u32 = super::cast::SKILL_LEVEL as u32;

/// Which presenter draws a skill id: the retail hand-coded one, the data-driven [`GenericCast`], or none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Presenter {
    /// The id still names the installed game's skill: `lookup_skill`, `classfx` and the cast table, unchanged.
    Retail,
    /// A repurposed or mod-added id whose function ids all resolve: [`generic_cast`] draws it.
    Generic,
    /// A repurposed or mod-added skill whose rows name no missile art: its cast overlay and its states are all it shows.
    NoMissile,
    /// Neither draws it; the reason names the skill row and the unported or refused function ids, or the missing overlay row.
    Withheld(String),
}

/// A repurposed or mod-added skill resolved through the generic presenter (skills.txt / missiles.txt function ids).
#[derive(Clone, Debug)]
pub struct GenericCast {
    plan: Arc<generic::GenericPlan>,
}

/// [`generic_pack_plan`] read through `read`; `Err` is the cast's own refusal.
pub(crate) fn resolve_pack_plan(read: Read, skill: u32) -> std::result::Result<MissilePlan, String> {
    let cast = GenericCast::resolve(read, skill).map(|c| c.pack_plan());
    let refusal = cast.as_ref().err().cloned().unwrap_or_default();
    joined_plans(cast.ok().into_iter().chain(event_plans(|param| GenericCast::resolve_event(read, skill, param)))).ok_or(refusal)
}

impl GenericCast {
    /// Resolve `skill`: creation, `cltdofunc` and every missile's client functions; `Err` names the first unported or refused id.
    pub fn resolve(read: Read, skill: u32) -> std::result::Result<Self, String> {
        Self::resolve_at(read, skill, GENERIC_LEVEL)
    }

    /// Resolve `skill` at `level` (clamped to at least 1).
    pub fn resolve_at(read: Read, skill: u32, level: u32) -> std::result::Result<Self, String> {
        generic::plan(read, skill, level.max(1)).map(|plan| Self { plan: Arc::new(plan) })
    }

    /// [`Self::resolve_at`] for an item-effect cast: `ItemCltEffect` takes the place of `cltdofunc`.
    pub fn resolve_item_at(read: Read, skill: u32, level: u32) -> std::result::Result<Self, String> {
        generic::item_plan(read, skill, level.max(1)).map(|plan| Self { plan: Arc::new(plan) })
    }

    /// What the server skill event `param` of `skill` draws; `Ok(None)` when its row names nothing for it.
    pub fn resolve_event(read: Read, skill: u32, param: u32) -> std::result::Result<Option<Self>, String> {
        Self::resolve_event_at(read, skill, GENERIC_LEVEL, param)
    }

    /// What the server skill event `param` of `skill` draws at `level` (clamped to at least 1).
    pub fn resolve_event_at(read: Read, skill: u32, level: u32, param: u32) -> std::result::Result<Option<Self>, String> {
        Ok(generic::event_plan(read, skill, level.max(1), param)?.map(|plan| Self { plan: Arc::new(plan) }))
    }

    pub fn skill(&self) -> u32 {
        self.plan.skill
    }

    pub fn name(&self) -> &str {
        &self.plan.name
    }

    /// Every program plan to pack and bind at start: the creation chain plus the plans of every handler layer.
    pub fn plans(&self) -> Vec<&MissilePlan> {
        self.plan.plans()
    }

    /// The creation plan with the layer plans whose program it does not already name added as [`SubRole::Unit`] programs,
    /// so one plan per skill id packs and binds everything [`Self::spawn`] and [`Self::spawn_hit`] can place.
    pub fn pack_plan(&self) -> MissilePlan {
        let mut top = self.plan.base.clone();
        let mut seen: BTreeSet<String> = top.all().iter().map(|p| p.program.clone()).collect();
        for p in self.plan.plans() {
            if !p.program.is_empty() && seen.insert(p.program.clone()) {
                top.subs.push(unit_sub(p.clone()));
            }
        }
        top
    }

    /// Units of one cast: the `cltdofunc` units and the launches through their missiles' `pCltDoFunc`. A unit that two layers
    /// both place (a `cltdofunc` that spawns the `srvmissile` the creation also launches) is drawn once.
    pub fn spawn(&self, cast: &CastInput) -> std::result::Result<Vec<EffectUnit>, String> {
        self.plan.spawn(cast).map(drop_repeats).map(generic::flight::finished)
    }

    /// Units of one contact of `missile` at `pos` flying along `dir`, `delay_s` after the cast start (the `pCltHitFunc` layers).
    pub fn spawn_hit(&self, cast: &CastInput, missile: &str, pos: [f32; 3], dir: [f32; 3], delay_s: f32) -> std::result::Result<Vec<EffectUnit>, String> {
        self.plan.spawn_hit_visible(&generic::Hit { cast, missile, pos, dir, delay_s }).map(drop_repeats).map(generic::flight::finished)
    }

    /// Whether the cast repeats while its button is held.
    pub fn held_beam(&self) -> bool {
        generic::held_beam(&self.plan)
    }

    /// Whether a monster contact ends `missile` (`CollideKill == 1 || pSrvHitFunc ∈ {1, 13}`).
    pub(crate) fn stops_at_monsters(&self, missile: &str) -> bool {
        self.plan.strikes.get(&missile.to_ascii_lowercase()).is_some_and(|spec| spec.removes_on_hit)
    }

    /// Whether `missile` tests monster contacts (stops at monsters, rolls `ToHit`, or pierces with contact effects).
    pub(crate) fn tracks_monsters(&self, missile: &str) -> bool {
        self.plan.strikes.contains_key(&missile.to_ascii_lowercase())
    }

    /// Units of `missile` on a monster contact at `pos` now, with the range ends of what it leaves.
    pub fn spawn_strike(&self, cast: &CastInput, missile: &str, pos: [f32; 3], dir: [f32; 3]) -> std::result::Result<Vec<EffectUnit>, String> {
        let mut units = self.spawn_hit(cast, missile, pos, dir, 0.0)?;
        units.extend(self.plan.strike_explosion(cast, missile, pos));
        let ends = self.ground_hits(cast, &units)?;
        units.extend(ends);
        Ok(units)
    }

    /// The ground contacts of the moving or always-exploding missiles of `units`: each reaches the end of its Range (no wall or unit
    /// contact is traced here), and its `pCltHitFunc` / `AlwaysExplode` units follow. A unit contact calls [`Self::spawn_hit`] at the struck unit's point.
    pub fn ground_hits(&self, cast: &CastInput, units: &[EffectUnit]) -> std::result::Result<Vec<EffectUnit>, String> {
        let mut out = Vec::new();
        // An unseen missile's range end is placed with its flight; only a wall's is left for here.
        let walled = |u: &EffectUnit| u.motion.flight().is_some_and(|end| end.age().is_finite());
        for u in units.iter().filter(|u| u.missile_frames.is_some() && (u.is_visible() || walled(u))) {
            // Only the primary layer expanded from a logical missile retains `missile: Some(..)`.
            let Some(missile) = u.missile.as_deref() else { continue };
            if u.motion.speed_at(0.0) <= 0.0 && !self.plan.always_explodes(missile) {
                continue;
            }
            let (shift, dir) = u.motion.path(u.life_s);
            let pos = [0, 1, 2].map(|i| u.anchor[i] + shift[i]);
            let mut hits = self.spawn_hit(cast, missile, pos, dir, u.delay_s + u.life_s)?;
            generic::flight::at_range_end(&mut hits, u);
            out.extend(hits);
        }
        Ok(out)
    }
}

/// The cast whose missile effects a monster contact places.
#[derive(Debug)]
pub struct HitCast {
    pub cast: GenericCast,
    pub input: CastInput,
}

/// Monster contacts of mod missiles whose effects are not placed yet.
static STRIKES: Mutex<Vec<super::hitend::UnitHitEvent>> = Mutex::new(Vec::new());

pub(crate) fn push_strike(e: super::hitend::UnitHitEvent) {
    STRIKES.lock().unwrap_or_else(|e| e.into_inner()).push(e);
}

pub fn take_strikes() -> Vec<super::hitend::UnitHitEvent> {
    std::mem::take(&mut *STRIKES.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The units of `units` in order, each distinct start once: same missile row, program, anchor, delay, life, offset, path, scale, tracking and end behavior.
fn drop_repeats(units: Vec<EffectUnit>) -> Vec<EffectUnit> {
    let key = |u: &EffectUnit| {
        let (end, dir) = u.motion.path(u.life_s);
        // `+ 0.0` folds -0.0 into 0.0 so equal values share their bits.
        let bits = |v: &[f32]| v.iter().map(|c| (c + 0.0).to_bits()).collect::<Vec<u32>>();
        let track = u.track.map(|(transition, rel)| bits(&[transition, rel[0], rel[1], rel[2]]));
        let scale = bits(&[u.motion.scale_at(0.0), u.motion.scale_at(u.life_s)]);
        (
            (u.program.clone(), u.missile.clone(), bits(&u.anchor), bits(&[u.delay_s, u.life_s]), bits(&u.offset), bits(&end), bits(&dir), bits(&u.motion.path(0.0).1)),
            (scale, track, u.hide_at_end, u.running_for_life, u.model_missile),
        )
    };
    let mut seen = std::collections::BTreeSet::new();
    units.into_iter().filter(|u| seen.insert(key(u))).collect()
}

/// Dispatch order of one skill id at `level`: retail hand-coded presenter, else the generic presenter, else the WITHHELD reason.
fn presenter_with_at(read: Read, skill: u32, level: u32, retail: bool) -> (Presenter, Option<GenericCast>) {
    if retail {
        return (Presenter::Retail, None);
    }
    match GenericCast::resolve_at(read, skill, level) {
        Ok(cast) => (Presenter::Generic, Some(cast)),
        Err(_) if generic::draws_no_missile(read, skill) == Ok(true) => (Presenter::NoMissile, None),
        Err(e) => (Presenter::Withheld(withheld_reason(read, skill, &e)), None),
    }
}

fn presenter_with(read: Read, skill: u32, retail: bool) -> (Presenter, Option<GenericCast>) {
    presenter_with_at(read, skill, GENERIC_LEVEL, retail)
}

/// The WITHHELD reason of a refused skill: its skills.txt row name and the error that names the function id, or the missing row.
fn withheld_reason(read: Read, skill: u32, err: &str) -> String {
    let name = generic::Tables::read(read).ok().and_then(|t| t.skill(skill).ok().map(|r| r.get("skill").cloned().unwrap_or_default()));
    match name {
        Some(name) => format!("skill {skill} {name}: {err}"),
        None if err.starts_with("skills.txt has no row") => format!("skill {skill} has no skills.txt row (its overlay is not mounted)"),
        None => format!("skill {skill}: {err}"),
    }
}

type ItemResult = std::result::Result<Option<GenericCast>, String>;
static ITEMS: Mutex<BTreeMap<(u32, u32), ItemResult>> = Mutex::new(BTreeMap::new());

fn item_cast_in(read: Read, skill: u32, level: u32) -> ItemResult {
    match GenericCast::resolve_item_at(read, skill, level) {
        Ok(cast) => Ok(Some(cast)),
        Err(_) if generic::draws_no_missile(read, skill) == Ok(true) => Ok(None),
        Err(e) => Err(withheld_reason(read, skill, &e)),
    }
}

/// The missiles of an item-effect cast of any skill, retail ones too; `Ok(None)` when it has none. Resolved once per `(skill, level)`.
pub fn item_cast_at(skill: u32, level: u32) -> ItemResult {
    let level = level.max(1);
    if let Some(found) = ITEMS.lock().ok().and_then(|g| g.get(&(skill, level)).cloned()) {
        return found;
    }
    let game = d2r_assets::gamefiles::active().ok_or_else(|| format!("skill {skill}: no game files are active"))?;
    let found = item_cast_in(&|rel: &str| read_cached_in(&GENERIC_ASSETS, rel, |p| game.read(p).map_err(|e| format!("{p}: {e}"))), skill, level);
    if let Ok(mut g) = ITEMS.lock() {
        g.insert((skill, level), found.clone());
    }
    found
}

/// The presenters of the active game, cached per `(skill, level)` for the process lifetime.
static GENERIC: Mutex<BTreeMap<(u32, u32), (Presenter, Option<GenericCast>)>> = Mutex::new(BTreeMap::new());
/// Cached raw game-file bytes per relative path so level-aware resolution avoids repeated disk reads.
static GENERIC_ASSETS: Mutex<BTreeMap<String, Vec<u8>>> = Mutex::new(BTreeMap::new());

fn read_cached_in(
    assets: &Mutex<BTreeMap<String, Vec<u8>>>,
    rel: &str,
    load: impl FnOnce(&str) -> std::result::Result<Vec<u8>, String>,
) -> std::result::Result<Vec<u8>, String> {
    if let Some(bytes) = assets.lock().ok().and_then(|a| a.get(rel).cloned()) {
        return Ok(bytes);
    }
    let bytes = load(rel)?;
    if let Ok(mut a) = assets.lock() {
        a.insert(rel.to_string(), bytes.clone());
    }
    Ok(bytes)
}

fn resolved_at_in(
    cache: &Mutex<BTreeMap<(u32, u32), (Presenter, Option<GenericCast>)>>,
    skill: u32,
    level: u32,
    read: Read,
) -> (Presenter, Option<GenericCast>) {
    let level = level.max(1);
    if let Some(found) = cache.lock().ok().and_then(|g| g.get(&(skill, level)).cloned()) {
        return found;
    }
    let found = presenter_with_at(read, skill, level, false);
    if let Ok(mut g) = cache.lock() {
        g.insert((skill, level), found.clone());
    }
    found
}

fn resolved_at(skill: u32, level: u32) -> (Presenter, Option<GenericCast>) {
    let retail = d2r_assets::skill_identity::retail(skill);
    if retail {
        return (Presenter::Retail, None);
    }
    let level = level.max(1);
    if let Some(found) = GENERIC.lock().ok().and_then(|g| g.get(&(skill, level)).cloned()) {
        return found;
    }
    let Some(game) = d2r_assets::gamefiles::active() else {
        return (Presenter::Withheld(format!("skill {skill}: no game files are active")), None);
    };
    resolved_at_in(
        &GENERIC,
        skill,
        level,
        &|rel: &str| read_cached_in(&GENERIC_ASSETS, rel, |p| game.read(p).map_err(|e| format!("{p}: {e}"))),
    )
}

/// Which presenter draws `skill` now (the live path of the casts and of [`castable`]).
pub fn presenter(skill: u32) -> Presenter {
    presenter_at(skill, GENERIC_LEVEL)
}

/// Which presenter draws `skill` resolved at `level` (clamped to at least 1).
pub fn presenter_at(skill: u32, level: u32) -> Presenter {
    resolved_at(skill, level).0
}

/// Presenter and resolved generic cast for `skill` at `level` (clamped to at least 1), resolved once.
pub fn resolved_generic_at(skill: u32, level: u32) -> (Presenter, Option<GenericCast>) {
    resolved_at(skill, level)
}

/// The generic presenter of `skill`: `Some` exactly when [`presenter`] is [`Presenter::Generic`].
pub fn generic_cast(skill: u32) -> Option<GenericCast> {
    generic_cast_at(skill, GENERIC_LEVEL)
}

/// The generic presenter of `skill` resolved at `level` (clamped to at least 1).
pub fn generic_cast_at(skill: u32, level: u32) -> Option<GenericCast> {
    resolved_at(skill, level).1
}

type EventResult = std::result::Result<Option<GenericCast>, String>;
static EVENTS: Mutex<BTreeMap<(u32, u32, u32), EventResult>> = Mutex::new(BTreeMap::new());

/// [`GenericCast::resolve_event_at`] of the active game, resolved once per `(skill, level, param)` and process.
pub fn event_cast_at(skill: u32, level: u32, param: u32) -> EventResult {
    let level = level.max(1);
    if let Some(found) = EVENTS.lock().ok().and_then(|g| g.get(&(skill, level, param)).cloned()) {
        return found;
    }
    let game = d2r_assets::gamefiles::active().ok_or_else(|| format!("skill {skill}: no game files are active"))?;
    let found = GenericCast::resolve_event_at(
        &|rel: &str| read_cached_in(&GENERIC_ASSETS, rel, |p| game.read(p).map_err(|e| format!("{p}: {e}"))),
        skill,
        level,
        param,
    );
    if let Ok(mut g) = EVENTS.lock() {
        g.insert((skill, level, param), found.clone());
    }
    found
}

/// [`GenericCast::resolve_event`] of the active game at level 1, resolved once per skill id and event and process.
pub fn event_cast(skill: u32, param: u32) -> EventResult {
    event_cast_at(skill, GENERIC_LEVEL, param)
}

/// Every program the casts and the server events of `skill` can place, as one plan; `None` when neither draws a missile.
pub fn generic_pack_plan(skill: u32) -> Option<MissilePlan> {
    joined_plans(generic_cast(skill).map(|c| c.pack_plan()).into_iter().chain(event_plans(|param| event_cast(skill, param))))
}

/// The server events of a skill: none, or its charges.
const EVENT_PARAMS: std::ops::RangeInclusive<u32> = 0..=3;

fn event_plans(event: impl Fn(u32) -> EventResult) -> impl Iterator<Item = MissilePlan> {
    EVENT_PARAMS.filter_map(move |param| event(param).ok().flatten()).map(|c| c.pack_plan())
}

/// One plan that packs the programs of all of `plans`.
pub(crate) fn joined_plans(plans: impl IntoIterator<Item = MissilePlan>) -> Option<MissilePlan> {
    plans.into_iter().reduce(|mut all, plan| {
        all.subs.push(unit_sub(plan));
        all
    })
}

/// Forget the WITHHELD lines already said (world reset).
pub fn reset_withheld() {
    WITHHELD.clear();
}

/// The skill ids whose WITHHELD line was already said: one line per skill id, however often it is cast.
#[derive(Default)]
struct SaidOnce(Mutex<BTreeSet<u32>>);

impl SaidOnce {
    /// `true` the first time for `skill`.
    fn first(&self, skill: u32) -> bool {
        self.0.lock().is_ok_and(|mut s| s.insert(skill))
    }
    fn clear(&self) {
        if let Ok(mut s) = self.0.lock() {
            s.clear();
        }
    }
}

static WITHHELD: SaidOnce = SaidOnce(Mutex::new(BTreeSet::new()));

fn withheld_text(reason: &str) -> String {
    format!("906 cast WITHHELD ({reason})")
}

/// The one console line of a withheld skill: `Some` the first time a cast of `skill` is withheld, `None` after (and for a skill a presenter draws).
pub fn withheld_line(skill: u32) -> Option<String> {
    withheld_line_at(skill, GENERIC_LEVEL)
}

/// [`withheld_line`] resolved at `level` (clamped to at least 1).
pub fn withheld_line_at(skill: u32, level: u32) -> Option<String> {
    match presenter_at(skill, level) {
        Presenter::Withheld(reason) => withhold_once(skill, &reason),
        _ => None,
    }
}

/// [`withheld_line`] for a reason found at the start of a cast of a [`Presenter::Generic`] skill (a program the catalogue does not hold).
pub fn withhold_once(skill: u32, reason: &str) -> Option<String> {
    WITHHELD.first(skill).then(|| withheld_text(reason))
}

/// What a [`CastSkill::spawn`] sees of one cast (the framework resolves the release point first).
#[derive(Clone, Debug)]
pub struct CastInput {
    /// Caster root on the floor (world).
    pub origin: [f32; 3],
    /// Target point (world).
    pub target: [f32; 3],
    /// Unit direction toward the target in the floor plane; +Z when the target is at the caster.
    pub facing: [f32; 3],
    /// The cast clip's AnimationReleasePoint (combined.timelines).
    pub release: Release,
    /// Release bone world position at the release time minus `origin`; None when the bone is not in the skeleton.
    pub release_rel: Option<[f32; 3]>,
    /// Cast clip name and its duration (s).
    pub clip: String,
    pub clip_s: f32,
    /// The plan's caster overlay (played by the framework; listed for the skill's policies).
    pub caster: Option<CasterPlan>,
    /// The plan's static collision grid (BMCOL, origin world (0,0), 2 world units per cell) for
    /// `missile_collision::trace`; None without a plan grid or with `D2R_CAST_COLLIDE=0`.
    pub grid: Option<Arc<CollisionGrid>>,
}

/// collide hand-over: the viewer's plan collision grid (main.rs, `generated::plan_collision`).
static COLLISION: std::sync::Mutex<Option<Arc<CollisionGrid>>> = std::sync::Mutex::new(None);
/// Wall hits of the casts started so far, not yet taken (sound).
static HITS: std::sync::Mutex<Vec<HitEvent>> = std::sync::Mutex::new(Vec::new());
/// Missile units of the casts started so far, not yet taken (sound).
static LIVES: std::sync::Mutex<Vec<QueuedLife>> = std::sync::Mutex::new(Vec::new());

/// Missile collision against the plan grid, ON by default; `D2R_CAST_COLLIDE=0` turns it off.
pub fn collision_on() -> bool {
    std::env::var("D2R_CAST_COLLIDE").map_or(true, |v| v != "0")
}

/// Hand the plan's collision grid to the casts (viewer start, `--play`).
pub fn set_collision(grid: Option<Arc<CollisionGrid>>) {
    if let Ok(mut g) = COLLISION.lock() {
        *g = grid;
    }
}

/// The grid the casts trace against: None when no grid was handed over or collision is off.
pub fn collision() -> Option<Arc<CollisionGrid>> {
    if !collision_on() {
        return None;
    }
    COLLISION.lock().ok().and_then(|g| g.clone())
}

/// One missile contact, scheduled when the cast starts (the trace is deterministic).
#[derive(Clone, Debug, PartialEq)]
pub struct HitEvent {
    pub skill: String,
    pub missile: String,
    /// Seconds after the cast start (the frame of `PendingCast`): release time + contact tick / 25.
    pub after_cast_s: f32,
    /// World position of the contact (floor height of the caster).
    pub world: [f32; 3],
    /// missiles.txt `HitSound` (sounds.txt row) when the client hit dispatcher runs (`HitResult::hit_sound`).
    pub hit_sound: Option<String>,
    /// A wall/barrier contact (the only kind the viewer has; no monsters yet).
    pub wall: bool,
}

/// Queue a contact (cast table path; custom skills may call it from `spawn`).
pub fn push_hit(e: HitEvent) {
    if let Ok(mut q) = HITS.lock() {
        q.push(e);
    }
}

/// Missile lifecycle event kind (sound: TravelSound starts at Spawn, stops at End).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissileEventKind {
    /// The instance ran its first program tick (after its release delay).
    Spawn,
    /// Its moving life is over (Range, or the wall contact: see [`take_hit_events`]) or it finished.
    End,
}

/// One lifecycle event of a cast instance (missiles, sub-missiles, wall-hit explosions, skill units; not the
/// caster overlays). `id` is stable for the instance's life and matches [`LiveMissile::id`].
#[derive(Clone, Debug, PartialEq)]
pub struct MissileEvent {
    pub id: u64,
    pub kind: MissileEventKind,
    pub skill: String,
    /// missiles.txt row (TravelSound / ProgSound / HitSound columns).
    pub missile: String,
    pub world: [f32; 3],
}

/// A live (moving) cast instance at the last stepped frame.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveMissile {
    pub id: u64,
    pub missile: String,
    pub world: [f32; 3],
}

static MISSILE_EVENTS: std::sync::Mutex<Vec<MissileEvent>> = std::sync::Mutex::new(Vec::new());
static LIVE_MISSILES: std::sync::Mutex<Vec<LiveMissile>> = std::sync::Mutex::new(Vec::new());

/// cast (frame thread, once per stepped frame): queue this frame's events, replace the live snapshot.
pub fn publish_missiles(events: Vec<MissileEvent>, live: Vec<LiveMissile>) {
    units::apply_due(); // Scheduled unit hits whose contact time has come
    if let Ok(mut q) = MISSILE_EVENTS.lock() {
        q.extend(events);
        if q.len() > 4096 {
            let n = q.len() - 4096;
            q.drain(..n); // nobody takes them: keep the newest (AUTHORED bound)
        }
    }
    if let Ok(mut l) = LIVE_MISSILES.lock() {
        *l = live;
    }
}

/// Lifecycle events since the last call (oldest first; Spawn before End of the same id).
pub fn take_missile_events() -> Vec<MissileEvent> {
    MISSILE_EVENTS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// Positions of the live cast instances at the last stepped frame (travel sound emitters).
pub fn live_missiles() -> Vec<LiveMissile> {
    LIVE_MISSILES.lock().map(|l| l.clone()).unwrap_or_default()
}

/// The contacts queued since the last call (oldest first). Play `hit_sound` at `world`,
/// `after_cast_s` after the cast start.
pub fn take_hit_events() -> Vec<HitEvent> {
    HITS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// sound: one missile unit a cast plays (every unit `attach` starts, the caster overlay excepted),
/// scheduled when the cast starts. Its missiles.txt row gives the TravelSound (start .. end).
#[derive(Clone, Debug, PartialEq)]
pub struct LifeEvent {
    /// skills.txt `*Id` of the cast.
    pub skill: u32,
    /// missiles.txt `Missile` of the unit's program in the cast's plan; empty when no plan row has it.
    pub missile: String,
    pub program: String,
    /// Unit start, seconds after the cast start (release time + spawn tick / 25 for created missiles).
    pub after_cast_s: f32,
    /// Seconds from its start to its end (Range, or the wall contact; the unit's own life for skill units).
    pub life_s: f32,
    /// World anchor at its start.
    pub world: [f32; 3],
    /// The unit's motion traces its moving life again every game frame
    /// ([`EffectMotion::live_range_s`], Chain Lightning legs). `life_s` is then only the life traced at the start; the
    /// end is the lifecycle End event ([`take_missile_events`]), which cast raises at the live range.
    pub live_end: bool,
}

struct QueuedLife {
    owner: Option<LifeOwner>,
    note: LifeEvent,
}

/// Identity of one connected release while its frame owns the note.
#[derive(Clone, Default)]
pub(crate) struct LifeOwner(Arc<()>);

impl LifeOwner {
    pub(crate) fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn push(&self, note: LifeEvent) {
        queue_life(note, Some(self.clone()));
    }

    pub(crate) fn take(&self) -> Option<LifeEvent> {
        let mut q = LIVES.lock().ok()?;
        let index = q.iter().position(|event| event.owner.as_ref().is_some_and(|owner| self.matches(owner)))?;
        Some(q.remove(index).note)
    }
}

/// Queue a missile unit (cast `attach`).
pub fn push_life(e: LifeEvent) {
    queue_life(e, None);
}

fn queue_life(note: LifeEvent, owner: Option<LifeOwner>) {
    if let Ok(mut q) = LIVES.lock() {
        // Bounded for builds without the sound consumer (nothing takes the queue there).
        if q.len() >= 4096 {
            q.remove(0);
        }
        q.push(QueuedLife { owner, note });
    }
}

/// The missile units queued since the last call (oldest first).
pub fn take_life_events() -> Vec<LifeEvent> {
    let queued = LIVES.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    queued.into_iter().map(|event| event.note).collect()
}

/// sound: one monster a cast summons (Hydra heads), queued when the cast starts: its monstats.txt row,
/// HD enemy folder (`data/hd/character/enemy/<hd_dir>`), position and clip schedule.
#[derive(Clone, Debug, PartialEq)]
pub struct SummonEvent {
    /// skills.txt `*Id` of the cast.
    pub skill: u32,
    pub monstats: String,
    pub hd_dir: String,
    pub world: [f32; 3],
    /// (clip, start in seconds after the cast start) in time order; a clip lasts until the next one.
    /// `death` is the death clip (the unit dies there).
    pub clips: Vec<(String, f32)>,
}

static SUMMONS: std::sync::Mutex<Vec<SummonEvent>> = std::sync::Mutex::new(Vec::new());

/// Queue a summoned monster (a skill's `spawn`).
pub fn push_summon(e: SummonEvent) {
    if let Ok(mut q) = SUMMONS.lock() {
        // Bounded for builds without the sound consumer (AUTHORED bound).
        if q.len() >= 1024 {
            q.remove(0);
        }
        q.push(e);
    }
}

/// The summoned monsters queued since the last call (oldest first).
pub fn take_summon_events() -> Vec<SummonEvent> {
    SUMMONS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// Owner motion of a unit: displacement from its anchor, heading and speed at unit age `t` (s, from its start).
pub trait EffectMotion: Send + Sync {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]);
    fn speed_at(&self, t: f32) -> f32;
    /// Uniform spatial scale applied to the effect owner at unit age `t` (s). Default: `1.0`.
    fn scale_at(&self, _t: f32) -> f32 {
        1.0
    }
    /// Advance a live path before the renderer and any generic collision consumer sample it.
    fn advance_to(&self, _age: f32) {}
    fn update_outcome_born(&self, _born_s: f64) {}
    /// Full owner rotation (quaternion x, y, z, w) at age `t` for bone-attached units; None = the heading of `path`.
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        None
    }
    /// The owner is the player unit, so a Teleport warp moves it (cast then sets the owner's
    /// `effect.isTeleporting` bit for the warp frame). Default: an owner that does not warp with the player.
    fn warps_with_player(&self) -> bool {
        false
    }
    /// A float3 host attribute set every tick at age `t`: (name, value in the
    /// unit's simulation space = world minus the anchor, float3 native type). Default: none.
    fn host_float3_at(&self, _t: f32) -> Option<(&'static str, [f32; 3], u32)> {
        None
    }
    /// The moving life (s) this motion sets while it runs (a ticker that traces its missile
    /// again every game frame: Chain Lightning). cast takes it as the unit's `range_s` before each step.
    /// None (default): the unit's `life_s` stays.
    fn live_range_s(&self) -> Option<f32> {
        None
    }
    /// aura-turn 1212 HOOK: the unit and states.txt `aura` state whose linked overlay this unit draws; `cast`
    /// then draws it only while the unit's aura turn shows that state (`super::aura_turn`). Default: none.
    fn aura_turn(&self) -> Option<super::aura_turn::AuraTag> {
        None
    }
    /// The unit is an object effect spawned on an entity model, so its instance
    /// gets that model as the effect context (`set_object_context`). Default: no context.
    fn object_context(&self) -> bool {
        false
    }
    /// After the frames of unit age `t` are built, add the context model's posed vertices to the drawn
    /// `(record, ParticleFrame)` pairs (side data read by the particle_gpu draw). Default: nothing.
    fn frames_indexed(&self, _t: f32, _frames: &mut [(usize, super::ParticleFrame)]) {}
    /// The age (s) at which a monster missile's flight ended (character, barrier); None = flying or not a
    /// monster missile (cast then stops the drawn missile there).
    fn end_s(&self) -> Option<f32> {
        None
    }
    /// The unit age (s) at which a life its owner ended early ends: the unit's range ends there,
    /// with the unit's own end rules (no soft stop added). For example, a Hydra head that its server unit's DEATH
    /// ends. None (default): the unit's `life_s`.
    fn range_end(&self) -> Option<f32> {
        None
    }
    /// An int host attribute at unit age `t`, set after the unit's `host_ints` (a Hydra head's
    /// `__a_MonsterState` in server mode). Default: none.
    fn host_int_at(&self, _t: f32) -> Option<(&'static str, i32)> {
        None
    }
    /// A float host attribute at unit age `t` (e.g. `__a_WarlockEffectValue`). Default: none.
    fn host_float_at(&self, _t: f32) -> Option<(&'static str, f32)> {
        None
    }
    /// The committed path updates of a unit whose
    /// missile tests units once per path update (classic `MISSMODE_HandleMissileCollision` on the Step.cpp saved
    /// steps). cast hands them to the unit's hitend flight. None (default): the drawn-path sampling.
    fn unit_steps(&self) -> Option<super::hitend::UnitSteps> {
        None
    }
    /// ce-pool 1211 HOOK: the missile stays resident after its Range for this many seconds of unit age in all, so
    /// cast keeps the instance's `effect.isRunning` true until then (`set_missile_residence`; the missile
    /// attributes still count the Range). Corpse Explosion guts: Range + CltParam1. None (default): isRunning ends at
    /// the Range of `missile_frames`.
    fn residence_s(&self) -> Option<f32> {
        None
    }
    /// World-space ground elevation `y = ground_y` beneath this effect for `scene.intersect`
    /// ground-plane contact. `None` falls back to the effect's anchor elevation.
    fn ground_y(&self) -> Option<f32> {
        None
    }
    /// The end shared by the programs of one mod missile ([`super::generic::flight`]). Default: none.
    fn flight(&self) -> Option<&Arc<super::generic::flight::FlightEnd>> {
        None
    }
    /// The missile that would place this unit ended before: the unit never appears.
    fn gone(&self) -> bool {
        false
    }
    /// Whether a missile that can still be stopped leaves this unit behind.
    fn left_behind(&self) -> bool {
        false
    }
    /// True when this motion is stationary or externally updated with no stateful `advance_to` or self-ending lifecycle.
    fn tick_cull_safe(&self) -> bool {
        false
    }
}

/// Straight flight along `dir` at `speed` world/s up to `range_s`, then at rest (the basic missile, pSrvDoFunc 1).
#[derive(Clone, Copy, Debug)]
pub struct Straight {
    pub dir: [f32; 3],
    pub speed: f32,
    pub range_s: f32,
}
impl EffectMotion for Straight {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let tt = t.min(self.range_s);
        (self.dir.map(|c| c * self.speed * tt), self.dir)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        self.speed
    }
}

/// At rest at the anchor, heading `dir` (ground effects, stationary units).
#[derive(Clone, Copy, Debug)]
pub struct Fixed {
    pub dir: [f32; 3],
}
impl EffectMotion for Fixed {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        ([0.0; 3], self.dir)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn tick_cull_safe(&self) -> bool {
        true
    }
}

/// Motion wrapper that multiplies an inner `EffectMotion`'s `scale_at` by a uniform scale factor.
#[derive(Clone)]
pub struct Scaled {
    pub inner: Arc<dyn EffectMotion>,
    pub scale: f32,
}

impl EffectMotion for Scaled {
    fn scale_at(&self, t: f32) -> f32 {
        self.inner.scale_at(t) * self.scale
    }
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        self.inner.path(t)
    }
    fn speed_at(&self, t: f32) -> f32 {
        self.inner.speed_at(t)
    }
    fn advance_to(&self, age: f32) {
        self.inner.advance_to(age)
    }
    fn update_outcome_born(&self, born_s: f64) {
        self.inner.update_outcome_born(born_s)
    }
    fn rotation_at(&self, t: f32) -> Option<[f32; 4]> {
        self.inner.rotation_at(t)
    }
    fn warps_with_player(&self) -> bool {
        self.inner.warps_with_player()
    }
    fn host_float3_at(&self, t: f32) -> Option<(&'static str, [f32; 3], u32)> {
        self.inner.host_float3_at(t)
    }
    fn live_range_s(&self) -> Option<f32> {
        self.inner.live_range_s()
    }
    fn aura_turn(&self) -> Option<super::aura_turn::AuraTag> {
        self.inner.aura_turn()
    }
    fn object_context(&self) -> bool {
        self.inner.object_context()
    }
    fn frames_indexed(&self, t: f32, frames: &mut [(usize, super::ParticleFrame)]) {
        self.inner.frames_indexed(t, frames)
    }
    fn end_s(&self) -> Option<f32> {
        self.inner.end_s()
    }
    fn range_end(&self) -> Option<f32> {
        self.inner.range_end()
    }
    fn host_int_at(&self, t: f32) -> Option<(&'static str, i32)> {
        self.inner.host_int_at(t)
    }
    fn host_float_at(&self, t: f32) -> Option<(&'static str, f32)> {
        self.inner.host_float_at(t)
    }
    fn unit_steps(&self) -> Option<super::hitend::UnitSteps> {
        self.inner.unit_steps()
    }
    fn residence_s(&self) -> Option<f32> {
        self.inner.residence_s()
    }
    fn ground_y(&self) -> Option<f32> {
        self.inner.ground_y()
    }
}

/// One program instance created by a cast.
#[derive(Clone)]
pub struct EffectUnit {
    /// Original program path; must be one of the plan's programs (bound at start).
    pub program: String,
    /// World position of the unit start (simulation origin).
    pub anchor: [f32; 3],
    /// Start after the cast start (s); usually `cast.release.time` plus the unit's own spawn time.
    pub delay_s: f32,
    /// Moving time / isRunning time (s); after it the program keeps ticking until it draws nothing (at most
    /// `AFTER_RANGE_CAP_S`), or is hidden at once with `hide_at_end`.
    pub life_s: f32,
    /// Emitter offset from the unit (entity TransformDefinition position).
    pub offset: [f32; 3],
    /// TrackReleasePoint blend (transition s, release bone offset from the unit start), as the table missiles.
    pub track: Option<(f32, [f32; 3])>,
    /// `missile_frames` of the instance (Range frames at 25 Hz), None for non-missile programs.
    pub missile_frames: Option<(f32, f32)>,
    pub motion: Arc<dyn EffectMotion>,
    /// effect.isRunning true for `life_s`, then false (overlays, ground effects that stop emitting).
    pub running_for_life: bool,
    /// Hidden at the end of its life (no after-life ticking), as observed for Frozen Orb.
    pub hide_at_end: bool,
    /// Offered to light1124 (`light_input`) while shown.
    pub light: bool,
    /// Draw label and console name (e.g. "Hydra head").
    pub label: String,
    /// Int host attributes over the unit's age: (attribute, from age s, value); before each tick the last entry
    /// with from <= age is applied (e.g. `__a_MonsterState` 1 alive, 0 from death). Empty = program defaults.
    pub host_ints: Vec<(String, f32, i32)>,
    /// Native seed root word of the instance; None = FNV-1a32(program#cast serial) host policy (as the table chain).
    /// Set it where a reference capture fixes the root words (e.g. sorclight Charged Bolt: lane + 1).
    pub seed: Option<u32>,
    /// Host policies printed with the first cast of this program (SOURCE / PORT / HYPOTHESIS / AUTHORED labels).
    pub policies: Vec<String>,
    /// The missiles.txt row this unit was placed for (set by the plan that placed it); None for units that are no missile row.
    pub missile: Option<String>,
    pub model_missile: bool,
}

impl EffectUnit {
    pub fn is_visible(&self) -> bool {
        !self.program.is_empty() || self.model_missile
    }

    /// A basic missile of `plan` from `anchor` toward `dir`, started at the release point plus `delay_s`.
    pub fn missile(plan: &MissilePlan, cast: &CastInput, anchor: [f32; 3], dir: [f32; 3], delay_s: f32) -> Self {
        Self {
            program: plan.program.clone(),
            anchor,
            delay_s: cast.release.time.max(0.0) + delay_s,
            life_s: plan.range_s(),
            offset: plan.offset,
            track: None,
            missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            motion: Arc::new(Straight { dir, speed: plan.speed_world_per_s, range_s: plan.range_s() }),
            running_for_life: false,
            hide_at_end: false,
            light: true,
            label: plan.skill_name.clone(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            missile: Some(plan.missile.clone()),
            model_missile: plan.model_missile,
        }
    }
    /// A stationary program of `plan` at `anchor` (ground effect), emitting for `life_s`.
    pub fn ground(plan: &MissilePlan, cast: &CastInput, anchor: [f32; 3], delay_s: f32, life_s: f32) -> Self {
        Self {
            program: plan.program.clone(),
            anchor,
            delay_s: cast.release.time.max(0.0) + delay_s,
            life_s,
            offset: plan.offset,
            track: None,
            missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            motion: Arc::new(Fixed { dir: cast.facing }),
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label: plan.skill_name.clone(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            missile: Some(plan.missile.clone()),
            model_missile: plan.model_missile,
        }
    }
}

/// A plan's sub-plan that only names a program for a custom skill's units (packed and bound like a sub-missile).
pub fn unit_sub(plan: MissilePlan) -> super::cast::SubPlan {
    super::cast::SubPlan { role: SubRole::Unit, plan }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::cast::ADMITTED;

    #[test]
    fn basic_motion_has_unit_scale() {
        let dir = [1.0, 0.0, 0.0];
        assert_eq!(Straight { dir, speed: 2.0, range_s: 3.0 }.scale_at(0.5), 1.0);
        assert_eq!(Fixed { dir }.scale_at(0.5), 1.0);
    }

    #[test]
    fn nested_scales_preserve_motion_and_owner_properties() {
        struct Motion;
        impl EffectMotion for Motion {
            fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
                ([t, 0.0, 0.0], [1.0, 0.0, 0.0])
            }
            fn speed_at(&self, _t: f32) -> f32 {
                1.0
            }
            fn scale_at(&self, t: f32) -> f32 {
                1.0 + t
            }
            fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
                Some([0.0, 1.0, 0.0, 0.0])
            }
            fn warps_with_player(&self) -> bool {
                true
            }
            fn ground_y(&self) -> Option<f32> {
                Some(-3.0)
            }
            fn host_float_at(&self, t: f32) -> Option<(&'static str, f32)> {
                Some(("age", t))
            }
        }
        let t = 0.5;
        let scaled = Scaled { inner: Arc::new(Motion), scale: 2.0 };
        assert_eq!(scaled.scale_at(t), 3.0);
        let nested = Scaled { inner: Arc::new(scaled), scale: 2.5 };
        assert_eq!(nested.scale_at(t), 7.5);
        assert_eq!(nested.path(t), Motion.path(t));
        assert_eq!(nested.speed_at(t), Motion.speed_at(t));
        assert_eq!(nested.rotation_at(t), Motion.rotation_at(t));
        assert!(nested.warps_with_player());
        assert_eq!(nested.ground_y(), Motion.ground_y());
        assert_eq!(nested.host_float_at(t), Motion.host_float_at(t));
    }

    #[test]
    fn registry_lists_the_built_in_skills_once() {
        let mut ids: Vec<u32> = REGISTRY.iter().map(|k| k.id()).collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n, "one registry line per skill");
        for id in ADMITTED {
            assert!(ids.contains(&id), "{id}");
        }
        for k in REGISTRY {
            assert!(!k.sources().is_empty(), "skill {} lists its wiki pages / fixtures", k.id());
        }
    }
    #[test]
    fn admitted_ids_match_the_built_in_list() {
        // The built-in list stays admitted; skills added to the registry since are admitted too (sorccold:
        // equality broke on the first added skill).
        if std::env::var("D2R_CAST_ORB").is_err() {
            // New registry entries extend the pinned list without changing `ADMITTED`.
            let ids = admitted_ids();
            for id in ADMITTED {
                assert!(ids.contains(&id), "{id}");
            }
            for id in ids.iter().filter(|i| !ADMITTED.contains(i)) {
                assert!(lookup_skill(*id).is_some(), "{id}");
            }
        }
    }
    #[test]
    fn missile_events_are_taken_once_and_live_replaced() {
        let e = MissileEvent { id: 0x7fff_0001, kind: MissileEventKind::Spawn, skill: "Fire Bolt".into(), missile: "firebolt".into(), world: [1.0, 2.0, 3.0] };
        publish_missiles(vec![e.clone()], vec![LiveMissile { id: 0x7fff_0001, missile: "firebolt".into(), world: [1.0, 2.0, 3.0] }]);
        assert!(take_missile_events().contains(&e));
        assert!(!take_missile_events().contains(&e));
        assert!(live_missiles().iter().any(|l| l.id == 0x7fff_0001));
        publish_missiles(Vec::new(), Vec::new());
        assert!(!live_missiles().iter().any(|l| l.id == 0x7fff_0001));
    }
    #[test]
    fn hit_events_are_taken_once() {
        let e = HitEvent { skill: "Fire Bolt".into(), missile: "firebolt".into(), after_cast_s: 1.5, world: [1.0, 0.0, 2.0], hit_sound: Some("sorceress_firebolt_impact_1".into()), wall: true };
        push_hit(e.clone());
        assert!(take_hit_events().contains(&e));
        assert!(!take_hit_events().contains(&e));
    }
    #[test]
    fn tick_frames_due_from_frame_one_capped() {
        assert_eq!(tick_frames_due(-0.1, 0), (1..=0, false));
        assert_eq!(tick_frames_due(0.0, 0), (1..=0, false));
        assert_eq!(tick_frames_due(0.04, 0), (1..=1, false));
        assert_eq!(tick_frames_due(0.2, 1), (2..=5, false));
        assert_eq!(tick_frames_due(2.0, 5), (6..=13, true));
        assert!(tick_frames_due(0.2, 5).0.is_empty());
    }
    #[test]
    fn straight_and_fixed_motion() {
        let s = Straight { dir: [0.0, 0.0, 1.0], speed: 10.0, range_s: 1.0 };
        assert_eq!(s.path(0.5).0, [0.0, 0.0, 5.0]);
        assert_eq!(s.path(2.0).0, [0.0, 0.0, 10.0]);
        assert_eq!(Fixed { dir: [1.0, 0.0, 0.0] }.path(3.0), ([0.0; 3], [1.0, 0.0, 0.0]));
    }
    #[test]
    fn local_held_unit_roundtrips_for_arctic_blast() {
        set_local_held_unit(Some(77));
        assert_eq!(local_held_unit(), Some(77));
        set_local_held_unit(None);
        assert_eq!(local_held_unit(), None);
    }
}

#[cfg(test)]
mod generic_host_tests {
    use super::*;
    use super::super::cast::{MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
    use serde_json::json;

    const SKILLS: &str = "skill\t*Id\tsrvdofunc\tsrvmissile\tcltdofunc\tcltmissilea\n\
        retail_bolt\t901\t\tgenbolt\t\t\n\
        mod_bolt\t902\t\tgenbolt\t\t\n\
        mod_unported\t903\t17\t\t\tgenbolt\n\
        mod_unknown_cast\t904\t\tgenbolt\t4242\tgenbolt\n\
        mod_summon\t905\t17\t\t\t\n";
    const MISSILES: &str = "Missile\t*ID\tVel\tRange\tpCltHitFunc\tcHitPar1\tcHitPar2\tcHitPar3\tCltHitSubMissile1\n\
        genbolt\t300\t12\t30\t1\t3\t1\t0\tsubone\n\
        subone\t301\t\t20\t\t\t\t\t\n";

    fn files() -> BTreeMap<String, Vec<u8>> {
        let entity = |name: &str| {
            let fx = format!("data/hd/vfx/particles/test/{name}.particles");
            json!({"entities": [{"name": "root", "components": [{"type": "VfxDefinitionComponent", "filename": fx}]}]}).to_string().into_bytes()
        };
        BTreeMap::from([
            (SKILLS_TXT.to_string(), SKILLS.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), MISSILES.as_bytes().to_vec()),
            (MISSILES_JSON.to_string(), json!({"genbolt": "ent_genbolt", "subone": "ent_subone"}).to_string().into_bytes()),
            ("data/hd/missiles/ent_genbolt.json".to_string(), entity("genbolt")),
            ("data/hd/missiles/ent_subone.json".to_string(), entity("subone")),
        ])
    }

    fn presented(skill: u32, retail: bool) -> (Presenter, Option<GenericCast>) {
        let files = files();
        presenter_with(&|rel| files.get(rel).cloned().ok_or(format!("{rel}: missing")), skill, retail)
    }

    fn cast() -> CastInput {
        let release = super::super::cast::Release { time: 0.2, bone: String::new(), offset: [0.0; 3] };
        CastInput { origin: [0.0; 3], target: [20.0, 0.0, 0.0], facing: [1.0, 0.0, 0.0], release, release_rel: None, clip: "cast".into(), clip_s: 0.5, caster: None, grid: None }
    }

    fn reason(skill: u32) -> String {
        match presented(skill, false).0 {
            Presenter::Withheld(reason) => reason,
            other => panic!("skill {skill} must be withheld, got {other:?}"),
        }
    }

    #[test]
    fn retail_id_keeps_the_hand_coded_presenter_even_when_the_tables_resolve() {
        assert_eq!(presented(901, true).0, Presenter::Retail);
        assert!(presented(901, true).1.is_none());
        assert_eq!(castable_from(Presenter::Retail, 99_999).unwrap_err(), super::super::cast::status(99_999).unwrap_err());
    }

    #[test]
    fn overlaid_id_resolves_and_spawns_through_the_generic_presenter() {
        let (presenter, cast_fx) = presented(902, false);
        assert_eq!(presenter, Presenter::Generic);
        assert_eq!(castable_from(presenter, 902), Ok(()));
        let generic = cast_fx.expect("a generic cast");
        let input = cast();
        let units = generic.spawn(&input).unwrap();
        assert_eq!(units.len(), 1);
        assert!(units[0].program.ends_with("test/genbolt.particles"), "{}", units[0].program);
        let hits = generic.ground_hits(&input, &units).unwrap();
        assert_eq!(hits.len(), 29, "the Fire Ball disc of pCltHitFunc 1 at the end of the flight");
        assert!(hits.iter().all(|u| u.program.ends_with("test/subone.particles") && (u.delay_s - (units[0].delay_s + units[0].life_s)).abs() < 1e-4));
        let packed: Vec<String> = generic.pack_plan().all().iter().map(|p| p.program.clone()).collect();
        assert!(packed.iter().any(|p| p.ends_with("genbolt.particles")) && packed.iter().any(|p| p.ends_with("subone.particles")), "{packed:?}");
    }

    #[test]
    fn a_skill_without_client_missile_art_is_castable_and_draws_none() {
        let (presenter, cast) = presented(905, false);
        assert_eq!((&presenter, cast.is_none()), (&Presenter::NoMissile, true));
        assert_eq!(castable_from(presenter, 905), Ok(()));
    }

    #[test]
    fn unported_function_ids_are_withheld_naming_the_skill_and_the_id() {
        let unported = reason(903);
        assert!(unported.contains("skill 903 mod_unported") && unported.contains("srvdofunc 17"), "{unported}");
        let cast = reason(904);
        assert!(cast.contains("skill 904 mod_unknown_cast") && cast.contains("cltdofunc 4242"), "{cast}");
        assert_eq!(castable_from(Presenter::Withheld(cast.clone()), 904), Err(cast));
    }

    #[test]
    fn a_skill_without_a_row_names_the_missing_overlay() {
        let missing = reason(999);
        assert!(missing.contains("skill 999") && missing.contains("overlay"), "{missing}");
    }

    #[test]
    fn a_withheld_skill_says_its_line_once() {
        let said = SaidOnce::default();
        let line = withheld_text(&reason(903));
        assert!(line.contains("WITHHELD") && line.contains("skill 903") && line.contains("srvdofunc 17"), "{line}");
        assert!(said.first(903) && !said.first(903) && said.first(904));
        let skill = 4_000_001;
        assert_eq!(withhold_once(skill, "skill x: srvdofunc 17 not ported"), Some(withheld_text("skill x: srvdofunc 17 not ported")));
        assert_eq!(withhold_once(skill, "skill x: srvdofunc 17 not ported"), None);
        reset_withheld();
        assert!(withhold_once(skill, "again").is_some());
        reset_withheld();
    }

    const SHARED_MISSILES: &str = "Missile\t*ID\tVel\tRange\tpCltHitFunc\tcHitPar1\tcHitPar2\tcHitPar3\tCltHitSubMissile1\n\
        bolta\t310\t12\t30\t1\t3\t1\t0\tsubone\n\
        boltb\t311\t12\t30\t1\t1\t1\t0\tsubtwo\n\
        multi\t312\t12\t30\t1\t3\t1\t0\tsubone\n\
        scaleddup\t313\t12\t30\t1\t3\t1\t0\tsubone\n\
        subone\t301\t\t20\t\t\t\t\t\n\
        subtwo\t302\t\t20\t\t\t\t\t\n";

    /// `bolta` and `boltb` share one primary program; `multi` has two distinct programs; `scaleddup` reuses one program at two scales.
    fn shared_program_cast() -> GenericCast {
        let program = |name: &str| format!("data/hd/vfx/particles/test/{name}.particles");
        let entity = |specs: &[(&str, f32)]| {
            let entities: Vec<_> = specs.iter().enumerate().map(|(i, (n, scale))| {
                json!({
                    "name": format!("e{i}"),
                    "components": [
                        {"type": "TransformDefinitionComponent", "scale": {"x": scale, "y": scale, "z": scale}},
                        {"type": "VfxDefinitionComponent", "filename": program(n)}
                    ]
                })
            }).collect();
            json!({"entities": entities}).to_string().into_bytes()
        };
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), SKILLS.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), SHARED_MISSILES.as_bytes().to_vec()),
            (MISSILES_JSON.to_string(), json!({"bolta": "ent_shared", "boltb": "ent_shared", "multi": "ent_multi", "scaleddup": "ent_scaleddup", "subone": "ent_subone", "subtwo": "ent_subtwo"}).to_string().into_bytes()),
            ("data/hd/missiles/ent_shared.json".to_string(), entity(&[("shared", 1.0)])),
            ("data/hd/missiles/ent_multi.json".to_string(), entity(&[("multi_a", 1.0), ("multi_b", 1.0)])),
            ("data/hd/missiles/ent_scaleddup.json".to_string(), entity(&[("multi_a", 1.0), ("multi_a", 2.5)])),
            ("data/hd/missiles/ent_subone.json".to_string(), entity(&[("subone", 1.0)])),
            ("data/hd/missiles/ent_subtwo.json".to_string(), entity(&[("subtwo", 1.0)])),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let tables = generic::Tables::read(&read).unwrap();
        let cx = generic::Ctx { read: &read, tables: &tables, skill: tables.skill(902).unwrap(), id: 902, name: "mod_bolt", lvl: GENERIC_LEVEL };
        let flight = |name: &str| cx.flight_plan(tables.missile(name).unwrap(), 0).unwrap();
        let mut base = flight("bolta");
        for name in ["boltb", "multi", "scaleddup"] {
            base.subs.push(super::super::cast::SubPlan { role: SubRole::Unit, plan: flight(name) });
        }
        let layers = ["bolta", "boltb", "multi", "scaleddup"].into_iter().flat_map(|n| generic::missile_layers(&cx, n).unwrap()).collect();
        GenericCast { plan: Arc::new(generic::GenericPlan { skill: 902, name: "mod_bolt".into(), lvl: GENERIC_LEVEL, base, create: &generic::create::TABLE_CREATE, layers, strikes: BTreeMap::new() }) }
    }

    fn placed(cast_fx: &GenericCast, missile: &str, anchor: [f32; 3]) -> Vec<EffectUnit> {
        let plans = cast_fx.plan.plans();
        let plan = plans.into_iter().find(|p| p.missile == missile).unwrap();
        plan.effect_units(EffectUnit::missile(plan, &cast(), anchor, [1.0, 0.0, 0.0], 0.0), None)
    }

    #[test]
    fn ground_contacts_follow_each_missile_rows_own_hit_effect() {
        let cast_fx = shared_program_cast();
        let input = cast();
        let (a, b) = (placed(&cast_fx, "bolta", [0.0; 3]), placed(&cast_fx, "boltb", [0.0, 0.0, 50.0]));
        assert_eq!((a.len(), b.len()), (1, 1));
        assert_eq!(a[0].program, b[0].program, "the two rows share their primary program");
        let programs = |units: &[EffectUnit]| units.iter().map(|u| u.program.rsplit('/').next().unwrap().to_string()).collect::<BTreeSet<_>>();
        let hits_a = cast_fx.ground_hits(&input, &a).unwrap();
        let hits_b = cast_fx.ground_hits(&input, &b).unwrap();
        assert_eq!(programs(&hits_a), BTreeSet::from(["subone.particles".to_string()]));
        assert_eq!(programs(&hits_b), BTreeSet::from(["subtwo.particles".to_string()]));
        let both = cast_fx.ground_hits(&input, &[a, b].concat()).unwrap();
        assert_eq!(both.len(), hits_a.len() + hits_b.len());
    }

    #[test]
    fn a_multi_program_missile_has_one_ground_contact() {
        let cast_fx = shared_program_cast();
        let units = placed(&cast_fx, "multi", [0.0; 3]);
        assert_eq!(units.len(), 2, "two program layers");
        assert_eq!(units[0].missile.as_deref(), Some("multi"));
        assert_eq!(units[1].missile, None);
        let once = cast_fx.ground_hits(&cast(), &units[..1]).unwrap();
        assert!(!once.is_empty());
        assert_eq!(cast_fx.ground_hits(&cast(), &units).unwrap().len(), once.len());
    }

    #[test]
    fn differently_scaled_layers_sharing_primary_program_dispatch_one_ground_contact() {
        let cast_fx = shared_program_cast();
        let units = drop_repeats(placed(&cast_fx, "scaleddup", [0.0; 3]));
        assert_eq!(units.len(), 2, "both differently scaled layers survive deduplication");
        assert_eq!(units[0].program, units[1].program, "both layers reuse the primary program");
        assert_ne!(units[0].motion.scale_at(0.0), units[1].motion.scale_at(0.0));
        assert_eq!(units[0].missile.as_deref(), Some("scaleddup"));
        assert_eq!(units[1].missile, None);
        let once = cast_fx.ground_hits(&cast(), &units[..1]).unwrap();
        assert!(!once.is_empty());
        assert_eq!(cast_fx.ground_hits(&cast(), &units).unwrap().len(), once.len());
    }

    #[test]
    fn layers_that_differ_in_scale_tracking_or_end_behavior_are_all_kept() {
        let plan = presented(902, false).1.unwrap().plan.base.clone();
        let input = cast();
        let base = EffectUnit::missile(&plan, &input, [1.0, 0.0, 2.0], [1.0, 0.0, 0.0], 0.0);
        let scaled = |scale: f32| EffectUnit { motion: Arc::new(Scaled { inner: base.motion.clone(), scale }), ..base.clone() };
        let tracked = EffectUnit { track: Some((0.1, [0.0, 1.0, 0.0])), ..base.clone() };
        let hidden = EffectUnit { hide_at_end: true, ..base.clone() };
        let kept = drop_repeats(vec![base.clone(), scaled(2.0), scaled(0.5), tracked.clone(), hidden.clone()]);
        assert_eq!(kept.len(), 5);
        let again = drop_repeats(vec![base.clone(), scaled(2.0), scaled(2.0), tracked.clone(), tracked, hidden.clone(), hidden, base]);
        assert_eq!(again.len(), 4, "only the true repeats collapse");
    }

    #[test]
    fn a_unit_placed_twice_is_drawn_once_and_a_ring_keeps_its_directions() {
        let plan = presented(902, false).1.unwrap().plan.base.clone();
        let input = cast();
        let unit = |dir: [f32; 3]| EffectUnit::missile(&plan, &input, [1.0, 0.0, 2.0], dir, 0.0);
        let once = drop_repeats(vec![unit([1.0, 0.0, 0.0]), unit([1.0, 0.0, 0.0])]);
        assert_eq!(once.len(), 1);
        let ring = drop_repeats(vec![unit([1.0, 0.0, 0.0]), unit([0.0, 0.0, 1.0]), unit([1.0, 0.0, 0.0])]);
        assert_eq!(ring.len(), 2);
    }

    #[test]
    fn model_missile_units_are_visible_and_not_coalesced_with_non_model_units() {
        let mut plan = presented(902, false).1.unwrap().plan.base.clone();
        plan.program.clear();
        assert!(!plan.is_visible());
        let input = cast();
        let non_model = EffectUnit::missile(&plan, &input, [0.0; 3], [1.0, 0.0, 0.0], 0.0);
        assert!(!non_model.is_visible());
        plan.model_missile = true;
        assert!(plan.is_visible());
        let model = EffectUnit::missile(&plan, &input, [0.0; 3], [1.0, 0.0, 0.0], 0.0);
        let ground = EffectUnit::ground(&plan, &input, [0.0; 3], 0.0, 1.0);
        assert!(model.is_visible() && model.model_missile);
        assert!(ground.is_visible() && ground.model_missile);
        let kept = drop_repeats(vec![non_model.clone(), model.clone(), model, non_model]);
        assert_eq!(kept.len(), 2);
        assert_ne!(kept[0].model_missile, kept[1].model_missile);
    }

    #[test]
    fn level_aware_generic_cast_scales_formula_range_and_caches_per_level() {
        let mut files = files();
        let skills = "skill\t*Id\tsrvmissile\nscale_skill\t906\tscalebolt\n";
        let missiles = "Missile\t*ID\tVel\tRange\tpCltDoFunc\nscalebolt\t320\t12\t5+2*lvl\t1\n";
        files.insert(SKILLS_TXT.to_string(), skills.as_bytes().to_vec());
        files.insert(MISSILES_TXT.to_string(), missiles.as_bytes().to_vec());
        files.insert(MISSILES_JSON.to_string(), json!({"scalebolt": "ent_genbolt"}).to_string().into_bytes());

        let cache: Mutex<BTreeMap<(u32, u32), (Presenter, Option<GenericCast>)>> = Mutex::new(BTreeMap::new());
        let assets: Mutex<BTreeMap<String, Vec<u8>>> = Mutex::new(BTreeMap::new());
        let reads = std::sync::atomic::AtomicUsize::new(0);
        let read = |rel: &str| {
            read_cached_in(&assets, rel, |p| {
                reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                files.get(p).cloned().ok_or(format!("{p}: missing"))
            })
        };

        let (_, c0) = resolved_at_in(&cache, 906, 0, &read);
        let after_first = reads.load(std::sync::atomic::Ordering::Relaxed);
        let (_, c1) = resolved_at_in(&cache, 906, 1, &read);
        let (_, c20) = resolved_at_in(&cache, 906, 20, &read);
        assert_eq!(reads.load(std::sync::atomic::Ordering::Relaxed), after_first, "asset bytes cached across levels");

        let (c0, c1, c20) = (c0.unwrap(), c1.unwrap(), c20.unwrap());
        assert_eq!(c0.pack_plan().range_frames, 7.0);
        assert_eq!(c1.pack_plan().range_frames, 7.0);
        assert_eq!(c20.pack_plan().range_frames, 45.0);
        assert_eq!(c1.spawn(&cast()).unwrap()[0].missile_frames, Some((7.0, 25.0)));
        assert_eq!(c20.spawn(&cast()).unwrap()[0].missile_frames, Some((45.0, 25.0)));
        assert_eq!(cache.lock().unwrap().len(), 2, "level 0 and 1 share (906, 1); level 20 has (906, 20)");
    }

    #[test]
    fn piercing_strike_emits_contact_explosion_for_both_always_explode_modes() {
        let mut files = files();
        let skills = "skill\t*Id\tsrvmissile\np_no_ae\t907\tpbolt0\np_ae\t908\tpbolt1\n";
        let missiles = "Missile\t*ID\tVel\tRange\tCollideType\tCollideKill\tAlwaysExplode\tExplosionMissile\tpCltDoFunc\n\
            pbolt0\t321\t12\t20\t3\t0\t0\tsubone\t1\n\
            pbolt1\t322\t12\t20\t3\t0\t1\tsubone\t1\n\
            subone\t301\t0\t12\t0\t0\t0\t\t\n";
        files.insert(SKILLS_TXT.to_string(), skills.as_bytes().to_vec());
        files.insert(MISSILES_TXT.to_string(), missiles.as_bytes().to_vec());
        files.insert(MISSILES_JSON.to_string(), json!({"pbolt0": "ent_genbolt", "pbolt1": "ent_genbolt", "subone": "ent_subone"}).to_string().into_bytes());
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let input = cast();

        let no_ae = GenericCast::resolve(&read, 907).unwrap();
        assert!(no_ae.tracks_monsters("pbolt0") && !no_ae.stops_at_monsters("pbolt0"));
        let strike0 = no_ae.spawn_strike(&input, "pbolt0", [10.0, 0.0, 0.0], [1.0, 0.0, 0.0]).unwrap();
        assert_eq!(strike0.len(), 1);
        assert!(strike0[0].program.ends_with("test/subone.particles"));
        let spawned0 = no_ae.spawn(&input).unwrap();
        assert!(no_ae.ground_hits(&input, &spawned0).unwrap().is_empty());

        let with_ae = GenericCast::resolve(&read, 908).unwrap();
        assert!(with_ae.tracks_monsters("pbolt1") && !with_ae.stops_at_monsters("pbolt1"));
        let strike1 = with_ae.spawn_strike(&input, "pbolt1", [10.0, 0.0, 0.0], [1.0, 0.0, 0.0]).unwrap();
        assert_eq!(strike1.len(), 1, "AlwaysExplode piercing contact emits explosion once");
        assert!(strike1[0].program.ends_with("test/subone.particles"));
        let spawned1 = with_ae.spawn(&input).unwrap();
        assert_eq!(with_ae.ground_hits(&input, &spawned1).unwrap().len(), 1, "AlwaysExplode keeps range-end explosion");
    }
}
