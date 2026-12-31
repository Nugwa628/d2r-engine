//! 908 assembly port vs from_window_sources region-5 `assembly.json` (per piece).
//! Reads the retained region-5 capture from the main repo at run time (ignored checks) and the installed game files.
use d2r_map::generation::assembly::*;
use serde_json::Value;
use std::path::PathBuf;
use std::time::Instant;

fn root() -> PathBuf {
    PathBuf::from(std::env::var("D2R_WINDOW_FIXTURE_ROOT").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../..").into()))
}
fn read(p: PathBuf) -> Value {
    serde_json::from_slice(&std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap()
}

#[test]
#[ignore = "reads retained original path controls outside git (D2R_WINDOW_FIXTURE_ROOT)"]
fn cluster_path_matches_observed_original_routine() {
    let p = root().join("artifacts/blood-moor-map-worker/tree17/path-controls.json");
    assert!(p.exists(), "missing private input: {} absent", p.display());
    let v = read(p);
    let cases = v["cases"].as_array().unwrap();
    for c in cases {
        let got = cluster_path(c["source"].as_str().unwrap(), c["index"].as_i64().unwrap());
        assert_eq!(got.as_deref(), c["result"].as_str(), "{c}");
    }
    eprintln!("cluster paths: {} cases equal", cases.len());
}

#[test]
#[ignore = "reads the retained region-5 world capture outside git (D2R_WINDOW_FIXTURE_ROOT)"]
fn pieces_match_region5_assembly() {
    let r = root();
    let e = r.join("artifacts/blood-moor-endless151");
    let region = e.join("pipeline17/region-5/assembly.json");
    assert!(region.exists(), "missing private input: {} absent", region.display());
    let t = Instant::now();
    let catalog = InstalledCatalog::from_paths(d2r_assets::gamefiles::require().paths().map(str::to_owned));
    let presets = PresetFiles::from_lvlprest_txt(
        &String::from_utf8(d2r_assets::gamefiles::require().read_io("data/global/excel/lvlprest.txt").unwrap()).unwrap(),
    )
    .unwrap();
    let mut roots = Roots::from_window_sources(&r).unwrap();
    eprintln!("inputs loaded in {:?}", t.elapsed());
    let t = Instant::now();
    let reg = read(region);
    eprintln!("region assembly parsed in {:?}", t.elapsed());
    let inputs = AssemblyInputs { catalog: &catalog, presets: &presets };
    let mut reader = DefinitionReader::new(&mut roots);
    let mut total = 0;
    let mut first0 = None;
    for i in 0..5i64 {
        let chunk = read(e.join(format!("pipeline17/source-world/pieces/chunk-{i}.json")));
        let t = Instant::now();
        let a = assemble(&join_piece(&chunk["layout"], i), [1024, 1024], &inputs, &mut reader).unwrap();
        let dt = t.elapsed();
        if i == 0 {
            first0 = Some(a.clone());
        }
        let mine = |p: &Value| -> bool {
            let pl = &p["placement"];
            match pl["kind"].as_str().unwrap() {
                "preset" => (8 * i..8 * i + 8).contains(&pl["cell"][0].as_i64().unwrap()),
                _ => (1024 + 64 * i..1024 + 64 * i + 64).contains(&pl["room"][0].as_i64().unwrap()),
            }
        };
        for field in ["placements", "entities"] {
            let want: Vec<&Value> = reg[field].as_array().unwrap().iter().filter(|p| mine(p)).collect();
            let got = a[field].as_array().unwrap();
            assert_eq!(got.len(), want.len(), "piece {i} {field} count");
            for (k, (g, w)) in got.iter().zip(&want).enumerate() {
                assert_eq!(g, *w, "piece {i} {field}[{k}]");
            }
            total += got.len();
        }
        let ground: Vec<&Value> = reg["roomGround"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|g| (8 * i..8 * i + 8).contains(&g["cell"][0].as_i64().unwrap()))
            .collect();
        assert_eq!(a["roomGround"].as_array().unwrap().iter().collect::<Vec<_>>(), ground, "piece {i} roomGround");
        for b in a["biomes"].as_array().unwrap() {
            assert!(reg["biomes"].as_array().unwrap().contains(b), "piece {i} biome {}", b["source"]);
        }
        assert_eq!(a["missingPresets"].as_array().unwrap().len(), 0);
        assert_eq!(python_sha256(&chunk["layout"]), chunk["layoutSHA256"].as_str().unwrap(), "piece {i} layout sha");
        eprintln!(
            "piece {i}: {} placements, {} entities, {} ground, {} biomes in {dt:?}",
            a["placements"].as_array().unwrap().len(),
            a["entities"].as_array().unwrap().len(),
            a["roomGround"].as_array().unwrap().len(),
            a["biomes"].as_array().unwrap().len()
        );
    }
    // Warm cross-call expansion cache must replay identical output (issues/sources included).
    let chunk = read(e.join("pipeline17/source-world/pieces/chunk-0.json"));
    let t = Instant::now();
    let again = assemble(&join_piece(&chunk["layout"], 0), [1024, 1024], &inputs, &mut reader).unwrap();
    assert_eq!(Some(again), first0, "warm replay of piece 0");
    eprintln!("warm replay piece 0 equal in {:?}", t.elapsed());
    eprintln!("total rows equal: {total}");
}

/// The former Value assembler (pre-928b), kept verbatim here as the byte-equality
/// oracle of the typed assembler and its JSON emitter.
mod legacy {
    use d2r_assets::source::AssetSource;
    use d2r_map::generation::assembly::{AssemblyInputs, cluster_path, python_sha256};
    use serde_json::{Map, Value, json};
    use std::collections::{BTreeMap, HashMap, HashSet};

    pub struct Reader<'a> {
        pub source: &'a mut dyn AssetSource,
        pub cache: HashMap<String, (Value, String)>,
    }
    struct Ctx<'r, 'a> {
        reader: &'r mut Reader<'a>,
        inputs: &'r AssemblyInputs<'r>,
        sources: BTreeMap<String, Value>,
        issues: Vec<Value>,
    }
    fn component<'v>(c: &'v [Value], ty: &str) -> Option<&'v Value> {
        c.iter().find(|a| a["type"] == ty)
    }
    fn truthy(v: &Value) -> bool {
        match v {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
            Value::String(s) => !s.is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
        }
    }
    impl Ctx<'_, '_> {
        fn read(&mut self, name: &str) -> Value {
            let name = name.to_ascii_lowercase();
            if !self.reader.cache.contains_key(&name) {
                let a = self.reader.source.read(&name).unwrap();
                let v: Value = serde_json::from_slice(a.bytes()).unwrap();
                // loadhash: the same identity the typed reader records (CKey when game files serve it).
                self.reader.cache.insert(name.clone(), (v, a.identity_hex()));
            }
            let (v, sha) = self.reader.cache[&name].clone();
            self.sources.insert(name.clone(), json!({"sha256": sha, "path": name}));
            v
        }
        fn expand(&mut self, name: &str, chain: &[Value], stack: &[String]) -> (Vec<Value>, Value, Vec<Value>) {
            assert!(!stack.iter().any(|s| s == name), "Prefab cycle");
            let d = self.read(name);
            let mut out = Vec::new();
            let mut entity_rows = Vec::new();
            let mut ents: Vec<Value> = d["entities"].as_array().cloned().unwrap_or_default();
            if truthy(&d["terrain"]) {
                ents.push(d["terrain"].clone());
            }
            for e in ents {
                let c: Vec<Value> = e["components"].as_array().cloned().unwrap_or_default();
                let tr = component(&c, "TransformDefinitionComponent").cloned().unwrap_or(Value::Null);
                let mut ch = chain.to_vec();
                ch.push(json!({"source": name, "entity": e["name"], "id": e["id"], "transform": tr}));
                entity_rows.push(json!({"entity": e["name"], "id": e["id"], "source": name, "transformChain": ch, "components": c}));
                if truthy(&tr) && truthy(&tr["inheritOnlyPosition"]) {
                    self.issues.push(json!({"reason": "inheritOnlyPosition semantics unresolved", "chain": ch}));
                }
                for m in &c {
                    match m["type"].as_str() {
                        Some("ModelDefinitionComponent") => {
                            let f = m["filename"].as_str().unwrap_or("").to_ascii_lowercase();
                            if f.is_empty() {
                                self.issues.push(json!({"reason": "component names no model (treatment unresolved)", "source": name, "entity": e["name"], "component": m["name"]}));
                                continue;
                            }
                            let n = if self.inputs.catalog.contains(&f) { f } else { format!("{}_lod0.model", f.strip_suffix(".model").unwrap_or(&f)) };
                            if !self.inputs.catalog.contains(&n) {
                                self.issues.push(json!({"reason": "model absent from installed catalogue", "path": n}));
                                continue;
                            }
                            out.push(json!({"resolvedModel": n, "model": m, "transformChain": ch, "components": c}));
                        }
                        Some("PrefabPlacementDefinitionComponent") => {
                            let child = m["prefab"].as_str().unwrap_or("").to_ascii_lowercase();
                            let mut st = stack.to_vec();
                            st.push(name.to_string());
                            let (rows, _, child_entities) = self.expand(&child, &ch, &st);
                            out.extend(rows);
                            entity_rows.extend(child_entities);
                        }
                        Some("ModelVariationDefinitionComponent") => {
                            self.issues.push(json!({"reason": "Original model variation selection unresolved; component omitted from rendered placements",
                                "source": name, "entity": e["name"], "id": e["id"], "component": m,
                                "evidence": "land13/model-variation-audit.json"}));
                        }
                        _ => {}
                    }
                }
            }
            (out, d, entity_rows)
        }
    }
    fn with(row: &Value, offset: &Value, placement: &Value) -> Value {
        let mut m: Map<String, Value> = row.as_object().cloned().unwrap_or_default();
        m.insert("offsetWorld".into(), offset.clone());
        m.insert("placement".into(), placement.clone());
        Value::Object(m)
    }
    pub fn assemble(layout: &Value, origin: [i64; 2], inputs: &AssemblyInputs, reader: &mut Reader) -> Value {
        let mut cx = Ctx { reader, inputs, sources: BTreeMap::new(), issues: Vec::new() };
        let mut definitions: HashMap<String, (Vec<Value>, Vec<Value>)> = HashMap::new();
        let mut biomes = Vec::new();
        let mut placements: Vec<Value> = Vec::new();
        let mut entities: Vec<Value> = Vec::new();
        let mut missing = Vec::new();
        let mut add = |cx: &mut Ctx, name: &str, offset: Value, prov: Value| {
            let name = name.to_ascii_lowercase();
            if !definitions.contains_key(&name) {
                let (rows, d, ents) = cx.expand(&name, &[], &[]);
                biomes.push(json!({"source": name, "biomeFilename": d["biomeFilename"],
                    "perTileBiomeOverrides": if d.get("perTileBiomeOverrides").is_some() { d["perTileBiomeOverrides"].clone() } else { json!([]) },
                    "specialTiles": if d.get("specialTiles").is_some() { d["specialTiles"].clone() } else { json!({}) }}));
                definitions.insert(name.clone(), (rows, ents));
            }
            let (rows, ents) = &definitions[&name];
            placements.extend(rows.iter().map(|r| with(r, &offset, &prov)));
            entities.extend(ents.iter().map(|r| with(r, &offset, &prov)));
        };
        let int = |v: &Value| v.as_i64().unwrap();
        for t in layout["tiles"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            let (def, fi, x, y) = (int(&t["def"]), int(&t["fileIndex"]), int(&t["x"]), int(&t["y"]));
            let name = match inputs.presets.hd_preset(def, fi) {
                Some(n) if inputs.catalog.contains(&n) => n,
                _ => {
                    missing.push(t.clone());
                    continue;
                }
            };
            add(&mut cx, &name, json!([80 * x, 0, 80 * y]), json!({"kind": "preset", "cell": [x, y], "def": def, "fileIndex": fi}));
        }
        for sub in layout["substitutions"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            let src = sub["source"].as_str().unwrap_or("");
            let Some(cluster) = cluster_path(src, int(&sub["group"])) else {
                cx.issues.push(json!({"reason": "unknown source cluster path mapping", "substitution": sub}));
                continue;
            };
            let off = json!([10 * (int(&sub["room"][0]) + int(&sub["tile"][0]) - origin[0]), 0,
                             10 * (int(&sub["room"][1]) + int(&sub["tile"][1]) - origin[1])]);
            let mut prov = Map::new();
            prov.insert("kind".into(), json!("cluster"));
            for (k, v) in sub.as_object().into_iter().flatten() {
                prov.insert(k.clone(), v.clone());
            }
            add(&mut cx, &cluster, off, Value::Object(prov));
        }
        let mut seen = HashSet::new();
        let unique: Vec<Value> = placements
            .into_iter()
            .filter(|p| seen.insert(serde_json::to_string(&json!([p["placement"], p["resolvedModel"], p["transformChain"]])).unwrap()))
            .collect();
        let ground: Vec<Value> = layout["interiorRooms"].as_array().map(|a| a.as_slice()).unwrap_or(&[]).iter().map(|r| {
            let (x, y) = (r["x"].as_i64().unwrap_or(0), r["y"].as_i64().unwrap_or(0));
            json!({"cell": [x, y], "model": "data/hd/env/model/global/terrain/outdoor_lod0.model",
                "offsetWorld": [80 * x, 0, 80 * y], "scale": [80, 1, 80],
                "heightStatus": "zero-height host fixture; native room height producer unresolved",
                "floor": r["floor"], "wall": r["wall"], "tileType": r["tileType"]})
        }).collect();
        let unique_models: HashSet<&str> = unique.iter().filter_map(|p| p["resolvedModel"].as_str()).collect();
        let mut counts: BTreeMap<String, u64> = BTreeMap::new();
        for e in &entities {
            for c in e["components"].as_array().into_iter().flatten() {
                *counts.entry(c["type"].as_str().unwrap_or("").to_string()).or_default() += 1;
            }
        }
        let summary = json!({"modelInstances": unique.len() + ground.len(), "uniqueModels": unique_models.len(),
            "sourceDefinitions": definitions.len(), "biomeDefinitions": biomes.len(), "issues": cx.issues.len(),
            "missingPresets": missing.len(), "allEntityInstances": entities.len(), "componentCounts": counts});
        json!({"version": 1, "layoutSeed": layout["seed"], "originTile": origin,
            "extentWorld": [int(&layout["gridWidth"]) * 80, int(&layout["gridHeight"]) * 80],
            "sourceLayoutSHA256": python_sha256(layout),
            "placements": unique, "entities": entities, "roomGround": ground, "biomes": biomes,
            "units": layout["units"], "sources": cx.sources, "issues": cx.issues, "missingPresets": missing,
            "claims": {"sourceSelectedPlacements": true, "nativeSeedParity": false, "runtimeLoaded": false,
                "fullMaterialCoverage": false, "biomeDistributionParity": false, "closedRiverEndpoints": false},
            "summary": summary})
    }
}

#[test]
fn nested_prefab_assembly_matches_legacy_cold_and_warm() {
    use d2r_assets::source::{AssetBytes, AssetSource};
    use serde_json::json;
    use std::collections::HashMap;

    // Both assemblers get one read per file. A fresh reader on the warm
    // expansion cache must reproduce the manifest without any source reads.
    #[derive(Clone)]
    struct Once(HashMap<&'static str, AssetBytes>);
    impl AssetSource for Once {
        fn read(&mut self, name: &str) -> d2r_assets::Result<AssetBytes> {
            self.0.remove(name).ok_or_else(|| d2r_assets::Error(format!("unexpected read of {name}")))
        }
    }

    let parent = "data/hd/env/preset/test/court.json";
    let child = "data/hd/env/test/pillar.json";
    let model = "data/test/stone.model";
    // Only the parent IDs distinguish the two paths to the same model.
    let place = |id: u32| json!({"name": "pillar", "id": id, "components": [
        {"type": "PrefabPlacementDefinitionComponent", "prefab": child}
    ]});
    let stone = json!({"type": "ModelDefinitionComponent", "filename": model});
    let preset = json!({
        "entities": [place(1), {"name": "missing"}, {"name": "not an array", "components": stone}, place(2)],
        "terrain": {"name": "ground", "id": 3, "components": [stone, {"type": "TerrainStampDefinitionComponent"}]},
        "biomeFilename": "court", "perTileBiomeOverrides": [{"tile": [1, 2]}],
        "specialTiles": {"stone.dt1": [{"name": "stone_1", "presetFilename": child}]}
    });
    let prefab = json!({"entities": [{"name": "stone", "id": 4, "components": [
        {"type": "TransformDefinitionComponent", "inheritOnlyPosition": true}, stone
    ]}]});
    let mut source = Once(HashMap::from([
        (parent, AssetBytes::new(parent, serde_json::to_vec(&preset).unwrap())),
        (child, AssetBytes::new(child, serde_json::to_vec(&prefab).unwrap())),
    ]));
    let catalog = InstalledCatalog::from_paths([parent, child, model].map(String::from));
    let presets = PresetFiles::from_lvlprest_txt(
        "Def\tFile1\tFile2\tFile3\tFile4\tFile5\tFile6\n1\ttest/court.ds1\t\t\t\t\t\n",
    ).unwrap();
    let inputs = AssemblyInputs { catalog: &catalog, presets: &presets };
    let layout = json!({"seed": 7, "gridWidth": 2, "gridHeight": 1, "tiles": [
        {"def": 1, "fileIndex": 0, "x": 0, "y": 0}, {"def": 1, "fileIndex": 0, "x": 1, "y": 0}
    ]});
    let origin = [1024, 1024];
    let mut reference = source.clone();
    let mut legacy_reader = legacy::Reader { source: &mut reference, cache: Default::default() };
    let expected = legacy::assemble(&layout, origin, &inputs, &mut legacy_reader);
    assert_eq!(expected["placements"].as_array().unwrap().len(), 6);
    assert_eq!(expected["entities"].as_array().unwrap().len(), 14);
    assert_eq!(expected["issues"].as_array().unwrap().len(), 2);
    let bytes = serde_json::to_vec(&expected).unwrap();
    let cache = ExpansionCache::default();
    for pass in ["cold", "warm"] {
        let actual = assemble_typed(&layout, origin, &inputs, &mut DefinitionReader::with_cache(&mut source, cache.clone()))
            .unwrap().to_json();
        assert!(source.0.is_empty(), "{pass} source files");
        assert_eq!(actual, expected, "{pass} manifest");
        assert!(serde_json::to_vec(&actual).unwrap() == bytes, "{pass} JSON order");
    }
}

/// 928b: the typed assembler's JSON emitter is byte-equal to the former Value
/// assembler on region-5 pieces 0..4 and on endless pieces outside region-5 (negative
/// and far indices), cold and with a warm shared expansion cache; the typed consumers
/// equal the JSON-view consumers.
#[test]
#[ignore = "reads the retained region-5 world capture outside git (D2R_WINDOW_FIXTURE_ROOT)"]
fn typed_assembly_json_byte_equal_to_legacy_assembler() {
    use d2r_map::generation::layout::LayoutTables;
    use d2r_map::generation::piece_environment::PieceEnvironment;
    use d2r_map::generation::piece_vfx::PieceVfx;
    use d2r_map::generation::stamps::StampSet;
    use d2r_map::generation::window_producer::endless_roots;
    use d2r_map::generation::world::{ORIGIN_TILE, WorldConfig, select_piece};
    let r = root();
    assert!(r.join("artifacts/blood-moor-endless151").exists(), "missing private input: region-5 capture absent");
    let catalog = InstalledCatalog::from_paths(d2r_assets::gamefiles::require().paths().map(str::to_owned));
    let presets = PresetFiles::from_lvlprest_txt(
        &String::from_utf8(d2r_assets::gamefiles::require().read_io("data/global/excel/lvlprest.txt").unwrap()).unwrap(),
    )
    .unwrap();
    let inputs = AssemblyInputs { catalog: &catalog, presets: &presets };
    let tables = LayoutTables::load(&mut Roots::layout(&r).unwrap()).unwrap();
    let cfg = WorldConfig::default();
    let mut lroots = endless_roots(&r).unwrap();
    let mut legacy_reader = legacy::Reader { source: &mut lroots, cache: Default::default() };
    let mut troots = endless_roots(&r).unwrap();
    let cache = ExpansionCache::default();
    let anchor = [0.0f32, 0.0, 0.0];
    let indices = [0i64, 1, 2, 3, 4, -3, 7, 12, -40];
    for (pass, &i) in indices.iter().chain(&[0, -3]).enumerate() {
        let rec = select_piece(&tables, &cfg, i).unwrap();
        let joined = join_piece(&rec.layout, i);
        let t = Instant::now();
        let want = serde_json::to_vec(&legacy::assemble(&joined, ORIGIN_TILE, &inputs, &mut legacy_reader)).unwrap();
        let legacy_ms = t.elapsed();
        let t = Instant::now();
        let mut reader = DefinitionReader::with_cache(&mut troots, cache.clone());
        let typed = assemble_typed(&joined, ORIGIN_TILE, &inputs, &mut reader).unwrap();
        let typed_ms = t.elapsed();
        let json = typed.to_json();
        let got = serde_json::to_vec(&json).unwrap();
        assert!(got == want, "piece {i} (pass {pass}): typed JSON differs from the legacy assembler ({} vs {} bytes)", got.len(), want.len());
        // Typed consumers == consumers of the JSON view.
        let env_t = PieceEnvironment::from_piece(i, &typed, 0, 2).map(|e| format!("{e:?}")).map_err(|e| e.to_string());
        let env_j = PieceEnvironment::from_assembly(i, &json, 0, 2).map(|e| format!("{e:?}")).map_err(|e| e.to_string());
        assert_eq!(env_t, env_j, "piece {i} environment");
        let fx_t = PieceVfx::from_piece(i, &typed, [1.0, 0.0, 1.0]).unwrap();
        assert_eq!(fx_t, PieceVfx::from_assembly(i, &json, [1.0, 0.0, 1.0]).unwrap(), "piece {i} vfx");
        let st_t = StampSet::from_pieces(&[&typed], ORIGIN_TILE, anchor, 0).unwrap();
        let st_j = StampSet::from_assemblies(&[&json], ORIGIN_TILE, anchor, 0).unwrap();
        assert_eq!(st_t.stamps.len(), st_j.stamps.len(), "piece {i} stamps");
        for z in [0i64, 16, 32, 48] {
            for x in [64 * i, 64 * i + 16, 64 * i + 32, 64 * i + 48] {
                assert!(st_t.window_records([x, z]) == st_j.window_records([x, z]), "piece {i} stamp records {x}-{z}");
            }
        }
        eprintln!(
            "piece {i} pass {pass}: {} placements, {} entities, {} JSON bytes equal; legacy {legacy_ms:?}, typed {typed_ms:?}; owned {} KiB, expansion cache {} MiB ({} definitions)",
            typed.placements.len(), typed.entities.len(), got.len(), typed.owned_bytes() / 1024, cache.heap_bytes() >> 20, cache.len()
        );
    }
}
