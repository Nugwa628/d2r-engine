//! The suicide minion explosion in the connected client (Act V suicide minions showed no
//! explode animation and left no corpse; andy GPU run 4 leg B: `vfx_suicideminion_death` "not in the catalogue",
//! no explosion program started at the death of Frenzied Ice Spawn unit 17).
//!
//! SOURCE (wiki Monsters/Suicide minion explosions):
//! - every installed suicide minion row (`BaseId` suicideminion1, index 461) selects overlay 204 `suicide_death`
//!   (kind 2) on the death event 8 (dispatch02 continuity proof); its HD entity
//!   `data/hd/overlays/common/suicide_death.json` places `suicide_death.particles` at (0, 5.5, 0): fire, sparks, lit
//!   guts, smoke and light (the accepted warm explosion, human approval 2026-11-03 in the standalone viewer);
//! - the client callback of unique modifier 33 `suicideminion_explode` reads monstats `aip1` for the
//!   difficulty and, in death mode 0 when the animation frame counter crosses 0x400, requests missile 427
//!   `suicidefireexplode` (aip1 = 1) or 428 `suicideiceexplode` (aip1 >= 2), then 426 `suicidecorpseexplode`
//!   (the corpse guts, its gore pile and bone fragments). The server's callback (classic D2MOO
//!   `MONSTERUNIQUE_CastSuicideExplodeMissile`) makes the same choice for the damage. 0x400 at the death speed 96
//!   per frame is the 11th client frame: 0.44 s (the accepted preview's conditional origin).
//! - The regular-minion human reference has no cold cloud: only units carrying modifier 33 get the 426 / 427 / 428
//!   requests. Which rows the server gives the modifier is UNRESOLVED; the client follows the assign packet.
//!
//! The game server owns the death: the client hook (d2r-client `play.rs`, andy suicide HOOK) pushes the first
//! confirmed DEATH of a suicide minion spawn. The death clip's own `vfx_suicideminion_death` blood decal is not
//! started here (a decal program; the cast packer has no decal path: UNRESOLVED). `D2R_SUICIDE_FX=0` turns the
//! module off.

use super::{Fixed, EffectUnit};
use crate::map_particles::cast::{json_of, tsv_rows, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT};
use crate::map_particles::diablo::CLASSIC_HZ;
use std::sync::{Arc, Mutex};

pub const OFF_ENV: &str = "D2R_SUICIDE_FX";
pub const PACK_KEY_BASE: u32 = 0x1208_B000;
/// overlay.txt `*ID` of `suicide_death`.
pub const OVERLAY_ID: u32 = 204;
/// The modifier-33 missiles start this many client frames after the death (0x400 / 96 rounded up).
pub const MOD33_FRAME: u32 = 11;
pub const UMOD_SUICIDE: u8 = 33;
/// Missile rows in key order after the overlay: 426, 427, 428.
pub const ROWS: [&str; 3] = ["suicidecorpseexplode", "suicidefireexplode", "suicideiceexplode"];
const MONSTATS_TXT: &str = "data/global/excel/monstats.txt";

/// The monstats rows whose death starts overlay 204: the installed suicide minion rows (`suicideminion1..11`, all
/// `BaseId` suicideminion1).
pub fn suicide_row(monstats: &str) -> bool {
    monstats.trim().to_ascii_lowercase().starts_with("suicideminion")
}

/// monstats `BaseId` of the suicide minion class.
pub const BASE_ROW: &str = "suicideminion1";

/// The monstats rows on the suicide minion death path, derived from the installed table (lower-case `Id`):
/// `BaseId` suicideminion1 or `AI` SuicideMinion. Public legacy-code reconstruction (D2MOO, D2Game
/// `MONSTERSPAWN_SetupNormalMods`, noted there as checked against 1.14d Game.0x5B21B0): every monster whose base is
/// `MONSTER_SUICIDEMINION1` gets unique modifier 33 `suicideminion_explode`; `AITHINK_Fn117_SuicideMinion` blows
/// the unit up with a DEATH mode. The CPU test checks that [`suicide_row`] covers exactly these rows.
pub fn table_rows(monstats: &[std::collections::BTreeMap<String, String>]) -> std::collections::BTreeSet<String> {
    monstats
        .iter()
        .filter(|r| {
            r.get("BaseId").is_some_and(|b| b.trim().eq_ignore_ascii_case(BASE_ROW))
                || r.get("AI").is_some_and(|a| a.trim().eq_ignore_ascii_case("SuicideMinion"))
        })
        .filter_map(|r| r.get("Id").map(|i| i.trim().to_ascii_lowercase()))
        .filter(|i| !i.is_empty())
        .collect()
}

pub fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

/// Rows of the 426 / 427 / 428 requests for `aip1` (427 when 1, 428 when >= 2, then 426).
pub fn mod33_rows(aip1: i32) -> Vec<&'static str> {
    let mut out = Vec::new();
    if aip1 == 1 {
        out.push(ROWS[1]);
    } else if aip1 >= 2 {
        out.push(ROWS[2]);
    }
    out.push(ROWS[0]);
    out
}

/// A confirmed suicide minion death pushed by the client hook.
#[derive(Clone, Debug)]
pub struct Death {
    pub monster: u32,
    /// monstats `Id` of the unit.
    pub monstats: String,
    /// The unit carries unique modifier 33 (assign packet).
    pub mod33: bool,
    /// Game difficulty 0..2 (selects `aip1` / `aip1(N)` / `aip1(H)`).
    pub difficulty: usize,
}

#[derive(Clone)]
struct Overlay {
    program: String,
    offset: [f32; 3],
    hard_kill: bool,
}

struct Plans {
    overlay: Result<Overlay, String>,
    /// Per `ROWS` entry.
    missiles: Vec<Result<MissilePlan, String>>,
    /// monstats `Id` (lower case) -> `aip1` per difficulty.
    aip1: std::collections::BTreeMap<String, [i32; 3]>,
}

static QUEUE: Mutex<Vec<Death>> = Mutex::new(Vec::new());
static PLANS: Mutex<Option<Arc<Plans>>> = Mutex::new(None);
static PENDING: Mutex<Vec<(std::time::Instant, f32, EffectUnit)>> = Mutex::new(Vec::new());

pub fn push_death(d: Death) {
    if on() {
        QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push(d);
    }
}

fn overlay(read: Read) -> Result<(Overlay, MissilePlan), String> {
    let rows = tsv_rows(&read(super::castoverlay::OVERLAY_TXT)?);
    let row = rows
        .iter()
        .find(|r| r.get("*ID").and_then(|v| v.parse::<u32>().ok()) == Some(OVERLAY_ID))
        .ok_or_else(|| format!("overlay.txt has no row {OVERLAY_ID}"))?;
    let name = row.get("overlay").ok_or("overlay 204 has no name")?.to_ascii_lowercase();
    let folder = row.get("Character").ok_or("overlay 204 has no folder")?.to_ascii_lowercase();
    let path = format!("data/hd/overlays/{folder}/{name}.json");
    let (program, offset, hard_kill) = super::castoverlay::overlay_program(&json_of(read, &path)?, &path)?;
    let plan = super::diabclip::clip_plan(PACK_KEY_BASE, &name, &program, super::units::IMPACT_LIFE_S);
    Ok((Overlay { program, offset, hard_kill }, plan))
}

fn plans(read: Read) -> (Plans, Vec<(u32, Result<MissilePlan, String>)>) {
    let mut packed = Vec::new();
    let overlay = match overlay(read) {
        Ok((o, plan)) => {
            packed.push((PACK_KEY_BASE, Ok(plan)));
            Ok(o)
        }
        Err(e) => {
            packed.push((PACK_KEY_BASE, Err(e.clone())));
            Err(e)
        }
    };
    let tables = read(MISSILES_TXT).map(|b| tsv_rows(&b)).and_then(|rows| json_of(read, MISSILES_JSON).map(|m| (rows, m)));
    let missiles: Vec<Result<MissilePlan, String>> = ROWS
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let (rows, map) = tables.as_ref().map_err(|e| e.clone())?;
            let m = rows
                .iter()
                .find(|r| r.get("Missile").is_some_and(|v| v.eq_ignore_ascii_case(name)))
                .ok_or_else(|| format!("{MISSILES_TXT} has no row {name}"))?;
            super::andariel::row_plan(read, map, m, PACK_KEY_BASE + 1 + i as u32)
        })
        .collect();
    for (i, m) in missiles.iter().enumerate() {
        // `suicidefireexplode` -> `fsexplode` has no VFX component: an Err here is the installed data, not a defect.
        packed.push((PACK_KEY_BASE + 1 + i as u32, m.clone()));
    }
    let aip1 = read(MONSTATS_TXT)
        .map(|b| tsv_rows(&b))
        .unwrap_or_default()
        .iter()
        .filter_map(|r| {
            let id = r.get("Id")?.to_ascii_lowercase();
            let v = |k: &str| r.get(k).and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0);
            Some((id, [v("aip1"), v("aip1(N)"), v("aip1(H)")]))
        })
        .collect();
    (Plans { overlay, missiles, aip1 }, packed)
}

/// The packed plans (bound into the session catalogue at start, beside `andariel::pack_plans`).
pub fn pack_plans(read: Read) -> Vec<(u32, Result<MissilePlan, String>)> {
    if !on() {
        return Vec::new();
    }
    let (plans, packed) = plans(read);
    *PLANS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(plans));
    packed
}

/// The units of one death at `origin` (world), each with its start (s after the death).
fn units(plans: &Plans, origin: [f32; 3], d: &Death) -> (Vec<(f32, EffectUnit)>, Vec<String>) {
    let mut out = Vec::new();
    let mut missing = Vec::new();
    match &plans.overlay {
        Ok(o) => out.push((
            0.0,
            EffectUnit {
                missile: None,
                program: o.program.clone(),
                anchor: origin,
                delay_s: 0.0,
                life_s: super::units::IMPACT_LIFE_S,
                offset: o.offset,
                track: None,
                missile_frames: None,
                motion: Arc::new(Fixed { dir: [1.0, 0.0, 0.0] }),
                running_for_life: false,
                hide_at_end: o.hard_kill,
                light: true,
                label: format!("suicide {} overlay 204 suicide_death", d.monster),
                host_ints: Vec::new(),
                seed: None,
                policies: Vec::new(),
                model_missile: false,
            },
        )),
        Err(e) => missing.push(format!("overlay 204: {e}")),
    }
    let aip1 = d.mod33.then(|| plans.aip1.get(&d.monstats.to_ascii_lowercase()).map_or(0, |a| a[d.difficulty.min(2)]));
    if let Some(aip1) = aip1 {
        let t = MOD33_FRAME as f32 / CLASSIC_HZ;
        for row in mod33_rows(aip1) {
            let i = ROWS.iter().position(|r| *r == row).unwrap_or(0);
            match &plans.missiles[i] {
                Ok(plan) => out.push((t, super::andariel::fixed_unit(plan, origin, format!("suicide {} {row}", d.monster)))),
                Err(e) => missing.push(format!("{row}: {e}")),
            }
        }
    }
    (out, missing)
}

fn death_plans(read: Read) -> Arc<Plans> {
    let mut g = PLANS.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(|| Arc::new(plans(read).0)).clone()
}

/// Builds the death plans with the cast plans, not at the first death on the frame thread.
pub(crate) fn prepare(read: Read) {
    if on() {
        let _ = death_plans(read);
    }
}

/// Scene HOOK (`trap::trap_frame`), every frame: start queued deaths and due units.
pub fn frame(s: &mut super::super::ParticleStreamer, root_path: &std::path::Path, read: Read) {
    let deaths: Vec<Death> = std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()));
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if deaths.is_empty() && pending.is_empty() {
        return;
    }
    if !deaths.is_empty() {
        let plans = death_plans(read);
        for d in deaths {
            let Some(origin) = super::andariel::server_pose(d.monster) else {
                println!("andy suicide death {}: no server pose, explosion not started", d.monster);
                continue;
            };
            let (units, missing) = units(&plans, origin, &d);
            println!(
                "andy suicide death {} {} at ({:.1},{:.1}): {} units ({}), modifier 33 {}{}",
                d.monster,
                d.monstats,
                origin[0],
                origin[2],
                units.len(),
                units.iter().map(|u| format!("{} at {:.2} s", u.1.label, u.0)).collect::<Vec<_>>().join(", "),
                d.mod33,
                if missing.is_empty() { String::new() } else { format!("; not packed: {}", missing.join("; ")) }
            );
            let now = std::time::Instant::now();
            pending.extend(units.into_iter().map(|(t, u)| (now, t, u)));
        }
    }
    let mut keep = Vec::new();
    for (start, t, unit) in pending.drain(..) {
        if start.elapsed().as_secs_f32() < t {
            keep.push((start, t, unit));
            continue;
        }
        let label = unit.label.clone();
        match crate::map_particles::cast::CastFx::equipment_fx(root_path, &s.catalogue, unit) {
            Ok(fx) => s.casts.push(fx),
            Err(e) => println!("andy {label} not started: {e}"),
        }
    }
    *pending = keep;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier33_requests_follow_aip1() {
        assert_eq!(mod33_rows(0), vec!["suicidecorpseexplode"]);
        assert_eq!(mod33_rows(1), vec!["suicidefireexplode", "suicidecorpseexplode"]);
        assert_eq!(mod33_rows(15), vec!["suicideiceexplode", "suicidecorpseexplode"]);
    }

    #[test]
    fn modifier33_frame_is_the_0x400_crossing_at_speed_96() {
        assert_eq!(MOD33_FRAME, 0x400u32.div_ceil(96));
        assert!((MOD33_FRAME as f32 / CLASSIC_HZ - 0.44).abs() < 1e-6);
    }

    /// `(time, meshRenderLayer, visible)` of a clip's `SetSingleMeshLayerVisibility` events, in time order.
    fn layer_events(tl: &serde_json::Value, clip: &str) -> Vec<(f64, u64, bool)> {
        fn param<'a>(e: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
            e["eventParams"].as_array()?.iter().find(|p| p["parameterName"] == name).map(|p| &p["value"])
        }
        let mut out: Vec<(f64, u64, bool)> = tl["timelines"][clip]["animationEvents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e["type"] == "SetSingleMeshLayerVisibility")
            .filter_map(|e| Some((e["eventTimestamp"].as_f64()?, param(e, "meshRenderLayer")?.as_u64()?, param(e, "visible")?.as_bool()?)))
            .collect();
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// The visibility of `layer` after a clip's events up to `t` (`None`: the clip does not set it).
    fn layer_at(events: &[(f64, u64, bool)], layer: u64, t: f64) -> Option<bool> {
        events.iter().filter(|e| e.1 == layer && e.0 <= t).last().map(|e| e.2)
    }

    /// andy checks explosion coverage for every suicide minion. Installed tables:
    /// - the rows are derived from monstats (`BaseId` suicideminion1 or `AI` SuicideMinion), not listed by hand, and
    ///   [`suicide_row`] (the runtime test of the client hook and this module) covers exactly these rows;
    /// - minion parties (`minion1` / `minion2`) and superuniques that name a suicide minion name one of these rows;
    /// - every row on every difficulty (`aip1`, `aip1(N)`, `aip1(H)`) starts overlay 204 at the death, then with
    ///   modifier 33 the cold `suicideiceexplode` (428) and `suicidecorpseexplode` (426) at 0.44 s, all packed;
    ///   without modifier 33 only the overlay;
    /// - every row draws the one HD entity, whose death clip hides the body (layer 2) at 0.3 s and shows the
    ///   destruction layer 16, and whose dead clip keeps the body hidden and layer 16 shown (the source never shows
    ///   the body again after the explosion).
    #[test]
    fn installed_every_suicide_row_explodes_on_every_difficulty() {
        let casc = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let casc = std::sync::Mutex::new(casc);
        let read = |p: &str| casc.lock().unwrap_or_else(|e| e.into_inner()).read_raw(p).map_err(|e| e.0);
        let monstats = tsv_rows(&read(MONSTATS_TXT).expect("monstats.txt"));
        let rows = table_rows(&monstats);
        println!("SUICIDE rows from monstats: {} {rows:?}", rows.len());
        assert!((1..=6).all(|i| rows.contains(&format!("suicideminion{i}"))), "suicideminion1..6 missing from {rows:?}");
        let by_runtime: std::collections::BTreeSet<String> = monstats
            .iter()
            .filter_map(|r| r.get("Id").map(|i| i.trim().to_ascii_lowercase()))
            .filter(|i| suicide_row(i))
            .collect();
        assert_eq!(by_runtime, rows, "suicide_row must cover exactly the table-derived rows");

        // Minion parties and superuniques.
        let mut party = Vec::new();
        for r in monstats.iter() {
            for col in ["minion1", "minion2"] {
                let m = r.get(col).map(|v| v.trim().to_ascii_lowercase()).unwrap_or_default();
                if rows.contains(&m) || suicide_row(&m) {
                    party.push(format!("{} {col} {m}", r.get("Id").map_or("?", |v| v.as_str())));
                    assert!(rows.contains(&m) && suicide_row(&m), "party minion {m} of {:?} takes another path", r.get("Id"));
                }
            }
        }
        let superuniques = tsv_rows(&read("data/global/excel/superuniques.txt").expect("superuniques.txt"));
        for r in superuniques.iter() {
            let class = r.get("Class").map(|v| v.trim().to_ascii_lowercase()).unwrap_or_default();
            if rows.contains(&class) || suicide_row(&class) {
                party.push(format!("superunique {:?} {class}", r.get("Superunique")));
                assert!(rows.contains(&class) && suicide_row(&class), "superunique class {class} takes another path");
            }
        }
        println!("SUICIDE party / superunique references: {party:?}");

        // Every row, every difficulty.
        let (plans, _) = plans(&read);
        if let Err(e) = &plans.overlay {
            panic!("overlay 204: {e}");
        }
        let t = MOD33_FRAME as f32 / CLASSIC_HZ;
        let mut failures = Vec::new();
        for row in &rows {
            let Some(aip1) = plans.aip1.get(row).copied() else {
                failures.push(format!("{row}: no aip1"));
                continue;
            };
            for difficulty in 0..3 {
                let base = Death { monster: 1, monstats: row.clone(), mod33: true, difficulty };
                let (units, missing) = units(&plans, [0.0; 3], &base);
                let got: Vec<(String, f32)> = units.iter().map(|(s, u)| (u.label.clone(), *s)).collect();
                let mut want = vec![("suicide 1 overlay 204 suicide_death".to_string(), 0.0)];
                want.extend(mod33_rows(aip1[difficulty]).into_iter().map(|r| (format!("suicide 1 {r}"), t)));
                if aip1[difficulty] < 2 {
                    failures.push(format!("{row} difficulty {difficulty}: aip1 {} is not the cold path", aip1[difficulty]));
                }
                if !missing.is_empty() || got != want {
                    failures.push(format!("{row} difficulty {difficulty}: got {got:?}, want {want:?}, not packed {missing:?}"));
                }
                let (plain, _) = super::units(&plans, [0.0; 3], &Death { mod33: false, ..base });
                if plain.len() != 1 || plain[0].0 != 0.0 {
                    failures.push(format!("{row} difficulty {difficulty}: without modifier 33 {} units", plain.len()));
                }
            }
        }
        assert!(failures.is_empty(), "suicide rows off the explosion path: {failures:#?}");

        // One HD entity for every row; its death / dead clip visibility.
        let hd: serde_json::Value = json_of(&read, "data/hd/character/monsters.json").expect("monsters.json");
        for row in &rows {
            let dir = hd.as_object().and_then(|m| m.iter().find(|(k, _)| k.eq_ignore_ascii_case(row))).and_then(|(_, v)| v.as_str());
            assert!(dir.is_some_and(|d| d.eq_ignore_ascii_case(BASE_ROW)), "{row}: HD dir {dir:?}");
        }
        let entity = json_of(&read, &format!("data/hd/character/enemy/{BASE_ROW}.json")).expect("entity");
        assert!(
            entity["entities"].as_array().into_iter().flatten().any(|e| e["name"] == "entity_dead"),
            "the entity has no entity_dead (destruction model)"
        );
        let tl = json_of(&read, &format!("data/hd/character/enemy/{BASE_ROW}/animation/combined.timelines")).expect("timelines");
        let death = layer_events(&tl, "death");
        let dead = layer_events(&tl, "dead");
        println!("SUICIDE death layer events {death:?}; dead layer events {dead:?}");
        assert_eq!(layer_at(&death, 2, 0.0), Some(true), "body shown at the death start");
        assert_eq!(layer_at(&death, 2, 0.29), Some(true), "body still shown before 0.3 s");
        assert_eq!(layer_at(&death, 2, 0.31), Some(false), "body hidden after 0.3 s");
        assert_eq!(layer_at(&death, 16, 0.31), Some(true), "destruction layer shown after 0.3 s");
        assert_eq!(layer_at(&dead, 2, 0.0), Some(false), "the dead clip shows the body again");
        assert_eq!(layer_at(&dead, 16, 0.0), Some(true), "the dead clip hides the destruction layer");
    }
}
