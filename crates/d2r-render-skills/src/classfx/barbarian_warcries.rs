//! Stock player-warcry recipient overlays for the confirmed Play presenter.
//!
//! The same confirmed-state path also draws the Frenzy (147) and Berserk (152) states. SOURCE redivivus
//! D2Game SkillBar.cpp (legacy code reconstruction, 1.14d): `SKILLS_SrvDo009_Frenzy` -> `SKILLS_ApplyFrenzyStats` sets
//! the Frenzy state at the hit; `SKILLS_SrvSt39_Berserk` sets the Berserk state only when the attack has a target.
//! Their skills.txt `aurastate` names the state (warcries: `auratargetstate`). The retail capture shows the Frenzy
//! buff around the character on hit (`S/Barbarian/Frenzy*.mp4`). `D2R_BARB_STATES=0` leaves both out.
use super::{cast, int, named_overlay, ring_presentation, tsv_rows, Read};
use crate::map_particles::cast::{CasterPlan, MissilePlan};
use crate::map_particles::castapi::{
    diabclip::clip_plan, overlay_clock::overlay_clock, Fixed, EffectMotion, EffectUnit,
};
use crate::world_frame::warcry_recipients::Recipient;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

const SKILLS: &[(u32, &str, State)] = &[
    (138, "Shout", State::Shout),
    (149, "Battle Orders", State::BattleOrders),
    (155, "Battle Command", State::BattleCommand),
    (277, "Blade Shield", State::BladeShield),
    (147, "Frenzy", State::Frenzy),
    (152, "Berserk", State::Berserk),
];

/// Confirmed states drawn on other players only. The local hero's Whirlwind overlay starts with its cast
/// (`state_action` releases the same `overlay1` program at the action start), so it is not listed in `SKILLS` and
/// `confirmed_cast(151)` stays false for the local path.
const OTHER_STATES: &[(u32, &str, State)] = &[(151, "Whirlwind", State::Whirlwind)];

/// Confirmed debuff states drawn on monsters (`warcry_recipients::monster_state`). Howl stands for the
/// terror state row (Grim Ward names the same state). The state draws whoever applied it.
const MONSTER_STATES: &[(u32, &str, State)] = &[
    (137, "Taunt", State::Taunt),
    (146, "Battle Cry", State::BattleCry),
    (130, "Howl", State::Terror),
];

/// Every confirmed-state profile (player buffs, other players' states, monster debuffs).
fn all_states() -> impl Iterator<Item = &'static (u32, &'static str, State)> {
    SKILLS.iter().chain(OTHER_STATES).chain(MONSTER_STATES)
}

/// An other player's cast whose effect the confirmed state draws (the cast-start copy is skipped).
pub fn other_state_cast(skill: u32) -> bool {
    crate::skill_identity::retail(skill) && barb_states_on() && OTHER_STATES.iter().any(|&(id, _, _)| id == skill)
}

/// `D2R_BARB_STATES=0` turns the Frenzy, Berserk and other players' Whirlwind confirmed-state overlays off.
pub(crate) fn barb_states_on() -> bool {
    !std::env::var("D2R_BARB_STATES").is_ok_and(|v| v.trim() == "0")
}

fn listed(state: State) -> bool {
    match state {
        State::Frenzy | State::Berserk | State::Whirlwind => barb_states_on(),
        State::Taunt | State::BattleCry | State::Terror => crate::world_frame::warcry_recipients::monster_states_on(),
        _ => true,
    }
}
const STATES_TXT: &str = "data/global/excel/states.txt";
const OVERLAYS_TXT: &str = "data/global/excel/overlay.txt";
const PACK_BASE: u32 = 0x1262_b000;

pub fn confirmed_cast(skill: u32) -> bool {
    crate::skill_identity::retail(skill) && SKILLS.iter().any(|&(id, _, state)| id == skill && listed(state))
}

type Row = BTreeMap<String, String>;

fn text<'a>(row: &'a Row, column: &str) -> &'a str {
    row.get(column).map_or("", |value| value.trim())
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum State {
    Shout,
    BattleOrders,
    BattleCommand,
    BladeShield,
    Frenzy,
    Berserk,
    /// States.txt `whirlwind` (174), `overlay1 whirlwind`; other players only (`OTHER_STATES`).
    Whirlwind,
    /// States.txt `taunt` (27), `overlay1 taunt`; monsters (`MONSTER_STATES`).
    Taunt,
    /// States.txt `battlecry` (89), `overlay1 battlecry`; monsters.
    BattleCry,
    /// States.txt `terror` (56), `overlay1 curseterror`, `castoverlay curse_hit`; monsters.
    Terror,
}

impl State {
    fn row(self) -> &'static str {
        match self {
            Self::Shout => "shout",
            Self::BattleOrders => "battleorders",
            Self::BattleCommand => "battlecommand",
            Self::BladeShield => "bladeshield",
            Self::Frenzy => "frenzy",
            Self::Berserk => "berserk",
            Self::Whirlwind => "whirlwind",
            Self::Taunt => "taunt",
            Self::BattleCry => "battlecry",
            Self::Terror => "terror",
        }
    }

    /// The skills.txt column naming the state and the cast row's `anim`.
    fn source(self) -> (&'static str, &'static str) {
        match self {
            Self::Shout | Self::BattleOrders | Self::BattleCommand | Self::Taunt | Self::BattleCry | Self::Terror => ("auratargetstate", "SC"),
            Self::BladeShield => ("aurastate", "SC"),
            Self::Frenzy | Self::Whirlwind => ("aurastate", "SQ"),
            Self::Berserk => ("aurastate", "A1"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub world: [f32; 3],
    pub heading: [f32; 3],
    /// Which overlay.txt height column the recipient adds ([`overlay_lift_hd`]).
    pub overlay_height: OverlayHeight,
}

/// The overlay.txt height column a unit adds to its overlays. SOURCE (STATIC): the original
/// overlay constructor picks `Height1` for no unit or a unit that is neither a player
/// nor a monster, `Height2` for a player, and for a monster its monstats2 `OverlayHeight` (0 adds 75 instead of a
/// column, 1 to 4 pick `Height1` to `Height4`, a higher value adds nothing; a monster without a monstats2 row
/// takes `Height1`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverlayHeight {
    #[default]
    Other,
    Player,
    Monster(u8),
}

/// An overlay.txt row's classic height terms (`Yoffset`, `Height1..4`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RowHeights {
    pub y: i32,
    pub height: [i32; 4],
}

impl RowHeights {
    fn of(rows: &[Row], overlay: &str) -> Self {
        let Some(row) = rows.iter().find(|r| r.get("overlay").is_some_and(|n| n.trim().eq_ignore_ascii_case(overlay))) else {
            return Self::default();
        };
        let n = |column: &str| int(row, column).unwrap_or(0);
        Self { y: n("Yoffset"), height: [n("Height1"), n("Height2"), n("Height3"), n("Height4")] }
    }
}

/// HD units per classic overlay height unit: sqrt(6) / 24 (the initializer output of the scale global the HD overlay
/// placement reads).
const HD_PER_OVERLAY_HEIGHT: f32 = 0.102_062_07;

/// The vertical HD translation of an overlay on a unit. SOURCE (STATIC): the original
/// overlay constructor stores `Yoffset` plus the unit's height column
/// ([`OverlayHeight`]) in the overlay record, and the HD overlay placement translates the effect entity by
/// `(0, -record * sqrt(6) / 24, 0)` before its definition transform (a positive classic height moves down, as on the
/// classic screen). Battle Cry on a Fallen (OverlayHeight 1, Height1 14): 1.43 HD lower; Taunt: 0 for every unit.
/// Off: `D2R_OVERLAY_HEIGHT=0`.
pub(crate) fn overlay_lift_hd(row: RowHeights, unit: OverlayHeight) -> f32 {
    if std::env::var("D2R_OVERLAY_HEIGHT").is_ok_and(|v| v.trim() == "0") {
        return 0.;
    }
    let add = match unit {
        OverlayHeight::Other => row.height[0],
        OverlayHeight::Player => row.height[1],
        OverlayHeight::Monster(0) => 75,
        OverlayHeight::Monster(n @ 1..=4) => row.height[usize::from(n) - 1],
        OverlayHeight::Monster(_) => 0,
    };
    -((row.y + add) as f32) * HD_PER_OVERLAY_HEIGHT
}

impl Pose {
    fn valid(self) -> bool {
        self.world.iter().chain(&self.heading).all(|value| value.is_finite())
            && self.heading[0].hypot(self.heading[2]) > 0.
    }
}

pub struct Emission {
    skill: u32,
    name: &'static str,
    target: u64,
    pub units: Vec<EffectUnit>,
}

impl Emission {
    pub fn submit_recipient(self, tick: u64, frame: &ring_presentation::RecipientFrame) -> bool {
        frame.enqueue(ring_presentation::Presentation {
            skill: self.skill,
            name: self.name,
            missile: None,
            event: if crate::skill_identity::retail(self.skill) && self.skill == 277 { "Blade Shield" } else { "barbarian warcry" },
            clock: tick,
            target: Some(self.target),
            units: self.units,
        })
    }
}

struct StateLayers {
    kind: State,
    id: Option<u16>,
    /// aura-turn 1212: states.txt `aura` (Shout 26, Battle Orders 32, Battle Command 51): the lasting layers are the
    /// classic type 8 overlays that take the unit's aura turn (`map_particles::aura_turn`).
    aura: bool,
    lasting: Vec<CasterPlan>,
    /// The overlay.txt height terms of each lasting layer and of the onset ([`overlay_lift_hd`]).
    lasting_heights: Vec<RowHeights>,
    onset_heights: RowHeights,
    /// The classic type-3 loop pass of a monster debuff state's overlay1 ([`loop_pass`]).
    pass_s: Option<f32>,
    onset: Option<(CasterPlan, Result<f32, String>)>,
}

struct Profile {
    name: &'static str,
    state: StateLayers,
}

/// Immutable installed state profile data, shared by every recipient in this world.
pub struct Assets {
    profiles: BTreeMap<u32, Result<Profile, String>>,
    /// Monstats `Id` (lowercase) -> its monstats2 `OverlayHeight` (through `MonStatsEx`).
    overlay_heights: BTreeMap<String, u8>,
}

impl Assets {
    pub fn load(read: Read) -> Result<Self, String> {
        let skills = tsv_rows(&read(cast::SKILLS_TXT)?);
        let states = tsv_rows(&read(STATES_TXT)?);
        let overlays = tsv_rows(&read(OVERLAYS_TXT)?);
        let mut assets = Self::from_rows(read, &skills, &states, &overlays);
        // Without the monster tables every monster takes Height1, as the original does for a missing monstats2 row.
        if let (Ok(monsters), Ok(definitions)) = (read("data/global/excel/monstats.txt"), read("data/global/excel/monstats2.txt")) {
            assets.overlay_heights = monster_overlay_heights(&tsv_rows(&monsters), &tsv_rows(&definitions));
        }
        Ok(assets)
    }

    /// The monstats2 `OverlayHeight` of a monstats row (None: no such row or no value).
    pub fn monster_overlay_height(&self, monstats: &str) -> Option<u8> {
        self.overlay_heights.get(&monstats.trim().to_ascii_lowercase()).copied()
    }

    fn from_rows(read: Read, skills: &[Row], states: &[Row], overlays: &[Row]) -> Self {
        let profiles = all_states()
            .filter(|&&(id, _, state)| listed(state) && crate::skill_identity::retail(id))
            .map(|&(id, name, state)| {
            let profile = (|| {
                let class = if state == State::BladeShield { "ass" } else { "bar" };
                let skill = skills.iter().find(|row| int(row, "*Id") == Some(id as i32)
                    && text(row, "skill") == name && text(row, "charclass") == class
                    && text(row, "anim") == state.source().1).ok_or_else(|| format!("{name} installed cast row missing"))?;
                let state = read_state(read, states, overlays, skill, state)?;
                Ok(Profile { name, state })
            })();
            (id, profile)
        }).collect();
        Self { profiles, overlay_heights: BTreeMap::new() }
    }

    /// Resolve a confirmed states.txt ID without deducing which cast caused it.
    pub fn state_source(&self, id: u16) -> Option<(u32, State)> {
        self.profiles.iter().find_map(|(&skill, profile)| {
            let state = &profile.as_ref().ok()?.state;
            (state.id == Some(id)).then_some((skill, state.kind))
        })
    }

    fn profile(&self, skill: u32) -> Result<&Profile, String> {
        if !crate::skill_identity::retail(skill) {
            return Err(format!("skill {skill} is not retail"));
        }
        self.profiles.get(&skill).ok_or_else(|| format!("skill {skill} is outside the Barbarian warcries"))?
            .as_ref().map_err(Clone::clone)
    }

}

/// The overlay.txt height rule for the other drawers this module owns (the
/// confirmed Paladin aura draw). Installed HD program -> the height terms of the overlay.txt row that resolves to it,
/// kept for the rows with a non-zero term only (every other row adds nothing). A program named by rows with different
/// terms is ambiguous and gets no lift (listed in `ambiguous`; UNRESOLVED which row the drawer meant).
#[derive(Default)]
pub struct OverlayHeights {
    by_program: BTreeMap<String, RowHeights>,
    ambiguous: std::collections::BTreeSet<String>,
    monsters: BTreeMap<String, u8>,
}

impl OverlayHeights {
    pub fn load(read: Read) -> Result<Self, String> {
        let overlays = tsv_rows(&read(OVERLAYS_TXT)?);
        let mut heights = Self::from_rows(read, &overlays);
        if let (Ok(monsters), Ok(definitions)) = (read("data/global/excel/monstats.txt"), read("data/global/excel/monstats2.txt")) {
            heights.monsters = monster_overlay_heights(&tsv_rows(&monsters), &tsv_rows(&definitions));
        }
        Ok(heights)
    }

    fn from_rows(read: Read, overlays: &[Row]) -> Self {
        let mut out = Self::default();
        for row in overlays {
            let name = text(row, "overlay");
            let terms = RowHeights::of(std::slice::from_ref(row), name);
            if name.is_empty() || terms == RowHeights::default() {
                continue;
            }
            // Rows without an HD definition are not drawn by any installed program: nothing to place.
            let Ok(plan) = named_overlay(read, name, overlays) else { continue };
            let key = plan.program.to_ascii_lowercase();
            match out.by_program.get(&key) {
                Some(seen) if *seen != terms => {
                    out.ambiguous.insert(key);
                }
                Some(_) => {}
                None => {
                    out.by_program.insert(key, terms);
                }
            }
        }
        for key in &out.ambiguous {
            out.by_program.remove(key);
        }
        out
    }

    /// The height column of a unit: players (unit type 0) Height2, monsters (1) their monstats2 `OverlayHeight`
    /// (unknown class: Height1, as a missing monstats2 row), anything else Height1.
    pub fn unit(&self, unit_type: u8, monstats: Option<&str>) -> OverlayHeight {
        match unit_type {
            0 => OverlayHeight::Player,
            1 => monstats
                .and_then(|class| self.monsters.get(&class.trim().to_ascii_lowercase()).copied())
                .map_or(OverlayHeight::Other, OverlayHeight::Monster),
            _ => OverlayHeight::Other,
        }
    }

    /// The vertical HD translation of `program` drawn as an overlay on `unit` (0 for a row with no height term).
    pub fn lift(&self, program: &str, unit: OverlayHeight) -> f32 {
        self.by_program.get(&program.to_ascii_lowercase()).map_or(0., |&row| overlay_lift_hd(row, unit))
    }
}

/// The installed height table shared by the hit and state overlay drawers that load with a reader
/// (Smite / Conversion stun, Rabies): loaded once by [`install_shared_heights`].
static SHARED_HEIGHTS: Mutex<Option<std::sync::Arc<OverlayHeights>>> = Mutex::new(None);

/// Load the shared height table once (a failed load stays empty and lifts nothing).
pub(crate) fn install_shared_heights(read: Read) {
    let Ok(mut shared) = SHARED_HEIGHTS.lock() else { return };
    if shared.is_none() {
        match OverlayHeights::load(read) {
            Ok(heights) => *shared = Some(std::sync::Arc::new(heights)),
            Err(e) => eprintln!("overlay heights: not loaded: {e}"),
        }
    }
}

/// The shared table ([`install_shared_heights`]); None before it is loaded.
pub fn shared_heights() -> Option<std::sync::Arc<OverlayHeights>> {
    SHARED_HEIGHTS.lock().ok().and_then(|h| h.clone())
}

/// The lift of `program` drawn as an overlay on the monster of monstats `Id` `monstats` (the shared table;
/// 0 before it is loaded, for an empty class or a row with no height term).
pub(crate) fn monster_lift(program: &str, monstats: &str) -> f32 {
    if monstats.trim().is_empty() {
        return 0.;
    }
    let Some(heights) = SHARED_HEIGHTS.lock().ok().and_then(|h| h.clone()) else { return 0. };
    heights.lift(program, heights.unit(1, Some(monstats)))
}

/// Monstats `Id` -> monstats2 `OverlayHeight`, joined through `MonStatsEx` (empty: the same `Id`).
fn monster_overlay_heights(monsters: &[Row], definitions: &[Row]) -> BTreeMap<String, u8> {
    let heights: BTreeMap<String, u8> = definitions.iter()
        .filter_map(|r| Some((text(r, "Id").to_ascii_lowercase(), text(r, "OverlayHeight").parse().ok()?)))
        .collect();
    monsters.iter().filter_map(|r| {
        let id = text(r, "Id");
        let ex = text(r, "MonStatsEx");
        let key = if ex.is_empty() { id } else { ex }.to_ascii_lowercase();
        Some((id.to_ascii_lowercase(), *heights.get(&key)?))
    }).collect()
}

fn read_state(read: Read, states: &[Row], overlays: &[Row], skill: &Row, kind: State,
) -> Result<StateLayers, String>
{
    let name = kind.row();
    if text(skill, kind.source().0) != name {
        return Err(format!("{} no longer names state {name}", text(skill, "skill")));
    }
    let row = states.iter().find(|row| text(row, "state") == name)
        .ok_or_else(|| format!("installed warcry state {name} missing"))?;
    let mut lasting = Vec::new();
    let mut lasting_heights = Vec::new();
    for column in ["overlay1", "overlay2", "overlay3", "overlay4"] {
        match overlay(read, text(row, column), overlays) {
            Ok(Some(layer)) => {
                lasting_heights.push(RowHeights::of(overlays, &layer.overlay));
                lasting.push(layer);
            }
            Ok(None) => {}
            // Berserk overlay2 berserkback has an HD definition without a program. The layer
            // draws nothing and overlay1 berserkfront still draws (HYPOTHESIS: an empty definition is an empty layer).
            Err(error) if error.ends_with(": no program") => {}
            Err(error) => return Err(error),
        }
    }
    let id = int(row, "*ID").and_then(|id| u16::try_from(id).ok());
    let onset = overlay(read, text(row, "castoverlay"), overlays)?.map(|layer| {
        let seconds = overlay_clock(read, &layer.overlay).map(|clock| clock.owner_seconds());
        (layer, seconds)
    });
    let pass_s = loop_pass(kind, lasting.first().map(|layer| layer.overlay.as_str()), |name| {
        overlay_clock(read, name).map(|clock| clock.owner_seconds())
    });
    let onset_heights = RowHeights::of(overlays, text(row, "castoverlay"));
    let aura = text(row, "aura").trim() == "1";
    Ok(StateLayers { kind, id, aura, lasting, lasting_heights, onset_heights, onset, pass_s })
}

/// The replay period of a monster debuff state's lasting overlay. SOURCE (legacy code reconstruction,
/// redivivus 44edd32 `D2Client/Unit/PlrSkills.cpp` `STATES_AddStateOverlays`, `Engine/Gfx.cpp` overlay tick): a
/// state's overlay1 / overlay2 are type-3 overlays that loop until the state is removed; one pass is the overlay.txt
/// clock (`Frames * 16 / AnimRate` 25 Hz ticks: taunt 24 frames at rate 16 = 0.96 s). The HD state programs of
/// taunt, battlecry and curseterror end after one pass, so the host replays them every pass while the server holds
/// the state (HYPOTHESIS: D2R loops its HD overlay with the classic pass). Player buffs keep their looping programs.
/// Off: `D2R_STATE_LOOP=0` (one pass, as before).
fn loop_pass(kind: State, overlay1: Option<&str>, clock: impl Fn(&str) -> Result<f32, String>) -> Option<f32> {
    if !matches!(kind, State::Taunt | State::BattleCry | State::Terror)
        || std::env::var("D2R_STATE_LOOP").is_ok_and(|v| v.trim() == "0")
    {
        return None;
    }
    clock(overlay1?).ok().filter(|s| valid_duration(*s))
}

fn overlay(read: Read, name: &str, rows: &[Row]) -> Result<Option<CasterPlan>, String> {
    if name.is_empty() {
        return Ok(None);
    }
    named_overlay(read, name, rows).map(Some)
}

fn valid_duration(seconds: f32) -> bool { seconds.is_finite() && seconds > 0. }

fn unit(program: &str, name: &str, world: [f32; 3], offset: [f32; 3], life_s: f32, hide_at_end: bool,
    missile_frames: Option<(f32, f32)>, motion: Arc<dyn EffectMotion>) -> EffectUnit
{
    EffectUnit { missile: None, program: program.into(), anchor: world, delay_s: 0., life_s, offset, track: None,
        missile_frames, motion, running_for_life: true, hide_at_end, light: false, label: name.into(),
        host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false }
}

fn overlay_unit(layer: &CasterPlan, name: &str, world: [f32; 3], life_s: f32,
    motion: Arc<dyn EffectMotion>) -> EffectUnit
{
    unit(&layer.program, name, world, layer.offset, life_s, layer.hard_kill_on_destroy, None, motion)
}

struct StateMotion {
    origin: [f32; 3],
    sample: Mutex<(Pose, f32, bool)>,
    /// aura-turn 1212: (unit, aura state) of a linked state's lasting layers.
    aura: Option<crate::map_particles::aura_turn::AuraTag>,
}

impl StateMotion {
    fn new(pose: Pose, aura: Option<crate::map_particles::aura_turn::AuraTag>) -> Self {
        Self { origin: pose.world, sample: Mutex::new((pose, 0., true)), aura }
    }

    fn update(&self, pose: Pose) {
        let mut sample = self.sample.lock().unwrap_or_else(|error| error.into_inner());
        if sample.2 {
            sample.0 = pose;
        }
    }

    fn retire(&self) { self.sample.lock().unwrap_or_else(|error| error.into_inner()).2 = false; }
}

impl EffectMotion for StateMotion {
    fn aura_turn(&self) -> Option<crate::map_particles::aura_turn::AuraTag> {
        self.aura
    }

    fn path(&self, age: f32) -> ([f32; 3], [f32; 3]) {
        let mut sample = self.sample.lock().unwrap_or_else(|error| error.into_inner());
        if sample.2 {
            sample.1 = sample.1.max(age);
        }
        (std::array::from_fn(|i| sample.0.world[i] - self.origin[i]), sample.0.heading)
    }

    fn speed_at(&self, _age: f32) -> f32 { 0. }

    fn live_range_s(&self) -> Option<f32> {
        let sample = self.sample.lock().unwrap_or_else(|error| error.into_inner());
        Some(if sample.2 { f32::INFINITY } else { sample.1 })
    }
}

struct Entry {
    revision: u64,
    motion: Arc<StateMotion>,
    /// When this pass started and its replay period ([`loop_pass`]).
    started: std::time::Instant,
    pass_s: Option<f32>,
}

/// One presentation state collection per world; the same recipient can have several independent effects.
#[derive(Default)]
pub struct States {
    entries: BTreeMap<(Recipient, State), Entry>,
}

impl States {
    /// A connected or engine host can use the installed onset clock directly.
    pub fn apply_installed(&mut self, assets: &Assets, skill: u32, state: State, recipient: Recipient,
        revision: u64, pose: Pose, play_onset: bool,
    ) -> Result<Option<Emission>, String> {
        let onset = if play_onset {
            assets.profile(skill)?.state.onset.as_ref().and_then(|(_, seconds)| seconds.as_ref().ok()).copied()
        } else {
            None
        };
        self.apply_inner(assets, skill, state, recipient, revision, pose, onset)
    }

    fn apply_inner(&mut self, assets: &Assets, skill: u32, state: State, recipient: Recipient,
        revision: u64, pose: Pose, onset_s: Option<f32>,
    ) -> Result<Option<Emission>, String> {
        if !pose.valid() || onset_s.is_some_and(|s| !valid_duration(s)) {
            return Err("invalid Barbarian warcry state pose or onset duration".into());
        }
        let profile = assets.profile(skill)?;
        let layers = &profile.state;
        if layers.kind != state {
            return Err("state does not belong to this Barbarian warcry".into());
        }
        let key = (recipient, state);
        if let Some(entry) = self.entries.get(&key) {
            if revision <= entry.revision {
                return Ok(None);
            }
        }
        // aura-turn 1212: the lasting layers of an `aura` state carry the unit's aura turn tag.
        let aura_tag = layers.aura.then_some(()).and(layers.id).map(|id| (recipient.unit(), id));
        let motion = Arc::new(StateMotion::new(pose, aura_tag));
        if let Some(entry) = self.entries.insert(key, Entry {
            revision, motion: motion.clone(), started: std::time::Instant::now(), pass_s: layers.pass_s,
        }) {
            entry.motion.retire();
        }
        let (kind, id) = recipient.unit();
        let mut event = Emission {
            skill, name: profile.name, target: (u64::from(kind) << 32) | u64::from(id), units: Vec::new(),
        };
        for (index, layer) in layers.lasting.iter().enumerate() {
            let mut unit = overlay_unit(layer, profile.name, pose.world, f32::INFINITY, motion.clone());
            unit.offset[1] += overlay_lift_hd(layers.lasting_heights.get(index).copied().unwrap_or_default(), pose.overlay_height);
            unit.light = state == State::BladeShield;
            event.units.push(unit);
        }
        if let (Some((layer, _)), Some(onset_s)) = (&layers.onset, onset_s) {
            let mut unit = overlay_unit(layer, profile.name, pose.world, onset_s, Arc::new(Fixed { dir: pose.heading }));
            unit.offset[1] += overlay_lift_hd(layers.onset_heights, pose.overlay_height);
            event.units.push(unit);
        }
        Ok(Some(event))
    }

    pub fn move_recipient(&self, recipient: Recipient, pose: Pose) {
        if pose.valid() {
            for &(_, _, state) in all_states() {
                if let Some(entry) = self.entries.get(&(recipient, state)) {
                    entry.motion.update(pose);
                }
            }
        }
    }

    /// The drawn pass of a looping monster debuff state ended ([`loop_pass`]); the host replays it.
    pub fn replay_due(&self, recipient: Recipient, state: State, revision: u64) -> bool {
        self.entries.get(&(recipient, state)).is_some_and(|entry| {
            entry.revision == revision && entry.pass_s.is_some_and(|pass| entry.started.elapsed().as_secs_f32() >= pass)
        })
    }

    /// A delayed removal for an earlier activation cannot stop a replacement's visual.
    pub fn retire(&mut self, recipient: Recipient, state: State, revision: u64) {
        let key = (recipient, state);
        if self.entries.get(&key).is_some_and(|entry| entry.revision == revision)
            && let Some(entry) = self.entries.remove(&key)
        {
            entry.motion.retire();
        }
    }
}

impl Drop for States {
    fn drop(&mut self) {
        for entry in self.entries.values() {
            entry.motion.retire();
        }
    }
}

/// Add only the original program dependencies to the normal class particle catalogue.
pub(super) fn pack_plans(read: Read, skills: &[Row], states: &[Row], overlays: &[Row])
    -> Vec<(u32, Result<MissilePlan, String>)>
{
    let assets = Assets::from_rows(read, skills, states, overlays);
    let mut plans = Vec::new();
    for (skill, profile) in assets.profiles {
        let key = PACK_BASE + skill * 16;
        let profile = match profile {
            Ok(profile) => profile,
            Err(error) => {
                plans.push((key, Err(error)));
                continue;
            }
        };
        let layers = profile.state.lasting.iter().chain(profile.state.onset.iter().map(|(layer, _)| layer));
        for (index, layer) in layers.enumerate() {
            let key = key + index as u32 + 1;
            plans.push((key, Ok(clip_plan(key, profile.name, &layer.program, 1.))));
        }
    }
    plans
}

#[cfg(test)]
mod overlay_height_tests {
    use super::*;

    fn row(pairs: &[(&str, &str)]) -> Row {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn overlay_lift_follows_the_classic_height_column() {
        let battlecry = RowHeights { y: 0, height: [14, 0, -14, -60] };
        let k = HD_PER_OVERLAY_HEIGHT;
        assert!((k - 6f32.sqrt() / 24.).abs() < 1e-7);
        // Fallen (OverlayHeight 1): Height1 14 -> 1.43 HD lower; zombies (2): Height2 0; Andariel (4): -60 -> higher.
        assert!((overlay_lift_hd(battlecry, OverlayHeight::Monster(1)) + 14. * k).abs() < 1e-6);
        assert_eq!(overlay_lift_hd(battlecry, OverlayHeight::Monster(2)), 0.);
        assert!((overlay_lift_hd(battlecry, OverlayHeight::Monster(4)) - 60. * k).abs() < 1e-5);
        // OverlayHeight 0 adds 75; above 4 adds nothing but Yoffset; players take Height2; no unit takes Height1.
        let shifted = RowHeights { y: -7, height: [-30, 5, 0, -50] };
        assert!((overlay_lift_hd(shifted, OverlayHeight::Monster(0)) + 68. * k).abs() < 1e-5);
        assert!((overlay_lift_hd(shifted, OverlayHeight::Monster(9)) - 7. * k).abs() < 1e-6);
        assert!((overlay_lift_hd(shifted, OverlayHeight::Player) - 2. * k).abs() < 1e-6);
        assert!((overlay_lift_hd(shifted, OverlayHeight::Other) - 37. * k).abs() < 1e-5);
        // Taunt has no height terms: no lift on any unit.
        let taunt = RowHeights::of(&[row(&[("overlay", "taunt"), ("Yoffset", "0"), ("Height1", "0")])], "Taunt");
        assert_eq!(overlay_lift_hd(taunt, OverlayHeight::Monster(1)), 0.);
        let parsed = RowHeights::of(&[row(&[("overlay", "battlecry"), ("Yoffset", "0"), ("Height1", "14"),
            ("Height2", "0"), ("Height3", "-14"), ("Height4", "-60")])], "battlecry");
        assert_eq!(parsed, battlecry);
    }

    /// The installed aura fronts, curses and the cloak row resolve to their HD programs.
    #[test]
    #[ignore = "reads the installed game (D2R_GAME_FILES); CPU only"]
    fn installed_overlay_heights_place_aura_fronts_and_curses() {
        d2r_assets::gamefiles::require();
        let legacy = std::path::PathBuf::from(".local/extracted");
        let read = |path: &str| d2r_assets::gamefiles::read_under(&legacy, path).map_err(|e| format!("{path}: {e}"));
        let heights = OverlayHeights::load(&read).unwrap();
        let k = HD_PER_OVERLAY_HEIGHT;
        let program = |overlay: &str| {
            let overlays = tsv_rows(&read(OVERLAYS_TXT).unwrap());
            named_overlay(&read, overlay, &overlays).unwrap().program
        };
        // Fanaticism's front: Yoffset -1, Height2 0 -> one unit up on a player.
        let fanaticism = program("fanaticismfront");
        let lift = heights.lift(&fanaticism, OverlayHeight::Player);
        println!("fanaticismfront: {fanaticism} -> {lift:+.4} HD on a player");
        assert!((lift - k).abs() < 1e-6);
        // Sanctuary's front row (Yoffset -1) has an empty HD definition: Sanctuary draws from sanctuaryback (no term).
        let overlays = tsv_rows(&read(OVERLAYS_TXT).unwrap());
        assert!(named_overlay(&read, "sanctuaryfront", &overlays).is_err(), "sanctuaryfront gained an HD program");
        assert_eq!(heights.lift(&program("sanctuaryback"), OverlayHeight::Player), 0.);
        // A Paladin aura without height terms is not moved.
        assert_eq!(heights.lift(&program("convictionfront"), OverlayHeight::Player), 0.);
        // A curse on a Fallen sinks 14 units; the Act 2 hireling takes its own monstats2 row.
        let fallen = heights.unit(1, Some("fallen1"));
        assert_eq!(fallen, OverlayHeight::Monster(1));
        assert!((heights.lift(&program("curseterror"), fallen) + 14. * k).abs() < 1e-5);
        let hireling = heights.unit(1, Some("act2hire"));
        println!("act2hire: {hireling:?}; ambiguous programs: {:?}", heights.ambiguous);
        assert_ne!(hireling, OverlayHeight::Other, "act2hire has a monstats2 row");
        // Root rows 1 and 2: the hit and state overlays other drawers place. Their terms on a Fallen and
        // a player, and whether their HD definition has a program.
        for name in ["bash", "stun", "rabiesplague", "steallife", "stealmana", "fire_hit", "frozenarmor_hit", "energyshieldhit0"] {
            match named_overlay(&read, name, &overlays) {
                Ok(plan) => println!(
                    "{name}: {} -> fallen {:+.4} HD, player {:+.4} HD, Andariel {:+.4} HD",
                    plan.program,
                    heights.lift(&plan.program, fallen),
                    heights.lift(&plan.program, OverlayHeight::Player),
                    heights.lift(&plan.program, heights.unit(1, Some("andariel"))),
                ),
                Err(e) => println!("{name}: no HD program ({e})"),
            }
        }
        // The connected hit-class overlays (death_fx::queue_at: overlay.txt *ID by the hit class's high nibble).
        for id in [54, 81, 36, 1, 147, 21, 113, 310, 312] {
            let Some(name) = overlays.iter().find(|r| r.get("*ID").and_then(|v| v.parse::<u32>().ok()) == Some(id)).and_then(|r| r.get("overlay").cloned()) else {
                println!("hit overlay {id}: no overlay.txt row");
                continue;
            };
            match named_overlay(&read, &name, &overlays) {
                Ok(plan) => println!("hit overlay {id} {name}: {} -> fallen {:+.4} HD, Andariel {:+.4} HD", plan.program,
                    heights.lift(&plan.program, fallen), heights.lift(&plan.program, heights.unit(1, Some("andariel")))),
                Err(e) => println!("hit overlay {id} {name}: no HD program ({e})"),
            }
        }
        // The shared table lifts the Smite stun on a Fallen by the stun row's Height1.
        install_shared_heights(&read);
        let stun = program("stun");
        assert_eq!(monster_lift(&stun, "fallen1"), heights.lift(&stun, fallen));
        assert_eq!(monster_lift(&stun, ""), 0.);
    }

    /// aura-turn 1212: the lasting layers of the linked warcry states (states.txt `aura`: Shout 26, Battle Orders 32,
    /// Battle Command 51) carry the recipient's aura turn tag; their cast (onset) and the unlinked states do not.
    #[test]
    #[ignore = "reads the installed game (D2R_GAME_FILES); CPU only"]
    fn linked_warcry_layers_take_the_aura_turn() {
        d2r_assets::gamefiles::require();
        let legacy = std::path::PathBuf::from(".local/extracted");
        let read = |path: &str| d2r_assets::gamefiles::read_under(&legacy, path).map_err(|e| format!("{path}: {e}"));
        let assets = Assets::load(&read).unwrap();
        let recipient = Recipient::OtherPlayer { id: 9, generation: 1 };
        let pose = Pose { world: [10., 0., 20.], heading: [1., 0., 0.], overlay_height: OverlayHeight::Player };
        let mut seen = Vec::new();
        for (skill, state, id, linked) in [
            (138, State::Shout, 26u16, true),
            (149, State::BattleOrders, 32, true),
            (155, State::BattleCommand, 51, true),
            (147, State::Frenzy, 94, false),
            (152, State::Berserk, 95, false),
        ] {
            assert_eq!(assets.state_source(id), Some((skill, state)), "state {id}");
            let mut states = States::default();
            let emission = states.apply_installed(&assets, skill, state, recipient, 1, pose, true).unwrap().unwrap();
            let lasting = assets.profile(skill).unwrap().state.lasting.len();
            assert!(lasting > 0, "state {id}");
            for (index, unit) in emission.units.iter().enumerate() {
                let tag = unit.motion.aura_turn();
                if index < lasting && linked {
                    assert_eq!(tag, Some(((0, 9), id)), "state {id} layer {index} {}", unit.program);
                } else {
                    assert_eq!(tag, None, "state {id} unit {index} {}", unit.program);
                }
            }
            seen.push(format!("{id}: {} lasting, {} units", lasting, emission.units.len()));
        }
        println!("aura-turn 1212 warcry tags: {seen:?}");
    }

    #[test]
    fn monster_overlay_height_joins_monstatsex() {
        let monsters = [row(&[("Id", "fallen1"), ("MonStatsEx", "fallen1")]), row(&[("Id", "fallen2"), ("MonStatsEx", "fallen1")]),
            row(&[("Id", "andariel"), ("MonStatsEx", "")]), row(&[("Id", "ghost"), ("MonStatsEx", "missing")])];
        let definitions = [row(&[("Id", "fallen1"), ("OverlayHeight", "1")]), row(&[("Id", "andariel"), ("OverlayHeight", "4")])];
        let heights = monster_overlay_heights(&monsters, &definitions);
        assert_eq!(heights.get("fallen2"), Some(&1));
        assert_eq!(heights.get("andariel"), Some(&4));
        assert_eq!(heights.get("ghost"), None);
    }
}
