//! Headless census of a mod overlay mounted on the installed game (needs `D2R_GAME`, `D2R_GAME_FILES`, `D2R_MOD_DIR`; run with `--ignored`).
use d2r_assets::gamefiles::{self, GameFiles};
use d2r_assets::gr2::Reader;
use d2r_assets::model::read_model;
use d2r_assets::source::{AssetBytes, AssetSource, ExtractedFolder};
use d2r_map::environment::EnvironmentData;
use d2r_map::generation::collision::parse_dt1_collision;
use d2r_map::generation::floors::parse_dt1_identities;
use d2r_map::generation::outdoor_official::{load_preset_ds1, PresetDs1};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const TILES: &str = "data/global/tiles/";
const PRESETS: &str = "data/hd/env/preset/";
const BIOMES: &str = "data/hd/env/biome/";
const ENV_MODELS: &str = "data/hd/env/model/";
/// HD world units per DS1 tile.
const UNITS_PER_TILE: f64 = 10.0;
/// Tiles an HD preset may reach past its DS1 grid (retail's largest is 21 units).
const MAX_OVERHANG_TILES: f64 = 3.0;

struct Overlay {
    gf: &'static GameFiles,
    /// Every lower-case virtual path the mounted overlay adds or replaces.
    names: Vec<String>,
}

impl Overlay {
    fn with_ext<'a>(&'a self, dir: &'a str, ext: &'a str) -> impl Iterator<Item = &'a String> {
        self.names.iter().filter(move |n| n.starts_with(dir) && n.ends_with(ext))
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.gf.read(name).map_err(|e| e.0)
    }
}

fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let e = e.unwrap();
        let name = format!("{rel}/{}", e.file_name().to_string_lossy().to_ascii_lowercase());
        if e.file_type().unwrap().is_dir() {
            walk(&e.path(), &name, out);
        } else {
            out.push(name);
        }
    }
}

fn overlay() -> &'static Overlay {
    static O: OnceLock<Overlay> = OnceLock::new();
    O.get_or_init(|| {
        assert!(std::env::var_os("D2R_GAME").is_some_and(|v| !v.is_empty()), "D2R_GAME is not set");
        let dir = PathBuf::from(std::env::var_os("D2R_MOD_DIR").expect("D2R_MOD_DIR is not set"));
        let gf = gamefiles::require();
        let manifest = d2_mod::ModManifest::load_from_file(&dir.join("mod.toml")).expect("mod.toml");
        let roots = d2_mod::resolve_asset_overlays([(dir.as_path(), &manifest)]).expect("resolve overlays");
        gf.mount_overlays(&roots).expect("mount overlays");
        let mut names = Vec::new();
        for r in &roots {
            walk(&r.dir, r.virtual_prefix.trim_matches('/').to_ascii_lowercase().as_str(), &mut names);
        }
        names.sort();
        names.dedup();
        eprintln!("overlay: {} roots, {} files mounted from the mod package", roots.len(), names.len());
        Overlay { gf, names }
    })
}

/// The `lvlprest` rows as `(def, name, [File1..File6])`.
fn lvlprest_rows(text: &str) -> Result<Vec<(i64, String, Vec<String>)>, String> {
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().ok_or("empty lvlprest")?.split('\t').collect();
    let col = |n: &str| head.iter().position(|h| *h == n).ok_or(format!("lvlprest column {n}"));
    let (name, def) = (col("Name")?, col("Def")?);
    let files = (1..=6).map(|i| col(&format!("File{i}"))).collect::<Result<Vec<_>, _>>()?;
    let mut rows = Vec::new();
    for l in lines {
        let c: Vec<&str> = l.split('\t').collect();
        let Some(d) = c.get(def).and_then(|s| s.trim().parse::<i64>().ok()) else { continue };
        let f = files.iter().map(|&i| c.get(i).unwrap_or(&"").trim().replace('\\', "/").to_ascii_lowercase()).collect();
        rows.push((d, c.get(name).unwrap_or(&"").to_string(), f));
    }
    Ok(rows)
}

/// World extent `[min_x, min_z, max_x, max_z]` of the entity transforms of an HD preset.
fn entity_extent(preset: &Value) -> Option<[f64; 4]> {
    let mut e: Option<[f64; 4]> = None;
    for ent in preset["entities"].as_array()? {
        for c in ent["components"].as_array().into_iter().flatten() {
            if c["type"] != "TransformDefinitionComponent" {
                continue;
            }
            let (Some(x), Some(z)) = (c["position"]["x"].as_f64(), c["position"]["z"].as_f64()) else { continue };
            let b = e.get_or_insert([x, z, x, z]);
            *b = [b[0].min(x), b[1].min(z), b[2].max(x), b[3].max(z)];
        }
    }
    e
}

/// How far (HD units) the entity extent of a preset reaches past a DS1 grid of `w x h` tiles; 0 when inside.
fn preset_overhang(extent: [f64; 4], w: i32, h: i32) -> f64 {
    let (fw, fh) = (f64::from(w) * UNITS_PER_TILE, f64::from(h) * UNITS_PER_TILE);
    [-extent[0], -extent[1], extent[2] - fw, extent[3] - fh].into_iter().fold(0.0, f64::max)
}

/// Text of the retail preset of an overlay preset path, also with its first path component dropped (a mod folder).
fn retail_preset_text(gf: &GameFiles, overlay_path: &str) -> Option<String> {
    let rel = overlay_path.strip_prefix(PRESETS)?;
    let stripped = rel.split_once('/').map(|(_, r)| r);
    [Some(rel), stripped].into_iter().flatten().find_map(|r| gf.read_base(&format!("{PRESETS}{r}")).ok()).map(|b| String::from_utf8_lossy(&b).to_ascii_lowercase())
}

/// The retail (overlay-free) game files as a source.
struct Retail(&'static GameFiles);
impl AssetSource for Retail {
    fn read(&mut self, name: &str) -> d2r_assets::Result<AssetBytes> {
        self.0.read_base(name).map(|b| AssetBytes::new(name, b))
    }
}

fn ds1_problem(d: &PresetDs1) -> Option<String> {
    let cells = (d.width.max(0) * d.height.max(0)) as usize;
    if d.width <= 0 || d.height <= 0 {
        return Some(format!("size {} x {}", d.width, d.height));
    }
    let bad: Vec<String> = std::iter::once(("floor0", d.floor0.len()))
        .chain(d.walls.iter().flat_map(|(w, o)| [("wall", w.len()), ("orient", o.len())]))
        .filter(|(_, n)| *n != cells)
        .map(|(k, n)| format!("{k} has {n} cells, expected {cells}"))
        .collect();
    (!bad.is_empty()).then(|| bad.join("; "))
}

#[test]
fn lvlprest_rows_parse_file_columns() {
    let text = "Name\tDef\tFile1\tFile2\tFile3\tFile4\tFile5\tFile6\nNone\t0\t0\t0\t0\t0\t0\t0\nTown\t1\tAct1\\Town\\A.ds1\t0\t0\t0\t0\t0\nbad\tx\t0\t0\t0\t0\t0\t0\n";
    let rows = lvlprest_rows(text).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1], (1, "Town".into(), vec!["act1/town/a.ds1".into(), "0".into(), "0".into(), "0".into(), "0".into(), "0".into()]));
    assert!(lvlprest_rows("Name\tDef\n").is_err());
}

#[test]
fn overhang_measures_only_entities_outside_the_footprint() {
    assert_eq!(preset_overhang([0.0, 0.0, 40.0, 40.0], 9, 9), 0.0);
    assert_eq!(preset_overhang([-3.0, 0.0, 400.0, 40.0], 9, 9), 310.0);
    let p: Value = serde_json::json!({"entities": [{"components": [{"type": "TransformDefinitionComponent", "position": {"x": 3.0, "z": 7.0}}]}]});
    assert_eq!(entity_extent(&p), Some([3.0, 7.0, 3.0, 7.0]));
    assert_eq!(entity_extent(&serde_json::json!({"entities": []})), None);
}

#[test]
#[ignore = "reads the installed game and the mod package (D2R_GAME, D2R_GAME_FILES, D2R_MOD_DIR)"]
fn mod_overlay_map_census() {
    let o = overlay();
    let mut failures: Vec<String> = Vec::new();
    let mut findings: Vec<String> = Vec::new();

    // DS1: every overlay room file decodes and its layers cover the grid.
    let mut folder = ExtractedFolder::new(o.gf.mirror()).expect("extracted folder");
    let ds1s: Vec<&String> = o.with_ext(TILES, ".ds1").collect();
    let mut ds1_size: BTreeMap<&str, (i32, i32)> = BTreeMap::new();
    let (mut walls, mut objects) = (0, 0);
    for n in &ds1s {
        match load_preset_ds1(&mut folder, &n[TILES.len()..]) {
            Ok(d) => {
                if let Some(why) = ds1_problem(&d) {
                    failures.push(format!("ds1 {n}: {why}"));
                }
                walls += d.walls.len();
                objects += d.objects.len();
                ds1_size.insert(n, (d.width, d.height));
            }
            Err(e) => failures.push(format!("ds1 {n}: {e:?}")),
        }
    }
    eprintln!("ds1: {} files, {} decoded, {walls} wall layers, {objects} objects", ds1s.len(), ds1_size.len());

    // DT1: header table parses two ways and agrees on the tile count.
    let dt1s: Vec<&String> = o.with_ext(TILES, ".dt1").collect();
    let (mut dt1_ok, mut dt1_tiles) = (0, 0);
    for n in &dt1s {
        let parsed = o.read(n).and_then(|b| {
            let t = parse_dt1_collision(&b).map_err(|e| format!("{e:?}"))?;
            let i = parse_dt1_identities(&b).map_err(|e| format!("{e:?}"))?;
            if t.len() != i.len() || t.is_empty() {
                return Err(format!("{} collision tiles vs {} identities", t.len(), i.len()));
            }
            Ok(t.len())
        });
        match parsed {
            Ok(c) => {
                dt1_ok += 1;
                dt1_tiles += c;
            }
            Err(e) => failures.push(format!("dt1 {n}: {e}")),
        }
    }
    eprintln!("dt1: {} files, {dt1_ok} decoded, {dt1_tiles} tiles", dt1s.len());

    // HD presets: valid JSON, a biome record, and every model they place resolves.
    let preset_files: Vec<&String> = o.with_ext(PRESETS, ".json").collect();
    let mut preset_biomes: BTreeSet<String> = BTreeSet::new();
    let (mut entities, mut placed_models) = (0, BTreeSet::new());
    for n in &preset_files {
        let v: Value = match o.read(n).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
            Ok(v) => v,
            Err(e) => {
                failures.push(format!("preset {n}: {e}"));
                continue;
            }
        };
        match v["biomeFilename"].as_str() {
            Some(b) if v["type"] == "Preset" => {
                preset_biomes.insert(b.to_ascii_lowercase());
            }
            _ => failures.push(format!("preset {n}: not a Preset with a biomeFilename")),
        }
        for e in v["entities"].as_array().into_iter().flatten().chain(std::iter::once(&v["terrain"])) {
            entities += 1;
            for c in e["components"].as_array().into_iter().flatten() {
                let Some(m) = c["filename"].as_str().filter(|_| c["type"] == "ModelDefinitionComponent") else { continue };
                let m = m.to_ascii_lowercase();
                let lod0 = format!("{}_lod0.model", m.strip_suffix(".model").unwrap_or(&m));
                if !placed_models.insert(m.clone()) || (!m.is_empty() && (o.gf.contains(&m) || o.gf.contains(&lod0))) {
                    continue;
                }
                let dangling_in_retail = retail_preset_text(o.gf, n).is_some_and(|t| !m.is_empty() && t.contains(&m));
                let why = format!("model {m:?} placed by {n} ({}) is in neither overlay nor game", e["name"].as_str().unwrap_or("?"));
                if m.is_empty() {
                    findings.push(format!("{why}; empty filename"));
                } else if dangling_in_retail {
                    findings.push(format!("{why}; the retail preset names it too"));
                } else {
                    failures.push(why);
                }
            }
        }
    }
    eprintln!("presets: {} files, {entities} entities, {} distinct models placed", preset_files.len(), placed_models.len());

    // Biomes: every biome a preset names plus every biome file the overlay adds, with its visual profiles and IBL.
    let mut biomes: BTreeSet<String> = preset_biomes.clone();
    biomes.extend(o.with_ext(BIOMES, ".json").cloned());
    let mut read = |p: &str| o.gf.read(p).map_err(|e| d2r_map::environment::Error::Invalid(e.0));
    let (mut profiles, mut cubemaps) = (BTreeSet::new(), BTreeSet::new());
    for b in &biomes {
        match EnvironmentData::load(&[b.as_str()], &mut read) {
            Ok(d) => {
                profiles.extend(d.profiles.keys().cloned());
                cubemaps.extend(d.biomes.values().map(|v| v.cubemap.to_ascii_lowercase()));
            }
            Err(e) => failures.push(format!("biome {b}: {e}")),
        }
    }
    let overlay_biomes = o.with_ext(BIOMES, ".json").count();
    eprintln!("biomes: {} loaded of {} ({} named by presets, {overlay_biomes} in overlay), {} visual profiles, {} IBL cubemaps", biomes.len() - failures.iter().filter(|f| f.starts_with("biome ")).count(), biomes.len(), preset_biomes.len(), profiles.len(), cubemaps.len());

    // GR2 environment models of the overlay.
    let models: Vec<&String> = o.with_ext(ENV_MODELS, ".model").collect();
    let (mut ok_models, mut meshes, mut verts) = (0, 0, 0);
    let mut by_dir: BTreeMap<String, usize> = BTreeMap::new();
    for n in &models {
        let parsed = o.read(n).and_then(|b| Reader::new(&b).and_then(|mut r| read_model(&mut r)).map_err(|e| e.0));
        match parsed {
            Ok(m) => {
                ok_models += 1;
                meshes += m.meshes.len();
                verts += m.meshes.iter().map(|x| x.vertices.len()).sum::<usize>();
                *by_dir.entry(n.split('/').take(6).collect::<Vec<_>>().join("/")).or_default() += 1;
            }
            Err(e) => failures.push(format!("model {n}: {e}")),
        }
    }
    eprintln!("gr2 env models: {} files, {ok_models} parsed, {meshes} meshes, {verts} vertices, in {} directories", models.len(), by_dir.len());

    // lvlprest rows that point at overlay DS1 files.
    let overlay_ds1: BTreeSet<String> = ds1s.iter().map(|n| n[TILES.len()..].to_owned()).collect();
    let lvlprest = o.read("data/global/excel/lvlprest.txt").expect("lvlprest.txt");
    let rows = lvlprest_rows(&String::from_utf8_lossy(&lvlprest)).expect("lvlprest rows");
    let (mut hit_rows, mut hit_files) = (BTreeSet::new(), BTreeSet::new());
    for (def, name, files) in &rows {
        for (i, f) in files.iter().enumerate().filter(|(_, f)| overlay_ds1.contains(*f)) {
            hit_rows.insert(*def);
            hit_files.insert(f.clone());
            let stem = f.strip_suffix(".ds1").unwrap_or(f);
            if !o.gf.contains(&format!("{PRESETS}{stem}.json")) {
                findings.push(format!("lvlprest def {def} {name:?} File{} {f}: no HD preset in overlay or game", i + 1));
            }
        }
    }
    let unreferenced: Vec<&String> = overlay_ds1.iter().filter(|f| !hit_files.contains(*f)).collect();
    eprintln!("lvlprest: {} rows, {} rows reference overlay ds1, {} of {} overlay ds1 referenced, unreferenced: {unreferenced:?}", rows.len(), hit_rows.len(), hit_files.len(), overlay_ds1.len());

    // Overlay DS1 without an overlay HD preset: the retail preset describes the retail DS1 grid, so the overlay
    // DS1 must keep that grid and layer shape, and the preset entities must stay near that footprint.
    let overlay_presets: BTreeSet<&str> = preset_files.iter().map(|s| s.as_str()).collect();
    let mut retail = Retail(o.gf);
    let mut table = vec!["ds1\toverlay grid/walls/objects\tretail grid/walls/objects\tfloor cells changed\tpreset entities\tentity overhang (units)\tverdict".to_owned()];
    let (mut checked, mut fits) = (0, 0);
    for rel in ds1_size.keys() {
        let stem = rel[TILES.len()..].strip_suffix(".ds1").unwrap();
        let path = format!("{PRESETS}{stem}.json");
        if overlay_presets.contains(path.as_str()) {
            continue;
        }
        checked += 1;
        let (ours, base) = (load_preset_ds1(&mut folder, &rel[TILES.len()..]), load_preset_ds1(&mut retail, &rel[TILES.len()..]));
        let preset = o.gf.read(&path).map_err(|e| e.0).and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string()));
        let (Ok(ours), Ok(base)) = (ours, base) else {
            failures.push(format!("retail check {rel}: overlay or retail ds1 did not load"));
            continue;
        };
        let shape = |d: &PresetDs1| format!("{}x{}/{}/{}", d.width, d.height, d.walls.len(), d.objects.len());
        let changed = if ours.floor0.len() == base.floor0.len() { ours.floor0.iter().zip(&base.floor0).filter(|(a, b)| a != b).count().to_string() } else { "n/a".into() };
        let (entities, overhang) = match &preset {
            Ok(v) => (v["entities"].as_array().map_or(0, Vec::len).to_string(), entity_extent(v).map_or(0.0, |x| preset_overhang(x, ours.width, ours.height))),
            Err(_) => ("none".into(), 0.0),
        };
        let mut problems = Vec::new();
        if (ours.width, ours.height, ours.walls.len()) != (base.width, base.height, base.walls.len()) {
            problems.push("GRID OR LAYER MISMATCH vs retail ds1".to_owned());
        }
        if let Err(e) = &preset {
            problems.push(format!("NO RETAIL PRESET: {e}"));
        }
        if overhang > MAX_OVERHANG_TILES * UNITS_PER_TILE {
            problems.push("PRESET ENTITIES OUTSIDE FOOTPRINT".to_owned());
        }
        if problems.is_empty() {
            fits += 1;
        }
        let verdict = if problems.is_empty() { "fits".to_owned() } else { problems.join(", ") };
        table.push(format!("{stem}\t{}\t{}\t{changed}\t{entities}\t{overhang:.1}\t{verdict}", shape(&ours), shape(&base)));
        if !problems.is_empty() {
            failures.push(format!("retail check {stem}: {verdict}"));
        }
    }
    eprintln!("retail-preset ds1 check: {checked} overlay ds1 without overlay preset, {fits} fit");
    for l in &table {
        eprintln!("  {l}");
    }

    for f in &findings {
        eprintln!("FINDING: {f}");
    }
    for f in &failures {
        eprintln!("FAILURE: {f}");
    }
    assert!(failures.is_empty(), "{} census failures (listed above)", failures.len());
}
