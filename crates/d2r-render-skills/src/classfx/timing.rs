//! Installed legacy action markers for class state effects without an HD release event.

use super::{class_skill_rows, BTreeMap, Read, PLAYERCLASS_TXT};
use crate::map_particles::cast::{tsv_rows, Release};
use crate::map_particles::castapi::diabskills::{read_animdata, event_tick, ClipAnimData, ANIMDATA};
use crate::map_particles::diablo::CLASSIC_HZ;
use std::sync::Mutex;

const PLRTYPE: &str = "data/global/excel/plrtype.txt";

struct StateAction {
    release: Release,
    source: String,
}

static ACTIONS: Mutex<BTreeMap<u32, StateAction>> = Mutex::new(BTreeMap::new());
/// druid: the installed AnimData and the Druid's plrtype token, for the action tag of any Druid cast clip.
static DRUID: Mutex<Option<(std::sync::Arc<Vec<u8>>, String)>> = Mutex::new(None);
/// The installed AnimData and every class's plrtype token (class code -> token), for the SC action of a
/// class cast clip in any weapon stance ([`sc_action`]).
static CLASS_SC: Mutex<Option<(std::sync::Arc<Vec<u8>>, BTreeMap<String, String>)>> = Mutex::new(None);

/// The legacy action of the class's cast clip `<stance>_cast` (AnimData `<token>SC<STANCE>`, a single
/// action tag), for a client do function that runs at the action frame (Grim Ward, client do 41).
pub(super) fn sc_action(class: &str, clip: &str, clip_s: f32) -> Option<(Release, String)> {
    let stance = clip.strip_suffix("_cast")?;
    let (bytes, tokens) = CLASS_SC.lock().ok()?.clone()?;
    let cof = format!("{}SC{}", tokens.get(class)?, stance.to_ascii_uppercase());
    let record = read_animdata(&bytes, &cof).ok()?;
    let action = action_from_cof(&cof, &record)?;
    (action.release.time <= clip_s).then_some((action.release, action.source))
}

/// The legacy action of a class clip `<stance><suffix>` in AnimData mode `mode`
/// (`<token><mode><STANCE>`, a single action tag), e.g. Charged Strike's client do on `1ht_attack1` (`AMA11HT`).
pub(super) fn mode_action(class: &str, mode: &str, suffix: &str, clip: &str, clip_s: f32) -> Option<(Release, String)> {
    let stance = clip.strip_suffix(suffix)?;
    let (bytes, tokens) = CLASS_SC.lock().ok()?.clone()?;
    let cof = format!("{}{mode}{}", tokens.get(class)?, stance.to_ascii_uppercase());
    let record = read_animdata(&bytes, &cof).ok()?;
    let action = action_from_cof(&cof, &record)?;
    (action.release.time <= clip_s).then_some((action.release, action.source))
}

pub(super) fn paladin_sc_actions(animdata: &[u8]) -> BTreeMap<String, (String, u32)> {
    ["hth", "1hs", "1ht", "2ht", "2hs", "stf", "bow", "xbw"].into_iter().filter_map(|stance| {
        let cof = format!("PASC{}", stance.to_ascii_uppercase());
        let record = read_animdata(animdata, &cof).ok()?;
        let mut tags = record.events.iter().filter(|&&(frame, flag)| frame < record.frames && matches!(flag, 1 | 2));
        let &(frame, _) = tags.next()?;
        let tick = event_tick(frame, record.speed)?;
        tags.next().is_none().then(|| (format!("{stance}_cast"), (cof, tick)))
    }).collect()
}

pub(super) fn paladin_sc_release(actions: &BTreeMap<String, (String, u32)>, clip: &str, duration: f32) -> Option<(Release, String)> {
    let (cof, tick) = actions.get(clip)?;
    let time = *tick as f32 / CLASSIC_HZ;
    (time <= duration).then(|| (Release { time, bone: String::new(), offset: [0.; 3] },
        format!("installed {cof} action tick {tick} ({time:.3} s)")))
}

fn action_from_cof(cof: &str, record: &ClipAnimData) -> Option<StateAction> {
    let mut events = record.events.iter().filter(|&&(frame, flag)| frame < record.frames && matches!(flag, 1 | 2));
    let &(frame, flag) = events.next()?;
    if events.next().is_some() {
        return None;
    }
    let tick = event_tick(frame, record.speed)?;
    let time = tick as f32 / CLASSIC_HZ;
    Some(StateAction {
        release: Release { time, bone: String::new(), offset: [0.; 3] },
        source: format!("AnimData {cof} action frame {frame} flag {flag}, game tick {tick} ({time:.3} s); alignment to the HD pose is unverified"),
    })
}

pub(super) fn load(read: Read, skills: &[BTreeMap<String, String>]) {
    let classes = read(PLAYERCLASS_TXT).map(|b| tsv_rows(&b)).unwrap_or_default();
    let player_types = read(PLRTYPE).map(|b| tsv_rows(&b)).unwrap_or_default();
    let animdata = read(ANIMDATA);
    let mut actions = BTreeMap::new();
    if let (Ok(bytes), Some(token)) = (&animdata, player_types.iter().find(|row| row.get("Name").is_some_and(|n| n == "Druid")).and_then(|row| row.get("Token")).filter(|t| t.len() == 2)) {
        if let Ok(mut g) = DRUID.lock() {
            *g = Some((std::sync::Arc::new(bytes.clone()), token.clone()));
        }
    }
    if let Ok(bytes) = &animdata {
        let tokens: BTreeMap<String, String> = classes.iter().filter_map(|class| {
            let (name, code) = (class.get("Player Class")?, class.get("Code").filter(|c| !c.is_empty())?);
            let token = player_types.iter().find(|row| row.get("Name") == Some(name)).and_then(|row| row.get("Token")).filter(|t| t.len() == 2)?;
            Some((code.clone(), token.clone()))
        }).collect();
        if let Ok(mut g) = CLASS_SC.lock() {
            *g = Some((std::sync::Arc::new(bytes.clone()), tokens));
        }
    }
    if let Ok(bytes) = animdata {
        for class in &classes {
            let Some(name) = class.get("Player Class") else { continue };
            let Some(code) = class.get("Code").filter(|code| !code.is_empty() && *code != "sor") else { continue };
            let Some(token) = player_types.iter().find(|row| row.get("Name") == Some(name)).and_then(|row| row.get("Token")).filter(|token| token.len() == 2) else { continue };
            let cof = format!("{token}SCHTH");
            let Some(action) = read_animdata(&bytes, &cof).ok().and_then(|record| action_from_cof(&cof, &record)) else { continue };
            for (id, _, _) in class_skill_rows(skills).into_iter().filter(|(_, class, _)| class == code) {
                if skills.iter().any(|row| super::int(row, "*Id") == Some(id as i32) && row.get("anim").is_some_and(|mode| mode == "SC")) {
                    actions.insert(id, StateAction { release: action.release.clone(), source: action.source.clone() });
                }
            }
        }
    }
    if let Ok(mut installed) = ACTIONS.lock() {
        *installed = actions;
    }
}

/// State effects attach to a caster or target root. They do not need a guessed release bone.
/// Accept any equipped weapon stance `<stance>_cast` (`1hs_cast`, `stf_cast`, etc.) via AnimData
/// `<token>SC<STANCE>`, falling back to the stored `hth_cast` action when the stance COF is absent.
pub(super) fn for_state(skill: u32, clip: &str, clip_s: f32) -> Option<(Release, String)> {
    let stance = clip.strip_suffix("_cast")?;
    let actions = ACTIONS.lock().ok()?;
    let action = actions.get(&skill)?;
    if stance != "hth"
        && let Some((bytes, tokens)) = CLASS_SC.lock().ok().and_then(|g| g.clone())
        && let Some(token) = action.source.strip_prefix("AnimData ").and_then(|s| s.get(..2))
        && tokens.values().any(|t| t == token)
    {
        let cof = format!("{token}SC{}", stance.to_ascii_uppercase());
        if let Some(st_action) = read_animdata(&bytes, &cof).ok().and_then(|record| action_from_cof(&cof, &record))
            && st_action.release.time <= clip_s
        {
            return Some((st_action.release, st_action.source));
        }
    }
    (action.release.time <= clip_s).then(|| (action.release.clone(), action.source.clone()))
}

/// druid: the legacy action tag of a Druid cast clip without an HD release event. A human clip
/// `<stance>_<mode>` reads AnimData `<plrtype token><mode code><STANCE>` (falling back to `HTH`, single action tag,
/// as [`for_state`]); a wereform `cast` clip falls back to `<token>SCHTH`; the Werewolf / Werebear toggles
/// (cltstfunc 45, overlay at the skill start, SOURCE) start at the cast start.
pub(super) fn druid_action(skill: u32, clip: &str, clip_s: f32) -> Option<(Release, String)> {
    if crate::skill_identity::retail(skill) && matches!(skill, 223 | 228) {
        return Some((Release { time: 0.0, bone: String::new(), offset: [0.; 3] }, format!("{clip}: cltstfunc 45 toggle overlay at the skill start (redivivus SkillsDru.cpp, legacy code reconstruction); no release tag needed")));
    }
    let (stance, suffix) = match clip.split_once('_') {
        Some((s, m)) => (s, m),
        None => ("hth", clip),
    };
    let mode = match suffix {
        "cast" => "SC",
        "skill1" => "S1",
        "skill2" => "S2",
        "skill3" => "S3",
        "skill4" => "S4",
        "attack1" => "A1",
        "attack2" => "A2",
        _ => return None,
    };
    let (bytes, token) = DRUID.lock().ok()?.clone()?;
    let cof = format!("{token}{mode}{}", stance.to_ascii_uppercase());
    let action = read_animdata(&bytes, &cof)
        .ok()
        .and_then(|record| action_from_cof(&cof, &record))
        .or_else(|| {
            let fallback = format!("{token}{mode}HTH");
            read_animdata(&bytes, &fallback).ok().and_then(|record| action_from_cof(&fallback, &record))
        })?;
    (action.release.time <= clip_s).then_some((action.release, action.source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_timing_uses_a_single_legacy_action_tag() {
        let mut record = ClipAnimData { frames: 20, speed: 208, events: vec![(2, 3), (9, 1)] };
        let action = action_from_cof("ZZSCHTH", &record).unwrap();
        assert_eq!(action.release.time, 12. / 25.);
        assert!(action.release.bone.is_empty());
        record.events.push((11, 2));
        assert!(action_from_cof("ZZSCHTH", &record).is_none());
    }
}
