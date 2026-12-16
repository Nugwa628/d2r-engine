use super::*;
use std::path::{Path, PathBuf};

type ReadResult = std::result::Result<Vec<u8>, String>;

/// One census row: how a `monstats.txt` row resolves and loads through `KindActors::load_tier_body_at`.
#[derive(Debug, Default)]
struct Row {
    id: String,
    token: String,
    entity: String,
    status: String,
    state_machine: Option<String>,
    bindings: usize,
    bindings_differing: usize,
    variant_table: Option<String>,
    variant_entry: Option<usize>,
    variant_identity: Option<bool>,
    custom_shift_entries: usize,
    object_effects: usize,
    vfx_defs: usize,
}

fn components<'a>(def: &'a Value) -> impl Iterator<Item = &'a Value> {
    def["entities"].as_array().into_iter().flatten().flat_map(|e| e["components"].as_array().into_iter().flatten())
}

fn count_components(def: &Value, ty: &str) -> usize {
    components(def).filter(|c| c["type"] == ty).count()
}

fn first_filename(def: &Value, ty: &str) -> Option<String> {
    components(def).find(|c| c["type"] == ty).and_then(|c| c["filename"].as_str()).map(str::to_owned)
}

/// (bindings, bindings whose first bound clip differs from the state's own mode name).
fn binding_counts(state: &Value) -> (usize, usize) {
    let mut total = 0;
    let mut differing = 0;
    for row in state["states"].as_array().into_iter().flatten() {
        let mode = row["name"].as_str().and_then(|n| n.strip_prefix("State_")).or(row["_name"].as_str()).unwrap_or("");
        for clip in row["animationBindings"].as_object().into_iter().flat_map(|b| b.values()).filter_map(|b| b.as_array()?.first()?.as_str()) {
            total += 1;
            differing += usize::from(!clip.eq_ignore_ascii_case(mode));
        }
    }
    (total, differing)
}

/// The mod overlay mounted over the installed game files: a file the mod dir carries wins.
fn overlay_read(mod_dir: PathBuf) -> impl Fn(&str) -> ReadResult {
    move |rel: &str| {
        let file = mod_dir.join(rel.to_ascii_lowercase());
        if file.is_file() {
            return std::fs::read(&file).map_err(|e| format!("{rel}: {e}"));
        }
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }
}

fn token_map(read: &dyn Fn(&str) -> ReadResult) -> BTreeMap<String, String> {
    let mj: Value = serde_json::from_slice(&read("data/hd/character/monsters.json").expect("monsters.json")).expect("monsters.json parses");
    mj.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.to_ascii_lowercase(), v.as_str()?.to_owned()))).collect()
}

fn census_row(read: &dyn Fn(&str) -> ReadResult, ms: &str, ms2: &str, id: &str, token: &str) -> Row {
    let entity_path = entity_path(token);
    let mut row = Row { id: id.into(), token: token.into(), entity: entity_path.clone(), ..Row::default() };
    let Ok(bytes) = read(&entity_path) else {
        row.status = "WITHHELD: entity not in overlay".into();
        return row;
    };
    let def: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    row.object_effects = count_components(&def, "ObjectEffectDefinitionComponent");
    row.vfx_defs = count_components(&def, "VfxDefinitionComponent");
    row.state_machine = components(&def).find(|c| c["type"] == "UnitRootComponent").and_then(|c| c["state_machine_filename"].as_str()).map(str::to_owned);
    if let Some(sm) = row.state_machine.as_deref().and_then(|p| read(p).ok()).and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
        (row.bindings, row.bindings_differing) = binding_counts(&sm);
    }
    let (kind, _) = crate::map_monsters::kind_from_tables(UnitKind::blank(id, token), ms, ms2);
    if let Ok(Some((path, entry, identity))) = variant_identity(&bytes, read, kind.trans_lvl) {
        row.variant_table = Some(path);
        row.variant_entry = Some(entry);
        row.variant_identity = Some(identity);
    } else {
        row.variant_table = first_filename(&def, "VariantDefinitionComponent");
    }
    row.custom_shift_entries = row.variant_table.as_deref().and_then(|p| read(p).ok()).and_then(|b| serde_json::from_slice::<Value>(&b).ok()).map_or(0, |t| t["customColorShiftEntries"].as_array().map_or(0, Vec::len));
    row.status = match KindActors::load_tier_body_at(read, kind, 0, true, entity_path) {
        Ok(_) => "Ok".into(),
        Err(why) => format!("WITHHELD: {}", why.into_reason().chars().take(160).collect::<String>()),
    };
    row
}

fn row_json(r: &Row) -> Value {
    json!({
        "id": r.id, "token": r.token, "entity": r.entity, "status": r.status,
        "stateMachine": r.state_machine, "bindings": r.bindings, "bindingsDifferingFromModeName": r.bindings_differing,
        "variantTable": r.variant_table, "variantEntry": r.variant_entry, "variantIdentity": r.variant_identity,
        "customColorShiftEntries": r.custom_shift_entries,
        "objectEffectComponents": r.object_effects, "vfxDefinitionComponents": r.vfx_defs,
    })
}

fn out_path() -> PathBuf {
    std::env::var_os("D2R_KIND_CENSUS_OUT").map(PathBuf::from).unwrap_or_else(|| {
        let exe = std::env::current_exe().expect("test exe");
        // <target>/<profile>/deps/<exe>
        exe.ancestors().nth(3).unwrap_or(Path::new(".")).join("kind-census.json")
    })
}

/// Every `monstats.txt` row whose `monsters.json` token resolves in the mod overlay, through `load_tier_body_at`.
#[test]
#[ignore = "installed game files (D2R_GAME_FILES) and a mod overlay (D2R_MOD_DIR)"]
fn mod_kind_census() {
    let mod_dir = PathBuf::from(std::env::var_os("D2R_MOD_DIR").expect("D2R_MOD_DIR"));
    let read = overlay_read(mod_dir);
    let ms = String::from_utf8_lossy(&read("data/global/excel/monstats.txt").unwrap()).into_owned();
    let ms2 = String::from_utf8_lossy(&read("data/global/excel/monstats2.txt").unwrap()).into_owned();
    let tokens = token_map(&read);
    let mut lines = ms.lines();
    let id_col = lines.next().unwrap().split('\t').position(|h| h == "Id").expect("Id column");
    let mut rows = Vec::new();
    for line in lines {
        let id = line.split('\t').nth(id_col).unwrap_or("").trim();
        if id.is_empty() || id == "Expansion" {
            continue;
        }
        let Some(token) = tokens.get(&id.to_ascii_lowercase()) else { continue };
        if read(&entity_path(token)).is_ok() {
            rows.push(census_row(&read, &ms, &ms2, id, token));
        }
    }
    let ok = rows.iter().filter(|r| r.status == "Ok").count();
    let identity = rows.iter().filter(|r| r.variant_identity == Some(true)).count();
    let non_identity = rows.iter().filter(|r| r.variant_identity == Some(false)).count();
    let summary = json!({
        "rows": rows.len(), "ok": ok, "withheld": rows.len() - ok,
        "distinctTokens": rows.iter().map(|r| r.token.as_str()).collect::<std::collections::BTreeSet<_>>().len(),
        "withStateMachine": rows.iter().filter(|r| r.state_machine.is_some()).count(),
        "variantIdentity": identity, "variantNonIdentity": non_identity,
        "withCustomColorShifts": rows.iter().filter(|r| r.custom_shift_entries > 0).count(),
        "objectEffectComponents": rows.iter().map(|r| r.object_effects).sum::<usize>(),
        "vfxDefinitionComponents": rows.iter().map(|r| r.vfx_defs).sum::<usize>(),
    });
    let report = json!({"summary": summary, "rows": rows.iter().map(row_json).collect::<Vec<_>>()});
    let out = out_path();
    std::fs::write(&out, serde_json::to_vec_pretty(&report).unwrap()).expect("write census report");
    println!("KIND_CENSUS {summary} -> {}", out.display());
}
