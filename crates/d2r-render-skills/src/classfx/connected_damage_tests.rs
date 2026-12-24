//! Every skill with its own cast code must draw in a connected client, which has a collision grid but no damage tables.
use crate::map_particles::cast::{Release, SKILLS_TXT, MISSILES_TXT};
use crate::map_particles::castapi::{CastInput, lookup_skill};
use crate::map_player_hit::{server_owned_resources, set_server_owned_resources};
use crate::map_units::{D2Seed, UnitRegistry, with_units};
use d2r_game::walkability::CollisionGrid;
use std::collections::BTreeMap;
use std::sync::Arc;

#[test]
#[ignore = "reads the installed tables and changes process-global skill and unit state; run alone (D2R_TEST_MOD_DIR adds a mod's data)"]
fn connected_casts_never_need_local_damage_tables() {
    let game = d2r_assets::gamefiles::require();
    if let Some(dir) = std::env::var_os("D2R_TEST_MOD_DIR").map(std::path::PathBuf::from) {
        let manifest = d2_mod::ModManifest::load_from_file(&dir.join("mod.toml")).unwrap();
        game.mount_overlays(&d2_mod::resolve_asset_overlays([(dir.as_path(), &manifest)].into_iter()).unwrap()).unwrap();
    }
    let files = std::cell::RefCell::new(BTreeMap::new());
    let read = |path: &str| files.borrow_mut().entry(path.to_owned()).or_insert_with(|| game.read(path).map_err(|e| e.to_string())).clone();
    let mut plans: BTreeMap<_, _> = super::class_plans(&read, true).into_iter().chain(crate::map_particles::castapi::amazon::plans(&read, false)).collect();
    let text = |path: &str| String::from_utf8_lossy(&read(path).unwrap()).into_owned();
    let tables = crate::map_monsters::damage_tables(&text(SKILLS_TXT), &text(MISSILES_TXT), None, 20).unwrap();
    let grid = Arc::new(CollisionGrid { width: 128, height: 128, flags: vec![0; 128 * 128], known: vec![1; 128 * 128], sha256: String::new() });
    let owned = server_owned_resources();
    let old = with_units(|reg| std::mem::replace(reg, UnitRegistry::new()));
    let (mut tested, mut refused, mut needs_tables_offline) = (0, Vec::new(), Vec::new());
    for id in 0..1000 {
        let Some(skill) = lookup_skill(id) else { continue };
        let Ok(plan) = plans.remove(&id).unwrap_or_else(|| skill.plan(&read)) else { continue };
        let cast = CastInput {
            origin: [129., 0., 129.], target: [149., 0., 129.], facing: [1., 0., 0.],
            release: Release { time: 0.3, bone: String::new(), offset: [0.; 3] }, release_rel: None,
            clip: "hth_cast".into(), clip_s: 1., caster: plan.caster.clone(), grid: Some(grid.clone()),
        };
        let [offline, with, without] = [(false, None), (true, Some(tables.clone())), (true, None)].map(|(owned, tables)| {
            set_server_owned_resources(owned);
            with_units(|reg| {
                *reg = UnitRegistry::new();
                reg.set_damage_tables(tables, D2Seed::for_unit(id.into(), 0));
            });
            (skill.spawn(&plan, &cast).and_then(Result::err), skill.ticker(&plan, &cast).is_some())
        });
        tested += 1;
        println!("connected cast {id} {}: refusal and ticker with tables {with:?}, without {without:?}, offline without {offline:?}", plan.skill_name);
        if with != without {
            refused.push((id, plan.skill_name.clone(), with, without.clone()));
        }
        if offline != without {
            needs_tables_offline.push(id);
        }
    }
    with_units(|reg| *reg = old);
    set_server_owned_resources(owned);
    println!("connected casts tested: {tested}; refused only offline: {needs_tables_offline:?}");
    assert_eq!(needs_tables_offline.contains(&super::blessed_hammer::ID), super::retail(super::blessed_hammer::ID));
    assert!(refused.is_empty(), "refused without local damage tables: {refused:#?}");
}
