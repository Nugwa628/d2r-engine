//! Unarmed Druid strikes, charges and leech in the skill test.
use super::*;
use crate::map_monsters::{collision_ray_trace, units_test_collision, MASK_PLAYER_FLYING};
use crate::map_particles::cast::Release;
use crate::map_particles::castapi::diabskills::{
    read_animdata, event_tick, ClipAnimData, ANIMDATA,
};
use crate::map_player_hit::{
    chance_to_hit, player_level, player_life, restore_player_mana, roll_to_hit,
    spend_player_mana, with_player, PlayerLife,
};
use crate::map_units::{
    self, apply_ratio, roll_damage256, unit_distance, D2Seed, DamageTables,
    UnitHitResult, Unit, UnitClass, UnitId, UnitMode, UnitRegistry, SKILL_DAMAGE,
};
use d2r_game::{
    missile_unit_hit::eval_skill_calc, path::{cell_of, mask::MISSILE_BARRIER}, walkability::CollisionGrid,
};

const HZ: f64 = 25.0;
static SOURCES: Mutex<[Option<Arc<Source>>; 8]> = Mutex::new([const { None }; 8]);
static SESSIONS: Mutex<[Option<Session>; 6]> = Mutex::new([const { None }; 6]);

pub(super) fn base_defense(monstats: &str) -> Option<i32> {
    SOURCES.lock().ok()?.iter().flatten().find_map(|source| source.defense.get(monstats).map(|defense| defense.armor))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Skill {
    FeralRage,
    Maul,
    FireClaws,
    Hunger,
    Fury,
    Rabies,
}

impl Skill {
    const ALL: [Self; 6] = [Self::FeralRage, Self::Maul, Self::FireClaws, Self::Hunger, Self::Fury, Self::Rabies];

    pub(super) fn from_id(id: u32) -> Option<Self> {
        crate::skill_identity::retail(id)
            .then(|| Self::ALL.into_iter().find(|skill| skill.id() == id))
            .flatten()
    }

    fn id(self) -> u32 {
        match self {
            Self::FeralRage => 232,
            Self::Maul => 233,
            Self::FireClaws => 239,
            Self::Hunger => 242,
            Self::Fury => 248,
            Self::Rabies => 238,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::FeralRage => "Feral Rage",
            Self::Maul => "Maul",
            Self::FireClaws => "Fire Claws",
            Self::Hunger => "Hunger",
            Self::Fury => "Fury",
            Self::Rabies => "Rabies",
        }
    }

    fn forms(self) -> &'static [Form] {
        match self {
            Self::FeralRage | Self::Fury | Self::Rabies => &[Form::Wolf],
            Self::Maul => &[Form::Bear],
            Self::FireClaws | Self::Hunger => &[Form::Wolf, Form::Bear],
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::FeralRage => "feralrage",
            Self::Maul => "maul",
            Self::FireClaws => "fireclaws",
            Self::Hunger => "hunger",
            Self::Fury => "fury",
            Self::Rabies => "rabies",
        }
    }

    fn source_index(self, form: Form) -> usize {
        match (self, form) {
            (Self::FireClaws, Form::Wolf) => 2,
            (Self::FireClaws, Form::Bear) => 3,
            (Self::Hunger, Form::Wolf) => 4,
            (Self::Hunger, Form::Bear) => 5,
            (Self::Fury, Form::Wolf) => 6,
            (Self::Rabies, Form::Wolf) => 7,
            _ => self as usize,
        }
    }

    fn mode_and_clip(self) -> (&'static str, &'static str) {
        match self {
            Self::Hunger | Self::Rabies => ("S3", "skill3"),
            _ => ("A1", "attack1"),
        }
    }

    pub(super) fn summary(self) -> &'static str {
        match self {
            Self::FeralRage => "Unarmed werewolf strike, timed charge and life steal. Equipped strikes, movement bonus and charge art pending.",
            Self::Maul => "Unarmed bear hit, timed Maul charge, charged damage and stun. Charge art and attack speed pending.",
            Self::FireClaws => "Unarmed wolf and bear hits with physical and fire damage. Equipment, invested synergies and hit art pending.",
            Self::Hunger => "Unarmed wolf and bear bites with reduced physical damage and life and mana recovery on surviving hits. Equipped strikes and leech art pending.",
            Self::Fury => "Unarmed wolf strike chain with effective shapeshift speed, rollback timing and live target cycling. Equipped item stats pending.",
            Self::Rabies => "Unarmed wolf bite, timed poison and contagion when the installed carrier and child validate. Equipment pending.",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Wolf,
    Bear,
}

impl Form {
    fn name(self) -> &'static str {
        match self {
            Self::Wolf => "wolf",
            Self::Bear => "bear",
        }
    }
}

type Row = BTreeMap<String, String>;

pub(super) struct Defense {
    pub(super) level: i32,
    pub(super) armor: i32,
    pub(super) block_rate: i32,
    pub(super) shield_override: i32,
    pub(super) block_without_shield: bool,
    drain: i32,
}

struct Source {
    skill: Skill,
    form: Form,
    strength: i32,
    attack_rating: i32,
    to_hit: [i32; 2],
    size: u32,
    form_bonus: [i32; 2],
    life_steal_divisor: i32,
    hunger_mana: Option<HungerMana>,
    fury: Option<FurySource>,
    rabies: Option<RabiesSource>,
    duration: i32,
    charge_cap_formula: String,
    params: [i32; 8],
    defense: BTreeMap<String, Defense>,
    shields: Vec<String>,
    release: (Release, String),
    /// The classic animation length (s) at the shapeshift speed; the HD clip plays
    /// over it (None = the HD release point or the record speed applies).
    classic_anim_s: Option<f32>,
    /// The form's HD unit definition (`data/hd/character/enemy/<form>.json`).
    entity: String,
}

struct HungerMana {
    cost: ManaCost,
    steal_divisor: i32,
}

struct RabiesSource {
    cost: ManaCost,
    spread: Result<Arc<rabies_spread::Source>, String>,
}

pub(super) struct ManaCost {
    base: i32,
    per_level: i32,
    minimum: i32,
    shift: u32,
}

impl ManaCost {
    pub(super) fn parse(row: &Row) -> Result<Self, String> {
        let (base, per_level, minimum) = (number(row, "mana")?, number(row, "lvlmana")?, number(row, "minmana")?);
        let shift = number(row, "manashift")?;
        if !(1..=i32::from(u16::MAX)).contains(&base)
            || i16::try_from(per_level).is_err()
            || u16::try_from(minimum).is_err()
            || !(0..=8).contains(&shift)
        {
            return Err("Invalid skill mana cost".into());
        }
        Ok(Self { base, per_level, minimum, shift: shift as u32 })
    }

    pub(super) fn cost256(&self, level: i32) -> i32 {
        let leveled = i64::from(self.base) + (i64::from(level) - 1).max(0) * i64::from(self.per_level);
        ((leveled << self.shift).clamp(0, i64::from(i32::MAX)) as i32).max(self.minimum << 8)
    }
}

struct FurySource {
    repeat_ticks: u64,
    mana: ManaCost,
}

#[derive(Clone, Copy)]
struct FurySequence {
    index: i32,
    total: i32,
}

#[derive(Default)]
struct Recovery {
    life256: i32,
    mana256: i32,
}

#[derive(Clone, Copy)]
struct Charge {
    count: i32,
    until: u64,
    /// Calc2 (# of max charges) at the strike level, for the charge overlay tier.
    cap: i32,
}

struct Session {
    seed: D2Seed,
    charge: Option<Charge>,
    strike: Option<Strike>,
}

fn text<'a>(row: &'a Row, key: &str) -> &'a str {
    row.get(key).map_or("", |cell| cell.trim())
}

fn find<'a>(rows: &'a [Row], key: &str, value: &str) -> Option<&'a Row> {
    rows.iter().find(|row| text(row, key) == value)
}

fn number(row: &Row, key: &str) -> Result<i32, String> {
    int(row, key).ok_or_else(|| format!("Transformed melee field {key} missing or nonnumeric"))
}

/// druid: `D2R_WERE_SPEED=0` keeps the AnimData record speed for the transformed strikes.
pub const WERE_SPEED_OFF_ENV: &str = "D2R_WERE_SPEED";
/// D2MOO `D2Common_11043`: the weapon attack speed divisor of a shapeshifted player without a weapon.
pub const UNARMED_ATTACK_SPEED: u32 = 19;

fn were_speed_on() -> bool {
    !std::env::var(WERE_SPEED_OFF_ENV).is_ok_and(|v| v.trim() == "0")
}

/// D2MOO (legacy code reconstruction) `UNITS_UpdateAttackAnimRateAndVelocity` with STATEMASK_MELEEONLY (the wolf
/// and bear states, states.txt `meleeonly` 1): base speed = `D2Common_11043` = (wereform frames << 8) / the weapon
/// attack speed (19 unarmed); rate = item faster attack (diminished 120x/(x+120)) + STAT_ATTACKRATE (100 base,
/// PlayerStats.cpp, plus the form's aurastat), clamped 15..175; anim speed = rate x base / 100.
pub fn shapeshift_speed(frames: u32, attack_rate: i32, faster_attack: i32) -> (u32, i32) {
    shapeshift_speed_equipped(frames, UNARMED_ATTACK_SPEED, 0, 0, attack_rate, faster_attack)
}

/// D2MOO `D2Common_11043` effective shapeshift attack speed for an equipped weapon (or unarmed at
/// `human_frames = UNARMED_ATTACK_SPEED`, `wsm = 0`, `weapon_ias = 0`).
/// `wsm` is weapons.txt `speed` (negative = faster).
pub fn shapeshift_speed_equipped(
    were_frames: u32,
    human_frames: u32,
    wsm: i32,
    weapon_ias: i32,
    attack_rate: i32,
    faster_attack: i32,
) -> (u32, i32) {
    let weapon_rate = (100 + weapon_ias - wsm).clamp(15, 175) as u32;
    let weapon_anim_speed = ((256 * weapon_rate) / 100).max(1);
    let weapon_ticks = ((human_frames << 8) / weapon_anim_speed).max(1);
    let base = (were_frames << 8) / weapon_ticks;
    let total_ias = weapon_ias + faster_attack;
    let far = if total_ias > 0 {
        120 * total_ias / (total_ias + 120)
    } else {
        total_ias
    };
    let rate = (far + 100 - wsm + attack_rate).clamp(15, 175);
    ((rate as u32 * base) / 100, rate)
}

/// Classic `SUNIT_RewindAnimationByPercentage` first-strike tick and per-repeat tick interval
/// at animation speed `speed` (8-bit fixed point).
pub fn fury_rollback_ticks(action_frame: u32, rollback_pct: u32, speed: u32) -> Option<(u32, u64)> {
    if action_frame == 0 || !(1..=100).contains(&rollback_pct) || speed == 0 {
        return None;
    }
    let keep = (100 - rollback_pct) * action_frame / 100;
    let first_tick = event_tick(action_frame, speed)?;
    let repeat_ticks = u64::from(event_tick(action_frame.saturating_sub(keep), speed)?);
    Some((first_tick, repeat_ticks))
}

/// The form skill's attackrate / item_fasterattackrate aurastats at the skill test level 1 (HOST POLICY level).
fn form_attack_rates(transform: &Row) -> Result<(i32, i32), String> {
    let params: [i32; 8] = std::array::from_fn(|i| int(transform, &format!("Param{}", i + 1)).unwrap_or_default());
    let (mut rate, mut far) = (0, 0);
    for n in 1..=6 {
        let stat = text(transform, &format!("aurastat{n}"));
        if !matches!(stat, "attackrate" | "item_fasterattackrate") {
            continue;
        }
        let calc = text(transform, &format!("aurastatcalc{n}"));
        // dmXY (D2Common #11033) is not in the shared evaluator; the digits name Param X / Param Y.
        let v = match calc.strip_prefix("dm").map(str::as_bytes) {
            Some(&[x @ b'1'..=b'8', y @ b'1'..=b'8']) => diminishing_stat(1, [params[usize::from(x - b'1')], params[usize::from(y - b'1')]]),
            _ => eval_skill_calc(calc, &params, 1, &|_| None)?,
        };
        if stat == "attackrate" {
            rate += v
        } else {
            far += v
        }
    }
    Ok((rate, far))
}

fn strike_release(
    read: Read,
    skill: Skill,
    form: &str,
    token: &str,
    base_weapon: &str,
    rates: (i32, i32),
) -> Result<((Release, String), Option<f32>), String> {
    let (mode, clip) = skill.mode_and_clip();
    let path = format!("data/hd/character/enemy/{form}/animation/combined.timelines");
    if let Ok(release) = json_of(read, &path).and_then(|timeline| cast::clip_release(&timeline, clip)) {
        let label = format!(
            "{form} {clip} AnimationReleasePoint at {:.3} s",
            release.time
        );
        return Ok(((release, label), None));
    }
    let key = format!("{token}{mode}{}", base_weapon.to_ascii_uppercase());
    let (record, frame, tick) = classic_strike_marker(read, &key)?;
    if were_speed_on() {
        let (speed, rate) = shapeshift_speed(record.frames, rates.0, rates.1);
        let were_tick = event_tick(frame, speed).ok_or("shapeshift speed is zero")?;
        let anim_ticks = ((record.frames << 8) + speed - 1) / speed;
        return Ok((
            (
                classic_release(were_tick),
                format!(
                    "AnimData {key} strike frame {frame} at the D2Common_11043 shapeshift speed {speed} (({} frames << 8) / {UNARMED_ATTACK_SPEED} unarmed x rate {rate} / 100), tick {were_tick} (record speed {} gave tick {tick}); HD clip over the {anim_ticks}-tick animation (HYPOTHESIS)",
                    record.frames, record.speed
                ),
            ),
            Some(anim_ticks as f32 / HZ as f32),
        ));
    }
    Ok(((classic_release(tick), format!("AnimData {key} strike frame {frame}, tick {tick}, HD alignment unverified ({WERE_SPEED_OFF_ENV}=0)")), None))
}

fn classic_strike_marker(read: Read, key: &str) -> Result<(ClipAnimData, u32, u32), String> {
    let record = read_animdata(&read(ANIMDATA)?, key)?;
    let actions: Vec<_> = record
        .events
        .iter()
        .filter(|&&(frame, flag)| frame < record.frames && flag == 1)
        .collect();
    let [action] = actions.as_slice() else {
        return Err(format!("{key} has no unique strike marker"));
    };
    let (frame, _) = **action;
    let tick = event_tick(frame, record.speed).ok_or("strike AnimData speed is zero")?;
    Ok((record, frame, tick))
}

fn classic_release(tick: u32) -> Release {
    Release { time: tick as f32 / HZ as f32, bone: String::new(), offset: [0.; 3] }
}

pub(super) fn rabies_release(clip: &str, clip_s: f32) -> Option<(Release, String)> {
    let skill = Skill::Rabies;
    if !crate::skill_identity::retail(skill.id()) {
        return None;
    }
    let slots = SOURCES.lock().ok()?;
    let source = slots[skill.source_index(Form::Wolf)].as_ref()?;
    (clip == skill.mode_and_clip().1 && source.release.0.time <= clip_s).then(|| source.release.clone())
}

/// The entity of the actor that cast last (were-speed: picks the form source of a skill usable in both forms).
static CASTER_ENTITY: Mutex<String> = Mutex::new(String::new());

/// druid: the installed strike release of a transformed skill on its own clip (the casting form first, else any
/// loaded form), for the castapi start of its art (charge overlay, Fire Claws hit): the same release the strike uses.
pub(super) fn form_strike_release(skill: u32, clip: &str, clip_s: f32) -> Option<(Release, String)> {
    let skill = Skill::from_id(skill)?;
    if clip != skill.mode_and_clip().1 {
        return None;
    }
    let caster = CASTER_ENTITY.lock().map(|g| g.clone()).unwrap_or_default();
    let slots = SOURCES.lock().ok()?;
    let mut forms: Vec<&Source> = skill.forms().iter().filter_map(|&form| slots[skill.source_index(form)].as_deref()).collect();
    forms.sort_by_key(|s| !s.entity.eq_ignore_ascii_case(&caster));
    forms.into_iter().find(|s| s.release.0.time <= clip_s).map(|s| s.release.clone())
}

/// The HD clip rate of a transformed strike cast by `entity`, so
/// the clip spans the classic animation at the shapeshift speed (rate = clip s / classic s).
pub(super) fn action_rate(skill: u32, entity: &str, clip: &str, clip_s: f32) -> Option<(f32, String)> {
    let skill = Skill::from_id(skill)?;
    if let Ok(mut g) = CASTER_ENTITY.lock() {
        *g = entity.to_string();
    }
    if clip != skill.mode_and_clip().1 || clip_s <= 0.0 {
        return None;
    }
    let slots = SOURCES.lock().ok()?;
    let source = skill.forms().iter().filter_map(|&form| slots[skill.source_index(form)].as_deref()).find(|s| s.entity.eq_ignore_ascii_case(entity))?;
    let anim_s = source.classic_anim_s.filter(|a| *a > 0.0)?;
    Some((clip_s / anim_s, format!("HD {clip} {clip_s:.3} s over the classic {anim_s:.3} s; {}", source.release.1)))
}

pub(super) fn defend(monsters: &[Row], levels: &[Row]) -> BTreeMap<String, Defense> {
    // Normal, non-ladder as in the registry. The monlvl index is the level in the original compiled table.
    monsters
        .iter()
        .filter_map(|row| {
            if !matches!(text(row, "Align"), "" | "0") || text(row, "npc") == "1" {
                return None;
            }
            let level = int(row, "Level").filter(|level| *level > 0)?;
            let armor = int(row, "AC")?;
            let armor = if text(row, "noRatio") == "1" {
                armor
            } else {
                apply_ratio(armor, int(levels.get(level as usize)?, "AC")?, 100)
            };
            let block_rate = int(row, "ToBlock").unwrap_or(0).clamp(0, 75);
            let block_without_shield = text(row, "noShldBlock") == "1";
            Some((
                text(row, "Id").into(),
                Defense {
                    level,
                    armor,
                    block_rate,
                    shield_override: int(row, "ShieldBlockOverride").unwrap_or(0),
                    block_without_shield,
                    drain: int(row, "Drain").unwrap_or(0).max(0),
                },
            ))
        })
        .collect()
}

pub(super) fn load(
    skill: Skill,
    read: Read,
    row: &Row,
    skills: &[Row],
    states: &[Row],
    install: bool,
) -> Result<(), String> {
    if install {
        let mut sources = SOURCES
            .lock()
            .map_err(|_| "Transformed melee source lock poisoned")?;
        for &form in skill.forms() {
            sources[skill.source_index(form)] = None;
        }
    }
    if !crate::skill_identity::retail(skill.id()) {
        return Err("Transformed melee skill id is not retail".into());
    }
    let sources = skill
        .forms()
        .iter()
        .map(|&form| load_source(skill, form, read, row, skills, states))
        .collect::<Result<Vec<_>, _>>()?;
    if install {
        let mut slots = SOURCES
            .lock()
            .map_err(|_| "Transformed melee source lock poisoned")?;
        for source in sources {
            let index = skill.source_index(source.form);
            slots[index] = Some(Arc::new(source));
        }
    }
    Ok(())
}

fn load_source(
    skill: Skill,
    shape_form: Form,
    read: Read,
    row: &Row,
    skills: &[Row],
    states: &[Row],
) -> Result<Source, String> {
    let form = shape_form.name();
    let charged = matches!(skill, Skill::Maul | Skill::FeralRage);
    let (start_callback, action_callback) = match skill {
        Skill::FireClaws => ("58", "2"),
        Skill::Hunger => ("", "122"),
        Skill::Maul | Skill::FeralRage => ("56", "120"),
        Skill::Fury => ("37", "13"),
        Skill::Rabies => ("57", "121"),
    };
    let (mode, _) = skill.mode_and_clip();
    if text(row, "skill") != skill.name()
        || text(row, "srvstfunc") != start_callback
        || text(row, "srvdofunc") != action_callback
        || text(row, "SrcDam") != if skill == Skill::Rabies { "" } else { "128" }
        || text(row, "range") != "h2h"
        || !["State1", "State2", "State3"]
            .into_iter()
            .any(|column| text(row, column) == form)
        || text(row, "restrict") != "2"
        || text(row, "anim") != mode
        || !["", "xx", mode].contains(&text(row, "monanim"))
        || !text(row, "ToHitCalc").is_empty()
        || text(row, "EType") != match skill { Skill::FireClaws => "fire", Skill::Rabies => "pois", _ => "" }
        || charged
            && (text(row, "aurastate") != skill.label()
                || find(states, "state", skill.label()).is_none())
    {
        return Err("Row differs from the supported transformed melee callback".into());
    }
    let transform = find(skills, "aurastate", form).ok_or("No installed transform skill")?;
    let params = std::array::from_fn(|i| int(row, &format!("Param{}", i + 1)).unwrap_or_default());
    let require_fields = |entry: &Row, fields: &[(&str, &str)]| {
        fields
            .iter()
            .all(|&(name, value)| text(entry, name) == value)
    };
    let form_bonus = match shape_form {
        Form::Bear
            if require_fields(
                transform,
                &[("aurastat1", "damagepercent"), ("aurastatcalc1", "ln12")],
            ) =>
        {
            [number(transform, "Param1")?, number(transform, "Param2")?]
        }
        Form::Wolf
            if require_fields(
                transform,
                &[
                    ("aurastat3", "item_tohit_percent"),
                    ("aurastatcalc3", "toht"),
                    ("ToHitCalc", ""),
                ],
            ) =>
        {
            [number(transform, "ToHit")?, number(transform, "LevToHit")?]
        }
        _ => return Err("Transform damage or attack-rating formula is unresolved".into()),
    };
    let duration = match skill {
        Skill::Maul
            if require_fields(
                row,
                &[
                    ("calc1", "0"),
                    ("auralencalc", "par4"),
                    ("aurastat1", "damagepercent"),
                    ("aurastatcalc1", "lvl*par3"),
                    ("aurastat2", "stunlength"),
                    ("aurastatcalc2", "dm56"),
                ],
            ) =>
        {
            params[3]
        }
        Skill::FeralRage
            if require_fields(
                row,
                &[
                    ("calc1", "ln56"),
                    ("auralencalc", "par1"),
                    ("aurastat2", "lifedrainmindam"),
                    ("aurastatcalc2", "par2 * lvl"),
                    ("aurastat3", "lifedrainmaxdam"),
                    ("aurastatcalc3", "par2 * lvl"),
                ],
            ) =>
        {
            params[0]
        }
        Skill::FireClaws if text(row, "calc1") == "0" => 0,
        Skill::Rabies
            if require_fields(row, &[
                ("calc1", "0"), ("calc4", "0"), ("ResultFlags", "1"), ("HitFlags", "2"),
                ("aurastate", ""), ("usemanaondo", ""),
                ("auratargetstate", "rabies"), ("srvmissilea", "rabiesplague"),
            ]) && find(states, "state", "rabies").is_some() => 0,
        Skill::Fury
            if text(row, "calc1").trim_matches('"') == "min((par5 + lvl -1), par6)"
                && text(row, "calc2") == "ln34"
                && (1..=i32::from(u8::MAX)).contains(&params[5])
                && (1..=params[5]).contains(&params[4]) => 0,
        Skill::Hunger
            if require_fields(
                row,
                &[("calc1", "par5"), ("calc2", "dm12"), ("calc3", "dm34")],
            ) && (-99..=0).contains(&params[4])
                && params[0] > 0
                && params[0] <= params[1]
                && params[2] > 0
                && params[2] <= params[3] =>
        {
            0
        }
        _ => return Err("Transformed strike or charge formulas are unresolved".into()),
    };
    let (life_steal_divisor, hunger_mana) = if matches!(skill, Skill::FeralRage | Skill::Hunger) {
        let difficulty = tsv_rows(&read("data/global/excel/difficultylevels.txt")?);
        let normal = find(&difficulty, "Name", "Normal").ok_or("Normal difficulty row missing")?;
        let hunger_mana = if skill == Skill::Hunger {
            Some(HungerMana { cost: ManaCost::parse(row)?, steal_divisor: number(normal, "ManaStealDivisor")?.max(1) })
        } else {
            None
        };
        (number(normal, "LifeStealDivisor")?.max(1), hunger_mana)
    } else {
        (1, None)
    };
    let shape = find(states, "state", form)
        .filter(|row| text(row, "gfxtype") == "1")
        .ok_or("No monster transform state")?;
    let monsters = tsv_rows(&read("data/global/excel/monstats.txt")?);
    let shape =
        find(&monsters, "*hcIdx", text(shape, "gfxclass")).ok_or("No transform monstats row")?;
    let sizes = tsv_rows(&read("data/global/excel/monstats2.txt")?);
    let size = find(&sizes, "Id", text(shape, "MonStatsEx")).ok_or("No transform footprint")?;
    let footprint =
        u32::try_from(number(size, "SizeX")?).map_err(|_| "Invalid transform footprint")?;
    let mut classic_anim_s = None;
    let (release, fury) = if skill == Skill::Fury {
        let key = format!("{}{mode}{}", text(shape, "Code"), text(size, "BaseW").to_ascii_uppercase());
        let (record, frame, tick) = classic_strike_marker(read, &key)?;
        let rollback = number(row, "Param2")?;
        if record.speed != 256 || !(1..=100).contains(&rollback) || frame == 0 || tick != frame {
            return Err("Fury stock unarmed rollback timing unresolved".into());
        }
        let rates = form_attack_rates(transform)?;
        if were_speed_on() {
            let (speed, rate) = shapeshift_speed(record.frames, rates.0, rates.1);
            let (first_tick, repeat_ticks) = fury_rollback_ticks(frame, rollback as u32, speed)
                .ok_or("Fury shapeshift rollback timing unresolved")?;
            let anim_ticks = ((record.frames << 8) + speed - 1) / speed;
            classic_anim_s = Some(anim_ticks as f32 / HZ as f32);
            (
                (
                    classic_release(first_tick),
                    format!(
                        "AnimData {key} action {frame} at D2Common_11043 shapeshift speed {speed} (rate {rate}), first {first_tick} ticks, rollback {rollback}%, repeats {repeat_ticks} ticks; HD clip over {anim_ticks}-tick animation"
                    ),
                ),
                Some(FurySource { repeat_ticks, mana: ManaCost::parse(row)? }),
            )
        } else {
            let (first_tick, repeat_ticks) = fury_rollback_ticks(frame, rollback as u32, record.speed)
                .ok_or("Fury stock unarmed rollback timing unresolved")?;
            (
                (
                    classic_release(first_tick),
                    format!("AnimData {key} action {frame}, first {first_tick} ticks, rollback {rollback}%, repeats {repeat_ticks} ticks ({WERE_SPEED_OFF_ENV}=0)"),
                ),
                Some(FurySource { repeat_ticks, mana: ManaCost::parse(row)? }),
            )
        }
    } else {
        let (release, anim_s) = strike_release(read, skill, form, text(shape, "Code"), text(size, "BaseW"), form_attack_rates(transform)?)?;
        classic_anim_s = anim_s;
        (release, None)
    };
    let charge_cap_formula = text(row, "calc2").to_owned();
    if charged
        && (duration <= 0 || eval_skill_calc(&charge_cap_formula, &params, 1, &|_| None)? < 1)
    {
        return Err("No positive charge lifetime or charge cap".into());
    }
    let heroes = tsv_rows(&read("data/global/excel/charstats.txt")?);
    let hero = find(&heroes, "class", "Druid").ok_or("no Druid charstats row")?;
    let levels = tsv_rows(&read("data/global/excel/monlvl.txt")?);
    let armor = tsv_rows(&read("data/global/excel/armor.txt")?);
    let shields = armor
        .iter()
        .filter(|r| matches!(text(r, "type"), "shie" | "ashd" | "head"))
        .map(|r| text(r, "code").to_owned())
        .collect();
    Ok(Source {
        skill,
        form: shape_form,
        strength: number(hero, "str")?,
        attack_rating: 5 * (number(hero, "dex")? - 7) + number(hero, "ToHitFactor")?,
        to_hit: [number(row, "ToHit")?, number(row, "LevToHit")?],
        size: footprint,
        form_bonus,
        life_steal_divisor,
        hunger_mana,
        fury,
        rabies: if skill == Skill::Rabies {
            Some(RabiesSource { cost: ManaCost::parse(row)?, spread: rabies_spread::Source::load(read) })
        } else {
            None
        },
        duration,
        charge_cap_formula,
        params,
        defense: defend(&monsters, &levels),
        shields,
        release,
        classic_anim_s,
        entity: format!("data/hd/character/enemy/{form}.json"),
    })
}

fn cast_tick() -> u64 {
    (cast::clock(0.0) * HZ + 1e-6).floor() as u64
}

fn expire(skill: Skill, session: &mut Session, now: u64) {
    if let Some(charge) = session.charge.filter(|charge| charge.until <= now) {
        session.charge = None;
        if sweep_on() {
            println!(
                "906 classes {} expiry {}",
                skill.label(),
                serde_json::json!({"due": charge.until, "at": now, "charge": charge.count})
            );
        }
    }
}

/// The live charge (count, calc2 cap) of Feral Rage / Maul for the charge overlay.
pub(super) fn charge(id: u32) -> Option<(i32, i32)> {
    let skill = Skill::from_id(id)?;
    let i = Skill::ALL.iter().position(|s| *s == skill)?;
    let now = cast_tick();
    SESSIONS.lock().ok()?.get(i)?.as_ref()?.charge.filter(|c| c.until > now).map(|c| (c.count, c.cap))
}

pub(super) fn clear_charges() {
    if let Ok(mut sessions) = SESSIONS.lock() {
        for (skill, entry) in Skill::ALL.into_iter().zip(sessions.iter_mut()) {
            let Some(session) = entry.take() else { continue };
            if let Some(strike) = session.strike {
                log_fury_interrupt(&strike, "class changed");
            }
            if let Some(charge) = session.charge.filter(|charge| charge.until > cast_tick()) {
                if sweep_on() {
                    println!(
                        "906 classes {} swap {}",
                        skill.label(),
                        serde_json::json!({
                            "charge_before": charge.count, "charge_after": 0, "due": charge.until, "at": cast_tick(),
                        })
                    );
                }
            }
        }
    }
}

struct Strike {
    source: Arc<Source>,
    target: Option<UnitId>,
    due: u64,
    grid: Option<Arc<CollisionGrid>>,
    fury: Option<FurySequence>,
}

#[derive(Clone, Copy)]
struct WeaponAura {
    damage_percent: i32,
    attack_rate_percent: i32,
}

fn weapon_aura() -> WeaponAura {
    #[cfg(feature = "map-viewer")]
    {
        let aura = crate::map_cows::companions::hero_aura();
        WeaponAura {
            damage_percent: aura.damage_percent,
            attack_rate_percent: aura.attack_rate_percent,
        }
    }
    #[cfg(not(feature = "map-viewer"))]
    WeaponAura {
        damage_percent: 0,
        attack_rate_percent: 0,
    }
}

impl Source {
    fn damage_range(&self, level: i32, charge: i32, aura_percent: i32) -> [i32; 2] {
        // SUNITDMG_ApplyDamageBonuses: unarmed range, then strength and additive damage percent.
        let bonus = match self.skill {
            Skill::Maul => charge * self.params[2],
            Skill::FeralRage => self.params[4] + (level - 1) * self.params[5],
            Skill::Fury => self.params[2] + (level - 1) * self.params[3],
            Skill::FireClaws | Skill::Hunger | Skill::Rabies => 0,
        };
        let shape_damage = if self.form == Form::Bear {
            self.form_bonus_at(level)
        } else {
            0
        };
        let percent = self.strength + bonus + shape_damage + aura_percent;
        [256, 512].map(|base| base + apply_ratio(base, percent.max(-90), 100))
    }

    fn fury_count(&self, level: i32) -> i32 {
        (self.params[4] + level - 1).min(self.params[5])
    }

    fn form_bonus_at(&self, level: i32) -> i32 {
        let [base, step] = self.form_bonus;
        base + (level - 1) * step
    }

    fn stun_frames(&self, charge: i32) -> i32 {
        if charge == 0 || self.skill != Skill::Maul {
            return 0;
        }
        // D2Common_11033, dm56, evaluated at the count of charges already held.
        diminishing_stat(charge, [self.params[4], self.params[5]])
    }

    fn hit_percent(&self, level: i32, aura_percent: i32) -> i32 {
        let [base, step] = self.to_hit;
        let own = base + (level - 1) * step;
        let shape_to_hit = if self.form == Form::Wolf {
            self.form_bonus_at(level)
        } else {
            0
        };
        own + shape_to_hit + aura_percent
    }

    fn leech_percent(&self, level: i32, charge: i32) -> i32 {
        match self.skill {
            Skill::FeralRage => charge * self.params[1],
            Skill::Hunger => diminishing_stat(level, [self.params[0], self.params[1]]),
            _ => 0,
        }
    }

    fn life_steal(&self, percent: i32, damage256: i32, target_life256: i32, drain: i32) -> i32 {
        steal_recovery(percent, damage256, target_life256, drain, self.life_steal_divisor)
    }

    fn hunger_physical(&self, roll256: i32) -> i32 {
        // SrvDo122 modifies the rolled physical amount before the victim's resistance.
        roll256 + apply_ratio(roll256, self.params[4], 100)
    }
}

fn steal_recovery(percent: i32, damage256: i32, target_life256: i32, drain: i32, divisor: i32) -> i32 {
    // SUNITDMG_ExecuteEvents uses six extra bits for the percentage and caps by target life.
    let percent64 = percent * 64 / divisor;
    let scaled = apply_ratio(damage256.min(target_life256), percent64, 100);
    apply_ratio(scaled, drain, 100) / 64
}

pub(super) fn diminishing_stat(level: i32, [min, max]: [i32; 2]) -> i32 {
    (min + (max - min) * (110 * level / (level + 6)) / 100).min(max)
}

fn fire_claws_range(tables: &DamageTables) -> Option<[i32; 2]> {
    let row = tables.skill(Skill::FireClaws.name())?;
    if row.etype != "fire" || !(0..=8).contains(&row.hit_shift) || row.e_len != 0 {
        return None;
    }
    // The skill test assigns no Firestorm/Molten Boulder hard points or fire mastery.
    let range = row.elem_range256(tables.level);
    (range[0] > 0 && range[0] <= range[1]).then_some(range)
}

fn rabies_payload(tables: &DamageTables) -> Option<([i32; 2], i32)> {
    let row = tables.skill(Skill::Rabies.name())?;
    if row.etype != "pois" || !(0..=8).contains(&row.hit_shift) {
        return None;
    }
    let range = row.elem_range256(tables.level);
    let len = tables.poison_len(Skill::Rabies.name(), None)?;
    // SrvDo121 floors the packet length to 10. The supported installed row always exceeds it.
    (range[0] > 0 && range[0] <= range[1] && len >= 10).then_some((range, len))
}

impl Strike {
    fn fury_eligible(&self, registry: &UnitRegistry, caster: [f32; 3], unit: &Unit) -> bool {
        let Some(grid) = self.grid.as_deref() else { return false };
        if !unit.targetable() || unit.class != UnitClass::Normal
            || registry.kind(unit.kind).boss || !self.source.defense.contains_key(&unit.monstats)
        {
            return false;
        }
        let [a, b] = [caster, unit.pos].map(|p| cell_of([p[0], p[2]]));
        let [dx, dz] = [b[0] - a[0], b[1] - a[1]];
        let distance = unit_distance([dx, dz], self.source.size, unit.size[0]);
        // SrvDo013 checks the target with range bonus zero before the normal attack roll.
        distance <= 1 && (distance == 0
            || !units_test_collision(grid, a, self.source.size, b, unit.size[0], MASK_PLAYER_FLYING))
    }

    fn fury_next(&self, registry: &UnitRegistry, caster: [f32; 3], previous: Option<UnitId>) -> Option<UnitId> {
        let grid = self.grid.as_deref()?;
        let a = cell_of([caster[0], caster[2]]);
        registry.units().iter()
            .filter(|unit| {
                let b = cell_of([unit.pos[0], unit.pos[2]]);
                let [dx, dz] = [b[0] - a[0], b[1] - a[1]];
                // The aura search adds four subtiles to unarmed reach and includes the 0x200 ray gate.
                dx.abs() <= 4 && dz.abs() <= 4 && dx * dx + dz * dz <= 16
                    && self.fury_eligible(registry, caster, unit)
                    && !collision_ray_trace(grid, a, b, MISSILE_BARRIER)
            })
            .map(|unit| unit.id)
            .min_by_key(|id| (previous.is_some_and(|previous| *id <= previous), *id))
    }

    fn resolve_fury(&mut self, caster: [f32; 3], registry: &mut UnitRegistry, now: u64, session: &mut Session, mut fury: FurySequence, aura: WeaponAura) -> (Value, bool) {
        let queued = self.target;
        if !queued.and_then(|id| registry.unit(id)).is_some_and(|unit| self.fury_eligible(registry, caster, unit)) {
            self.target = self.fury_next(registry, caster, queued);
        }
        let (mut receipt, _, outcome) = self.resolve(Some(caster), registry, now, session, aura);
        receipt["sequence_index"] = fury.index.into();
        receipt["sequence_total"] = fury.total.into();
        receipt["queued_unit"] = queued.into();
        let stop = match outcome {
            "hit" | "miss" if fury.index == fury.total => "complete",
            "hit" | "miss" => {
                if let Some(next) = self.fury_next(registry, caster, self.target) {
                    receipt["next_unit"] = next.into();
                    self.target = Some(next);
                    self.due += self.source.fury.as_ref().expect("Fury timing").repeat_ticks;
                    fury.index += 1;
                    self.fury = Some(fury);
                    return (receipt, true);
                }
                "target lost"
            }
            "no live target" => "target lost",
            _ => outcome,
        };
        receipt["stop"] = stop.into();
        (receipt, false)
    }

    fn resolve(
        &self,
        caster: Option<[f32; 3]>,
        registry: &mut UnitRegistry,
        now: u64,
        session: &mut Session,
        aura: WeaponAura,
    ) -> (Value, Recovery, &'static str) {
        let mut result = serde_json::json!({
            "skill": self.source.skill.id(), "form": self.source.form.name(), "unit": self.target, "cast_tick": now, "due": self.due, "registry_tick": registry.frame,
            "charge_before": session.charge.map_or(0, |charge| charge.count),
            "charge_until": session.charge.map(|charge| charge.until),
        });
        let outcome = self.contact(caster, registry, now, session, aura, &mut result);
        let status = outcome.as_ref().err().copied().unwrap_or("hit");
        result["outcome"] = status.into();
        result["charge_after"] = session.charge.map_or(0, |charge| charge.count).into();
        result["charge_until_after"] = session.charge.map(|charge| charge.until).into();
        let recovery = outcome.unwrap_or_default();
        result["heal_requested256"] = recovery.life256.into();
        (result, recovery, status)
    }

    fn contact(
        &self,
        caster: Option<[f32; 3]>,
        registry: &mut UnitRegistry,
        now: u64,
        session: &mut Session,
        aura: WeaponAura,
        result: &mut Value,
    ) -> Result<Recovery, &'static str> {
        let Some(caster) = caster else {
            return Err("caster changed");
        };
        let Some(unit) = self
            .target
            .and_then(|id| registry.unit(id))
            .filter(|u| u.targetable())
        else {
            return Err("no live target");
        };
        let id = unit.id;
        let hp = unit.hp256;
        result["before256"] = hp.into();
        result["after256"] = hp.into();
        result["stunned_until"] = registry.stunned_until(id).into();
        let Some(grid) = self.grid.as_ref() else {
            return Err("collision grid missing");
        };
        let [a, b] = [caster, unit.pos].map(|p| cell_of([p[0], p[2]]));
        result["from"] = serde_json::json!(a);
        result["to"] = serde_json::json!(b);
        let size = unit.size[0];
        let distance = unit_distance([b[0] - a[0], b[1] - a[1]], self.source.size, size);
        // Player range bonus is 1 in SUNITDMG_GetResultFlags; unarmed weapon reach is 0.
        result["in_reach"] = (distance <= 2).into();
        if distance > 0
            && units_test_collision(grid.as_ref(), a, self.source.size, b, size, MASK_PLAYER_FLYING)
        {
            return Err("line blocked");
        }
        if distance > 2 {
            return Err("out of reach");
        }
        let Some(defense) = self.source.defense.get(&unit.monstats) else {
            return Err("target defense unresolved");
        };
        let kind = registry.kind(unit.kind);
        if unit.class != UnitClass::Normal || kind.boss {
            return Err("special target combat unresolved");
        }
        // UNITS_GetBlockRate: ordinary monsters require a shield, unless noShldBlock is set.
        let shield = unit
            .component_code(kind, 7)
            .is_some_and(|code| self.source.shields.iter().any(|shield| shield == code));
        if defense.block_rate > 0 && (shield || defense.block_without_shield) {
            return Err("target block unresolved");
        }
        let Some(tables) = registry.damage_tables().filter(|tables| tables.level > 0) else {
            return Err("combat tables missing");
        };
        let level = tables.level;
        let source = &self.source;
        let rabies = if source.skill == Skill::Rabies {
            Some(rabies_payload(tables).ok_or("Rabies poison payload unresolved")?)
        } else {
            None
        };
        let fire = if source.skill == Skill::FireClaws {
            Some(fire_claws_range(tables).ok_or("Fire Claws fire range unresolved")?)
        } else {
            None
        };
        let cap = if source.duration > 0 {
            eval_skill_calc(&source.charge_cap_formula, &source.params, level, &|_| None)
                .map_err(|_| "charge cap unresolved")?
        } else {
            0
        };
        let level_attacker = player_level();
        let hit_pct = source.hit_percent(level, aura.attack_rate_percent);
        let effective_armor = registry.battle_cry_defense(id, defense.armor);
        let chance = chance_to_hit(
            source.attack_rating,
            hit_pct,
            effective_armor,
            level_attacker,
            defense.level,
        );
        result["skill_level"] = level.into();
        result["attacker_level"] = level_attacker.into();
        result["defender_level"] = defense.level.into();
        result["defense"] = effective_armor.into();
        result["hit_chance"] = chance.into();
        if aura.damage_percent != 0 || aura.attack_rate_percent != 0 {
            result["aura_damage_percent"] = aura.damage_percent.into();
            result["aura_attack_rate_percent"] = aura.attack_rate_percent.into();
        }
        if rabies.is_some() && !roll_to_hit(&mut session.seed, chance) {
            // SrvSt57 requires a successful bite before the action and its mana cost.
            return Err("start miss");
        }
        if let Some(mana) = source.hunger_mana.as_ref().map(|mana| &mana.cost).or(source.rabies.as_ref().map(|rabies| &rabies.cost)) {
            let cost = mana.cost256(level);
            result["mana_cost256"] = cost.into();
            if let Some((before, after, spent)) = spend_player_mana(cost) {
                result["mana_before_cost256"] = before.current256.into();
                result["mana_after_cost256"] = after.current256.into();
                if !spent {
                    return Err("insufficient mana");
                }
            }
        }
        if let Some((poison_range, len)) = rabies {
            // The transform combat is delivered first. Its explicit Werewolf ToHit repeats the stored form bonus.
            let physical_chance = chance_to_hit(source.attack_rating, 2 * source.form_bonus_at(level) + aura.attack_rate_percent,
                effective_armor, level_attacker, defense.level);
            let physical_range = source.damage_range(level, 0, aura.damage_percent);
            let physical_hit = roll_to_hit(&mut session.seed, physical_chance);
            result["physical_chance"] = physical_chance.into();
            result["physical_hit"] = physical_hit.into();
            result["physical_range256"] = serde_json::json!(physical_range);
            result["physical_resist"] = (kind.resist[0] + unit.resist_add[0]).into();
            result["poison_resist"] = (kind.resist[5] + unit.resist_add[5]).into();
            let killed = physical_hit && registry.damage_physical_table(id, "Rabies", None, physical_range) == UnitHitResult::Killed;
            let after_physical = registry.unit(id).map(|unit| unit.hp256);
            result["after_physical256"] = after_physical.into();
            if !killed {
                if let Some(rabies) = &source.rabies {
                    match &rabies.spread {
                        Ok(spread) => rabies_spread::start(registry, id, len, Arc::clone(spread), Arc::clone(grid)),
                        Err(error) => result["spread_withheld"] = error.as_str().into(),
                    }
                }
                // SrvDo121 uses ResultFlags=1 and HitFlags=2. Its poison packet is admitted
                // after the opening result and does not fill weapon damage a second time.
                registry.damage(id, SKILL_DAMAGE, "Rabies", None);
                result["poison_range256"] = serde_json::json!(poison_range);
                result["poison_len"] = len.into();
                if let Some(poison) = registry.poison_of(id) {
                    result["poison_rate256"] = poison.rate256.into();
                    result["poison_until"] = poison.until.into();
                }
            }
            result["after256"] = registry.unit(id).map(|unit| unit.hp256).into();
            return Ok(Recovery::default());
        }
        if !roll_to_hit(&mut session.seed, chance) {
            return Err("miss");
        }
        let previous = session.charge.map_or(0, |charge| charge.count);
        let range = source.damage_range(level, previous, aura.damage_percent);
        let payload = if source.skill == Skill::Hunger {
            let rolled = roll_damage256(&mut session.seed, range);
            let reduced = source.hunger_physical(rolled);
            result["physical_roll256"] = rolled.into();
            result["physical_penalty_percent"] = source.params[4].into();
            result["physical_after_penalty256"] = reduced.into();
            result["physical_resist"] = (kind.resist[0] + unit.resist_add[0]).into();
            // An exact singleton range applies the existing resistance and HP path with no second draw.
            [reduced; 2]
        } else {
            range
        };
        let stun = source.stun_frames(previous);
        // The registry checks stun during this hit's recovery decision and clears it on death.
        let stun_applied = registry.stun(id, stun);
        let drain = defense.drain;
        let hit = match fire {
            Some(fire256) => {
                registry.damage_fire_strike(id, source.skill.name(), range, fire256)
            }
            None => registry.damage_physical_table(id, source.skill.name(), None, payload),
        };
        if hit == UnitHitResult::NoUnit {
            return Err("contact lost");
        }
        if source.skill == Skill::FireClaws {
            // SrvDo002 srvoverlay on the successful hit.
            if let Some(target) = registry.unit(id) {
                super::fire_claws_hit::on_hit(target, now);
            }
        }
        if cap > 0 {
            session.charge = Some(Charge {
                count: (previous + 1).min(cap),
                until: now + source.duration as u64,
                cap,
            });
        }
        result["range256"] = serde_json::json!(range);
        let after = registry.unit(id).map(|u| u.hp256);
        result["after256"] = after.into();
        result["stun_requested"] = stun.into();
        result["stun_applied"] = stun_applied.into();
        result["stunned_until"] = registry.stunned_until(id).into();
        result["get_hit"] = registry
            .unit(id)
            .is_some_and(|u| u.mode == UnitMode::GetHit)
            .into();
        // For a surviving target the immediate HP delta is exactly the resolved physical hit.
        // A lethal hit can round a remainder below one HP to zero at the registry's HP floor.
        let leech = source.leech_percent(level, previous);
        if hit == UnitHitResult::Killed && leech > 0 {
            result["leech_withheld"] = "Physical payload of a lethal hit unresolved".into();
        }
        let damage = after
            .filter(|life| *life > 0)
            .map_or(0, |life| (hp - life).max(0));
        if matches!(source.skill, Skill::FeralRage | Skill::Hunger) {
            result["leech_percent"] = leech.into();
            result["drain_percent"] = drain.into();
            result["physical256"] = damage.into();
        }
        // SUNITDMG sets steallife / stealmana on the attacker of a physical hit with leech.
        let mana_rate = source.hunger_mana.as_ref().map_or(0, |_| diminishing_stat(level, [source.params[2], source.params[3]]));
        if let Some(name) = super::leech_overlay::on_hit(caster, leech, mana_rate, now) {
            result["leech_overlay"] = name.into();
        }
        let mana256 = source.hunger_mana.as_ref().map_or(0, |mana| {
            let rate = diminishing_stat(level, [source.params[2], source.params[3]]);
            result["mana_steal_percent"] = rate.into();
            result["mana_steal_divisor"] = mana.steal_divisor.into();
            steal_recovery(rate, damage, hp, drain, mana.steal_divisor)
        });
        Ok(Recovery { life256: source.life_steal(leech, damage, hp, drain), mana256 })
    }
}

pub(super) fn begin(skill: Skill, form: &str, clip: &str, clip_s: f32, caster: [f32; 3], point: [f32; 3]) {
    if !crate::skill_identity::retail(skill.id()) {
        return;
    }
    let Some(shape) = skill
        .forms()
        .iter()
        .copied()
        .find(|shape| shape.name() == form)
    else {
        return;
    };
    let Some(source) = SOURCES
        .lock()
        .ok()
        .and_then(|sources| sources[skill.source_index(shape)].clone())
    else {
        return;
    };
    let (release, label) = &source.release;
    if clip != skill.mode_and_clip().1 || release.time > clip_s {
        if sweep_on() {
            println!("906 classes {} contact withheld: no {form} strike marker within {clip} ({clip_s:.3} s)", skill.name());
        }
        return;
    }
    let now = cast_tick();
    let due = now + (((release.time * HZ as f32) - 1e-5).ceil().max(1.) as u64);
    let mut strike = Strike {
        source: Arc::clone(&source),
        target: None,
        due,
        grid: crate::map_particles::castapi::collision(),
        fury: None,
    };
    let admitted = map_units::with_units(|registry| {
        // The viewer supplies a point. Bind the actor under it and recheck at contact.
        strike.target = registry
            .nearest_units(point, 4, 12., &[])
            .into_iter()
            .find(|u| {
                u.targetable()
                    && (u.pos[0] - point[0]).hypot(u.pos[2] - point[2]) <= u.radius_hd
            })
            .map(|u| u.id);
        let Some(fury) = &source.fury else { return Ok(()) };
        if strike.grid.is_none() {
            return Err("collision grid missing");
        }
        if strike.target.is_none() {
            strike.target = strike.fury_next(registry, caster, None);
        }
        let target = strike.target.ok_or("no target at start")?;
        let level = registry.damage_tables().map(|tables| tables.level).filter(|level| *level > 0)
            .ok_or("combat tables missing")?;
        let total = source.fury_count(level);
        let cost = fury.mana.cost256(level);
        let debit = spend_player_mana(cost);
        if debit.is_some_and(|(_, _, spent)| !spent) {
            return Err("insufficient mana");
        }
        strike.fury = Some(FurySequence { index: 1, total });
        if sweep_on() {
            let mana = debit.map(|(before, after, _)| [before.current256, after.current256]);
            println!("906 classes fury start {}", serde_json::json!({
                "target": target, "at": now, "first_due": due, "repeat_ticks": fury.repeat_ticks,
                "total": total, "mana_cost256": cost, "mana256": mana,
            }));
        }
        Ok(())
    });
    if let Err(reason) = admitted {
        if sweep_on() {
            println!("906 classes fury refusal {}", serde_json::json!({"at": now, "reason": reason}));
        }
        return;
    }
    if sweep_on() {
        println!(
            "906 classes {} action {label} from tick {now}, due {due}",
            skill.name()
        );
    }
    if let Ok(mut sessions) = SESSIONS.lock() {
        let session = sessions[skill as usize].get_or_insert_with(|| Session {
            seed: D2Seed::for_unit(0, 0),
            charge: None,
            strike: None,
        });
        session.strike = Some(strike);
    }
}

fn heal_player(amount256: i32) -> Option<(PlayerLife, PlayerLife)> {
    // The viewer initializes this receiver with the level seed on its incoming combat path.
    // Only borrow an already-initialized receiver here. Its process-wide state stays initialized.
    player_life()?;
    with_player(0, |player| {
        let before = player.life();
        if before.life256 <= 0 {
            return None;
        }
        player.life256 = before.life256.saturating_add(amount256).min(before.max256);
        Some((before, player.life()))
    })
    .flatten()
}

pub(super) fn tick(form: &str, caster: Option<[f32; 3]>) {
    let Ok(mut sessions) = SESSIONS.lock() else {
        return;
    };
    let now = cast_tick();
    for (skill, session) in Skill::ALL.into_iter().zip(sessions.iter_mut()) {
        let Some(session) = session.as_mut() else {
            continue;
        };
        expire(skill, session, now);
        let caster_active = caster.filter(|_| session.strike.as_ref().is_some_and(|strike| strike.source.form.name() == form));
        if skill == Skill::Fury && caster_active.is_none() {
            if let Some(strike) = session.strike.take() {
                log_fury_interrupt(&strike, "caster changed");
            }
            continue;
        }
        let Some(mut strike) = session.strike.take_if(|strike| strike.due <= now) else {
            continue;
        };
        let aura = weapon_aura();
        if let (Some(fury), Some(caster)) = (strike.fury, caster_active) {
            let (receipt, continues) = map_units::with_units(|registry| {
                strike.resolve_fury(caster, registry, now, session, fury, aura)
            });
            if continues {
                session.strike = Some(strike);
            }
            if sweep_on() {
                println!("906 classes fury contact {receipt}");
            }
            continue;
        }
        let (mut receipt, recovery, _) = map_units::with_units(|registry| {
            strike.resolve(caster_active, registry, now, session, aura)
        });
        if recovery.life256 > 0 {
            if let Some((before, after)) = heal_player(recovery.life256) {
                receipt["player_before256"] = before.life256.into();
                receipt["player_after256"] = after.life256.into();
                receipt["player_max256"] = before.max256.into();
            } else {
                receipt["leech_withheld"] = "Player life receiver unavailable".into();
            }
        }
        if skill == Skill::Hunger {
            receipt["mana_requested256"] = recovery.mana256.into();
            if let Some((before, after)) = restore_player_mana(recovery.mana256) {
                receipt["mana_before_recovery256"] = before.current256.into();
                receipt["mana_after_recovery256"] = after.current256.into();
                receipt["mana_max256"] = before.max256.into();
                receipt["mana_receiver"] = "live".into();
            } else {
                receipt["mana_receiver"] = "unavailable".into();
            }
        }
        if sweep_on() {
            println!("906 classes {} contact {receipt}", skill.label());
        }
    }
}

fn log_fury_interrupt(strike: &Strike, reason: &str) {
    if let Some(fury) = strike.fury.filter(|_| sweep_on()) {
        println!("906 classes fury interrupt {}", serde_json::json!({
            "reason": reason, "next_index": fury.index, "total": fury.total, "due": strike.due, "at": cast_tick(),
        }));
    }
}

pub(super) fn interrupt_fury() {
    if let Some(strike) = SESSIONS.lock().ok().and_then(|mut sessions| {
        sessions[Skill::Fury as usize].as_mut()?.strike.take()
    }) {
        log_fury_interrupt(&strike, "another cast started");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_maul_uses_bear_action_and_source_charge_scaling() {
        let source = installed_source(Skill::Maul, Form::Bear);
        assert_eq!(source.attack_rating, 70);
        assert_eq!(source.defense["hellbovine"].armor, 147);
        assert_eq!(source.damage_range(1, 0, 0), [435, 870]);
        assert_eq!(source.damage_range(20, 0, 0), [1164, 2329]);
        assert_eq!(source.damage_range(20, 1, 0), [1241, 2483]);
        assert_eq!([source.stun_frames(0), source.stun_frames(1)], [0, 23]);
    }

    #[test]
    fn installed_feral_rage_uses_wolf_attack_rating_and_prior_charge_for_leech() {
        let source = installed_source(Skill::FeralRage, Form::Wolf);
        assert_eq!(source.hit_percent(1, 0), 70);
        assert_eq!(source.hit_percent(20, 0), 545);
        assert_eq!(source.damage_range(1, 0, 0), [422, 844]);
        assert_eq!(source.damage_range(20, 3, 0), [665, 1331]);
        // Installed Wolverine Aura rank 1 adds 20 physical damage percent and 25 attack rate percent.
        assert_eq!(source.damage_range(1, 0, 20), [473, 947]);
        assert_eq!(source.hit_percent(1, 25), 95);
        assert_eq!(source.stun_frames(3), 0);
        assert_eq!(source.defense["hellbovine"].drain, 100);
        assert_eq!(
            source.life_steal(source.leech_percent(20, 0), 1234, 5000, 100),
            0
        );
        assert_eq!(
            source.life_steal(source.leech_percent(20, 1), 1234, 5000, 100),
            49
        );
        assert_eq!(
            source.life_steal(source.leech_percent(20, 3), 1234, 1000, 50),
            60
        );
        assert_eq!(
            source.life_steal(source.leech_percent(20, 3), 1234, 1000, 0),
            0
        );
    }

    #[test]
    fn installed_fire_claws_binds_both_forms_and_the_original_fire_tiers() {
        let wolf = installed_source(Skill::FireClaws, Form::Wolf);
        let bear = installed_source(Skill::FireClaws, Form::Bear);
        assert!(bear.release.0.time > 0.0);
        assert_eq!(wolf.hit_percent(20, 0), 670);
        assert_eq!(bear.hit_percent(20, 0), 335);
        assert_eq!(wolf.damage_range(20, 0, 0), [294, 588]);
        assert_eq!(bear.damage_range(20, 0, 0), [1164, 2329]);
        assert_eq!(wolf.duration, 0);
        assert_eq!(bear.duration, 0);

        let game = d2r_assets::gamefiles::require();
        let skills = game.read(SKILLS_TXT).unwrap();
        let missiles = game.read(cast::MISSILES_TXT).unwrap();
        let mut tables = crate::map_monsters::damage_tables(
            &String::from_utf8_lossy(&skills),
            &String::from_utf8_lossy(&missiles),
            None,
            1,
        )
        .unwrap();
        assert_eq!(fire_claws_range(&tables), Some([32 << 8, 48 << 8]));
        tables.level = 20;
        assert_eq!(fire_claws_range(&tables), Some([464 << 8, 499 << 8]));
    }

    #[test]
    fn installed_hunger_uses_bite_actions_and_post_roll_leech() {
        let wolf = installed_source(Skill::Hunger, Form::Wolf);
        let bear = installed_source(Skill::Hunger, Form::Bear);
        assert_eq!(wolf.hit_percent(20, 0), 575);
        assert_eq!(bear.hit_percent(20, 0), 240);
        assert_eq!(wolf.damage_range(20, 0, 0), [294, 588]);
        assert_eq!(bear.damage_range(20, 0, 0), [1164, 2329]);
        assert_eq!(wolf.hunger_physical(725), 182);
        assert_eq!(bear.hunger_physical(1700), 425);
        assert_eq!(wolf.leech_percent(1, 0), 72);
        assert_eq!(wolf.leech_percent(20, 0), 176);
        assert_eq!(diminishing_stat(20, [wolf.params[2], wolf.params[3]]), 176);
        assert_eq!(wolf.life_steal(176, 182, 5000, 100), 320);
        assert_eq!(wolf.life_steal(176, 182, 100, 50), 88);
        assert_eq!(wolf.life_steal(176, 182, 5000, 0), 0);
        let mana = wolf.hunger_mana.unwrap();
        assert_eq!((mana.cost.cost256(1), mana.cost.cost256(20), mana.steal_divisor), (768, 768, 1));
        assert_eq!(steal_recovery(176, 478, 5000, 100, mana.steal_divisor), 841);
    }

    #[test]
    fn installed_fury_uses_source_count_damage_and_rollback() {
        let source = installed_source(Skill::Fury, Form::Wolf);
        assert_eq!([1, 2, 3, 4, 20].map(|level| source.fury_count(level)), [2, 3, 4, 5, 5]);
        assert_eq!(source.damage_range(20, 0, 0), [1377, 2754]);
        assert_eq!(source.hit_percent(20, 0), 575);
        let (first_tick, repeat_ticks, anim_ticks) = if were_speed_on() {
            (9., 7, Some(16))
        } else {
            (7., 5, None)
        };
        assert_eq!(source.release.0.time, first_tick / 25., "{}", source.release.1);
        assert_eq!(source.classic_anim_s.map(|a| (a * 25.0).round() as u32), anim_ticks);
        let fury = source.fury.unwrap();
        assert_eq!(fury.repeat_ticks, repeat_ticks);
        assert_eq!(fury.mana.cost256(20), 1024);
    }

    #[test]
    fn fury_equipped_shapeshift_speed_and_rollback_math() {
        // Unarmed equivalence: human_frames=19, wsm=0, weapon_ias=0 matches unarmed shapeshift_speed.
        assert_eq!(shapeshift_speed_equipped(13, UNARMED_ATTACK_SPEED, 0, 0, 20, 0), shapeshift_speed(13, 20, 0));
        assert_eq!(shapeshift_speed_equipped(13, UNARMED_ATTACK_SPEED, 0, 0, 20, 0), (210, 120));
        assert_eq!(fury_rollback_ticks(7, 70, 256), Some((7, 5)));
        assert_eq!(fury_rollback_ticks(7, 70, 210), Some((9, 7)));
        // Fast equipped weapon (Phase Blade: wsm=-30, 40% weapon IAS, 19 human frames) speeds up Fury strikes.
        let (fast_speed, fast_rate) = shapeshift_speed_equipped(13, 19, -30, 40, 20, 0);
        assert!(fast_speed > 210 && fast_rate <= 175, "fast=({fast_speed}, {fast_rate})");
        let (fast_first, fast_repeat) = fury_rollback_ticks(7, 70, fast_speed).unwrap();
        assert!(fast_first < 9 && fast_repeat < 7, "fast ticks=({fast_first}, {fast_repeat})");
        // Slow heavy weapon (wsm=+20, 0% IAS, 23 human frames) slows down Fury strikes.
        let (slow_speed, slow_rate) = shapeshift_speed_equipped(13, 23, 20, 0, 20, 0);
        assert!(slow_speed < 210 && slow_rate >= 15, "slow=({slow_speed}, {slow_rate})");
        let (slow_first, slow_repeat) = fury_rollback_ticks(7, 70, slow_speed).unwrap();
        assert!(slow_first > 9 && slow_repeat > 7, "slow ticks=({slow_first}, {slow_repeat})");
        // Invalid inputs fail cleanly.
        assert_eq!(fury_rollback_ticks(0, 70, 210), None);
        assert_eq!(fury_rollback_ticks(7, 0, 210), None);
        assert_eq!(fury_rollback_ticks(7, 70, 0), None);
    }

    #[test]
    fn installed_rabies_uses_wolf_bite_and_rank_twenty_poison() {
        let source = installed_source(Skill::Rabies, Form::Wolf);
        assert_eq!(source.damage_range(20, 0, 0), [294, 588]);
        assert_eq!(source.hit_percent(20, 0), 575);
        // The bite at the D2Common_11043 shapeshift speed (record speed 256 gave tick 7).
        let tick = if were_speed_on() { 10. } else { 7. };
        assert_eq!(source.release.0.time, tick / 25., "{}", source.release.1);
        let rabies = source.rabies.unwrap();
        assert_eq!(rabies.cost.cost256(20), 2560);
        assert!(rabies.spread.is_ok(), "{:?}", rabies.spread.err());
        let game = d2r_assets::gamefiles::require();
        let bytes = game.read(SKILLS_TXT).unwrap();
        let missiles = game.read(cast::MISSILES_TXT).unwrap();
        let tables = crate::map_monsters::damage_tables(
            &String::from_utf8_lossy(&bytes), &String::from_utf8_lossy(&missiles), None, 20,
        ).unwrap();
        assert_eq!(rabies_payload(&tables), Some(([816, 880], 290)));
    }

    #[test]
    fn installed_shapeshift_speed_moves_the_strikes() {
        // D2Common_11043 unarmed: TGA1HTH 12 frames -> 3072 / 19 = 161 at rate 100; 40A1HTH 13 frames -> 175 x 120 / 100.
        assert_eq!(shapeshift_speed(12, 0, 0), (161, 100));
        assert_eq!(shapeshift_speed(13, 20, 0), (210, 120));
        assert_eq!(shapeshift_speed(13, 200, 0).1, 175);
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map(|bytes| bytes.to_vec()).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let states = tsv_rows(&read(STATES_TXT).unwrap());
        // (skill, form, strike tick at the shapeshift speed, classic animation ticks)
        for (skill, form, tick, anim) in [
            (Skill::FireClaws, Form::Bear, 12, 20),
            (Skill::FireClaws, Form::Wolf, 9, 16),
            (Skill::FeralRage, Form::Wolf, 9, 16),
            (Skill::Fury, Form::Wolf, 9, 16),
            (Skill::Maul, Form::Bear, 12, 20),
        ] {
            let row = find(&skills, "*Id", &skill.id().to_string()).unwrap();
            let source = load_source(skill, form, &read, row, &skills, &states).expect("installed transformed melee source");
            println!("were-speed {} {}: release {:.3} s ({}), classic animation {:?} s", skill.name(), form.name(), source.release.0.time, source.release.1, source.classic_anim_s);
            assert_eq!((source.release.0.time * 25.0).round() as u32, tick, "{}", source.release.1);
            assert_eq!(source.classic_anim_s.map(|a| (a * 25.0).round() as u32), Some(anim));
            assert_eq!(source.entity, format!("data/hd/character/enemy/{}.json", form.name()));
        }
    }

    fn installed_source(skill: Skill, form: Form) -> Source {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| {
            game.read(path)
                .map(|bytes| bytes.to_vec())
                .map_err(|error| error.to_string())
        };
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let states = tsv_rows(&read(STATES_TXT).unwrap());
        let row = find(&skills, "*Id", &skill.id().to_string()).unwrap();
        let source = load_source(skill, form, &read, row, &skills, &states)
            .expect("installed transformed melee source");
        assert!(source.release.0.time > 0.0);
        if matches!(skill, Skill::FireClaws | Skill::Hunger | Skill::Fury | Skill::Rabies) {
            return source;
        }
        assert_eq!(source.duration, 500);
        assert_eq!(
            eval_skill_calc(&source.charge_cap_formula, &source.params, 1, &|_| None),
            Ok(3)
        );
        assert_eq!(
            eval_skill_calc(&source.charge_cap_formula, &source.params, 20, &|_| None),
            Ok(13)
        );
        source
    }
}
