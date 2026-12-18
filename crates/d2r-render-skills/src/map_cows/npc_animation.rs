//! Original mode clips for NPCs and selected hirelings, bound through the actor's state machine.

use std::collections::BTreeMap;

use d2r_animation::Animation;
use d2r_assets::gr2::Reader;
use serde_json::Value;

// stationary town NPCs (act2vendor1/2, malachai, tyrael1..3, izualghost) have `neutral` and no `walk` clip.
// `walk` is still loaded optionally whenever present in `modes`.
const LOCOMOTION: [&str; 1] = ["neutral"];
const JAB_STATE: &str = "data/hd/character/enemy/act2hire/act2hire_state_machine.json";
const JAB_FILE: &str = "data/hd/character/npc/act2guard1/animation/sequence.animation";
const AMAZON_STATE: &str = "data/hd/character/player/amazon/amazon_state_machine.json";
const ASSASSIN_STATE: &str = "data/hd/character/player/assassin/assassin_state_machine.json";
/// Load Decoy (`dopplezon`) and Valkyrie (`valkyrie`) through their state machines in
/// connected play (`D2R_AMAZON_SUMMONS=0` off).
pub const AMAZON_SUMMONS_ENV: &str = "D2R_AMAZON_SUMMONS";

fn amazon_summons_on() -> bool {
    std::env::var(AMAZON_SUMMONS_ENV).map_or(true, |v| v.trim() != "0")
}

/// State-machine kinds verified for the connected hireling and Amazon summon body paths. Both Act V rows
/// resolve the same entity, with separate installed MonStats2 BaseW stances.
pub(super) fn hireling_modes(
    monstats: &str,
    entity_path: &str,
    installed: impl FnOnce() -> Option<(u16, Option<String>)>,
) -> Result<Option<(&'static str, u16)>, String> {
    let (path, stance) = match monstats {
        "roguehire" => ("data/hd/character/enemy/roguehire.json", "hth"),
        "act2hire" => ("data/hd/character/enemy/act2hire.json", "hth"),
        "act5hire1" => ("data/hd/character/enemy/act5hire1.json", "1hs"),
        "act5hire2" => ("data/hd/character/enemy/act5hire1.json", "2hs"),
        "dopplezon" if amazon_summons_on() => ("data/hd/character/enemy/dopplezon.json", "hth"),
        "valkyrie" if amazon_summons_on() => ("data/hd/character/enemy/valkyrie.json", "hth"),
        // Assassin Shadows (`states.txt` `shadowwarrior` row 119: `transform=1, disguise=1, gfxtype=2, gfxclass=6`)
        // share all 167 bones with `player/assassin` while their local `combined.animations` only packs `hth_death`/`hth_dead`.
        "shadowwarrior" => ("data/hd/character/enemy/shadowwarrior.json", "hth"),
        "shadowmaster" => ("data/hd/character/enemy/shadowmaster.json", "hth"),
        _ => return Ok(None),
    };
    if entity_path != path {
        return Err(format!("{monstats}: expected hireling entity {path}, got {entity_path}"));
    }
    let (flags, base_w) = installed().ok_or_else(|| format!("{monstats}: installed hireling mode flags unavailable"))?;
    if base_w.as_deref() != Some(stance) {
        return Err(format!("{monstats}: expected installed hireling BaseW {stance}, got {base_w:?}"));
    }
    Ok(Some((stance, flags)))
}

/// The connected world requests classic mode names. State bindings may point to a different
/// authored clip or archive. In particular, rogue1 locomotion comes from the Navi archive.
pub(super) fn load(
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    state_path: &str,
) -> Result<Vec<(String, Animation)>, String> {
    load_with_flags(read, state_path, true)
}

/// Stationary town/quest NPCs (e.g. `tyrael2`, `tyrael3`, `malachai`/Hadriel,
/// `act2vendor1/2`, `izualghost`) have `monstats2.txt` `mWL = 0` and ship no `walk` clip in
/// `combined.animations`. When `walk_required` is false, only `neutral` is required (`walk`
/// still loads optionally if present; `drawn_mode` falls back `Walk -> Neutral`).
pub(super) fn load_with_flags(
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    state_path: &str,
    walk_required: bool,
) -> Result<Vec<(String, Animation)>, String> {
    let required: &[&str] = if walk_required { &LOCOMOTION } else { &["neutral"] };
    load_modes(read, state_path, None, required)
}

/// Load combat/summon actors whose `combined.animations` uses player-skeleton stance
/// prefixes (`colbarbwhirl`/`colbarbfrenzy`/`colbarbthrow` = the 3 Arreat Summit Ancients, plus `valkyrie`,
/// `dopplezon`, `shadowwarrior`, `shadowmaster`) directly through their installed `*_state_machine.json` and
/// `monstats2.txt` `BaseW` stance (falling back to `"hth"` / `"1hs"` / `"2hs"` / unambiguous binding).
pub(super) fn load_enemy_with_stance_fallback(
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    state_path: &str,
    skeleton_path: &str,
    monstats: &str,
    base_w: Option<&str>,
) -> Result<Vec<(String, Animation)>, String> {
    if let Some(stance) = base_w.filter(|s| !s.is_empty())
        && let Ok(clips) = load_modes(read, state_path, Some(stance), &["neutral"])
    {
        return Ok(clips);
    }
    if let Ok(clips) = load_modes(read, state_path, None, &["neutral"]) {
        return Ok(clips);
    }
    let mut last_err = String::new();
    for stance in ["1hs", "2hs", "1ht", "2ht", "spe", "ht1", "ht2", "hth"] {
        match load_modes(read, state_path, Some(stance), &["neutral"]) {
            Ok(clips) => return Ok(clips),
            Err(e) => last_err = e,
        }
    }
    // Player-clone summons (`valkyrie` -> Amazon `2ht_*`, `shadowwarrior`/`shadowmaster` -> Assassin `hth_*`):
    // their enemy archive ships only `death`/`dead`; combat/locomotion clips live in the class archive.
    let player_bundle = if let Some(parent) = d2r_assets::actor::skeleton_parent_dir(skeleton_path)
        && parent.starts_with("data/hd/character/player/")
    {
        Some((format!("{parent}/animation/combined.animations"), if monstats == "valkyrie" { "2ht" } else { "hth" }))
    } else if matches!(monstats, "shadowwarrior" | "shadowmaster") {
        Some(("data/hd/character/player/assassin/animation/combined.animations".to_string(), "hth"))
    } else {
        None
    };
    if let Some((archive, stance)) = player_bundle
        && let Ok(bytes) = read(&archive)
        && let Ok(mut reader) = Reader::new(&bytes)
    {
        let mut loaded = Vec::new();
        for mode in super::COW_CLIPS.into_iter().chain(["block", "cast", "skill2"]) {
            let key = match mode {
                "death" | "dead" => format!("hth_{mode}"),
                _ => format!("{stance}_{mode}"),
            };
            if let Ok(anim) = d2r_animation::decode::read_animation(&mut reader, &key)
                && anim.duration.is_finite()
                && anim.duration > 0.0
            {
                loaded.push((mode.to_owned(), anim));
            }
        }
        if loaded.iter().any(|(m, _)| m == "neutral") {
            return Ok(loaded);
        }
    }
    Err(last_err)
}

pub(super) fn load_hireling(
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    monstats: &str,
    state_path: &str,
    stance: &str,
    flags: u16,
) -> Result<Vec<(String, Animation)>, String> {
    let mut required: Vec<_> = (0..16).filter(|row| flags & (1 << row) != 0)
        .filter_map(crate::map_external_units::mode_from_monmode)
        .map(|mode| mode.clip())
        .filter(|&mode| mode != "sequence")
        .collect();
    if !LOCOMOTION.iter().all(|mode| required.contains(mode)) {
        return Err(format!("{state_path}: installed hireling neutral and walk modes required"));
    }
    if monstats == "act2hire" {
        if state_path != JAB_STATE || stance != "hth" || flags & (1 << 14) == 0 {
            return Err(format!("{state_path}: installed Act II Jab requires {JAB_STATE}, BaseW hth and mSQ"));
        }
        required.push("sequence");
    }
    if monstats == "dopplezon" {
        // Installed dopplezon_state_machine.json leaves State_Dead and State_Knockback unbound (death/gethit play).
        required.retain(|&mode| !matches!(mode, "dead" | "knockback"));
    }
    // Valkyrie's `states.txt` disguise (`transform=1, disguise=1, gfxtype=2, gfxclass=0`) uses the
    // Amazon player skeleton and 2ht spear clips (`companions.rs`); `valkyrie/animation/combined.animations`
    // only packs `death` / `dead`, so fall back to `amazon_state_machine.json` (`2ht`, `hth` for death/dead).
    // Assassin Shadows (`shadowwarrior` / `shadowmaster`, `gfxtype=2, gfxclass=6`) use `assassin_state_machine.json`.
    let fallback = match monstats {
        "valkyrie" => Some((AMAZON_STATE, "2ht")),
        "shadowwarrior" | "shadowmaster" => Some((ASSASSIN_STATE, "hth")),
        _ => None,
    };
    if matches!(monstats, "shadowwarrior" | "shadowmaster") {
        // Assassin HTH state machine has no skill2/skill3/skill4/sequence bindings; keep core combat/locomotion required.
        required.retain(|&mode| matches!(mode, "neutral" | "walk" | "run" | "attack1" | "gethit" | "death" | "dead" | "knockback" | "cast"));
    }
    let rule = match monstats {
        "roguehire" | "act2hire" | "act5hire1" | "act5hire2" => StanceRule::Strict(stance),
        _ => StanceRule::Prefer(stance),
    };
    load_modes_with_fallback(read, state_path, rule, &required, fallback)
}

/// state-machine clip loader for enemy actors whose clips are bound through their `state_machine_filename`
/// rather than bare mode names in a single local `combined.animations` (e.g. `baalcrabstairs`, `colbarbfrenzy`,
/// `colbarbthrow`, `colbarbwhirl`). Requires `"neutral"` and loads all other declared modes when available.
pub(super) fn load_enemy_state_machine(
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    state_path: &str,
    stance: Option<&str>,
) -> Result<Vec<(String, Animation)>, String> {
    let rule = stance.map_or(StanceRule::TownNpc, StanceRule::Prefer);
    load_modes_with_fallback(read, state_path, rule, &["neutral"], None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StanceRule<'a> {
    /// Town NPCs: `hth` or one unambiguous clip binding across all weapon classes.
    TownNpc,
    /// Classic split hirelings: require the declared base stance (Act V `death`/`dead` map to `hth`),
    /// never switching to another weapon class when the declared stance key is absent.
    Strict(&'a str),
    /// Summons and enemy state machines: prefer the declared stance (Act V `death`/`dead` map to `hth`),
    /// falling back to `hth` or one unambiguous clip binding.
    Prefer(&'a str),
}

fn load_modes(
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    state_path: &str,
    hireling_stance: Option<&str>,
    required: &[&str],
) -> Result<Vec<(String, Animation)>, String> {
    let rule = hireling_stance.map_or(StanceRule::TownNpc, StanceRule::Prefer);
    load_modes_with_fallback(read, state_path, rule, required, None)
}

fn load_modes_with_fallback(
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    state_path: &str,
    stance_rule: StanceRule<'_>,
    required: &[&str],
    fallback: Option<(&str, &str)>,
) -> Result<Vec<(String, Animation)>, String> {
    if state_path.is_empty() {
        return Err("actor entity has no state machine".into());
    }
    let state = read_state(read, state_path)?;
    let fallback_state: Option<(Value, &str)> = match fallback {
        Some((path, stance)) => Some((read_state(read, path)?, stance)),
        None => None,
    };
    let mut loaded = Vec::new();
    let mut modes: Vec<_> = super::COW_CLIPS.into_iter().chain(["block", "cast", "skill2"]).collect();
    for &mode in required {
        if !modes.contains(&mode) {
            modes.push(mode);
        }
    }
    let mut archives = ClipArchives::default();
    for mode in modes {
        let mut try_load = |st: &Value, rule: StanceRule<'_>| -> Result<Animation, String> {
            let (archive, key) = source_clip(st, mode, rule)?;
            archives.decode(read, &archive, key, mode == "sequence")
        };
        let clip = try_load(&state, stance_rule).or_else(|primary_err| {
            if let Some((fb_state, fb_stance)) = &fallback_state {
                let fb_s = if matches!(mode, "death" | "dead") { "hth" } else { *fb_stance };
                try_load(fb_state, StanceRule::Prefer(fb_s)).map_err(|fb_err| format!("{primary_err}; fallback: {fb_err}"))
            } else {
                Err(primary_err)
            }
        });
        match clip {
            Ok(animation) => loaded.push((mode.to_owned(), animation)),
            Err(error) if required.contains(&mode) => {
                return Err(format!("{state_path}: {mode}: {error}"));
            }
            Err(_) => {} // A declared optional mode may have no installed animation.
        }
    }
    Ok(loaded)
}

/// Classic split hirelings require the declared base stance, with the installed Act V death/dead
/// states shared through HTH. Enemy state machines prefer the declared stance before falling back
/// to HTH or an unambiguous binding. Town NPCs keep the HTH or unambiguous-binding rule.
fn source_clip<'a>(state: &'a Value, mode: &str, stance_rule: StanceRule<'_>) -> Result<(String, &'a str), String> {
    let bind = if mode == "sequence" {
        jab_binding(state)?
    } else {
        let row = state["states"].as_array().into_iter().flatten().find(|row| {
            let matches_key = |name: &str| {
                name.eq_ignore_ascii_case(mode) || (mode == "gethit" && name.eq_ignore_ascii_case("hit"))
            };
            row["name"]
                .as_str()
                .and_then(|name| name.strip_prefix("State_"))
                .is_some_and(matches_key)
                || row["_name"].as_str().is_some_and(matches_key)
        });
        let bindings = row.and_then(|row| row["animationBindings"].as_object())
            .ok_or("no state animation bindings")?;
        match stance_rule {
            StanceRule::Strict(stance) => {
                let stance = match (stance, mode) {
                    ("1hs" | "2hs", "death" | "dead") => "hth",
                    _ => stance,
                };
                bindings.get(stance).and_then(first_clip)
            }
            StanceRule::Prefer(stance) => {
                let stance = match (stance, mode) {
                    ("1hs" | "2hs", "death" | "dead") => "hth",
                    _ => stance,
                };
                choose_binding(bindings, Some(stance))
            }
            StanceRule::TownNpc => choose_binding(bindings, None),
        }
        .ok_or("no unambiguous clip binding")?
    };
    let file = animation_file(state, bind)?;
    if mode == "sequence" && file != JAB_FILE {
        return Err(format!("expected installed Jab animation {JAB_FILE}, got {file}"));
    }
    archive_key(file)
}

/// The state machine json at `path`.
pub(super) fn read_state(read: &dyn Fn(&str) -> Result<Vec<u8>, String>, path: &str) -> Result<Value, String> {
    serde_json::from_slice(&read(path)?).map_err(|error| format!("{path}: {error}"))
}

/// The first clip of a state's binding for `stance`, else its `hth` binding, else the one clip every binding agrees on.
pub(super) fn choose_binding<'a>(bindings: &'a serde_json::Map<String, Value>, stance: Option<&str>) -> Option<&'a str> {
    stance.and_then(|st| bindings.get(st)).and_then(first_clip).or_else(|| {
        bindings.get("hth").and_then(first_clip).or_else(|| {
            let mut names = bindings.values().filter_map(first_clip);
            let first = names.next()?;
            names.all(|name| name == first).then_some(first)
        })
    })
}

/// The `.animation` file of the declared `AnimationItem` named `bind` (one declaration only).
pub(super) fn animation_file<'a>(state: &'a Value, bind: &str) -> Result<&'a str, String> {
    let mut items = state["animations"].as_array().into_iter().flatten()
        .filter(|item| item["name"].as_str() == Some(bind));
    let file = items.next().and_then(|item| item["filename"].as_str()).ok_or("clip is not declared")?;
    if items.next().is_some() {
        return Err("ambiguous clip declaration".into());
    }
    Ok(file)
}

/// (`<dir>/combined.animations`, clip key) of an `<dir>/<key>.animation` file.
pub(super) fn archive_key(file: &str) -> Result<(String, &str), String> {
    let (parent, name) = file.rsplit_once('/').ok_or("clip filename has no directory")?;
    let key = name.strip_suffix(".animation").ok_or("invalid clip filename")?;
    Ok((format!("{parent}/combined.animations"), key))
}

/// The clip bound to engine mode row `mode_id` (monmode order, state `modeId`) as (bound clip name, archive, key).
/// The state is the mode's base state (`skillIndex` < 0, step 0); a mode with no state, no binding or no declared clip is an Err.
pub(super) fn mode_clip<'a>(state: &'a Value, mode_id: u8, stance: Option<&str>) -> Result<(&'a str, String, &'a str), String> {
    let row = state["states"].as_array().into_iter().flatten().find(|row| {
        row["modeId"].as_u64() == Some(u64::from(mode_id))
            && row["skillIndex"].as_i64().is_none_or(|skill| skill < 0)
            && row["stepIndex"].as_i64().is_none_or(|step| step == 0)
    }).ok_or("no state for the mode")?;
    let bindings = row["animationBindings"].as_object().ok_or("no state animation bindings")?;
    let bind = choose_binding(bindings, stance).ok_or("no unambiguous clip binding")?;
    let (archive, key) = archive_key(animation_file(state, bind)?)?;
    Ok((bind, archive, key))
}

/// Raw `combined.animations` bytes read once per archive and clips decoded from them.
#[derive(Default)]
pub(super) struct ClipArchives {
    raw: BTreeMap<String, Result<Vec<u8>, String>>,
}

impl ClipArchives {
    /// The clip `key` of `archive` (`unique`: the archive must declare it exactly once); a finite, positive duration is required.
    pub(super) fn decode(
        &mut self,
        read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
        archive: &str,
        key: &str,
        unique: bool,
    ) -> Result<Animation, String> {
        let bytes = self.raw.entry(archive.to_owned()).or_insert_with(|| read(archive));
        let bytes = bytes.as_ref().map_err(Clone::clone)?;
        let mut reader = Reader::new(bytes).map_err(|error| format!("{archive}: {error}"))?;
        if unique {
            let names = d2r_animation::decode::animation_names(&mut reader)
                .map_err(|error| format!("{archive}: {error}"))?;
            if names.iter().filter(|name| name.as_str() == key).count() != 1 {
                return Err(format!("{archive}: expected one Jab clip named {key}"));
            }
        }
        let animation = d2r_animation::decode::read_animation(&mut reader, key)
            .map_err(|error| format!("{archive} [{key}]: {error}"))?;
        if !animation.duration.is_finite() || animation.duration <= 0. {
            return Err(format!("{archive} [{key}]: invalid duration"));
        }
        Ok(animation)
    }
}

/// The (skill, step 0) states of an installed state machine (`sq_state`) as (skill, bound clip name,
/// archive path, archive key). The binding is chosen as for a mode: `stance`, then `hth`, then one unambiguous
/// binding (`choose_binding`). States without a usable binding or declaration are left out. A skill with two step-0
/// states keeps the first one (which one D2R keys is UNRESOLVED; none is installed, census 2026-12-10).
pub(super) fn skill_clips(state: &Value, stance: Option<&str>) -> Vec<(u16, String, String, String)> {
    let mut out: Vec<(u16, String, String, String)> = Vec::new();
    for row in state["states"].as_array().into_iter().flatten() {
        let (Some(skill), Some(0)) = (row["skillIndex"].as_i64(), row["stepIndex"].as_i64()) else { continue };
        let Ok(skill) = u16::try_from(skill) else { continue };
        if out.iter().any(|(s, ..)| *s == skill) {
            continue;
        }
        let Some(bindings) = row["animationBindings"].as_object() else { continue };
        let Some(bind) = choose_binding(bindings, stance) else { continue };
        let Ok((archive, key)) = animation_file(state, bind).and_then(archive_key) else { continue };
        out.push((skill, bind.to_owned(), archive, key.to_owned()));
    }
    out
}

fn jab_binding(state: &Value) -> Result<&'static str, String> {
    let mut states = state["states"].as_array().into_iter().flatten()
        .filter(|row| row["modeId"] == 14 && row["skillIndex"] == 10 && row["stepIndex"] == 0);
    let row = states.next().ok_or("missing Jab sequence state")?;
    if states.next().is_some() {
        return Err("ambiguous Jab sequence state".into());
    }
    let binding = row["animationBindings"]["hth"].as_array().map(Vec::as_slice);
    if row["loopCount"] != 1 || !matches!(binding, Some([clip]) if clip == "sequence") {
        return Err("expected one-shot HTH Jab bound only to sequence".into());
    }
    Ok("sequence")
}

fn first_clip(binding: &Value) -> Option<&str> {
    binding.as_array()?.first()?.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sq_skill_states_resolve_their_bound_clip() {
        let state = serde_json::json!({
            "states": [
                {"name": "State_Neutral", "modeId": 1, "skillIndex": -1, "stepIndex": 0, "animationBindings": {"hth": ["neutral"]}},
                {"name": "State_Res", "modeId": 14, "skillIndex": 181, "stepIndex": 0, "animationBindings": {"hth": ["attack2"]}},
                {"name": "State_Res2", "modeId": 14, "skillIndex": 181, "stepIndex": 0, "animationBindings": {"hth": ["cast"]}},
                {"name": "State_Step1", "modeId": 14, "skillIndex": 10, "stepIndex": 1, "animationBindings": {"hth": ["jab"]}},
                {"name": "State_Jab", "modeId": 14, "skillIndex": 10, "stepIndex": 0, "animationBindings": {"1hs": ["jab"], "hth": ["neutral"]}},
                {"name": "State_Gone", "modeId": 14, "skillIndex": 9, "stepIndex": 0, "animationBindings": {"hth": ["undeclared"]}}
            ],
            "animations": [
                {"name": "neutral", "filename": "data/hd/character/enemy/k/animation/neutral.animation"},
                {"name": "attack2", "filename": "data/hd/character/enemy/k/animation/attack2.animation"},
                {"name": "jab", "filename": "data/hd/character/enemy/k/animation/k_jab.animation"}
            ]
        });
        let got = skill_clips(&state, None);
        let dir = "data/hd/character/enemy/k/animation/combined.animations";
        assert_eq!(got, [
            (181, "attack2".to_string(), dir.to_string(), "attack2".to_string()),
            (10, "neutral".to_string(), dir.to_string(), "neutral".to_string()),
        ], "the first step-0 state per skill; step 1 and undeclared clips left out");
        let got = skill_clips(&state, Some("1hs"));
        assert_eq!(got[1], (10, "jab".to_string(), dir.to_string(), "k_jab".to_string()), "the stance binding first");
    }

    #[test]
    fn hireling_jab_requires_the_exact_one_shot_binding() {
        let valid = serde_json::json!({
            "states": [{"modeId": 14, "skillIndex": 10, "stepIndex": 0, "loopCount": 1,
                "animationBindings": {"hth": ["sequence"]}}],
            "animations": [{"name": "sequence", "filename": JAB_FILE}]
        });
        assert_eq!(source_clip(&valid, "sequence", StanceRule::Strict("hth")).unwrap(),
            ("data/hd/character/npc/act2guard1/animation/combined.animations".into(), "sequence"));
        let check = |field: &str, value: Value, why: &str| {
            let mut state = valid.clone();
            state[field] = value;
            assert!(source_clip(&state, "sequence", StanceRule::Strict("hth")).unwrap_err().contains(why));
        };
        let row = &valid["states"][0];
        check("states", serde_json::json!([]), "missing Jab sequence");
        check("states", serde_json::json!([row, row]), "ambiguous Jab sequence");
        let mut looping = row.clone();
        looping["loopCount"] = 0.into();
        check("states", serde_json::json!([looping]), "one-shot HTH Jab");
        let mut multiple = row.clone();
        multiple["animationBindings"]["hth"] = serde_json::json!(["sequence", "neutral"]);
        check("states", serde_json::json!([multiple]), "one-shot HTH Jab");
        let item = &valid["animations"][0];
        check("animations", serde_json::json!([]), "clip is not declared");
        check("animations", serde_json::json!([item, item]), "ambiguous clip");
        check("animations", serde_json::json!([{"name":"sequence", "filename":"other/sequence.animation"}]), "expected installed Jab animation");
    }

    #[test]
    fn original_mode_binding_names_the_other_actor_archive() {
        let state = serde_json::json!({
            "states": [{"name": "State_Neutral", "animationBindings": {"hth": ["neutral001"]}}],
            "animations": [{"name": "neutral001", "filename": "data/hd/character/npc/navi/animation/neutral.animation"}]
        });
        assert_eq!(source_clip(&state, "neutral", StanceRule::TownNpc).unwrap(),
            ("data/hd/character/npc/navi/animation/combined.animations".into(), "neutral"));
        assert!(source_clip(&state, "walk", StanceRule::TownNpc).is_err());
        let state_bytes = serde_json::to_vec(&state).unwrap();
        let read = |path: &str| if path == "rogue1_state_machine.json" {
            Ok(state_bytes.clone())
        } else {
            Err(format!("missing {path}"))
        };
        assert!(load(&read, "rogue1_state_machine.json").unwrap_err().contains("navi/animation/combined.animations"));
    }

    #[test]
    fn stationary_npc_loads_without_walk_clip() {
        // Stationary NPCs (mWL = 0: tyrael2, malachai, act2vendor1/2, izualghost) require only neutral.
        let state = serde_json::json!({
            "states": [{"name": "State_Neutral", "animationBindings": {"hth": ["neutral"]}}],
            "animations": [{"name": "neutral", "filename": "data/hd/character/npc/tyrael1/animation/neutral.animation"}]
        });
        let state_bytes = serde_json::to_vec(&state).unwrap();
        let read = |path: &str| if path == "tyrael1_state_machine.json" {
            Ok(state_bytes.clone())
        } else {
            Err(format!("missing {path}"))
        };
        let err_walk_req = load_with_flags(&read, "tyrael1_state_machine.json", true).unwrap_err();
        assert!(err_walk_req.contains("tyrael1/animation/combined.animations"), "{err_walk_req}");
        let err_walk_opt = load_with_flags(&read, "tyrael1_state_machine.json", false).unwrap_err();
        assert!(err_walk_opt.contains("neutral") && !err_walk_opt.contains("walk"), "{err_walk_opt}");
    }

    #[test]
    fn split_hireling_modes_and_strict_stance_reject_other_weapon_class() {
        for (monstats, path, stance) in [
            ("roguehire", "data/hd/character/enemy/roguehire.json", "hth"),
            ("act2hire", "data/hd/character/enemy/act2hire.json", "hth"),
            ("act5hire1", "data/hd/character/enemy/act5hire1.json", "1hs"),
            ("act5hire2", "data/hd/character/enemy/act5hire1.json", "2hs"),
        ] {
            let ok = hireling_modes(monstats, path, || Some((0xFFFF, Some(stance.to_owned())))).unwrap();
            assert_eq!(ok, Some((stance, 0xFFFF)), "{monstats}");
            assert!(hireling_modes(monstats, "data/hd/character/enemy/other.json", || Some((0xFFFF, Some(stance.to_owned())))).is_err());
            assert!(hireling_modes(monstats, path, || Some((0xFFFF, Some("bow".to_owned())))).is_err());
            assert!(hireling_modes(monstats, path, || None).is_err());
        }
        assert_eq!(hireling_modes("fallen1", "data/hd/character/enemy/fallen1.json", || None).unwrap(), None);

        let state = serde_json::json!({
            "states": [
                {"name": "State_Attack2", "animationBindings": {"1hs": ["a2_1hs"], "2hs": ["a2_2hs"]}},
                {"name": "State_Attack1", "animationBindings": {"2hs": ["a1_2hs"]}},
                {"name": "State_Death", "animationBindings": {"hth": ["death_hth"]}},
                {"name": "State_Dead", "animationBindings": {"hth": ["dead_hth"]}}
            ],
            "animations": [
                {"name": "a2_1hs", "filename": "data/hd/character/enemy/act5barb1/animation/attack2.animation"},
                {"name": "a2_2hs", "filename": "data/hd/character/enemy/act5barb2/animation/attack3.animation"},
                {"name": "a1_2hs", "filename": "data/hd/character/enemy/act5barb2/animation/attack1.animation"},
                {"name": "death_hth", "filename": "data/hd/character/enemy/act5barb1/animation/death.animation"},
                {"name": "dead_hth", "filename": "data/hd/character/enemy/act5barb1/animation/dead.animation"}
            ]
        });
        assert_eq!(
            source_clip(&state, "attack2", StanceRule::Strict("1hs")).unwrap(),
            ("data/hd/character/enemy/act5barb1/animation/combined.animations".into(), "attack2")
        );
        assert_eq!(
            source_clip(&state, "attack2", StanceRule::Strict("2hs")).unwrap(),
            ("data/hd/character/enemy/act5barb2/animation/combined.animations".into(), "attack3")
        );
        // Act V death/dead share HTH bindings from act5barb1 for both 1hs and 2hs stances.
        for stance in ["1hs", "2hs"] {
            assert_eq!(
                source_clip(&state, "death", StanceRule::Strict(stance)).unwrap(),
                ("data/hd/character/enemy/act5barb1/animation/combined.animations".into(), "death")
            );
            assert_eq!(
                source_clip(&state, "dead", StanceRule::Strict(stance)).unwrap(),
                ("data/hd/character/enemy/act5barb1/animation/combined.animations".into(), "dead")
            );
        }
        // Strict hireling stance never switches to the other weapon class when its own stance key is missing.
        assert!(source_clip(&state, "attack1", StanceRule::Strict("1hs")).is_err());
        assert_eq!(
            source_clip(&state, "attack1", StanceRule::Strict("2hs")).unwrap(),
            ("data/hd/character/enemy/act5barb2/animation/combined.animations".into(), "attack1")
        );
    }

    #[test]
    fn installed_split_hirelings_decode_all_required_state_machine_clips() {
        let read = |rel: &str| d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"));
        for (monstats, entity_path, expected_stance, need_sequence) in [
            ("roguehire", "data/hd/character/enemy/roguehire.json", "hth", false),
            ("act2hire", "data/hd/character/enemy/act2hire.json", "hth", true),
            ("act5hire1", "data/hd/character/enemy/act5hire1.json", "1hs", false),
            ("act5hire2", "data/hd/character/enemy/act5hire1.json", "2hs", false),
        ] {
            let (stance, flags) = hireling_modes(monstats, entity_path, || super::super::installed_kind_mode_info(&read, monstats))
                .unwrap()
                .expect("split hireling row");
            assert_eq!(stance, expected_stance, "{monstats}");
            let entity = read(entity_path).unwrap();
            let def = d2r_assets::actor::read_actor_definition(&entity, "lit").unwrap();
            let clips = load_hireling(&read, monstats, &def.state_machine, stance, flags).unwrap();
            let names: Vec<&str> = clips.iter().map(|(n, _)| n.as_str()).collect();
            for req in ["neutral", "walk", "run", "attack1", "gethit", "death", "dead", "knockback"] {
                assert!(names.contains(&req), "{monstats} missing required clip {req}: {names:?}");
            }
            if need_sequence {
                assert!(names.contains(&"sequence"), "{monstats} missing Act II Jab sequence clip: {names:?}");
            }
            for (name, anim) in &clips {
                assert!(anim.duration.is_finite() && anim.duration > 0.0, "{monstats} {name}: invalid duration {}", anim.duration);
            }
        }
    }
}
