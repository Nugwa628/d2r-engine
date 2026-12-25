//! One row per learnable skill of the installed (or modded) tables: what the live cast path draws, and what it refuses and why.
use crate::map_particles::cast::{int, tsv_rows, Release, SKILLS_TXT};
use crate::map_particles::castapi::{CastInput, GenericCast};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

type Row = BTreeMap<String, String>;

const HEAD: &str = "class\tid\tskill\tkind\tcast units\tcast programs\tcast refused\tcast overlay\tstate overlays\tprograms";

fn cell<'a>(row: &'a Row, key: &str) -> &'a str {
    row.get(key).map_or("", |v| v.trim())
}

fn short(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program).trim_end_matches(".particles")
}

fn placed(generic: &GenericCast, cast: &CastInput) -> Result<Vec<crate::map_particles::castapi::EffectUnit>, String> {
    let mut units = generic.spawn(cast)?;
    units.extend(generic.ground_hits(cast, &units)?);
    Ok(units)
}

/// The units of one cast and of its range-end contacts, or of one of its periodic server events.
fn units(read: super::Read, id: u32) -> Result<Vec<crate::map_particles::castapi::EffectUnit>, String> {
    let cast = CastInput {
        origin: [129., 0., 129.], target: [149., 0., 129.], facing: [1., 0., 0.],
        release: Release { time: 0.3, bone: String::new(), offset: [0.; 3] }, release_rel: None,
        clip: "hth_cast".into(), clip_s: 1., caster: None, grid: None,
    };
    if crate::map_particles::generic::draws_no_missile(read, id)? {
        return Ok(Vec::new());
    }
    match GenericCast::resolve(read, id) {
        Ok(generic) => placed(&generic, &cast),
        Err(e) => placed(&GenericCast::resolve_event(read, id, 0)?.ok_or(e)?, &cast),
    }
}

/// The table row of one skill, and whether an active skill places no cast unit.
fn audit(read: super::Read, id: u32, row: &Row, states: &[Row], overlays: &[Row]) -> (String, bool) {
    let kind = if int(row, "passive") == Some(1) { "passive" } else if cell(row, "anim").is_empty() { "aura" } else { "active" };
    let overlay = |name: &str| match super::named_overlay_programs(read, name, overlays) {
        Ok((_, programs)) => format!("{name}={}", programs.iter().map(|p| short(&p.program)).collect::<Vec<_>>().join("+")),
        Err(e) => format!("{name} MISSING {e}"),
    };
    let (spawned, refused) = units(read, id).map_or_else(|e| (Vec::new(), e), |u| (u, String::new()));
    let undrawn = kind == "active" && spawned.is_empty() && !crate::map_particles::generic::draws_no_missile(read, id).unwrap_or(false);
    let kind = if kind == "active" && spawned.is_empty() && !undrawn { "no missile" } else { kind };
    if std::env::var("D2R_SKILL_AUDIT_UNITS").is_ok_and(|ids| ids.split(',').any(|i| i == id.to_string())) {
        for u in &spawned {
            println!("unit {id} {} {} at {:?} +{:?} delay {:.2} life {:.2} scale {:.2} end {:?}", short(&u.program), u.missile.as_deref().unwrap_or("-"), u.anchor, u.offset, u.delay_s, u.life_s, u.motion.scale_at(0.), u.motion.path(u.life_s).0);
        }
    }
    let (mut count, mut programs) = (BTreeMap::<String, usize>::new(), BTreeSet::new());
    for unit in &spawned {
        let name = if unit.program.is_empty() { format!("model:{}", unit.missile.as_deref().unwrap_or("?")) } else { short(&unit.program).to_owned() };
        *count.entry(name).or_default() += 1;
        programs.insert(unit.program.as_str());
    }
    let mut held = Vec::new();
    for column in ["aurastate", "auratargetstate", "passivestate"].into_iter().filter(|c| !cell(row, c).is_empty()) {
        let Some(state) = states.iter().find(|s| cell(s, "state").eq_ignore_ascii_case(cell(row, column))) else { continue };
        held.extend(["castoverlay", "overlay1", "overlay2", "removerlay"].into_iter().filter(|p| !cell(state, p).is_empty())
            .map(|part| format!("{column}.{part}:{}", overlay(cell(state, part)))));
    }
    let caster = Some(cell(row, "castoverlay")).filter(|n| !n.is_empty()).map_or_else(|| "-".to_owned(), overlay);
    let fields = [
        cell(row, "charclass").to_owned(), id.to_string(), cell(row, "skill").to_owned(), kind.to_owned(), spawned.len().to_string(),
        count.iter().map(|(p, n)| format!("{p} x{n}")).collect::<Vec<_>>().join(", "), refused, caster, held.join("; "),
        programs.into_iter().collect::<Vec<_>>().join(" "),
    ];
    (fields.join("\t"), undrawn)
}

#[test]
#[ignore = "reads the installed tables (D2R_TEST_MOD_DIR adds a mod's data, D2R_SKILL_AUDIT_OUT names the table it writes)"]
fn every_learnable_skill_names_what_it_draws() {
    let game = d2r_assets::gamefiles::require();
    if let Some(dir) = std::env::var_os("D2R_TEST_MOD_DIR").map(std::path::PathBuf::from) {
        let manifest = d2_mod::ModManifest::load_from_file(&dir.join("mod.toml")).unwrap();
        game.mount_overlays(&d2_mod::resolve_asset_overlays([(dir.as_path(), &manifest)].into_iter()).unwrap()).unwrap();
    }
    let _tables = crate::map_particles::shared_tsv::Load::enter();
    let files = Mutex::new(BTreeMap::<String, Result<Vec<u8>, String>>::new());
    let read = |path: &str| {
        let cached = files.lock().unwrap().get(path).cloned();
        cached.unwrap_or_else(|| {
            let found = game.read(path).map_err(|e| e.to_string());
            files.lock().unwrap().insert(path.to_owned(), found.clone());
            found
        })
    };
    let rows = |path: &str| tsv_rows(&read(path).unwrap());
    let (skills, states, overlays) = (rows(SKILLS_TXT), rows(super::STATES_TXT), rows(super::OVERLAY_TXT));
    let learnable: Vec<(u32, &Row)> = skills.iter()
        .filter(|r| !cell(r, "charclass").is_empty() && !cell(r, "skilldesc").is_empty())
        .filter_map(|r| Some((u32::try_from(int(r, "*Id")?).ok()?, r)))
        .filter(|&(id, _)| !super::retail(id))
        .collect();
    let (next, found) = (std::sync::atomic::AtomicUsize::new(0), Mutex::new(BTreeMap::new()));
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| while let Some(&(id, row)) = learnable.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                let audited = crate::map_particles::generic::with_targets(&[[145., 0., 131.]], || audit(&read, id, row, &states, &overlays));
                found.lock().unwrap().insert(id, audited);
            });
        }
    });
    let found = found.into_inner().unwrap();
    let text = std::iter::once(HEAD).chain(found.values().map(|(line, _)| line.as_str())).collect::<Vec<_>>().join("\n");
    let packed: BTreeMap<u32, _> = super::class_plans(&read, false).into_iter().filter_map(|(id, plan)| Some((id, plan.ok()?))).collect();
    for &(id, row) in &learnable {
        let (Some(plan), Ok(cast)) = (packed.get(&id), crate::map_particles::castapi::resolve_pack_plan(&read, id)) else { continue };
        let held: BTreeSet<&str> = plan.all().into_iter().map(|p| p.program.as_str()).collect();
        let missing = cast.all().into_iter().filter(|p| !held.contains(p.program.as_str())).count();
        assert_eq!(missing, 0, "skill {id} {}: programs its class plan does not pack", cell(row, "skill"));
    }
    let mut plans: Vec<_> = learnable.iter().filter_map(|&(id, _)| crate::map_particles::castapi::resolve_pack_plan(&read, id).ok()).collect();
    for (key, plan) in crate::map_particles::cast::unit_overlay_plans_test(&read) {
        match plan {
            Ok(plan) => plans.push(plan),
            Err(refused) => println!("unit overlay {key:x} not prepared: {refused}"),
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| while let Some(plan) = plans.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                for (program, why) in crate::map_particles::cast::unbound_programs(std::path::Path::new("."), plan) {
                    println!("not bound {} {}: {program}: {why}", plan.skill, plan.skill_name);
                }
            });
        }
    });
    println!("{} skills, {} active ones place no cast unit", found.len(), found.values().filter(|(_, undrawn)| *undrawn).count());
    match std::env::var_os("D2R_SKILL_AUDIT_OUT") {
        Some(path) => std::fs::write(path, text).unwrap(),
        None => println!("{text}"),
    }
}
