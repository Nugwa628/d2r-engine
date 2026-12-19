//! Battle Cry's admitted-release effects and the attached battlecry state.
use super::battle_cry::{text, ID, MISSILE, SKILL, START_SOUND, STATE_SOUND, TRAVEL_SOUND};
use super::{cast, int, named_overlay, tsv_rows, Mutex, Read};
use super::ring_presentation::{self, CurseMotion, Identity, Layer, Presentation, Row};
use super::war_cry_presentation::Ray;
use crate::map_particles::cast::{CasterPlan, MissilePlan};
use crate::map_particles::castapi::{
    diabclip::clip_plan, unit_sub, EffectUnit,
};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_units::{MonsterCurse, UnitId};
use d2r_game::skills::Tsv;
use std::sync::Arc;

const IDENTITY: Identity = Identity { id: ID, skill: SKILL, missile: MISSILE, event: "battle cry" };
static SOURCE: Mutex<Option<Arc<Source>>> = Mutex::new(None);

struct Source {
    visual: Option<Layer>,
    overlay: Option<CasterPlan>,
    vocal: bool,
    travel_sound: bool,
    state_sound: bool,
}

fn travel(read: Read, skill: &Row, missile: &Row) -> Result<Layer, String> {
    if int(skill, "cltdofunc") != Some(25) || text(skill, "cltmissilea") != MISSILE
        || !matches!(text(skill, "cltcalc1"), "" | "0") || int(missile, "pCltDoFunc") != Some(1)
    {
        return Err("Battle Cry client release differs from the installed ring".into());
    }
    ring_presentation::filtered_layer(read, missile, IDENTITY)
}

fn sounds(read: Read, skill: &Row, missile: &Row, state: &Row) -> Result<[bool; 3], String> {
    let bank = Tsv::parse(&read("data/global/excel/sounds.txt")?);
    let row = |name| bank.rows.iter().find(|row| bank.get(row, "Sound") == name);
    let authored = |name, hd, group, compound| {
        let (Some(base), Some(resolved)) = (row(name), row(hd)) else { return false };
        bank.get(base, "Redirect") == hd && bank.get(resolved, "Group Size") == group
            && bank.get(resolved, "Compound") == compound && bank.get(resolved, "Loop") == "0"
            && bank.get(resolved, "Tracking") == "1" && bank.get(resolved, "Delay") == "0"
    };
    Ok([
        text(skill, "charclass") == "bar" && text(skill, "stsound").is_empty()
            && text(skill, "stsoundclass") == START_SOUND
            && ["stsuccessonly", "stsounddelay"].into_iter().all(|field| matches!(text(skill, field), "" | "0"))
            && authored(START_SOUND, "barbarian_battlecry_hd1", "3", "0"),
        text(missile, "TravelSound") == TRAVEL_SOUND
            && ["HitSound", "ProgSound", "OnDiedSound"].into_iter().all(|field| text(missile, field).is_empty())
            && authored(TRAVEL_SOUND, "barbarian_circle_hd1", "4", "4"),
        text(state, "onsound") == STATE_SOUND
            && authored(STATE_SOUND, "barbarian_battlecry_state_hd", "0", "0"),
    ])
}

pub(super) fn load(read: Read, skill: &Row, state: &Row, overlays: &[Row], install: bool) -> Result<MissilePlan, String> {
    if !crate::skill_identity::retail(ID) {
        return Err("Battle Cry skill id is not retail".into());
    }
    let rows = tsv_rows(&read(cast::MISSILES_TXT)?);
    let row = rows.iter().find(|row| text(row, "Missile") == MISSILE).ok_or("Battle Cry missile row missing")?;
    let visual = travel(read, skill, row);
    let overlay_name = text(state, "overlay1");
    let overlay = named_overlay(read, overlay_name, overlays);
    if install {
        let [vocal, travel_sound, state_sound] = sounds(read, skill, row, state).unwrap_or([false; 3]);
        if let Err(error) = &visual {
            println!("906 classes Battle Cry travel WITHHELD ({error})");
        }
        if let Err(error) = &overlay {
            println!("906 classes Battle Cry state overlay WITHHELD ({error})");
        }
        if !(vocal && travel_sound && state_sound) {
            println!("906 classes Battle Cry installed audio admission: vocal {vocal}, travel {travel_sound}, state {state_sound}");
        }
        *SOURCE.lock().map_err(|_| "Battle Cry presentation lock poisoned")? = Some(Arc::new(Source {
            visual: visual.as_ref().ok().cloned(), overlay: overlay.as_ref().ok().cloned(),
            vocal, travel_sound, state_sound,
        }));
    }
    let mut plan = match &visual {
        Ok(layer) => layer.plan.clone(),
        Err(_) if overlay.is_ok() => clip_plan(ID, SKILL, &overlay.as_ref().unwrap().program, 1.0),
        Err(error) => return Err(error.clone()),
    };
    if let Ok(layer) = overlay {
        if layer.program != plan.program {
            plan.subs.push(unit_sub(clip_plan(ID, SKILL, &layer.program, 1.0)));
        }
    }
    Ok(plan)
}

pub(super) fn vocal_ready(class: &str, skill: u32, sound: &str, delay: i64) -> bool {
    crate::skill_identity::retail(skill) && class == "bar" && skill == ID && sound == START_SOUND && delay == 0
        && SOURCE.lock().is_ok_and(|source| source.as_ref().is_some_and(|source| source.vocal))
}

fn source() -> Option<Arc<Source>> {
    SOURCE.lock().ok()?.clone()
}

pub(super) fn release(born: u64, anchor: [f32; 3], dirs: &[[f32; 3]], range: i32) -> Vec<Arc<Ray>> {
    if !crate::skill_identity::retail(ID) {
        return Vec::new();
    }
    let Some(source) = source() else { return Vec::new() };
    ring_presentation::release(IDENTITY, source.visual.as_ref(), source.travel_sound, born, anchor, dirs, range)
}

pub(super) fn state(id: UnitId, at: [f32; 3], facing: f32, state: MonsterCurse) {
    if !crate::skill_identity::retail(ID) {
        return;
    }
    let Some(source) = source() else { return };
    if source.state_sound {
        ring_presentation::queue_state_sound((ID, id, at, STATE_SOUND));
    }
    let Some(layer) = &source.overlay else { return };
    ring_presentation::enqueue(Presentation {
        skill: ID, name: SKILL, missile: None, event: IDENTITY.event, clock: 0, target: Some(id), units: vec![EffectUnit {
        missile: None,
        program: layer.program.clone(), anchor: at, delay_s: 0., life_s: (state.expire - state.began) as f32 / CLASSIC_HZ,
        offset: layer.offset, track: None, missile_frames: None,
        motion: Arc::new(CurseMotion::new(id, at, facing, state)),
        running_for_life: true, hide_at_end: layer.hard_kill_on_destroy, light: false,
        label: format!("{SKILL} state on {id}"), host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
    }] });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_battle_cry_uses_the_filtered_shockwave_and_three_audio_rows() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let missiles = tsv_rows(&read(cast::MISSILES_TXT).unwrap());
        let states = tsv_rows(&read("data/global/excel/states.txt").unwrap());
        let overlays = tsv_rows(&read("data/global/excel/overlay.txt").unwrap());
        let skill = skills.iter().find(|row| text(row, "skill") == SKILL).unwrap();
        let missile = missiles.iter().find(|row| text(row, "Missile") == MISSILE).unwrap();
        let state = states.iter().find(|row| text(row, "state") == MISSILE).unwrap();
        let Layer { plan, root, hard_kill, interpolate } = travel(&read, skill, missile).unwrap();
        assert!(!interpolate);
        assert!(plan.program.ends_with("/vfx_ba_yell_shockwave.particles"));
        assert_eq!(root, [0., 0.3826834, 0., 0.9238795]);
        assert!(!hard_kill);
        let layer = named_overlay(&read, text(state, "overlay1"), &overlays).unwrap();
        assert!(layer.program.ends_with("/vfx_battlecry.particles"));
        assert_eq!(sounds(&read, skill, missile, state).unwrap(), [true; 3]);
        assert!(!vocal_ready("sor", ID, START_SOUND, 0));
    }
}
