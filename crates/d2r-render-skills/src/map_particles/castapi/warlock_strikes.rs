//! Connected Warlock actions. The played body clip selects the event. A release
//! identifies the program. The server still owns hit outcomes.

use super::super::cast::{self, Creation, MissilePlan, Read, Release, int, json_of, tsv_rows};
use super::diabclip::{ClipFx, clip_fx, clip_plan};
use crate::world_host::others::Others;
use serde_json::Value;
use std::collections::BTreeMap;

const GRAPH: &str = "data/hd/character/player/warlock/warlock_state_machine.json";
const TIMELINES: &str = "data/hd/character/player/warlock/animation/combined.timelines";
const MODES: &str = "data/global/excel/plrmode.txt";
const ECHO: u32 = 388;
const WARP: u32 = 390;
const CLEAVE: u32 = 391;
type Row = BTreeMap<String, String>;

/// One original program per projectile. These are preparation inputs only.
/// Do not pass them to default missile creation or use expiry as contact.
pub struct Projectile {
    pub flight: MissilePlan,
    /// Only Blade Warp has a visible explosion. Echo's detonation maps to the empty program.
    pub explosion: Option<MissilePlan>,
}

pub struct Strikes {
    casts: BTreeMap<String, Release>,
    sweeps: BTreeMap<String, (u32, ClipFx)>,
    programs: Vec<MissilePlan>,
    echo: Projectile,
    warp: Projectile,
}

fn field<'a>(row: &'a Row, key: &str) -> Result<&'a str, String> {
    row.get(key).map(String::as_str).filter(|s| !s.is_empty()).ok_or_else(|| format!("missing {key}"))
}

fn projectile(read: Read, map: &Value, rows: &[Row], skill: u32, s: &Row) -> Result<Projectile, String> {
    let name = field(s, "skill")?;
    let missile = field(s, "cltmissilea")?;
    if field(s, "anim")? != "SC"
        || int(s, "cltdofunc") != Some(104)
        || int(s, "srvdofunc") != Some(166)
        || field(s, "srvmissilea")? != missile
    {
        return Err(format!("{name}: unsupported release"));
    }
    if !crate::skill_identity::retail(skill) {
        return Err(format!("non-retail strike {skill}"));
    }
    let (parent, child) = match skill {
        ECHO => (706, 720),
        WARP => (707, 692),
        _ => return Err(format!("unknown strike {skill}")),
    };
    let row = |id: i32, key: &str| {
        rows.iter()
            .find(|r| int(r, "*ID") == Some(id) && r.get("Missile").is_some_and(|v| v == key))
            .ok_or_else(|| format!("missile {key} does not match {id}"))
    };
    let m = row(parent, missile)?;
    if field(m, "Skill")? != name || int(m, "MissileWeaponVFX") != Some(1) || int(m, "VelLev").unwrap_or(0) != 0 {
        return Err(format!("{name}: unsupported weapon missile"));
    }
    let child_name = field(m, "ExplosionMissile")?;
    let end = row(child, child_name)?;
    if !int(end, "Range").is_some_and(|n| n > 0) {
        return Err(format!("{child_name}: missing range"));
    }
    // A single unit plan describes a resource, never the number of copies made by function 166.
    let flight = cast::missile_unit_plan(read, map, m, skill, name, Creation::Single, 0)?;
    let end = cast::explosion_plan(read, map, rows, child_name, skill, name)?;
    let empty = end.program.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/vfx_empty.particles");
    if empty != (skill == ECHO) {
        return Err(format!("{name}: changed detonation definition"));
    }
    Ok(Projectile { flight, explosion: (!empty).then_some(end) })
}

fn marker<'a>(timeline: &'a Value, kind: &str) -> Option<&'a Value> {
    let mut matching = timeline["animationEvents"].as_array()?.iter().filter(|e| e["type"] == kind);
    let event = matching.next()?;
    let time = event["eventTimestamp"].as_f64()?;
    let duration = timeline["duration"].as_f64()?;
    (matching.next().is_none() && duration > 0. && duration <= f32::MAX as f64 && (0.0..=duration).contains(&time))
        .then_some(event)
}

fn sweep(timelines: &Value, clip: &str) -> Option<(ClipFx, f32)> {
    let e = marker(&timelines["timelines"][clip], "SpawnVFX")?;
    let param =
        |key: &str| e["eventParams"].as_array()?.iter().find(|p| p["parameterName"] == key).map(|p| &p["value"]);
    let (mut effects, duration) = clip_fx(timelines, clip).ok()?;
    if effects.len() != 1
        || e["duration"].as_f64() != Some(-1.)
        || param("attachToEntity")?.as_bool() != Some(true)
        || param("hardKillOnTimeout")?.as_bool() != Some(false)
        || param("attachToDeadBody")?.as_bool() != Some(false)
    {
        return None;
    }
    let fx = effects.pop()?;
    (fx.played() && fx.bone == "root" && fx.translation_offset == [0.; 3] && !fx.program.is_empty())
        .then_some((fx, duration))
}

impl Strikes {
    /// Once per installed catalogue. An absent timeline withholds just that binding.
    pub fn load(read: Read) -> Result<Self, String> {
        let skills = tsv_rows(&read(cast::SKILLS_TXT)?);
        let missiles = tsv_rows(&read(cast::MISSILES_TXT)?);
        let map = json_of(read, cast::MISSILES_JSON)?;
        let skill = |id: u32| {
            if !crate::skill_identity::retail(id) {
                return Err(format!("non-retail Warlock skill {id}"));
            }
            skills
                .iter()
                .find(|s| int(s, "*Id") == Some(id as i32) && s.get("charclass").is_some_and(|v| v == "war"))
                .ok_or_else(|| format!("no Warlock skill {id}"))
        };
        let echo = projectile(read, &map, &missiles, ECHO, skill(ECHO)?)?;
        let warp = projectile(read, &map, &missiles, WARP, skill(WARP)?)?;
        let cleave = skill(CLEAVE)?;
        if field(cleave, "anim")? != "SQ"
            || int(cleave, "seqnum") != Some(24)
            || int(cleave, "cltstfunc") != Some(59)
            || int(cleave, "cltdofunc") != Some(103)
        {
            return Err("unsupported Cleave action".into());
        }
        let graph = json_of(read, GRAPH)?;
        let timelines = json_of(read, TIMELINES)?;
        let modes = tsv_rows(&read(MODES)?);
        let mode = |code: &str| {
            modes
                .iter()
                .position(|m| m.get("Code").is_some_and(|c| c == code))
                .map(|n| n as i64)
                .ok_or_else(|| format!("missing player mode {code}"))
        };
        let (sc, sq) = (mode("SC")?, mode("SQ")?);
        let mut casts = BTreeMap::new();
        let mut sweeps = BTreeMap::new();
        let mut programs = BTreeMap::new();
        for state in graph["states"].as_array().ok_or("missing Warlock states")? {
            let cast = state["modeId"] == sc && state["skillIndex"] == -1 && state["stepIndex"] == 0;
            let cleaving = state["modeId"] == sq && state["skillIndex"] == CLEAVE;
            if !(cast || cleaving) || state["loopCount"] != 1 {
                continue;
            }
            let Some(bindings) = state["animationBindings"].as_object() else { continue };
            for clip in bindings.values().filter_map(Value::as_array).flatten().filter_map(Value::as_str) {
                if cast {
                    if marker(&timelines["timelines"][clip], "AnimationReleasePoint").is_some()
                        && let Ok(release) = cast::clip_release(&timelines, clip)
                        && release.offset == [0.; 3]
                    {
                        casts.insert(clip.to_owned(), release);
                    }
                } else if let Some((fx, duration)) = sweep(&timelines, clip) {
                    let step =
                        state["stepIndex"].as_u64().and_then(|v| u32::try_from(v).ok()).ok_or("missing Cleave step")?;
                    let key = fx.program.to_ascii_lowercase();
                    let plan = clip_plan(CLEAVE, field(cleave, "skill")?, &fx.program, duration);
                    // The preparation window is not the event lifetime.
                    let frames = plan.range_frames;
                    let entry = programs.entry(key).or_insert(plan);
                    entry.range_frames = entry.range_frames.max(frames);
                    if let Some((old, _)) = sweeps.insert(clip.to_owned(), (step, fx))
                        && old != step
                    {
                        return Err(format!("{clip}: ambiguous Cleave step"));
                    }
                }
            }
        }
        if casts.is_empty() || sweeps.is_empty() {
            return Err("missing Warlock strike timelines".into());
        }
        Ok(Self { casts, sweeps, programs: programs.into_values().collect(), echo, warp })
    }

    /// Keep these optional resources separate from the existing caster-only plan.
    pub fn programs(&self) -> impl Iterator<Item = &MissilePlan> {
        self.programs.iter().chain([&self.echo.flight, &self.warp.flight]).chain(self.warp.explosion.iter())
    }

    fn cue(&self, skill: u32, clip: &str) -> Option<Cue<'_>> {
        if !crate::skill_identity::retail(skill) {
            return None;
        }
        match skill {
            ECHO | WARP => Some(Cue::Release {
                point: self.casts.get(clip)?,
                projectile: if skill == ECHO { &self.echo } else { &self.warp },
            }),
            CLEAVE => self.sweeps.get(clip).map(|(step, fx)| Cue::Sweep { step: *step, fx }),
            _ => None,
        }
    }

    /// Arm on one admitted local or remote action start. The caller owns session,
    /// capability, class and assignment checks and discards the track on retirement.
    pub fn begin(&self, others: &Others, owner: u32, skill: u32) -> Option<Track> {
        let actor = others.actor(owner)?;
        let clip = actor.action()?;
        self.cue(skill, clip)?;
        Some(Track { owner, skill, clip: clip.to_owned(), serial: actor.action_serial()?, phase: Phase::Waiting })
    }
}

pub enum Cue<'a> {
    Release { point: &'a Release, projectile: &'a Projectile },
    Sweep { step: u32, fx: &'a ClipFx },
}

impl Cue<'_> {
    pub fn time(&self) -> f32 {
        match self {
            Self::Release { point, .. } => point.time,
            Self::Sweep { fx, .. } => fx.time,
        }
    }
    fn bone(&self) -> &str {
        match self {
            Self::Release { point, .. } => &point.bone,
            Self::Sweep { fx, .. } => &fx.bone,
        }
    }
}

/// A release is delivered once. An attached sweep gets its spawn matrix at the
/// event time and subsequent root matrices at the actual playing clip time.
pub struct Sample<'a> {
    pub owner: u32,
    pub skill: u32,
    pub serial: u64,
    pub cue: Cue<'a>,
    pub start: bool,
    pub clip_time: f32,
    /// An unnamed release bone stays absent. Never substitute the other hand.
    pub bone_world: Option<[f32; 16]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Waiting,
    Following,
    Done,
}

pub struct Track {
    owner: u32,
    skill: u32,
    serial: u64,
    clip: String,
    phase: Phase,
}

impl Track {
    pub fn finished(&self) -> bool {
        self.phase == Phase::Done
    }

    pub fn sample<'a>(&mut self, book: &'a Strikes, others: &Others) -> Option<Sample<'a>> {
        let playing = others
            .actor(self.owner)
            .and_then(|a| Some((a.action_serial()?, a.action()?, a.action_time()?)));
        let owner = self.owner;
        self.advance(book, playing, |clip, t, bone| others.bone_world(owner, clip, t, bone).ok())
    }

    fn advance<'a>(
        &mut self,
        book: &'a Strikes,
        playing: Option<(u64, &str, f32)>,
        world: impl FnOnce(&str, f32, &str) -> Option<[f32; 16]>,
    ) -> Option<Sample<'a>> {
        if self.finished() {
            return None;
        }
        let phase = std::mem::replace(&mut self.phase, Phase::Done);
        let (serial, clip, t) = playing?;
        if self.serial != serial || self.clip != clip || !t.is_finite() || t < 0. {
            return None;
        }
        let cue = book.cue(self.skill, clip)?;
        let start = phase == Phase::Waiting;
        if t < cue.time() {
            if start {
                self.phase = Phase::Waiting;
            }
            return None;
        }
        let bone_world = if cue.bone().is_empty() {
            None
        } else {
            let m = world(clip, if start { cue.time() } else { t }, cue.bone())?;
            if !m.iter().all(|v| v.is_finite()) {
                return None;
            }
            Some(m)
        };
        if matches!(cue, Cue::Sweep { .. }) {
            self.phase = Phase::Following;
        }
        Some(Sample { owner: self.owner, skill: self.skill, serial: self.serial, cue, start, clip_time: t, bone_world })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::equip::{SkillModes, actions};

    fn read(path: &str) -> Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read(path).map_err(|e| format!("{path}: {e}"))
    }

    fn track(skill: u32, clip: &str) -> Track {
        Track { owner: 5, skill, clip: clip.into(), serial: 14, phase: Phase::Waiting }
    }

    #[test]
    fn installed_warlock_strikes_actions_and_clocks() {
        let book = Strikes::load(&read).unwrap();
        let states = json_of(&read, GRAPH).unwrap();
        let modes = tsv_rows(&read(MODES).unwrap());
        let skills = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let overlays = tsv_rows(&read("data/global/excel/overlay.txt").unwrap());
        let skill_modes = SkillModes::from_rows(&skills);
        let timing = crate::attack::ModeTables::read(read).unwrap();
        for skill in [ECHO, WARP, CLEAVE] {
            let row = skills.iter().find(|r| int(r, "*Id") == Some(skill as i32)).unwrap();
            let caster = crate::classfx::class_caster(&read, row, &overlays).unwrap().unwrap();
            assert!(caster.program.ends_with("/vfx_warlock_psychic_cast_1_hex.particles"));
            assert!(!read(&caster.program).unwrap().is_empty());
        }
        assert_eq!((book.casts.len(), book.sweeps.len(), book.programs.len()), (8, 10, 6));
        for (family, bone, first, second) in [
            ("1hs", "R_weapon_attach", 0.26, 0.27),
            ("1ht", "", 0.255, 0.2),
            ("2hs", "", 0.216, 0.216),
            ("2ht", "L_weapon_attach", 0.19, 0.218),
            ("stf", "R_weapon_attach", 0.25, 0.25),
        ] {
            let actions = actions(&states, &modes, &skill_modes, "war", family);
            for id in [ECHO, WARP] {
                let (_, clip) = actions.for_skill(id).unwrap();
                let Some(Cue::Release { point, .. }) = book.cue(id, clip) else { panic!("{clip}") };
                assert_eq!((point.time, point.bone.as_str(), point.offset), (0.3, bone, [0.; 3]));
                let base = timing.spell_timing(7, id, family, Some(0)).unwrap();
                assert_eq!((base.action_ticks, base.cycle_ticks, base.hd_rate), (8, 15, Some(1.)));
                assert!(timing.spell_timing(7, id, family, Some(100)).unwrap().hd_rate.unwrap() > 1.);
            }
            assert_eq!(actions.for_skill(CLEAVE).unwrap().1, format!("{family}_skill4_A1"));
            assert!(timing.spell_timing(7, CLEAVE, family, Some(0)).is_none());
            assert!(timing.skill_attack_timing_at(7, CLEAVE, family, Default::default()).unwrap().source.starts_with("weapon sequence 24"));
            for (variant, at) in [(1, first), (2, second)] {
                let clip = format!("{family}_skill4_A{variant}");
                let Some(Cue::Sweep { step, fx }) = book.cue(CLEAVE, &clip) else { panic!("{clip}") };
                let reversed = family == "1hs" && variant == 2;
                assert_eq!(step, u32::from(reversed));
                let suffix = if reversed { "_left_to_right" } else { "" };
                assert!(
                    fx.program
                        .to_ascii_lowercase()
                        .ends_with(&format!("/vfx_cleavewarlock_{family}{suffix}.particles"))
                );
                assert_eq!((fx.time, fx.duration, fx.bone.as_str()), (at, -1., "root"));
            }
        }
        assert!(book.cue(CLEAVE, "hth_cast").is_none());
        assert!(book.cue(ECHO, "1js_cast").is_none());
        assert!(book.cue(392, "1hs_skill4_A1").is_none());
        assert_eq!(book.programs().count(), 9);
        for p in book.programs() {
            assert!(!read(&p.program).unwrap().is_empty());
        }
        let echo = &book.echo;
        assert_eq!(
            (echo.flight.entity.as_str(), echo.flight.vel, echo.flight.range_frames),
            ("soaringstrike", 24, 20.)
        );
        assert!(echo.explosion.is_none());
        let warp = &book.warp;
        assert_eq!((warp.flight.entity.as_str(), warp.flight.vel, warp.flight.range_frames), ("bladedance", 36, 20.));
        let end = warp.explosion.as_ref().unwrap();
        assert_eq!((end.entity.as_str(), end.range_frames), ("bladedanceexplode", 16.));
    }

    #[test]
    fn installed_warlock_strikes_sample_original_clips_at_their_events() {
        use d2r_assets::gr2::Reader;
        let book = Strikes::load(&read).unwrap();
        let skeleton = read("data/hd/character/player/warlock/skeleton/warlock.skeleton").unwrap();
        let skeleton = d2r_assets::skeleton::read_skeleton(&mut Reader::new(&skeleton).unwrap()).unwrap();
        let bytes = read("data/hd/character/player/warlock/animation/combined.animations").unwrap();
        let mut reader = Reader::new(&bytes).unwrap();
        let casts = book.casts.keys().map(|name| (ECHO, name));
        let sweeps = book.sweeps.keys().map(|name| (CLEAVE, name));
        for (skill, name) in casts.chain(sweeps) {
            let cue = book.cue(skill, name).unwrap();
            let animation = d2r_animation::decode::read_animation(&mut reader, name).unwrap();
            let pose = d2r_animation::pose_original(&skeleton, &animation, cue.time()).unwrap();
            if !cue.bone().is_empty() {
                let bone = skeleton.bones.iter().position(|b| b.name == cue.bone()).unwrap();
                assert!(pose.world[bone].iter().all(|v| v.is_finite()), "{name}");
            }
        }
    }

    #[test]
    fn installed_warlock_strikes_follow_drawn_time_and_cancel_on_replacement() {
        let book = Strikes::load(&read).unwrap();
        let clip = "1hs_skill4_A1";
        let mut sweep = track(CLEAVE, clip);
        let mut matrix = [0.; 16];
        matrix[15] = 1.;
        let before = Some((14, clip, 0.25));
        assert!(sweep.advance(&book, before, |_, _, _| panic!()).is_none());
        let sampled = sweep
            .advance(&book, Some((14, clip, 0.29)), |name, t, bone| {
                assert_eq!((name, t, bone), (clip, 0.26, "root"));
                Some(matrix)
            })
            .unwrap();
        assert!(sampled.start);
        assert_eq!(sampled.bone_world, Some(matrix));
        let next = sweep
            .advance(&book, Some((14, clip, 0.33)), |_, t, _| {
                assert_eq!(t, 0.33);
                Some(matrix)
            })
            .unwrap();
        assert!(!next.start);
        for bad in [None, Some((15, clip, 0.31)), Some((14, "1hs_skill4_A2", 0.31)), Some((14, clip, f32::NAN))] {
            let mut action = track(CLEAVE, clip);
            assert!(action.advance(&book, bad, |_, _, _| panic!()).is_none());
            assert!(action.finished());
        }
        assert!(sweep.advance(&book, Some((14, clip, 0.35)), |_, _, _| None).is_none());
        assert!(sweep.finished());
        for skill in [ECHO, WARP] {
            let mut cast = track(skill, "2ht_cast");
            let now = Some((14, "2ht_cast", 0.3));
            let event = cast
                .advance(&book, now, |_, t, bone| {
                    assert_eq!((t, bone), (0.3, "L_weapon_attach"));
                    Some(matrix)
                })
                .unwrap();
            assert!(event.start && cast.finished());
            assert!(cast.advance(&book, now, |_, _, _| panic!()).is_none());
            let mut unnamed = track(skill, "1ht_cast");
            assert!(
                unnamed.advance(&book, Some((14, "1ht_cast", 0.31)), |_, _, _| panic!()).unwrap().bone_world.is_none()
            );
        }
    }

    #[test]
    fn warlock_strikes_reject_missing_duplicate_or_out_of_clip_events() {
        let mut clip = serde_json::json!({"duration":0.6,"animationEvents":[{"type":"SpawnVFX"}]});
        assert!(marker(&clip, "SpawnVFX").is_none());
        clip["animationEvents"][0]["eventTimestamp"] = 0.7.into();
        assert!(marker(&clip, "SpawnVFX").is_none());
        clip["animationEvents"][0]["eventTimestamp"] = 0.26.into();
        let duplicate = clip["animationEvents"][0].clone();
        clip["animationEvents"].as_array_mut().unwrap().push(duplicate);
        assert!(marker(&clip, "SpawnVFX").is_none());
    }
}
