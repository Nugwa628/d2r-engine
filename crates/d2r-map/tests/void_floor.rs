//! Void-floor probe (ignored; needs `D2R_GAME_FILES`, optionally `D2R_MOD_DIR` = a mod package dir): levels whose layout
//! declares no `interiorRooms` must assemble with no `room_ground` rows and no outdoor ground-plane placement.
//! Run: `cargo test -p d2r-map --test void_floor -- --ignored --nocapture`.

use d2r_map::generation::seed_pairing::UserSeed;
use d2r_map::generation::seed_world::{PlanOptions, SeedGenerator, level_slug};
use d2r_map::generation::window_producer::{EngineConfig, ProducerInputs, TerrainCompute, WindowEngine, variation_factory};
use d2r_map::generation::window_packets::RingOutputs;
use d2r_map::generation::world::WorldConfig;
use std::path::PathBuf;
use std::sync::Arc;

const GROUND_PLANE: &str = "outdoor_lod0";

struct NoRing;
impl TerrainCompute for NoRing {
    fn compute(&self, _packet: &[u8]) -> d2r_map::generation::window_producer::Result<RingOutputs> {
        Err(d2r_map::generation::window_producer::ProducerError::Failed("assembly probe computes no rings".into()))
    }
    fn label(&self) -> String {
        "void_floor no-ring stub".into()
    }
}

/// Returns (room_ground rows, ground-plane placements, total placements) of piece 0 of `level`.
fn probe(level: i32) -> Result<(usize, Vec<String>, usize), Box<dyn std::error::Error>> {
    let root = PathBuf::from(std::env::var("D2R_WINDOW_FIXTURE_ROOT").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../..").into()));
    let mut g = SeedGenerator::open(&root)?;
    let inputs = ProducerInputs::from_window_sources(&root, WorldConfig::default(), Arc::new(NoRing))?;
    let opts = PlanOptions { variation: variation_factory(inputs.source.clone()) };
    let sp = g.level_plan(UserSeed::CommandLine(4864), 0, level, &opts)?;
    let pieces = sp.layout.to_map_plan().pieces.len();
    let engine = WindowEngine::new(inputs.with_plan(sp.plan)?, EngineConfig::default());
    let piece = engine.piece(0)?;
    let a = piece.record.assembly.as_ref().ok_or("not assembled")?;
    let ground: Vec<String> = a.placements.iter().map(|p| p.row.resolved_model.to_string()).filter(|m| m.contains(GROUND_PLANE)).collect();
    println!("level {level} {}: {pieces} plan pieces, {} placements, {} room_ground, {} ground-plane placements", level_slug(level).unwrap_or("?"), a.placements.len(), a.room_ground.len(), ground.len());
    Ok((a.room_ground.len(), ground, a.placements.len()))
}

fn expect_no_ground(level: i32, label: &str) {
    let (rooms, ground, placed) = probe(level).unwrap_or_else(|e| panic!("{label}: level {level}: {e}"));
    assert!(placed > 0, "{label}: level {level} assembled no placements at all");
    assert_eq!(rooms, 0, "{label}: level {level} emitted room_ground rows");
    assert!(ground.is_empty(), "{label}: level {level} placed ground planes: {ground:?}");
}

// One test: the overlay mounts once per process, so the retail pass must run first.
#[test]
#[ignore = "needs D2R_GAME_FILES (installed game storage); D2R_MOD_DIR enables the overlay pass; run alone"]
fn void_levels_have_no_room_ground() -> Result<(), Box<dyn std::error::Error>> {
    let gf = d2r_assets::gamefiles::require();
    assert!(!gf.has_overlays(), "retail pass must run without an overlay");
    expect_no_ground(74, "retail");
    println!("retail level 74: zero room_ground, zero ground-plane placements");

    let Some(dir) = std::env::var_os("D2R_MOD_DIR").map(PathBuf::from).filter(|d| !d.as_os_str().is_empty()) else {
        println!("D2R_MOD_DIR unset: overlay pass skipped");
        return Ok(());
    };
    let mut manager = d2_mod::ModManager::new(d2_mod::global_hooks().clone());
    manager.register_manifest(d2_mod::ModManifest::load_from_file(&dir.join("mod.toml"))?, Some(dir))?;
    manager.enable_all()?;
    gf.mount_mod_overlays(&manager)?;
    assert!(gf.has_overlays(), "overlay did not mount");
    expect_no_ground(65, "overlay");
    println!("overlay level 65: zero room_ground, zero ground-plane placements");
    Ok(())
}
