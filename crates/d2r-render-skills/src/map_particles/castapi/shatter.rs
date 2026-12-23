//! Shatter port: a monster that dies with the `freeze` state shatters into the icebreak
//! missiles. ON by default; `D2R_SHATTER=0` turns it off (no plans packed, no deaths noted).
//!
//! Shatter selects an installed effect by monster height and places it at the unit's position.
//! See [`POLICIES`] for the viewer's timing and rendering status.
use super::super::super::cast::{explosion_plan, int, json_of, tsv_rows, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT};
use super::super::{Fixed, EffectUnit};
use d2r_particles::pvm::InstanceConfig;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

pub const SHATTER_ENV: &str = "D2R_SHATTER";
pub fn shatter_on() -> bool {
    std::env::var(SHATTER_ENV).map_or(true, |v| v.trim() != "0")
}
/// cast plan keys of the shatter rows: base + missiles.txt `*ID`.
pub const PLAN_BASE: u32 = 0x1153_0000;
pub fn plan_key(id: i32) -> u32 {
    PLAN_BASE + id.max(0) as u32
}
/// Base class for the viewer's height-based icebreak selection.
pub const ICEBREAK_BASE_CLASS: i32 = 271;
/// Name of the smoke row associated with icebreak.
pub const ICEBREAK_SMOKE: &str = "icebreaksmoke";
/// The rows packed for the shatter (the creator's reachable classes for Height 1..3). The smoke is not packed: its
/// program (the same 519-byte file as both melt programs) has no layers, and an unbindable plan withholds the whole
/// cast pack (observed on GPU with no bound layers, 26 skills withheld). No sound or light either.
pub const SHATTER_ROWS: [&str; 3] = ["icebreaksmall", "icebreakmedium", "icebreaklarge"];
/// Programs that get the shatter host profile ([`shatter_host`]).
pub const SHATTER_PROGRAMS: [&str; 2] = ["fx_ice_break_sml", "fx_ice_break_large"];

/// The policies printed with the first shatter.
pub const POLICIES: [&str; 6] = [
    "Frozen monster deaths can trigger an icebreak effect.",
    "The viewer selects the effect by monster height.",
    "The viewer starts the effect at the monster's position when it dies.",
    "Corpse and melt rendering parity remains unresolved.",
    "The viewer omits scene collision for icebreak effects.",
    "Large icebreak rendering parity remains unresolved.",
];

/// One noted frozen death (map_units hook).
#[derive(Clone, Debug, PartialEq)]
pub struct Death {
    pub unit: u64,
    pub monstats: String,
    pub world: [f32; 3],
}
/// One missile of a shatter, ready for cast (`CastFx::shatter`).
#[derive(Clone, Debug, PartialEq)]
pub struct Shatter {
    pub unit: u64,
    pub monstats: String,
    pub missile: String,
    pub plan_key: u32,
    pub origin: [f32; 3],
    /// The policies, on the first shatter only.
    pub policies: Vec<String>,
}

#[derive(Default)]
struct Tables {
    /// monstats `Id` (lower case) -> monstats2 `Height` through `MonStatsEx`.
    height: BTreeMap<String, i32>,
    /// monstats `Id` (lower case) rows with `boss == 1` or `primeevil == 1` (never shatter on death).
    boss_immune: BTreeSet<String>,
    /// missiles.txt `*ID` -> `Missile`.
    rows: BTreeMap<i32, String>,
    /// Rows with a packed plan (lower case).
    planned: Vec<String>,
}
static TABLES: Mutex<Option<Tables>> = Mutex::new(None);
static DEATHS: Mutex<Vec<Death>> = Mutex::new(Vec::new());
static FIRST: Mutex<bool> = Mutex::new(true);
/// Following the mtravel pattern, queue a copy of every shatter for the
/// sound tick, which starts the row's missiles.txt TravelSound (`impact_shatter_1`) at `origin`. Oldest dropped
/// beyond the cap so a viewer without sound cannot grow it.
static AUDIO_SHATTERS: Mutex<Vec<Shatter>> = Mutex::new(Vec::new());
const AUDIO_CAP: usize = 256;
/// sound seam: the shatters noted since the last call (drained by audio, capped at 256).
pub fn take_audio_shatters() -> Vec<Shatter> {
    AUDIO_SHATTERS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}
const DEATH_CAP: usize = 256;

/// monstats `Id` -> monstats2 `Height` (through `MonStatsEx`); rows without a Height are left out.
pub fn heights(monstats: &[BTreeMap<String, String>], monstats2: &[BTreeMap<String, String>]) -> BTreeMap<String, i32> {
    let h2: BTreeMap<String, i32> = monstats2.iter().filter_map(|r| Some((r.get("Id")?.to_ascii_lowercase(), int(r, "Height")?))).collect();
    monstats
        .iter()
        .filter_map(|r| {
            let id = r.get("Id")?.to_ascii_lowercase();
            let ex = r.get("MonStatsEx").filter(|v| !v.is_empty()).map(|v| v.to_ascii_lowercase()).unwrap_or_else(|| id.clone());
            Some((id, *h2.get(&ex)?))
        })
        .collect()
}

/// monstats `Id` (lower case) rows marked `boss == 1` or `primeevil == 1` (Act/Prime bosses never shatter).
pub fn boss_immune_ids(monstats: &[BTreeMap<String, String>]) -> BTreeSet<String> {
    monstats
        .iter()
        .filter_map(|r| {
            let boss = int(r, "boss").unwrap_or(0) != 0 || int(r, "primeevil").unwrap_or(0) != 0;
            if boss {
                Some(r.get("Id")?.to_ascii_lowercase())
            } else {
                None
            }
        })
        .collect()
}

/// True when `monstats` is a boss or prime evil that never shatters into ice on cold death.
/// Reads installed `monstats.txt` when loaded, with an Act/Prime boss fallback before table load.
pub fn is_boss_immune(monstats: &str) -> bool {
    let lower = monstats.to_ascii_lowercase();
    if let Ok(g) = TABLES.lock()
        && let Some(t) = g.as_ref()
    {
        return t.boss_immune.contains(&lower);
    }
    matches!(
        lower.as_str(),
        "andariel"
            | "duriel"
            | "mephisto"
            | "diablo"
            | "diabloclone"
            | "baalcrab"
            | "baalclone"
            | "ubermephisto"
            | "uberdiablo"
            | "uberbaal"
            | "uberandariel"
            | "uberduriel"
            | "izual"
            | "uberizual"
    )
}

/// Selects an icebreak class from the monster's height.
pub fn icebreak_class(height: i32) -> i32 {
    ICEBREAK_BASE_CLASS + height
}

/// The cast plans of [`SHATTER_ROWS`] (key [`plan_key`]). Empty when off.
pub fn plans(read: Read) -> Vec<(u32, std::result::Result<MissilePlan, String>)> {
    if !shatter_on() {
        return Vec::new();
    }
    let missiles = match read(MISSILES_TXT) {
        Ok(b) => tsv_rows(&b),
        Err(e) => return vec![(PLAN_BASE, Err(format!("shatter: {e}")))],
    };
    let map = match json_of(read, MISSILES_JSON) {
        Ok(m) => m,
        Err(e) => return vec![(PLAN_BASE, Err(format!("shatter: {e}")))],
    };
    SHATTER_ROWS
        .iter()
        .map(|name| {
            let Some(m) = missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some(*name)) else {
                return (PLAN_BASE, Err(format!("shatter: missiles.txt has no row {name}")));
            };
            let key = plan_key(int(m, "*ID").unwrap_or(0));
            (key, explosion_plan(read, &map, &missiles, name, key, &format!("shatter {name}")))
        })
        .collect()
}

/// cast start: the plans, and the tables for the deaths noted once (console lines).
pub fn start_plans(read: Read) -> Vec<(u32, std::result::Result<MissilePlan, String>)> {
    if !shatter_on() {
        println!("906 sorccold shatter OFF ({SHATTER_ENV}=0)");
        return Vec::new();
    }
    let plans = plans(read);
    let tables = (|| -> std::result::Result<Tables, String> {
        let ms = tsv_rows(&read("data/global/excel/monstats.txt")?);
        let ms2 = tsv_rows(&read("data/global/excel/monstats2.txt")?);
        let rows = tsv_rows(&read(MISSILES_TXT)?).iter().filter_map(|r| Some((int(r, "*ID")?, r.get("Missile")?.clone()))).collect();
        let planned = plans.iter().filter_map(|(_, p)| p.as_ref().ok().map(|p| p.missile.to_ascii_lowercase())).collect();
        Ok(Tables { height: heights(&ms, &ms2), boss_immune: boss_immune_ids(&ms), rows, planned })
    })();
    match tables {
        Ok(t) => {
            println!("906 sorccold shatter ON ({SHATTER_ENV}=0 off): {} monstats row(s) with a Height, planned {:?}", t.height.len(), t.planned);
            if let Ok(mut g) = TABLES.lock() {
                *g = Some(t);
            }
        }
        Err(e) => println!("906 sorccold shatter WITHHELD (tables: {e})"),
    }
    for (k, p) in &plans {
        match p {
            Ok(p) => println!("906 sorccold shatter plan {}: key {k:#x}, entity {}, program {}, Range {} frames", p.missile, p.entity, p.program, p.range_frames),
            Err(e) => println!("906 sorccold shatter plan WITHHELD ({e})"),
        }
    }
    plans
}

/// Unit `unit` (`monstats` row) died with the freeze state at `world`.
pub fn push_frozen_death(unit: u64, monstats: &str, world: [f32; 3]) {
    if !shatter_on() {
        return;
    }
    if let Ok(mut g) = DEATHS.lock() {
        if g.len() < DEATH_CAP {
            g.push(Death { unit, monstats: monstats.to_owned(), world });
        }
    }
}

/// Whether a frozen death waits for [`take_shatters`].
pub(crate) fn pending() -> bool {
    DEATHS.lock().is_ok_and(|q| !q.is_empty())
}

/// The missiles of the deaths noted since the last call: the icebreak class of the monster's Height, then the smoke.
pub fn take_shatters() -> Vec<Shatter> {
    let deaths = match DEATHS.lock() {
        Ok(mut g) => std::mem::take(&mut *g),
        Err(_) => return Vec::new(),
    };
    if deaths.is_empty() {
        return Vec::new();
    }
    let Ok(g) = TABLES.lock() else { return Vec::new() };
    let Some(t) = g.as_ref() else {
        println!("906 sorccold shatter of {} death(s) WITHHELD (no tables)", deaths.len());
        return Vec::new();
    };
    let mut out = Vec::new();
    for d in deaths {
        let (v, lines) = shatter_of(t, &d);
        for l in lines {
            println!("906 sorccold shatter unit {} {}: {l}", d.unit, d.monstats);
        }
        out.extend(v);
    }
    if let (Some(first), Ok(mut f)) = (out.first_mut(), FIRST.lock()) {
        if *f {
            *f = false;
            first.policies = POLICIES.iter().map(|s| s.to_string()).collect();
        }
    }
    if let (false, Ok(mut q)) = (out.is_empty(), AUDIO_SHATTERS.lock()) {
        q.extend(out.iter().cloned());
        let over = q.len().saturating_sub(AUDIO_CAP);
        q.drain(..over);
    }
    out
}

fn shatter_of(t: &Tables, d: &Death) -> (Vec<Shatter>, Vec<String>) {
    let mut out = Vec::new();
    let mut lines = Vec::new();
    let mut add = |class: i32, lines: &mut Vec<String>| match t.rows.get(&class) {
        Some(row) if t.planned.contains(&row.to_ascii_lowercase()) => {
            lines.push(format!("class {class} {row} at {:?}", d.world));
            out.push(Shatter { unit: d.unit, monstats: d.monstats.clone(), missile: row.clone(), plan_key: plan_key(class), origin: d.world, policies: Vec::new() });
        }
        Some(row) => lines.push(format!("class {class} {row} WITHHELD (not a packed shatter row)")),
        None => lines.push(format!("class {class} WITHHELD (no missiles.txt row)")),
    };
    match t.height.get(&d.monstats.to_ascii_lowercase()) {
        Some(h) => add(icebreak_class(*h), &mut lines),
        None => lines.push("icebreak WITHHELD (no monstats2 Height)".into()),
    }
    let smoke = t.rows.iter().find(|(_, r)| r.eq_ignore_ascii_case(ICEBREAK_SMOKE)).map(|(id, _)| *id);
    match smoke {
        Some(id) => lines.push(format!("class {id} {ICEBREAK_SMOKE} not created (its program has no layers; no sound, no light)")),
        None => lines.push("icebreaksmoke WITHHELD (no missiles.txt row)".into()),
    }
    (out, lines)
}

/// The standing unit of one shatter missile (cast `CastFx::shatter`): the row's Range is its life, the
/// HD entity offset applies, heading +Z (HOST POLICY: the client create's direction is not read).
pub fn shatter_unit(plan: &MissilePlan, s: &Shatter) -> EffectUnit {
    EffectUnit {
        missile: None,
        program: plan.program.clone(),
        anchor: s.origin,
        delay_s: 0.0,
        life_s: plan.range_s(),
        offset: plan.offset,
        track: None,
        missile_frames: Some((plan.range_frames, super::super::super::diablo::CLASSIC_HZ)),
        motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
        running_for_life: false,
        hide_at_end: false,
        light: plan.light.is_some(),
        label: format!("shatter {} ({} unit {})", s.missile, s.monstats, s.unit),
        host_ints: Vec::new(),
        seed: None,
        policies: s.policies.clone(),
        model_missile: false,
    }
}

/// The icebreak programs run with no scene
/// hit (policies above). Off with [`SHATTER_ENV`]=0.
pub fn shatter_host(stem: &str, cfg: &mut InstanceConfig) {
    if !shatter_on() || !SHATTER_PROGRAMS.iter().any(|p| stem.eq_ignore_ascii_case(p)) {
        return;
    }
    cfg.no_scene_hit = true;
}

/// Pack params key part (cast `params` through `atlas_sa_params`).
pub fn params() -> &'static str {
    if shatter_on() { " shatter" } else { "" }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(kv: &[(&str, &str)]) -> BTreeMap<String, String> {
        kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }
    fn tables() -> Tables {
        let ms = vec![row(&[("Id", "hellbovine"), ("MonStatsEx", "hellbovine")]), row(&[("Id", "fallen1"), ("MonStatsEx", "fallen1")]), row(&[("Id", "npc"), ("MonStatsEx", "npc")])];
        let ms2 = vec![row(&[("Id", "hellbovine"), ("Height", "3")]), row(&[("Id", "fallen1"), ("Height", "1")]), row(&[("Id", "npc"), ("Height", "0")])];
        let rows = [(271, "monglacialspike"), (272, "icebreaksmall"), (273, "icebreakmedium"), (274, "icebreaklarge"), (275, "icebreaksmoke")].iter().map(|(i, n)| (*i, n.to_string())).collect();
        Tables { height: heights(&ms, &ms2), boss_immune: boss_immune_ids(&ms), rows, planned: SHATTER_ROWS.iter().map(|s| s.to_string()).collect() }
    }
    #[test]
    fn height_selects_the_icebreak_class() {
        let t = tables();
        assert_eq!(t.height.get("hellbovine"), Some(&3));
        let (v, _) = shatter_of(&t, &Death { unit: 5, monstats: "HellBovine".into(), world: [1.0, 0.0, 2.0] });
        let got: Vec<(&str, u32)> = v.iter().map(|s| (s.missile.as_str(), s.plan_key)).collect();
        assert_eq!(got, vec![("icebreaklarge", PLAN_BASE + 274)]);
        let (v, _) = shatter_of(&t, &Death { unit: 6, monstats: "fallen1".into(), world: [0.0; 3] });
        assert_eq!(v[0].missile, "icebreaksmall");
    }
    #[test]
    fn unplanned_class_is_withheld_and_smoke_not_created() {
        let t = tables();
        let (v, lines) = shatter_of(&t, &Death { unit: 7, monstats: "npc".into(), world: [0.0; 3] });
        assert!(v.is_empty());
        assert!(lines[0].contains("271 monglacialspike WITHHELD"), "{lines:?}");
        assert!(lines[1].contains("icebreaksmoke not created"), "{lines:?}");
        let (v, lines) = shatter_of(&t, &Death { unit: 8, monstats: "unknown".into(), world: [0.0; 3] });
        assert!(v.is_empty());
        assert!(lines[0].contains("no monstats2 Height"));
    }
    #[test]
    fn host_profile_only_for_icebreak_programs() {
        let mut c = InstanceConfig::default();
        shatter_host("fx_ice_arrow_explode", &mut c);
        assert!(c.host_ints.is_empty());
        shatter_host("fx_ice_break_large", &mut c);
        if shatter_on() {
            assert!(c.no_scene_hit);
            assert!(c.host_ints.is_empty());
        }
    }
    #[test]
    fn act4_and_act5_bosses_are_cold_shatter_immune() {
        for boss in [
            "diablo",
            "diabloclone",
            "uberdiablo",
            "izual",
            "uberizual",
            "baalcrab",
            "baalclone",
            "uberbaal",
        ] {
            assert!(is_boss_immune(boss), "expected {boss} to be immune to cold shatter");
        }
        assert!(!is_boss_immune("fallen1"));
        assert!(!is_boss_immune("overseer1"));
    }
}
