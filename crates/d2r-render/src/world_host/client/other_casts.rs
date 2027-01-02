//! The cast effects of other players' casts (0x4C on a unit, 0x4D at a point) on their drawn units.
//!
//! - A cast pose (`OtherPlayerPose::Cast`, clientmove) with a new `serial` starts the skill's effect once, as soon
//!   as the drawn unit plays that serial's clip (`Others::cast_anchor`: the same serial, skill and clip).
//! - The effect goes through `cast::attach_other` from the unit's actor, its model-to-world transform and the
//!   pose clip (`Caster::other`): the caster overlay now, the missiles at the pose clip's release time.
//! - Origin: the unit's drawn ground point. Target: the pose's target point (0x4D: the packet point; 0x4C: the target
//!   unit's drawn point), its height from the floor map.
//! - The server owns the other player's hits and damage: the drawn missiles are presentation only.
//! - A cast whose clip does not play within [`WAIT_S`] (look still loading, no clip of the skill) is withheld with
//!   one line. A cast without a target point (0x4C on a unit that is not drawn) is withheld with one line.
//! - Off switch: `D2R_OTHER_CASTS=0`.
//!
//! The local hero of every class without the Avatars avatar (equip draws it through the other player path)
//! uses the same entry ([`OtherCasts::local`], NET.client-local-hero-class-fx for barb / assassin):
//! a sent cast starts its skill clip on the drawn unit (`Others::action`), then the caster overlay now and the
//! missiles, rings and plans of `cast` (`STATE.plans` by skill id) at the clip's release time. The server still
//! owns hits and damage. Off switch: `D2R_LOCAL_CASTS=0` (the clip only, as before).
//!
//! Dispatch of every cast here ([`dispatch`], one order for the local hero and other players): a retail skill id takes the
//! hand-coded presenter above unchanged; a repurposed or mod-added id goes to the generic presenter
//! (`castapi::GenericCast`, plans from skills.txt / missiles.txt function ids); an id neither draws gets one `WITHHELD`
//! line naming its row and the unported or refused function ids (once per skill id).

use crate::map_avatar::{AvatarId, PendingCast};
use crate::map_particles::cast::{attach_other, release_due_other, player_caster::RootPublisher, Caster, CastFx, Release};
use crate::map_particles::castapi::{self, flight, modelmissile, share::{self, Shared}, CastInput, EffectUnit, GenericCast, HitCast, Presenter};
use crate::map_particles::ParticleStreamer;
use crate::world_frame::unit_overlay::{table_rows::{self, SkillOverlays}, StagedOverlayOwner};
use crate::world_frame::{OtherPlayer, OtherPlayerPose};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Whether other players' casts draw their effects (`D2R_OTHER_CASTS=0` turns them off).
pub fn on() -> bool {
    std::env::var("D2R_OTHER_CASTS").map_or(true, |v| v != "0")
}

/// Whether the local hero drawn by the other player path presents its casts' effects (`D2R_LOCAL_CASTS=0` off).
pub fn local_on() -> bool {
    std::env::var("D2R_LOCAL_CASTS").map_or(true, |v| v.trim() != "0")
}

/// State 151 HOLDS draws the installed game's Cyclone Armor; a repurposed id keeps its cast effects.
fn is_retail_cyclone_armor(skill: u32) -> bool {
    cyclone_armor_of(skill, d2r_assets::skill_identity::retail(skill))
}

fn cyclone_armor_of(skill: u32, retail: bool) -> bool {
    retail && skill == crate::map_particles::castapi::druid::CYCLONE_ARMOR
}

/// Whether a cast of `skill` binds the client spin: retail Whirlwind, or a repurposed row with `cltstopfunc` 1.
pub(super) fn binds_spin(skill: u32, retail: bool) -> bool {
    spin_skill(skill, retail, table_rows::skill_overlays(skill))
}

fn spin_skill(skill: u32, retail: bool, rows: SkillOverlays) -> bool {
    if retail { skill == 151 } else { rows.stops_spin }
}

/// What is left of a local cast after the dispatch.
#[derive(Debug, PartialEq)]
enum LocalStep<'a> {
    /// The generic presenter handled it; the line to print.
    Done(Option<String>),
    /// The retail attach path is due on the drawn clip.
    Attach(&'a str),
    /// The retail attach path needs a playing clip and there is none.
    NoClip,
}

/// What [`dispatch`] did with a cast.
#[derive(Debug, PartialEq)]
pub enum Handled {
    /// The id is retail: the caller runs the hand-coded presenter.
    Retail,
    /// The generic presenter drew it, or its cast overlay and states are all it shows; the line to print.
    Shown(Option<String>),
    /// Refused; the line to print (`None`: that skill's WITHHELD line was already said).
    Withheld(Option<String>),
}

impl Handled {
    /// The line to print of a cast that needs no hand-coded presenter; `None` for a retail id.
    pub fn done(self) -> Option<Option<String>> {
        match self {
            Self::Retail => None,
            Self::Shown(line) | Self::Withheld(line) => Some(line),
        }
    }
}

/// The generic presenter's input for a cast from `origin` at `target` (world), released `release_s` after the cast start.
pub fn cast_input(origin: [f32; 3], target: [f32; 3], clip: &str, clip_s: f32, release_s: f32) -> CastInput {
    let (dx, dz) = (target[0] - origin[0], target[2] - origin[2]);
    let len = (dx * dx + dz * dz).sqrt();
    let facing = if len > 1e-6 { [dx / len, 0.0, dz / len] } else { [0.0, 0.0, 1.0] };
    let release = Release { time: release_s.max(0.0), bone: String::new(), offset: [0.0; 3] };
    CastInput { origin, target, facing, release, release_rel: None, clip: clip.into(), clip_s, caster: None, grid: castapi::collision() }
}

/// What a generic cast started, and why any of its units did not.
#[derive(Debug, Default)]
pub struct Started {
    pub units: usize,
    refused: std::collections::BTreeSet<String>,
}

impl Started {
    pub fn refusal(&self) -> Option<String> {
        (!self.refused.is_empty()).then(|| self.refused.iter().map(String::as_str).collect::<Vec<_>>().join("; "))
    }
}

/// Every unit of one generic cast (the cast's units and their range-end contacts) as a live particle instance or queued model missile;
/// a unit that cannot start leaves the others. `Err` when none starts.
pub fn start_generic(streamer: &mut ParticleStreamer, root: &std::path::Path, cast: &GenericCast, input: &CastInput) -> Result<Started, String> {
    let units = cast_units(cast, input)?;
    if units.is_empty() {
        return Ok(Started::default()); // No target in reach of a skill that only acts on targets
    }
    start_generic_units(streamer, root, whole_rings(units, CAST_UNITS_PER_PROGRAM), Some(&hit_cast(cast, input)))
}

/// The cast as its missiles carry it to the monsters they hit.
fn hit_cast(cast: &GenericCast, input: &CastInput) -> Arc<HitCast> {
    let release = Release { time: 0.0, ..input.release.clone() };
    Arc::new(HitCast { cast: cast.clone(), input: CastInput { release, ..input.clone() } })
}

/// What the missiles of mod skills leave at the monsters that stopped them.
fn start_strikes(streamer: &mut ParticleStreamer, root: &std::path::Path) {
    for e in castapi::take_strikes() {
        let Some(hits) = e.cast() else { continue };
        let started = hits.cast.spawn_strike(&hits.input, &e.missile, e.strike.world, e.dir)
            .and_then(|units| if units.is_empty() { Ok(Started::default()) } else { start_generic_units(streamer, root, thinned(units, EVENT_UNITS_PER_PROGRAM), Some(hits)) });
        if let Some(line) = started.map_or_else(Some, |s| s.refusal()).and_then(|why| castapi::withhold_once(e.skill_id, &format!("skill {} hit of {}: {why}", e.skill_id, e.missile))) {
            println!("{line}");
        }
    }
}

fn cast_units(cast: &GenericCast, input: &CastInput) -> Result<Vec<EffectUnit>, String> {
    let mut units = cast.spawn(input)?;
    let contacts = cast.ground_hits(input, &units)?;
    units.extend(contacts);
    Ok(units)
}

/// Most units one server event places of one program: these events repeat while a state lasts, and a mod's rows can ask for thousands.
const EVENT_UNITS_PER_PROGRAM: usize = 256;

/// [`start_generic`] for a repeating server event, thinned to [`EVENT_UNITS_PER_PROGRAM`].
pub fn start_event(streamer: &mut ParticleStreamer, root: &std::path::Path, cast: &GenericCast, input: &CastInput) -> Result<Started, String> {
    let units = cast_units(cast, input)?;
    if units.is_empty() {
        return Ok(Started::default());
    }
    start_generic_units(streamer, root, thinned(units, EVENT_UNITS_PER_PROGRAM), Some(&hit_cast(cast, input)))
}

/// At most `most` units of each program, evenly spread over the units it has.
fn thinned(units: Vec<EffectUnit>, most: usize) -> Vec<EffectUnit> {
    let mut total = std::collections::BTreeMap::<String, usize>::new();
    for unit in &units {
        *total.entry(unit.program.clone()).or_default() += 1;
    }
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    units
        .into_iter()
        .filter(|unit| {
            let (n, i) = (total[&unit.program], seen.entry(unit.program.clone()).or_default());
            let keep = n <= most || *i * most / n != (*i + 1) * most / n;
            *i += 1;
            keep
        })
        .collect()
}

/// Units of one program a single cast may start: repeated casts of a larger one overload the CPU.
const CAST_UNITS_PER_PROGRAM: usize = 512;

/// At most `most` units of each program: whole rings (units born together at one place), so each one kept stays closed.
fn whole_rings(mut units: Vec<EffectUnit>, most: usize) -> Vec<EffectUnit> {
    use std::collections::{BTreeMap, BTreeSet};
    let birth = |u: &EffectUnit| (u.delay_s.to_bits(), u.anchor.map(f32::to_bits));
    let mut total = BTreeMap::<String, usize>::new();
    for unit in &units {
        *total.entry(unit.program.clone()).or_default() += 1;
    }
    for (program, total) in total.into_iter().filter(|(_, total)| *total > most) {
        let mut seen = BTreeSet::new();
        let rings: Vec<_> = units.iter().filter(|u| u.program == program).map(birth).filter(|ring| seen.insert(*ring)).collect();
        let (n, keep) = (rings.len(), (rings.len() * most / total).max(1));
        let kept: BTreeSet<_> = rings.into_iter().enumerate().filter(|(i, _)| i * keep / n != (i + 1) * keep / n).map(|(_, ring)| ring).collect();
        units.retain(|u| u.program != program || kept.contains(&birth(u)));
    }
    units
}

fn start_generic_units(streamer: &mut ParticleStreamer, root: &std::path::Path, units: Vec<EffectUnit>, hits: Option<&Arc<HitCast>>) -> Result<Started, String> {
    if units.is_empty() {
        return Err("the presenter spawned no unit".into());
    }
    let mut started = Started::default();
    let units = units.into_iter().map(|unit| {
        let contact = hits.and_then(|hits| flight::contact(hits, &unit));
        (unit, contact)
    });
    for unit in share::shared(units, CastFx::strict_owner) {
        match start_generic_unit(streamer, root, unit) {
            Ok(()) => started.units += 1,
            Err(why) if empty_effect(&why) => started.units += 1,
            Err(why) => {
                started.refused.insert(why);
            }
        }
    }
    if started.units == 0 { Err(started.refusal().unwrap_or_default()) } else { Ok(started) }
}

/// Whether `why` names an effect file without layers: it has nothing to draw.
fn empty_effect(why: &str) -> bool {
    why.contains(d2r_particles::pvm::bind::NO_LAYERS)
}

fn start_generic_unit(streamer: &mut ParticleStreamer, root: &std::path::Path, Shared { unit, contact, copies }: Shared) -> Result<(), String> {
    if !unit.is_visible() {
        if let Some(contact) = contact {
            flight::launch_unseen(unit, contact);
            return Ok(());
        }
        return Err(format!("unit {:?} has neither a particle program nor a model missile", unit.label));
    }
    if !unit.program.is_empty() {
        let program = unit.program.clone();
        let mut fx = CastFx::equipment_fx(root, &streamer.catalogue, unit).map_err(|e| format!("{program}: {e}"))?;
        fx.set_contact(contact);
        fx.set_copies(&copies);
        streamer.casts.push(fx);
        return Ok(());
    }
    if !modelmissile::modelmissile_on() {
        return Err(format!("model missiles off ({}=0)", modelmissile::OFF_ENV_MODELMISSILE));
    }
    let missile = unit.missile.as_deref().filter(|m| !m.is_empty()).ok_or_else(|| format!("model missile unit {:?} has no missile row", unit.label))?;
    if !modelmissile::queue_contact_launch(missile, unit.anchor, unit.motion, unit.life_s, unit.delay_s, contact) {
        return Err(format!("model missile {missile} is not registered"));
    }
    Ok(())
}

pub(super) fn local_cast_level(skill: u32) -> u32 {
    u32::from(crate::world_frame::local_skill_level(skill).unwrap_or(1)).max(1)
}

fn dispatch_with(
    streamer: &mut ParticleStreamer,
    root: &std::path::Path,
    skill: u32,
    level: u32,
    resolve: impl FnOnce(u32, u32) -> (Presenter, Option<GenericCast>),
    input: impl FnOnce() -> CastInput,
) -> Handled {
    let level = level.max(1);
    let (presenter, cast) = resolve(skill, level);
    match presenter {
        Presenter::Retail => Handled::Retail,
        Presenter::NoMissile => Handled::Shown(None),
        Presenter::Withheld(reason) => Handled::Withheld(castapi::withhold_once(skill, &reason)),
        Presenter::Generic => {
            let Some(cast) = cast else { return Handled::Withheld(castapi::withhold_once(skill, &format!("skill {skill}: missing generic cast at level {level}"))) };
            let input = input();
            match start_generic(streamer, root, &cast, &input) {
                Ok(started) => {
                    let refused = started.refusal().map(|why| format!("; not drawn: {why}")).unwrap_or_default();
                    Handled::Shown(Some(format!("generic presenter: skill {skill} {} {} units from {:?} to {:?}{refused}", cast.name(), started.units, input.origin, input.target)))
                }
                Err(e) => Handled::Withheld(castapi::withhold_once(skill, &format!("skill {skill} {}: {e}", cast.name()))),
            }
        }
    }
}

/// Dispatches `skill` at `level` (clamped to at least 1): retail presenter, generic presenter, or WITHHELD.
pub fn dispatch_at(streamer: &mut ParticleStreamer, root: &std::path::Path, skill: u32, level: u32, input: impl FnOnce() -> CastInput) -> Handled {
    dispatch_with(streamer, root, skill, level, castapi::resolved_generic_at, input)
}

/// Dispatches `skill` at level 1: retail presenter, generic presenter, or WITHHELD.
pub fn dispatch(streamer: &mut ParticleStreamer, root: &std::path::Path, skill: u32, input: impl FnOnce() -> CastInput) -> Handled {
    dispatch_at(streamer, root, skill, 1, input)
}

/// How long a new cast waits for its unit's pose clip before its effect is withheld (s, AUTHORED).
pub const WAIT_S: f32 = 2.0;

/// Seconds between two shots of a held beam: two game frames.
const BEAM_STEP_S: f32 = 0.08;
/// Most shots of a held beam in one drawn frame.
const BEAM_CATCH_UP: u32 = 8;
/// How long a new beam waits for the input side to report its held button.
const BEAM_GRACE_S: f32 = 0.3;

/// The local hero's held beam: shot 0 is the cast itself.
struct Beam {
    skill: u32,
    level: u32,
    release_s: f32,
    age_s: f32,
    shots: u32,
    held: bool,
}

impl Beam {
    fn new(skill: u32, level: u32, release_s: f32) -> Self {
        Self { skill, level: level.max(1), release_s: release_s.max(0.0), age_s: 0.0, shots: 0, held: false }
    }

    /// The shots due after `dt` more seconds with the button `held`; `None` when the beam ends.
    fn due(&mut self, held: bool, dt: f32) -> Option<u32> {
        self.age_s += dt;
        self.held |= held;
        if !held && (self.held || self.age_s > BEAM_GRACE_S) {
            return None;
        }
        let due = ((self.age_s - self.release_s) / BEAM_STEP_S).floor().max(0.0) as u32;
        let n = if held { due.saturating_sub(self.shots).min(BEAM_CATCH_UP) } else { 0 };
        if held {
            self.shots = due;
        }
        Some(n)
    }
}

/// The serials handled per drawn unit.
#[derive(Default)]
pub struct OtherCasts {
    roots: RootPublisher,
    /// Unit id -> the last serial whose effect started or was withheld.
    done: BTreeMap<u32, u32>,
    /// Unit id -> (serial, seconds waited, drawn clip blocked by missing aim).
    waiting: BTreeMap<u32, (u32, f32, bool)>,
    /// The local hero's unit id while its effects run (its root follows like an other player's).
    local: Option<u32>,
    pub(super) strikes: super::warlock::strikes::Tracks,
    beam: Option<Beam>,
    /// The skills.txt `castoverlay` rows of the casts begun since the last [`Self::take_cast_overlays`].
    cast_overlays: Vec<(StagedOverlayOwner, u16)>,
    /// The skills.txt `tgtoverlay` rows and their places since the last [`Self::take_target_overlays`].
    target_overlays: Vec<([f32; 3], u16)>,
}

/// World distance within which a cast's target is the caster itself.
const OWN_TARGET: f32 = 0.5;

/// What to do with one unit's pose this frame.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// Nothing new (no cast pose, or its serial is handled).
    Idle,
    /// The serial waits for its clip.
    Wait,
    /// The serial waited too long: withhold it.
    Withhold,
    /// Start its effect now.
    Start,
}

// A cached action can still have an anchor while its floor is unavailable.
// Do not consume a late strike target against the last drawn assignment.
fn human_cast_anchor(
    others: &crate::world_host::others::Others, player: &OtherPlayer, skill: u32, serial: Option<u32>,
) -> Option<crate::world_host::others::OtherCastAnchor> {
    let serial = serial?;
    if (player.class == 7 || skill == crate::classfx::warlock_blades::MIRRORED_BLADES)
        && crate::classfx::warlock_peer_needs_aim(skill)
        && (player.generation == 0 || player.corpse_of.is_some()
            || others.unit_overlay_pose(player.id, player.generation).is_none())
    {
        return None;
    }
    others.cast_anchor(player.id).filter(|a| {
        a.cast.as_ref().is_some_and(|c| c.serial == serial && c.skill == skill)
    })
}

#[test]
#[ignore = "installed GameFiles and full Warlock action clips, CPU only"]
fn installed_adjacent_peer_aim_requires_a_drawn_assignment() {
    use crate::locomotion::{HeroMotion, Locomotion};
    use crate::world_host::others::Others;
    use std::time::{Duration, Instant};

    let _game = d2r_assets::gamefiles::require();
    let mut actors = Others::new(std::path::PathBuf::new());
    let mut player = OtherPlayer {
        id: 9,
        generation: 3,
        class: 7,
        ground_hd: [20., 24.],
        corpse_of: None,
        pose: OtherPlayerPose::Loco(HeroMotion {
            mode: Locomotion::Neutral,
            rate: 1.,
        }),
        worn: vec![("dgr".into(), "rarm".into())],
    };
    actors.prewarm(player.class, &player.worn);
    let start = Instant::now();
    while !actors.actions_settled() {
        assert!(start.elapsed() < Duration::from_secs(600), "look not ready");
        std::thread::sleep(Duration::from_millis(50));
    }

    let mut failures = Vec::new();
    for skill in [390, 399, 402] {
        player.id = skill;
        player.pose = OtherPlayerPose::Loco(HeroMotion {
            mode: Locomotion::Neutral,
            rate: 1.,
        });
        actors.sample(std::slice::from_ref(&player), &|_, _| Some(3.), 0.);
        let mut host = OtherCasts::default();
        let mut sample = |actors: &mut Others,
                          p: &mut OtherPlayer,
                          serial,
                          floor: Option<f32>,
                          target_hd,
                          dt| {
            p.pose = OtherPlayerPose::Cast {
                skill,
                serial,
                level: Some(15),
                target_hd,
                rates: None,
                stand: HeroMotion {
                    mode: Locomotion::Neutral,
                    rate: 1.,
                },
            };
            actors.sample(std::slice::from_ref(p), &|_, _| floor, dt);
            let drawn = human_cast_anchor(actors, p, skill, Some(serial)).is_some();
            let ready = peer_cast_ready(skill, target_hd, drawn);
            host.peer_step(p.id, Some(serial), ready, drawn, dt)
        };
        let point = Some([28., 24.]);
        let floor = Some(3.);
        assert_eq!(
            sample(&mut actors, &mut player, 1, floor, None, 0.01),
            (Step::Wait, false)
        );

        let before = actors.cast_anchor(player.id).unwrap().cast.unwrap();
        assert_eq!((before.skill, before.clip.as_str()), (skill, "1ht_cast"));
        let gap = sample(&mut actors, &mut player, 1, None, point, 0.01);
        assert!(
            actors
                .unit_overlay_pose(player.id, player.generation)
                .is_none()
        );
        assert_eq!(actors.cast_anchor(player.id).unwrap().cast, Some(before));
        let returned = sample(&mut actors, &mut player, 1, floor, point, 0.01);
        let repeated = sample(&mut actors, &mut player, 1, floor, point, 0.01);
        if gap != (Step::Wait, false)
            || returned != (Step::Start, true)
            || repeated != (Step::Idle, false)
        {
            failures.push((skill, gap, returned, repeated));
        }
    }
    assert!(
        failures.is_empty(),
        "gap, returned and replay effects by skill: {failures:?}"
    );
}

#[test]
#[ignore = "installed GameFiles and full Warlock action clips, CPU only"]
fn installed_mirrored_peer_aim_requires_a_drawn_assignment() {
    use crate::classfx::warlock_blades::MIRRORED_BLADES;
    use crate::locomotion::{HeroMotion, Locomotion};
    use crate::world_host::others::Others;
    use std::time::{Duration, Instant};

    let _game = d2r_assets::gamefiles::require();
    let mut actors = Others::new(std::path::PathBuf::new());
    let mut player = OtherPlayer {
        id: 9, generation: 3, class: 7, ground_hd: [20., 24.], corpse_of: None,
        pose: OtherPlayerPose::Loco(HeroMotion { mode: Locomotion::Neutral, rate: 1. }),
        worn: vec![("sbw".into(), "rarm".into())],
    };
    actors.prewarm(player.class, &player.worn);
    let start = Instant::now();
    while !actors.actions_settled() {
        assert!(start.elapsed() < Duration::from_secs(600), "look not ready");
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut host = OtherCasts::default();
    let mut sample = |actors: &mut Others, p: &mut OtherPlayer, serial, floor: Option<f32>, target_hd, dt| {
        p.pose = OtherPlayerPose::Cast {
            skill: MIRRORED_BLADES, serial, level: Some(15), target_hd, rates: None,
            stand: HeroMotion { mode: Locomotion::Neutral, rate: 1. },
        };
        actors.sample(std::slice::from_ref(p), &|_, _| floor, dt);
        let drawn = human_cast_anchor(actors, p, MIRRORED_BLADES, Some(serial)).is_some();
        let ready = peer_cast_ready(MIRRORED_BLADES, target_hd, drawn);
        host.peer_step(p.id, Some(serial), ready, drawn, dt)
    };
    let point = Some([28., 24.]);
    let floor = Some(3.);
    assert_eq!(sample(&mut actors, &mut player, 1, floor, None, 0.01), (Step::Wait, false));
    let before = actors.cast_anchor(player.id).unwrap().cast.unwrap();
    assert_eq!((before.serial, before.clip.as_str()), (1, "bow_skill3_A1"));
    assert!(human_cast_anchor(&actors, &player, MIRRORED_BLADES, Some(2)).is_none());
    assert_eq!(sample(&mut actors, &mut player, 1, None, point, 0.01), (Step::Wait, false));
    assert_eq!(actors.cast_anchor(player.id).unwrap().cast, Some(before));
    assert_eq!(sample(&mut actors, &mut player, 1, floor, point, 0.01), (Step::Start, true));
    assert_eq!(sample(&mut actors, &mut player, 1, floor, point, 0.01), (Step::Idle, false));
    player.generation += 1;
    assert!(human_cast_anchor(&actors, &player, MIRRORED_BLADES, Some(1)).is_none());

    // A valid floor and assignment cannot revive an expired action.
    assert_eq!(sample(&mut actors, &mut player, 2, floor, None, 0.01), (Step::Wait, false));
    let duration = actors.cast_anchor(player.id).unwrap().cast.unwrap().duration;
    assert!(duration > 0. && duration < WAIT_S - 0.02);
    assert_eq!(sample(&mut actors, &mut player, 2, floor, point, duration), (Step::Wait, false));
    assert!(actors.unit_overlay_pose(player.id, player.generation).is_some());
    assert!(actors.cast_anchor(player.id).unwrap().cast.is_none());
    assert_eq!(sample(&mut actors, &mut player, 2, floor, point, WAIT_S), (Step::Withhold, false));
    assert_eq!(sample(&mut actors, &mut player, 3, floor, point, 0.01), (Step::Start, false));
}

// An unresolved unit target can acquire its point while the clip is playing.
// Ground effects must not inherit the caster's position while that point is missing.
fn peer_cast_ready(skill: u32, target_hd: Option<[f32; 2]>, playing: bool) -> bool {
    playing && (target_hd.is_some() || !crate::classfx::warlock_peer_needs_aim(skill))
}

impl OtherCasts {
    /// Invalidate outstanding motion targets on a world change within this host.
    pub(super) fn reset_tracked_roots(&mut self) {
        self.roots = RootPublisher::default();
    }

    fn peer_step(&mut self, id: u32, serial: Option<u32>, ready: bool, drawn: bool, dt: f32) -> (Step, bool) {
        let waited = ready && self.waiting.get(&id).is_some_and(|&(s, _, held)| Some(s) == serial && held);
        let step = self.step(id, serial, ready, dt);
        if step == Step::Wait && drawn && let Some(w) = self.waiting.get_mut(&id) {
            w.2 = true;
        }
        (step, waited)
    }

    /// The rule for unit `id` with cast `serial` (None: no cast pose) whose clip plays now (`playing`).
    pub fn step(&mut self, id: u32, serial: Option<u32>, playing: bool, dt: f32) -> Step {
        let Some(serial) = serial else {
            self.waiting.remove(&id);
            return Step::Idle;
        };
        if self.done.get(&id) == Some(&serial) {
            return Step::Idle;
        }
        if playing {
            self.done.insert(id, serial);
            self.waiting.remove(&id);
            return Step::Start;
        }
        let w = self.waiting.entry(id).or_insert((serial, 0., false));
        if w.0 != serial {
            *w = (serial, 0., false);
        }
        w.1 += dt;
        if w.1 > WAIT_S {
            self.done.insert(id, serial);
            self.waiting.remove(&id);
            return Step::Withhold;
        }
        Step::Wait
    }

    pub(super) fn cast_overlay(&mut self, owner: StagedOverlayOwner, skill: u32, origin: [f32; 3], target: [f32; 3]) {
        let shaped = matches!(owner, StagedOverlayOwner::Local(id) | StagedOverlayOwner::Other { id, .. } if crate::shapeshift::is_shaped(id));
        self.queue_overlays(owner, table_rows::skill_overlays(skill), shaped, origin, target);
    }

    fn queue_overlays(&mut self, owner: StagedOverlayOwner, rows: SkillOverlays, shaped: bool, origin: [f32; 3], target: [f32; 3]) {
        self.queue(owner, rows.on_cast(shaped), rows.target, origin, target);
    }

    fn queue_item_overlays(&mut self, owner: StagedOverlayOwner, rows: SkillOverlays, origin: [f32; 3], target: [f32; 3]) {
        self.queue(owner, rows.item, rows.target, origin, target);
    }

    /// A self-targeted `tgtoverlay` follows the caster, once per overlay row.
    fn queue(&mut self, owner: StagedOverlayOwner, caster: impl IntoIterator<Item = u16>, on_target: Option<u16>, origin: [f32; 3], target: [f32; 3]) {
        let first = self.cast_overlays.len();
        self.cast_overlays.extend(caster.into_iter().map(|row| (owner, row)));
        let Some(row) = on_target else { return };
        if (target[0] - origin[0]).hypot(target[2] - origin[2]) > OWN_TARGET {
            self.target_overlays.push((target, row));
        } else if !self.cast_overlays[first..].contains(&(owner, row)) {
            self.cast_overlays.push((owner, row));
        }
    }

    /// The target overlays to play, once.
    pub(super) fn take_target_overlays(&mut self) -> Vec<([f32; 3], u16)> {
        std::mem::take(&mut self.target_overlays)
    }

    /// An item-effect cast of `owner`: `ItemCastOverlay`, `tgtoverlay` and the `ItemCltEffect` missiles; one line.
    pub fn item_cast(
        &mut self, scene: &mut crate::world_host::scene::Scene, owner: StagedOverlayOwner, skill: u32, level: u32,
        origin: [f32; 3], target: [f32; 3],
    ) -> Option<String> {
        self.queue_item_overlays(owner, table_rows::skill_overlays(skill), origin, target);
        let cast = match castapi::item_cast_at(skill, level) {
            Ok(cast) => cast?,
            Err(why) => return castapi::withhold_once(skill, &why),
        };
        let root = scene.args.root.clone();
        crate::classfx::double_throw::set_context_caster(None);
        match start_generic(&mut scene.p_streamer, &root, &cast, &cast_input(origin, target, "", 0.0, 0.0)) {
            Ok(started) => {
                let refused = started.refusal().map(|why| format!("; not drawn: {why}")).unwrap_or_default();
                Some(format!("skill {skill} {} {} units from {origin:?} to {target:?}{refused}", cast.name(), started.units))
            }
            Err(e) => castapi::withhold_once(skill, &format!("skill {skill} {} item cast: {e}", cast.name())),
        }
    }

    /// The local hero cast `skill` at `level`: a held beam goes on until the button is up.
    pub(super) fn begin_beam(&mut self, skill: u32, level: u32, release_s: f32) {
        let level = level.max(1);
        self.beam = castapi::generic_cast_at(skill, level).filter(GenericCast::held_beam).map(|_| Beam::new(skill, level, release_s));
    }

    /// The shots of the held beam due this frame, from the hero at `at` toward the cursor.
    pub(super) fn beam_frame(&mut self, scene: &mut crate::world_host::scene::Scene, at: [f32; 3], dt: f32) {
        let Some(beam) = self.beam.as_mut() else { return };
        let (skill, level) = (beam.skill, beam.level);
        let held = castapi::cast_held().and_then(|h| h.skill) == Some(skill);
        let (Some(shots), Some(cast)) = (beam.due(held, dt), castapi::generic_cast_at(skill, level)) else {
            self.beam = None;
            return;
        };
        let Some(aim) = castapi::inferno::cast_aim().filter(|_| shots > 0) else { return };
        let root = scene.args.root.clone();
        crate::classfx::double_throw::set_context_caster(None);
        let input = cast_input(at, aim, "", 0.0, 0.0);
        for _ in 0..shots {
            if let Some(line) = start_generic(&mut scene.p_streamer, &root, &cast, &input).err().and_then(|e| castapi::withhold_once(skill, &format!("skill {skill} held: {e}"))) {
                println!("{line}");
            }
        }
    }

    /// The cast overlays to play, once.
    pub(super) fn take_cast_overlays(&mut self) -> Vec<(StagedOverlayOwner, u16)> {
        std::mem::take(&mut self.cast_overlays)
    }

    /// This frame's other players (plan HD, after `Scene::sample_others`).
    pub fn frame(&mut self, scene: &mut crate::world_host::scene::Scene, players: &[OtherPlayer], floor: &dyn Fn(f32, f32) -> Option<f32>, dt: f32) {
        self.frame_with_warlock(scene, players, floor, dt, None);
    }

    pub(super) fn frame_with_warlock(
        &mut self, scene: &mut crate::world_host::scene::Scene, players: &[OtherPlayer],
        floor: &dyn Fn(f32, f32) -> Option<f32>, dt: f32, warlock_local: Option<u32>,
    ) {
        use crate::map_particles::castapi::druid_state as ds;
        start_strikes(&mut scene.p_streamer, &scene.args.root.clone());
        let remote_on = on();
        // Confirmed local events can arrive without a sent cast or any remote casters.
        let warlock_local = warlock_local.filter(|_| local_on());
        if !remote_on && !ds::connected() && warlock_local.is_none() {
            self.roots.publish(std::iter::empty());
            return;
        }
        self.done.retain(|id, _| players.iter().any(|p| p.id == *id));
        self.waiting.retain(|id, _| players.iter().any(|p| p.id == *id));
        crate::classfx::double_throw::retain_other_worn(|id| players.iter().any(|p| p.id == id));
        let root = scene.args.root.clone();
        let cows = scene.cows.as_ref();
        let cows_clip_s = |monstats: &str, clip: &str| {
            cows.and_then(|c| c.clip_seconds(monstats, clip))
        };
        let Some(others) = scene.others.as_ref() else {
            self.roots.publish(std::iter::empty());
            return;
        };
        let streamer = &mut scene.p_streamer;
        // The drawn units' roots and transforms of this frame: their caster overlays and tickers follow them (the local
        // hero and shape-shifted players too).
        let local = self.local.filter(|id| others.actor(*id).is_some() || crate::shapeshift::is_shaped(*id));
        let local_ids = [local, warlock_local, ds::local().filter(|_| ds::connected())];
        // Connected local actors have generation zero. The peer rows still include
        // players whose human look was replaced with a shape for this frame.
        let assigned = players.iter().map(|p| (p.id, p.generation))
            .chain(local_ids.into_iter().flatten().map(|id| (id, 0)));
        let shaped = crate::shapeshift::shaped_roots().into_iter().map(|(id, at, world)| {
            let generation = players.iter().find(|p| p.id == id).map(|p| p.generation)
                .or_else(|| local_ids.contains(&Some(id)).then_some(0));
            (id, generation, at, world)
        });
        self.roots.publish(assigned.filter_map(|(id, generation)| human_root(others, id, generation)).chain(shaped));
        // The feed can lead the actor snapshot by a frame. Wait for the matching
        // assignment and its drawn root, including a shaped or stationary player.
        for (id, skill, generation) in ds::owners() {
            let current = match generation {
                Some(g) => remote_on && players.iter().any(|p| p.id == id && p.generation == g && p.corpse_of.is_none()
                    && !matches!(p.pose, OtherPlayerPose::Dead | OtherPlayerPose::Death)),
                None => local_on() && ds::local() == Some(id),
            };
            if current {
                crate::map_particles::cast::bind_druid_in_scene(streamer, id, skill);
            } else {
                let _ = crate::map_particles::cast::end_druid(streamer, id, skill);
            }
        }
        if !remote_on {
            return;
        }
        for p in players {
            let (skill, serial, target_hd, level) = match p.pose {
                OtherPlayerPose::Cast { skill, serial, target_hd, level, .. } => (skill, Some(serial), target_hd, level),
                _ => (0, None, None, None),
            };
            // Use this assignment's own serial. A later cast may already be queued on the feed.
            let mirrored = level.filter(|_| matches!(
                skill,
                crate::classfx::warlock_blades::MIRRORED_BLADES
                    | crate::classfx::warlock_fire::APOCALYPSE
            ) && p.generation != 0 && p.corpse_of.is_none());
            let is_ring = crate::classfx::war_cry_presentation::local_ring_skill(skill);
            let is_landing = crate::classfx::war_cry_presentation::landing_ring_skill(skill);
            let confirmed_state = crate::classfx::barbarian_warcries::confirmed_cast(skill);
            let serial = serial.filter(|_| {
                (is_ring || is_landing || !confirmed_state)
                    && !crate::classfx::barbarian_warcries::other_state_cast(skill) // State 174 draws it
                    && !is_retail_cyclone_armor(skill)
            });
            let anchor = human_cast_anchor(others, p, skill, serial);
            let play = anchor.as_ref().and_then(|a| a.cast.clone());
            let shaped = if play.is_none() && serial.is_some() && crate::shapeshift::is_shaped(p.id) {
                crate::shapeshift::other_shaped_cast_anchor(p.id, skill, target_hd, &cows_clip_s, floor)
            } else {
                None
            };
            let serial_n = serial.unwrap_or(0);
            let ready = peer_cast_ready(skill, target_hd, play.is_some() || shaped.is_some());
            let (step, waited) = self.peer_step(p.id, serial, ready, play.is_some(), dt);
            match step {
                Step::Idle | Step::Wait => continue,
                Step::Withhold => {
                    println!("world other player {} cast serial {serial_n}: skill {skill} effect WITHHELD (clip or required aim unavailable within {WAIT_S} s)", p.id);
                    continue;
                }
                Step::Start => {}
            }
            if let Some((clip, origin, facing, clip_s)) = shaped {
                let t = target_hd.unwrap_or([origin[0], origin[2]]);
                let target = crate::unit_ray::feet(t, floor(t[0], t[1]).unwrap_or(origin[1]));
                let (s, c_cos) = facing.sin_cos();
                let world = [
                    -s, 0.0, c_cos, 0.0,
                    0.0, 1.0, 0.0, 0.0,
                    c_cos, 0.0, s, 0.0,
                    origin[0], origin[1], origin[2], 1.0,
                ];
                crate::classfx::double_throw::set_context_caster(Some(p.id));
                if let Some(line) = dispatch(streamer, &root, skill, || cast_input(origin, target, &clip, clip_s, 0.)).done() {
                    self.cast_overlay(StagedOverlayOwner::Other { id: p.id, generation: p.generation }, skill, origin, target);
                    if let Some(line) = line {
                        println!("world other shaped player {} cast serial {serial_n}: {line}", p.id);
                    }
                    continue;
                }
                let c = PendingCast { avatar: AvatarId::Sorceress, skill, origin, target, release_delay_s: 0. };
                println!("world other shaped player {} cast serial {serial_n}: skill {skill} effect from {origin:?} to {target:?} (clip {clip} {clip_s:.3} s)", p.id);
                attach_other(streamer, &root, &Caster::shaped(p.id, world, &clip, clip_s, facing, skill).with_mirrored_level(mirrored), &c);
                continue;
            }
            let (Some(a), Some(play)) = (anchor, play) else { continue };
            // Self-targeted / untargeted AoE & buff casts (e.g. Nova, Holy Shield, Warcries, Hurricane,
            // Cloak of Shadows, Poison Nova) default target to the remote caster's own feet instead of withholding.
            let t = target_hd.unwrap_or([a.at[0], a.at[2]]);
            let target = crate::unit_ray::feet(t, floor(t[0], t[1]).unwrap_or(a.at[1]));
            if is_ring {
                let queued = crate::classfx::war_cry_presentation::release_other(skill, u64::from(serial_n), a.at);
                println!("world other player {} cast serial {serial_n}: warcry ring skill {skill} at {:?} (queued={queued})", p.id, a.at);
                // Shout / BO / BC recipient overlays stay owned by `warcry_recipients`; Howl / Battle Cry / War Cry
                // keep the ring release (and War Cry 154 also attaches its caster shockwave overlay below).
                if skill != 154 {
                    continue;
                }
            } else if is_landing {
                let queued = crate::classfx::war_cry_presentation::release_other(skill, u64::from(serial_n), target);
                println!("world other player {} cast serial {serial_n}: leap landing ring skill {skill} at {:?} (queued={queued})", p.id, target);
            }
            if confirmed_state {
                continue;
            }
            crate::classfx::double_throw::set_context_caster(Some(p.id));
            if let Some(line) = dispatch(streamer, &root, skill, || cast_input(a.at, target, &play.clip, play.duration, 0.)).done() {
                self.cast_overlay(StagedOverlayOwner::Other { id: p.id, generation: p.generation }, skill, a.at, target);
                if let Some(line) = line {
                    println!("world other player {} cast serial {serial_n}: {line}", p.id);
                }
                continue;
            }
            let Some(actor) = others.actor(p.id) else { continue };
            self.strikes.remote(p, skill, serial_n, actor.action_stamp());
            // `avatar` only selects Diablo's own rules in cast; another player is never Diablo.
            let c = PendingCast { avatar: AvatarId::Sorceress, skill, origin: a.at, target, release_delay_s: 0. };
            println!("world other player {} cast serial {serial_n}: skill {skill} effect from {:?} to {:?} (pose clip {} at {:.3} of {:.3} s; the release follows the drawn clip time)", p.id, a.at, target, play.clip, play.t, play.duration);
            crate::classfx::double_throw::set_other_worn(p.id, &p.worn);
            let caster = Caster::other(p.id, actor, a.world, &play.clip, skill).with_mirrored_level(mirrored);
            let caster = if waited { caster.joined_after_aim(play.t) } else { caster.joined_at(play.t) };
            attach_other(streamer, &root, &caster, &c);
        }
        self.local = local;
        // Due releases build their missiles from the unit root of this tick (while the unit still plays the clip).
        release_due_other(streamer, &root, |id| {
            let actor = others.actor(id)?;
            let a = others.cast_anchor(id)?;
            Some((actor, a.world, actor.action().map(str::to_string), a.cast.map(|k| k.t)))
        });
    }
    /// The generic half of a local cast (overlay and beam) needs no clip.
    #[allow(clippy::too_many_arguments)]
    fn local_step<'a>(&mut self, id: u32, skill: u32, level: u32, release_s: f32, handled: Handled, clip: Option<&'a str>, [origin, target]: [[f32; 3]; 2]) -> LocalStep<'a> {
        let Some(line) = handled.done() else {
            return clip.filter(|c| !c.is_empty()).map_or(LocalStep::NoClip, LocalStep::Attach);
        };
        self.local = Some(id);
        self.cast_overlay(StagedOverlayOwner::Local(id), skill, origin, target);
        self.begin_beam(skill, level, release_s);
        LocalStep::Done(line.map(|line| format!("local hero {id}: {line}")))
    }

    /// A sent cast of the local hero `id` drawn by the other player path, right after `Others::action`
    /// (`clip_started`: it plays this cast's clip): the caster overlay now, the missiles at the clip's release time (wall clock from the clip
    /// start; the release closure of [`Self::frame`] serves it like an other player's). `target_xz` is plan HD, `y` its
    /// floor height (None: the hero's height). One line; None when off or the unit is not drawn.
    pub fn local(
        &mut self,
        scene: &mut crate::world_host::scene::Scene,
        id: u32,
        skill: u32,
        target_xz: [f32; 2],
        y: Option<f32>,
        release_delay_s: f32,
        clip_started: bool,
    ) -> Option<String> {
        if !local_on() || crate::classfx::barbarian_warcries::confirmed_cast(skill) || is_retail_cyclone_armor(skill) {
            return None;
        }
        // Howl and Battle Cry draw their client ring through the local warcry release instead.
        if crate::classfx::war_cry_presentation::local_ring_skill(skill) && skill != 154 {
            return None;
        }
        let root = scene.args.root.clone();
        let others = scene.others.as_ref()?;
        let a = others.cast_anchor(id)?;
        let actor = others.actor(id);
        let clip = actor.filter(|_| clip_started).and_then(|actor| actor.action()).map(str::to_string);
        let target = crate::unit_ray::feet(target_xz, y.unwrap_or(a.at[1]));
        crate::classfx::double_throw::set_context_caster(None);
        let level = local_cast_level(skill);
        let handled = dispatch_at(&mut scene.p_streamer, &root, skill, level, || cast_input(a.at, target, clip.as_deref().unwrap_or(""), 0., release_delay_s));
        let clip = match self.local_step(id, skill, level, release_delay_s, handled, clip.as_deref(), [a.at, target]) {
            LocalStep::Done(line) => return line,
            LocalStep::NoClip => return None,
            LocalStep::Attach(clip) => clip,
        };
        let actor = actor?;
        let t = actor.action_time().unwrap_or(0.);
        self.strikes.local(id, skill, actor.action_stamp());
        let c = PendingCast { avatar: AvatarId::Sorceress, skill, origin: a.at, target, release_delay_s };
        crate::classfx::double_throw::set_local(id); // The local hero's own thrown weapons and their TravelSound
        attach_other(&mut scene.p_streamer, &root, &Caster::other(id, actor, a.world, &clip, skill).local_player().joined_at(t), &c);
        self.local = Some(id);
        Some(format!("local hero {id}: skill {skill} effect from {:?} to {:?} (clip {clip} at {t:.3} s)", a.at, target))
    }

    /// A sent cast of the local hero `id` while drawn in a shape-shifted form (`shapeshift`, `Cows`):
    /// attaches `cast` effects (Shock Wave 243, Armageddon 249, Hurricane 250, Werewolf/Werebear undo 223/228, ...)
    /// using the shaped unit's position, facing, and monster clip duration.
    #[allow(clippy::too_many_arguments)]
    pub fn local_shaped(
        &mut self,
        scene: &mut crate::world_host::scene::Scene,
        id: u32,
        skill: u32,
        origin: [f32; 3],
        facing: f32,
        clip: &str,
        clip_s: f32,
        target_xz: [f32; 2],
        y: Option<f32>,
    ) -> Option<String> {
        if !local_on() || crate::classfx::barbarian_warcries::confirmed_cast(skill) || is_retail_cyclone_armor(skill) {
            return None;
        }
        let root = scene.args.root.clone();
        let target = crate::unit_ray::feet(target_xz, y.unwrap_or(origin[1]));
        let (s, c_cos) = facing.sin_cos();
        let world = [
            -s, 0.0, c_cos, 0.0,
            0.0, 1.0, 0.0, 0.0,
            c_cos, 0.0, s, 0.0,
            origin[0], origin[1], origin[2], 1.0,
        ];
        crate::classfx::double_throw::set_context_caster(None);
        let level = local_cast_level(skill);
        if let Some(line) = dispatch_at(&mut scene.p_streamer, &root, skill, level, || cast_input(origin, target, clip, clip_s, 0.)).done() {
            self.local = Some(id);
            self.cast_overlay(StagedOverlayOwner::Local(id), skill, origin, target);
            return line.map(|line| format!("local shaped hero {id}: {line}"));
        }
        let c = PendingCast { avatar: AvatarId::Sorceress, skill, origin, target, release_delay_s: 0. };
        attach_other(&mut scene.p_streamer, &root, &Caster::shaped(id, world, clip, clip_s, facing, skill).local_player(), &c);
        self.local = Some(id);
        Some(format!("local shaped hero {id}: skill {skill} effect from {origin:?} to {target:?} (clip {clip} {clip_s:.3} s)"))
    }

    /// An item-effect cast of `owner`: attaches the skill's effect from `origin` to `target` without a cast clip.
    pub fn item_cast(
        &mut self,
        scene: &mut crate::world_host::scene::Scene,
        owner: crate::world_frame::unit_overlay::StagedOverlayOwner,
        skill: u32,
        level: u32,
        origin: [f32; 3],
        target: [f32; 3],
    ) -> Result<(), String> {
        let root = scene.args.root.clone();
        let dx = target[0] - origin[0];
        let dz = target[2] - origin[2];
        let facing = if dx * dx + dz * dz > 1e-6 { dx.atan2(dz) } else { 0.0 };
        let (s, c_cos) = facing.sin_cos();
        let world = [
            -s, 0.0, c_cos, 0.0,
            0.0, 1.0, 0.0, 0.0,
            c_cos, 0.0, s, 0.0,
            origin[0], origin[1], origin[2], 1.0,
        ];
        let (id, local) = match owner {
            crate::world_frame::unit_overlay::StagedOverlayOwner::Local(id) => (id, true),
            crate::world_frame::unit_overlay::StagedOverlayOwner::Other { id, .. } => (id, false),
            crate::world_frame::unit_overlay::StagedOverlayOwner::Monster { .. } => return Err("monster item effects require a monster owner".into()),
        };
        let mut caster = Caster::item(id, world, facing, skill, level);
        if local {
            caster = caster.local_player();
        }
        let c = PendingCast { avatar: AvatarId::Sorceress, skill, origin, target, release_delay_s: 0.0 };
        crate::map_particles::cast::attach_item(&mut scene.p_streamer, &root, &caster, &c)
            .map_err(|e| format!("item skill {skill} level {level}: {e}"))
    }

}

// An actor can stay cached while it has no floor. Preserve its transform for
// ordinary overlays and break tether continuity until the assignment is drawn again.
fn human_root(
    others: &crate::world_host::others::Others, id: u32, generation: u32,
) -> Option<(u32, Option<u32>, [f32; 3], [f32; 16])> {
    let assigned = others.unit_overlay_pose(id, generation).map(|_| generation);
    others.cast_anchor(id).map(|a| (id, assigned, a.at, a.world))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::castapi::Straight;
    use crate::map_particles::Catalogue;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    static MODEL_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn empty_streamer() -> ParticleStreamer {
        ParticleStreamer::new(Arc::new(Catalogue { effects: BTreeMap::new() }), BTreeMap::new()).unwrap()
    }

    fn test_unit(program: &str, missile: Option<&str>, model_missile: bool) -> EffectUnit {
        EffectUnit {
            program: program.into(),
            anchor: [1.0, 0.0, 2.0],
            delay_s: 0.0,
            life_s: 1.0,
            offset: [0.0; 3],
            track: None,
            missile_frames: Some((25.0, 25.0)),
            motion: Arc::new(Straight { dir: [0.0, 0.0, 1.0], speed: 10.0, range_s: 1.0 }),
            running_for_life: false,
            hide_at_end: false,
            light: false,
            label: "test_unit".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            missile: missile.map(str::to_owned),
            model_missile,
        }
    }

    #[test]
    fn only_the_retail_row_is_cyclone_armor() {
        let id = crate::map_particles::castapi::druid::CYCLONE_ARMOR;
        assert!(cyclone_armor_of(id, true));
        assert!(!cyclone_armor_of(id, false), "a repurposed id keeps its cast effects");
        assert!(!cyclone_armor_of(id + 1, true));
    }

    #[test]
    fn cast_and_item_cast_queue_their_own_overlays() {
        let rows = SkillOverlays { cast: Some(1), item: Some(2), target: Some(3), start: Some(4), revert: Some(5), stops_spin: false };
        let owner = StagedOverlayOwner::Monster { id: 9, spawn: 1 };
        let (origin, target) = ([0.0; 3], [4.0, 0.0, 0.0]);
        let mut casts = OtherCasts::default();
        casts.queue_overlays(owner, rows, false, origin, target);
        assert_eq!(casts.take_cast_overlays(), [(owner, 1), (owner, 4)]);
        assert_eq!(casts.take_target_overlays(), [(target, 3)]);
        casts.queue_overlays(owner, rows, true, origin, origin);
        assert_eq!(casts.take_cast_overlays(), [(owner, 1), (owner, 5), (owner, 3)]);
        assert!(casts.take_target_overlays().is_empty(), "a self-target overlay follows the caster");
        casts.queue_item_overlays(owner, rows, origin, target);
        assert_eq!(casts.take_cast_overlays(), [(owner, 2)], "an item cast plays no start overlay");
        assert_eq!(casts.take_target_overlays(), [(target, 3)]);
    }

    #[test]
    fn a_self_targeted_tgtoverlay_is_dropped_only_when_the_caster_already_plays_it() {
        let owner = StagedOverlayOwner::Local(9);
        let at = [2.0, 0.0, 2.0];
        for (cast, item, target, want) in [
            (Some(1), Some(1), 3, vec![1, 3]),
            (None, None, 3, vec![3]),
            (Some(3), Some(3), 3, vec![3]),
        ] {
            let rows = SkillOverlays { cast, item, target: Some(target), ..Default::default() };
            let want: Vec<_> = want.into_iter().map(|row| (owner, row)).collect();
            let mut casts = OtherCasts::default();
            casts.queue_overlays(owner, rows, false, at, at);
            assert_eq!(casts.take_cast_overlays(), want);
            casts.queue_item_overlays(owner, rows, at, at);
            assert_eq!(casts.take_cast_overlays(), want);
            assert!(casts.take_target_overlays().is_empty());
        }
        let rows = SkillOverlays { cast: Some(3), target: Some(3), ..Default::default() };
        let mut casts = OtherCasts::default();
        casts.queue_overlays(owner, rows, false, at, [9.0, 0.0, 2.0]);
        assert_eq!(casts.take_cast_overlays(), [(owner, 3)]);
        assert_eq!(casts.take_target_overlays(), [([9.0, 0.0, 2.0], 3)], "another place keeps its own copy");
    }

    #[test]
    fn the_spin_binds_to_retail_whirlwind_and_to_rows_with_a_stop_function() {
        let stops = SkillOverlays { stops_spin: true, ..Default::default() };
        assert!(spin_skill(151, true, SkillOverlays::default()));
        assert!(!spin_skill(27, true, stops), "retail ids keep the retail rule");
        assert!(spin_skill(27, false, stops));
        assert!(!spin_skill(151, false, SkillOverlays::default()), "a repurposed 151 without cltstopfunc");
    }

    #[test]
    fn a_local_cast_without_a_clip_still_presents_its_generic_effects() {
        let mut casts = OtherCasts::default();
        let step = casts.local_step(7, 9001, 1, 0.0, Handled::Shown(Some("drawn".into())), None, [[0.0; 3]; 2]);
        assert_eq!(step, LocalStep::Done(Some("local hero 7: drawn".into())));
        assert_eq!(casts.local, Some(7));
        let mut casts = OtherCasts::default();
        assert_eq!(casts.local_step(7, 9001, 1, 0.0, Handled::Retail, None, [[0.0; 3]; 2]), LocalStep::NoClip);
        assert_eq!(casts.local_step(7, 9001, 1, 0.0, Handled::Retail, Some(""), [[0.0; 3]; 2]), LocalStep::NoClip);
        assert_eq!(casts.local, None);
        assert_eq!(casts.local_step(7, 9001, 1, 0.0, Handled::Retail, Some("cast"), [[0.0; 3]; 2]), LocalStep::Attach("cast"));
    }

    #[test]
    fn an_effect_file_without_layers_is_no_fault() {
        assert!(empty_effect("fx/a.particles: render input: map_particles: direct bind: prepared 862: fx/a.particles: Error(\"no bound layers\")"));
        assert!(!empty_effect("fx/a.particles: render input: map_particles: fx/a.particles not in the catalogue"));
    }

    #[test]
    fn a_held_beam_shoots_every_two_game_frames_until_the_button_is_up() {
        let mut beam = Beam::new(9001, 12, 0.2);
        assert_eq!(beam.level, 12);
        assert_eq!(Beam::new(9001, 0, 0.2).level, 1);
        assert_eq!(beam.due(false, 0.1), Some(0), "the button is not reported yet");
        assert_eq!(beam.due(true, 0.1), Some(0));
        let shots: u32 = (0..50).map(|_| beam.due(true, 0.02).unwrap()).sum();
        assert!((12..=13).contains(&shots), "{shots} shots in one second");
        assert_eq!(beam.due(true, 60.0), Some(BEAM_CATCH_UP));
        assert_eq!(beam.due(true, 0.0), Some(0), "a stall is not made up later");
        assert_eq!(beam.due(false, 0.02), None);
        assert_eq!(Beam::new(9001, 1, 0.0).due(false, 1.0), None, "a tap shoots once");
    }

    fn register_test_model(missile: &str) {
        modelmissile::add_thrown_rows(vec![modelmissile::ModelRow {
            missile: missile.into(),
            entity: "test_bolt".into(),
            model: "data/hd/missiles/test_bolt/test_bolt_lod0.model".into(),
            position: [0.0, 5.0, 0.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            root_override: [0.0, 0.0, 0.0, 1.0],
            do_not_inherit_rotation: false,
            vel: 16,
            range: 25,
        }]);
    }

    #[test]
    fn start_generic_units_routes_model_missiles_and_drops_only_what_cannot_start() {
        let _guard = MODEL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = modelmissile::drain_queued();
        let mut streamer = empty_streamer();
        let root = Path::new(".");

        let err = start_generic_units(&mut streamer, root, Vec::new(), None).unwrap_err();
        assert!(err.contains("no unit"), "{err}");

        let err = start_generic_units(&mut streamer, root, vec![test_unit("", Some("any"), false)], None).unwrap_err();
        assert!(err.contains("neither a particle program nor a model missile"), "{err}");
        assert_eq!(modelmissile::drain_queued(), 0);

        let err = start_generic_units(&mut streamer, root, vec![test_unit("", None, true)], None).unwrap_err();
        assert!(err.contains("no missile row"), "{err}");
        assert_eq!(modelmissile::drain_queued(), 0);

        let err = start_generic_units(&mut streamer, root, vec![test_unit("", Some("generic_unregistered_bolt"), true)], None).unwrap_err();
        assert!(err.contains("not registered"), "{err}");
        assert_eq!(modelmissile::drain_queued(), 0);

        register_test_model("generic_registered_bolt");
        let started = start_generic_units(
            &mut streamer,
            root,
            vec![
                test_unit("", Some("generic_registered_bolt"), true),
                test_unit("", Some("GENERIC_REGISTERED_BOLT"), true),
            ],
            None,
        )
        .unwrap();
        assert_eq!((started.units, started.refusal()), (2, None));
        assert!(streamer.casts.is_empty());
        assert_eq!(modelmissile::drain_queued(), 2);

        let started = start_generic_units(
            &mut streamer,
            root,
            vec![
                test_unit("", Some("generic_registered_bolt"), true),
                test_unit("missing/test.particles", Some("missing_fx"), false),
            ],
            None,
        )
        .unwrap();
        assert_eq!(started.units, 1);
        assert!(started.refusal().unwrap().contains("missing/test.particles"));
        assert!(streamer.casts.is_empty());
        assert_eq!(modelmissile::drain_queued(), 1);
    }

    #[test]
    fn a_large_cast_keeps_whole_rings() {
        let ring = |at: f32, n: usize| (0..n).map(move |_| EffectUnit { delay_s: at, ..test_unit("fire", None, false) });
        let one = || std::iter::once(test_unit("pillar", None, false));
        let kept = whole_rings((0..25).flat_map(|i| ring(i as f32, 64)).chain(one()).collect(), 256);
        let mut rings = std::collections::BTreeMap::<u32, usize>::new();
        kept.iter().filter(|u| u.program == "fire").for_each(|u| *rings.entry(u.delay_s as u32).or_default() += 1);
        assert_eq!(rings.values().copied().collect::<Vec<_>>(), [64; 4]);
        assert_eq!(kept.len(), 257);
        assert_eq!(whole_rings(ring(0.0, 300).collect(), 256).len(), 300, "one ring is never broken up");
        assert_eq!(whole_rings(ring(0.0, 64).chain(one()).collect(), 256).len(), 65);
    }

    #[test]
    fn a_repeating_event_is_thinned_evenly_per_program() {
        let ring = |program: &str, n: usize| (0..n).map(|i| EffectUnit { delay_s: i as f32, ..test_unit(program, None, false) }).collect::<Vec<_>>();
        let kept = thinned([ring("a", 1600), ring("b", 10)].concat(), 256);
        let of = |p: &str| kept.iter().filter(|u| u.program == p).map(|u| u.delay_s as usize).collect::<Vec<_>>();
        let (a, b) = (of("a"), of("b"));
        assert_eq!((a.len(), b), (256, (0..10).collect::<Vec<_>>()));
        assert!(a.windows(2).all(|w| (6..=7).contains(&(w[1] - w[0]))), "{a:?}");
    }

    #[test]
    fn local_cast_level_reads_noted_world_frame_level_and_clamps_to_one() {
        const SKILL: u32 = 90_402;
        crate::world_frame::note_local_skill_level(SKILL, None);
        assert_eq!(local_cast_level(SKILL), 1);
        crate::world_frame::note_local_skill_level(SKILL, Some(0));
        assert_eq!(local_cast_level(SKILL), 1);
        crate::world_frame::note_local_skill_level(SKILL, Some(14));
        assert_eq!(local_cast_level(SKILL), 14);
        crate::world_frame::note_local_skill_level(SKILL, None);
        assert_eq!(local_cast_level(SKILL), 1);
    }

    #[test]
    fn dispatch_with_forwards_clamped_level_to_generic_cast_resolver() {
        let _guard = MODEL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = modelmissile::drain_queued();
        let files = BTreeMap::from([
            ("data/global/excel/skills.txt".to_string(), "skill\t*Id\tsrvmissile\nscale_bolt\t906\tscale_model\n".to_string()),
            ("data/global/excel/missiles.txt".to_string(), "Missile\t*ID\tVel\tRange\tpCltDoFunc\nscale_model\t320\t12\t5+2*lvl\t1\n".to_string()),
            ("data/hd/missiles/missiles.json".to_string(), r#"{"scale_model":"scale_model_ent"}"#.to_string()),
            (
                "data/hd/missiles/scale_model_ent.json".to_string(),
                r#"{"entities":[{"name":"root","components":[{"type":"ModelDefinitionComponent","filename":"data/hd/missiles/scale_model/scale_model_lod0.model"}]}]}"#.to_string(),
            ),
            ("data/hd/missiles/scale_model/scale_model_lod0.model".to_string(), "mdl".to_string()),
        ]);
        let read = |rel: &str| files.get(rel).map(|s| s.clone().into_bytes()).ok_or(format!("{rel}: missing"));
        let mut streamer = empty_streamer();
        let root = Path::new(".");
        let mut seen_levels = Vec::new();
        let mut seen_ranges = Vec::new();
        for requested in [0u32, 1, 20] {
            let handled = dispatch_with(
                &mut streamer,
                root,
                906,
                requested,
                |skill, lvl| {
                    seen_levels.push((skill, lvl));
                    let cast = GenericCast::resolve_at(&read, skill, lvl).unwrap();
                    seen_ranges.push(cast.pack_plan().range_frames);
                    (Presenter::Generic, Some(cast))
                },
                || cast_input([0.0; 3], [0.0, 0.0, 20.0], "", 0.0, 0.32),
            );
            assert!(matches!(handled, Handled::Shown(Some(_))), "{handled:?}");
        }
        assert_eq!(seen_levels, vec![(906, 1), (906, 1), (906, 20)]);
        assert_eq!(seen_ranges, vec![7.0, 7.0, 45.0]);
        assert_eq!(modelmissile::drain_queued(), 3);

        // Withheld at requested level emits its level-specific WITHHELD line directly without gating on level 1.
        castapi::reset_withheld();
        let withheld = dispatch_with(
            &mut streamer,
            root,
            90_403,
            20,
            |skill, lvl| (Presenter::Withheld(format!("skill {skill} level {lvl}: count overflow")), None),
            || cast_input([0.0; 3], [0.0, 0.0, 20.0], "", 0.0, 0.32),
        );
        assert!(matches!(withheld, Handled::Withheld(Some(ref s)) if s.contains("level 20")), "{withheld:?}");
    }
}

#[test]
#[ignore = "installed GameFiles and full connected actor looks, CPU only"]
fn installed_chains_root_requires_the_current_ready_assignment() {
    use crate::locomotion::{HeroMotion, Locomotion};
    use crate::world_host::others::Others;
    use std::time::{Duration, Instant};

    let _game = d2r_assets::gamefiles::require();
    let mut actors = Others::new(std::path::PathBuf::new());
    let mut player = OtherPlayer {
        id: 9, generation: 3, class: 7, ground_hd: [20., 24.], corpse_of: None,
        pose: OtherPlayerPose::Loco(HeroMotion { mode: Locomotion::Neutral, rate: 1. }),
        worn: vec![("ssd".into(), "rarm".into())],
    };
    actors.prewarm(player.class, &player.worn);
    let start = Instant::now();
    while !actors.actions_settled() {
        assert!(start.elapsed() < Duration::from_secs(600), "look not ready");
        std::thread::sleep(Duration::from_millis(50));
    }
    let generation = |actors: &Others, expected| human_root(actors, 9, expected).and_then(|row| row.1);
    let floor = |_: f32, _: f32| Some(3.);
    actors.sample(std::slice::from_ref(&player), &floor, 0.);
    assert_eq!(generation(&actors, 3), Some(3));
    actors.sample(std::slice::from_ref(&player), &|_, _| None, 0.);
    assert!(actors.cast_anchor(9).is_some());
    assert!(actors.unit_overlay_pose(9, 3).is_none());
    let absent = generation(&actors, 3);
    actors.sample(std::slice::from_ref(&player), &floor, 0.);
    assert_eq!(generation(&actors, 3), Some(3));
    player.generation = 4;
    actors.sample(std::slice::from_ref(&player), &floor, 0.);
    assert_eq!(generation(&actors, 4), Some(4));
    let stale = generation(&actors, 3);
    assert_eq!((absent, stale), (None, None));
}

#[test]
fn mirrored_peer_strikes_wait_for_the_cast_target() {
    use crate::classfx::warlock_blades::MIRRORED_BLADES;
    let mut host = OtherCasts::default();
    let mut sample = |serial, target, playing, dt| {
        let ready = peer_cast_ready(MIRRORED_BLADES, target, playing);
        host.peer_step(9, serial, ready, playing, dt)
    };
    let aim = Some([28., 24.]);
    assert_eq!(sample(Some(1), None, true, 0.01), (Step::Wait, false));
    assert_eq!(sample(Some(1), aim, true, 0.01), (Step::Start, true));
    assert_eq!(sample(Some(1), aim, true, 0.01), (Step::Idle, false));
    assert_eq!(sample(Some(2), None, true, 0.01), (Step::Wait, false));
    assert_eq!(sample(None, None, false, 0.01), (Step::Idle, false));
    assert_eq!(sample(Some(3), aim, true, 0.01), (Step::Start, false));
    assert_eq!(sample(Some(4), None, true, WAIT_S + 0.01), (Step::Withhold, false));
    assert_eq!(sample(Some(4), aim, true, 0.01), (Step::Idle, false));
}

#[test]
fn peer_blade_warp_waits_for_its_aim_without_consuming_the_serial() {
    use crate::classfx::warlock_blades::BLADE_WARP;
    let mut host = OtherCasts::default();
    let step = |host: &mut OtherCasts, serial, target, playing, dt| {
        host.step(9, Some(serial), peer_cast_ready(BLADE_WARP, target, playing), dt)
    };
    let aim = Some([16., 22.]);
    assert!(peer_cast_ready(48, None, true)); // A self-centred Nova needs no aim.
    assert_eq!(step(&mut host, 1, None, true, 0.01), Step::Wait);
    assert_eq!(step(&mut host, 1, aim, true, 0.01), Step::Start);
    assert_eq!(step(&mut host, 1, aim, true, 0.01), Step::Idle);
    assert_eq!(step(&mut host, 2, None, true, WAIT_S + 0.01), Step::Withhold);
    assert_eq!(step(&mut host, 2, aim, true, 0.01), Step::Idle);
    assert_eq!(step(&mut host, 3, aim, false, 0.01), Step::Wait);
    assert_eq!(step(&mut host, 4, aim, true, 0.01), Step::Start);
}

#[test]
fn peer_abyss_and_chains_wait_for_an_aim_before_release() {
    use crate::classfx::warlock_eldritch::{ABYSS, MIASMA_CHAINS};
    for skill in [ABYSS, MIASMA_CHAINS] {
        let mut host = OtherCasts::default();
        let mut step = |serial, target, playing, dt| {
            host.step(9, Some(serial), peer_cast_ready(skill, target, playing), dt)
        };
        let point = Some([16., 22.]);
        assert_eq!(step(1, None, true, 0.01), Step::Wait, "skill {skill}");
        assert_eq!(step(1, point, true, 0.01), Step::Start);
        assert_eq!(step(1, point, true, 0.01), Step::Idle);
        assert_eq!(step(2, None, true, WAIT_S + 0.01), Step::Withhold);
        assert_eq!(step(2, point, true, 0.01), Step::Idle);
        assert_eq!(step(3, None, true, 0.01), Step::Wait);
        assert_eq!(step(4, point, false, 0.01), Step::Wait);
        assert_eq!(step(4, point, true, 0.01), Step::Start);
    }
}

#[test]
fn delayed_peer_aim_only_joins_its_own_playing_clip() {
    use crate::classfx::warlock_blades::BLADE_WARP;
    let mut host = OtherCasts::default();
    let mut sample = |serial, target, drawn| {
        let ready = peer_cast_ready(BLADE_WARP, target, drawn);
        host.peer_step(9, serial, ready, drawn, 0.01)
    };
    let point = Some([16., 22.]);
    assert_eq!(sample(Some(1), point, true), (Step::Start, false));
    assert_eq!(sample(Some(2), point, false), (Step::Wait, false));
    assert_eq!(sample(Some(2), point, true), (Step::Start, false));
    assert_eq!(sample(Some(3), None, true), (Step::Wait, false));
    assert_eq!(sample(Some(3), point, true), (Step::Start, true));
    assert_eq!(sample(Some(3), point, true), (Step::Idle, false));
    assert_eq!(sample(Some(4), None, true), (Step::Wait, false));
    assert_eq!(sample(Some(5), point, true), (Step::Start, false));
    assert_eq!(sample(Some(6), None, true), (Step::Wait, false));
    assert_eq!(sample(Some(6), point, false), (Step::Wait, false));
    assert_eq!(sample(None, point, false), (Step::Idle, false));
    assert_eq!(sample(Some(7), point, true), (Step::Start, false));
}
