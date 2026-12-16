//! CPU-only census: packages every `.particles` file a mod's `data/hd/**/*.json` references.
//!
//! Usage: `particle-pack-census [--mod-dir DIR] [--cache-dir DIR]` (env `D2R_MOD_DIR`, `D2R_GAME_FILES`).
//! Prints one JSON line per file and a final `{"summary": ...}` line grouped by refusal text.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use d2r_assets::prepared::{Cache, InstalledGame, Inputs, Mode, Outputs, Preparer};
use d2r_particles::pvm::InstanceConfig;
use d2r_render_skills::prepared::packaging::{self, EffectSpec, PackOptions};
use serde_json::{json, Value};

fn collect_json(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_json(&path, out)?;
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
            out.push(path);
        }
    }
    Ok(())
}

fn collect_particles(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::String(s) if s.to_ascii_lowercase().ends_with(".particles") => {
            out.insert(s.replace('\\', "/").to_ascii_lowercase());
        }
        Value::Array(a) => a.iter().for_each(|x| collect_particles(x, out)),
        Value::Object(o) => o.values().for_each(|x| collect_particles(x, out)),
        _ => {}
    }
}

fn pack_options() -> PackOptions {
    PackOptions {
        uber_fresnel_bools: true,
        soft_billboards: true,
        default_billboard_mode0: true,
        default_billboard_mode2: true,
        axial_quads: true,
        painted_meshes: true,
        soft_all_records: true,
        cinematic_fastlit_billboards: true,
        default_mesh_adapter: true,
        ..Default::default()
    }
}

struct Census {
    sources: Vec<String>,
    results: Mutex<Vec<(String, Result<usize, String>)>>,
}

impl Preparer for Census {
    fn kind(&self) -> String {
        "particle-pack-census".into()
    }
    fn version(&self) -> u32 {
        1
    }
    fn params(&self) -> Vec<u8> {
        serde_json::to_vec(&(packaging::pack_params(), &self.sources)).unwrap()
    }
    fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
        let session = packaging::Session::new(input, "census")?;
        let opt = pack_options();
        for (n, source) in self.sources.iter().enumerate() {
            let spec = EffectSpec {
                key: format!("census{n:05}"),
                source: source.clone(),
                frames: 60,
                sim: InstanceConfig::default(),
                soft_ps: true,
                atlas_screen_aligned: true,
                lit: true,
                withhold_capsule_quads: false,
            };
            let res = packaging::pack_with(&session, &spec, &opt, out).map_err(|e| e.0);
            let line = match &res {
                Ok(n) => json!({"path": source, "ok": true, "records": n, "error": null}),
                Err(e) => json!({"path": source, "ok": false, "records": null, "error": e}),
            };
            println!("{line}");
            self.results.lock().unwrap().push((source.clone(), res));
        }
        Ok(())
    }
}

fn arg_or_env(flag: &str, env: &str) -> Option<PathBuf> {
    let args: Vec<String> = std::env::args().collect();
    let cli = args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(PathBuf::from);
    cli.or_else(|| std::env::var_os(env).filter(|v| !v.is_empty()).map(PathBuf::from))
}

fn run() -> Result<(), String> {
    let mod_dir = arg_or_env("--mod-dir", "D2R_MOD_DIR").ok_or("set --mod-dir or D2R_MOD_DIR")?;
    let cache_dir = arg_or_env("--cache-dir", "D2R_CENSUS_CACHE").unwrap_or_else(|| std::env::temp_dir().join("particle-pack-census"));

    let games = d2r_assets::gamefiles::init_from_env().map_err(|e| e.0)?.ok_or("D2R_GAME_FILES is not set")?;
    let manifest = d2_mod::ModManifest::load_from_file(&mod_dir.join("mod.toml")).map_err(|e| format!("{}: {e}", mod_dir.display()))?;
    let roots = d2_mod::resolve_asset_overlays([(mod_dir.as_path(), &manifest)]).map_err(|e| e.to_string())?;
    games.mount_overlays(&roots).map_err(|e| e.0)?;

    let mut json_files = Vec::new();
    collect_json(&mod_dir.join("data/hd"), &mut json_files).map_err(|e| format!("scan data/hd: {e}"))?;
    json_files.sort();
    let mut sources = BTreeSet::new();
    for file in &json_files {
        let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => collect_particles(&v, &mut sources),
            Err(e) => eprintln!("skip {}: {e}", file.display()),
        }
    }
    eprintln!("{} json files, {} distinct .particles references", json_files.len(), sources.len());

    let census = Census { sources: sources.into_iter().collect(), results: Mutex::default() };
    let cache = Cache::open(&cache_dir, Mode::Verify).map_err(|e| e.0)?;
    cache.ensure(&census, &InstalledGame).map_err(|e| e.0)?;

    let results = census.results.into_inner().unwrap();
    let mut refusals: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (path, res) in &results {
        if let Err(e) = res {
            refusals.entry(e.as_str()).or_default().push(path.as_str());
        }
    }
    let ok = results.iter().filter(|(_, r)| r.is_ok()).count();
    let groups: Vec<Value> = refusals.iter().map(|(text, paths)| json!({"error": text, "count": paths.len(), "paths": paths})).collect();
    println!("{}", json!({"summary": {"total": results.len(), "ok": ok, "refused": results.len() - ok, "refusals": groups}}));
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("particle-pack-census: {e}");
        std::process::exit(1);
    }
}

#[test]
#[ignore = "reads the installed game (D2R_GAME_FILES)"]
fn capture_and_cast_use_transform_and_scene_hosts() {
    use d2r_particles::pvm::{EffectInstance, EffectProgram};
    use d2r_render_skills::map_particles::cast;
    use std::sync::Arc;

    let game = d2r_assets::gamefiles::require();
    let sources = vec![
        "data/hd/vfx/particles/missiles/lightning_strike/lightningstrike.particles".to_string(),
        "data/hd/vfx/particles/missiles/poison_nova/fx_poison_nova.particles".to_string(),
    ];
    for (i, path) in sources.iter().enumerate() {
        let program = Arc::new(EffectProgram::bind(&game.read(path).unwrap()).unwrap());
        assert!(EffectInstance::new(program.clone(), InstanceConfig::default()).is_err());
        if i == 0 {
            for symbol in ["xform_w2l_f_masked_float3_int_pCtxS", "dxformdt_w2l_f_masked_float3_int_pCtxS"] {
                assert!(program.probe_host_functions.iter().any(|s| s == symbol));
            }
        } else {
            assert_eq!(program.reference_stubs, ["view.axisSide_int_SceneCtx"]);
        }
        let mut live = cast::new_instance(program, InstanceConfig::default()).unwrap();
        assert!(!live.cfg.allow_reference_stubs);
        for _ in 0..60 {
            live.tick_frame(1.0 / 60.0).unwrap();
        }
    }
    let census = Census { sources, results: Mutex::default() };
    let dir = std::env::temp_dir().join("particle-pack-host-test");
    Cache::open(&dir, Mode::Verify).unwrap().ensure(&census, &InstalledGame).unwrap();
    let rows = census.results.into_inner().unwrap();
    assert_eq!(rows.len(), 2);
    for (path, result) in rows {
        assert!(matches!(result, Ok(n) if n > 0), "{path}: {result:?}");
    }
}
