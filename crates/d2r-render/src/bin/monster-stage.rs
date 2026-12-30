#[cfg(feature = "map-viewer")]
fn main() {
    let code = std::thread::Builder::new()
        .name("monster-stage".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(imp::run)
        .map_err(|e| format!("spawn main thread: {e}"))
        .and_then(|h| h.join().map_err(|_| "main thread panicked".to_string()))
        .and_then(|r| r);
    let exit_code = match code {
        Ok(c) => c,
        Err(e) => {
            eprintln!("monster-stage: {e}");
            1
        }
    };
    d2r_render::batch_exit::finish("MONSTER_STAGE", exit_code)
}

#[cfg(not(feature = "map-viewer"))]
fn main() {
    eprintln!("monster-stage requires the map-viewer feature");
    std::process::exit(1);
}

#[cfg(feature = "map-viewer")]
mod imp {
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use d2r_assets::gamefiles::{self, GameFiles};
    use d2r_assets::monster_catalog::{self, EntityFolder, MonsterCatalog};
    use d2r_quality::lod::{self, LodTable};
    use d2r_render::map_external_units::mode_from_token;
    use d2r_render::map_units::UnitMode;
    use d2r_render::world_frame::{
        server_key, WorldFrameHost, WorldKind, WorldOpenOptions, WorldUnit, WorldUnitCommand,
    };
    use d2r_render::world_host::client::WorldScene;
    use serde_json::{json, Value};

    const TARGET_SERVER_ID: u32 = 0x5100;
    const COMPARE_SERVER_ID: u32 = 0x5101;
    const GENERATION: u32 = 1;
    const MONMODE_TOKENS: [&str; 16] = [
        "DT", "NU", "WL", "GH", "A1", "A2", "BL", "SC", "S1", "S2", "S3", "S4", "DD", "KB", "SQ", "RN",
    ];

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum SampleTime {
        Normalized(f32),
        Millis(u64),
    }

    #[derive(Clone, Debug)]
    struct OverlaySpec {
        dir: PathBuf,
        prefix: Option<String>,
    }

    #[derive(Clone, Debug)]
    struct Args {
        root: Option<PathBuf>,
        cache: Option<PathBuf>,
        mods_dirs: Vec<PathBuf>,
        overlays: Vec<OverlaySpec>,
        monster: String,
        compare: Option<String>,
        level: String,
        seed: u32,
        modes: Vec<String>,
        times: Option<Vec<SampleTime>>,
        facings: Vec<u8>,
        dir8: bool,
        extent: [u32; 2],
        zoom: Option<f32>,
        backend: String,
        offset: [f32; 2],
        settle: u32,
        allow_missing_clips: bool,
        vfx: bool,
        vfx_warmup: f32,
        out: PathBuf,
    }

    #[derive(Clone, Debug)]
    struct ResolvedMonster {
        query: String,
        monstats: String,
        hcidx: Option<u32>,
        hd_token: String,
        entity_path: String,
        resolution: &'static str,
    }

    #[derive(Default)]
    struct Grab {
        want: bool,
        pending: Option<(wgpu::Buffer, u32, u32, u32, wgpu::TextureFormat)>,
        error: Option<String>,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct LumaStats {
        mean: f64,
        min: u8,
        max: u8,
        stddev: f64,
        nonzero_ratio: f64,
    }

    fn default_backend() -> String {
        if cfg!(windows) { "dx12".into() } else { "vulkan".into() }
    }

    fn usage() -> &'static str {
        "Usage: monster-stage --monster <id|hcidx|token> [options]\n\
         \n\
         Options:\n\
           --root <d2r-dir>           D2R install directory (or D2R_GAME env)\n\
           --cache <dir>              GameFiles cache dir (or D2R_GAME_FILES env)\n\
           --mods-dir <dir>           Mod directory or mods root (repeatable)\n\
           --overlay [prefix=]<dir>   Loose asset overlay directory (repeatable)\n\
           --monster <id|hcidx|token> Target monster monstats Id, *hcIdx, or HD token\n\
           --compare <id|hcidx|token> Optional reference monster spawned beside target\n\
           --level <id|slug>          Level ID or slug (default: 2)\n\
           --seed <u32>               Map seed in dec or 0x hex (default: 0x1210)\n\
           --modes <csv>              Classic mode tokens (default: NU,WL,A1,GH,DT,DD)\n\
           --times <csv>              Normalized 0..1 fractions or <N>ms (optional)\n\
           --facings <csv>            0..63 dir64 list, or d8:0..7 (default: 0)\n\
           --dir8                     Treat --facings values as 0..7 dir8\n\
           --size <WxH>               Render size (default: 1920x1080)\n\
           --zoom <f32>               Camera zoom factor (e.g. 2.25)\n\
           --backend <vulkan|dx12>    GPU backend (default: vulkan on Linux, dx12 on Windows)\n\
           --offset <dx,dz>           HD offset from level plan start (default: 0,0)\n\
           --settle <frames>          Initial settle frames after residency (default: 20)\n\
           --allow-missing-clips      Warn instead of failing when a requested mode clip is missing\n\
           --vfx                      Enable live monster/actor ambient VFX particles\n\
           --vfx-warmup <seconds>     VFX simulation warmup duration before capture (default: 1.5)\n\
           --out <dir>                Output directory for PNGs and report.json (default: monster-stage-out)"
    }

    fn parse_u32_radix(raw: &str, flag: &str) -> Result<u32, String> {
        let s = raw.trim();
        if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            u32::from_str_radix(hex, 16).map_err(|e| format!("{flag}: {e}"))
        } else {
            s.parse::<u32>().map_err(|e| format!("{flag}: {e}"))
        }
    }

    fn parse_size(raw: &str) -> Result<[u32; 2], String> {
        let (w, h) = raw.trim().split_once('x').or_else(|| raw.trim().split_once('X')).ok_or("--size expects WxH")?;
        let w: u32 = w.trim().parse().map_err(|e| format!("--size width: {e}"))?;
        let h: u32 = h.trim().parse().map_err(|e| format!("--size height: {e}"))?;
        if w < 64 || h < 64 {
            return Err("--size dimensions must be at least 64x64".into());
        }
        Ok([w, h])
    }

    fn parse_offset(raw: &str) -> Result<[f32; 2], String> {
        let (x, z) = raw.trim().split_once(',').ok_or("--offset expects dx,dz")?;
        let x: f32 = x.trim().parse().map_err(|e| format!("--offset x: {e}"))?;
        let z: f32 = z.trim().parse().map_err(|e| format!("--offset z: {e}"))?;
        Ok([x, z])
    }

    fn parse_overlay(raw: &str) -> Result<OverlaySpec, String> {
        let s = raw.trim();
        if s.is_empty() {
            return Err("--overlay requires a path".into());
        }
        if let Some((prefix, path)) = s.split_once('=') {
            if !prefix.contains('/') && !prefix.contains('\\') && !path.is_empty() {
                return Ok(OverlaySpec { dir: PathBuf::from(path), prefix: Some(prefix.to_string()) });
            }
        }
        Ok(OverlaySpec { dir: PathBuf::from(s), prefix: None })
    }

    fn parse_modes(raw: &str) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        for tok in raw.split(',').map(|s| s.trim().to_ascii_uppercase()).filter(|s| !s.is_empty()) {
            if mode_to_monmode(&tok).is_none() || mode_from_token(&tok).is_none() {
                return Err(format!("--modes: unsupported mode token {tok:?}"));
            }
            if !out.contains(&tok) {
                out.push(tok);
            }
        }
        if out.is_empty() {
            return Err("--modes requires at least one mode token".into());
        }
        Ok(out)
    }

    fn parse_times(raw: &str) -> Result<Vec<SampleTime>, String> {
        let mut out = Vec::new();
        for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(ms) = item.strip_suffix("ms").or_else(|| item.strip_suffix("MS")) {
                let v: u64 = ms.trim().parse().map_err(|e| format!("--times {item:?}: {e}"))?;
                out.push(SampleTime::Millis(v));
            } else {
                let v: f32 = item.parse().map_err(|e| format!("--times {item:?}: {e}"))?;
                if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                    return Err(format!("--times {item:?}: normalized fraction must be in 0.0..=1.0 (or suffix with ms)"));
                }
                out.push(SampleTime::Normalized(v));
            }
        }
        if out.is_empty() {
            return Err("--times requires at least one sample".into());
        }
        Ok(out)
    }

    fn parse_facings(raw: &str, force_dir8: bool) -> Result<Vec<u8>, String> {
        let (is_dir8, body) = match raw.trim().strip_prefix("d8:").or_else(|| raw.trim().strip_prefix("dir8:")) {
            Some(rest) => (true, rest),
            None => (force_dir8, raw.trim()),
        };
        let mut out = Vec::new();
        for item in body.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let v: u8 = item.parse().map_err(|e| format!("--facings {item:?}: {e}"))?;
            let dir64 = if is_dir8 {
                if v > 7 {
                    return Err(format!("--facings {item:?}: dir8 value must be 0..=7"));
                }
                v * 8
            } else {
                if v > 63 {
                    return Err(format!("--facings {item:?}: dir64 value must be 0..=63"));
                }
                v
            };
            if !out.contains(&dir64) {
                out.push(dir64);
            }
        }
        if out.is_empty() {
            return Err("--facings requires at least one direction".into());
        }
        Ok(out)
    }

    fn parse_args_from<I: IntoIterator<Item = String>>(iter: I) -> Result<Option<Args>, String> {
        let mut a = Args {
            root: None,
            cache: None,
            mods_dirs: Vec::new(),
            overlays: Vec::new(),
            monster: String::new(),
            compare: None,
            level: "2".into(),
            seed: 0x1210,
            modes: vec!["NU".into(), "WL".into(), "A1".into(), "GH".into(), "DT".into(), "DD".into()],
            times: None,
            facings: vec![0],
            dir8: false,
            extent: [1920, 1080],
            zoom: None,
            backend: default_backend(),
            offset: [0.0, 0.0],
            settle: 20,
            allow_missing_clips: false,
            vfx: false,
            vfx_warmup: 1.5,
            out: PathBuf::from("monster-stage-out"),
        };
        let mut raw_facings: Option<String> = None;
        let mut it = iter.into_iter();
        while let Some(k) = it.next() {
            match k.as_str() {
                "-h" | "--help" => {
                    println!("{}", usage());
                    return Ok(None);
                }
                "--dir8" => {
                    a.dir8 = true;
                    continue;
                }
                "--allow-missing-clips" => {
                    a.allow_missing_clips = true;
                    continue;
                }
                "--vfx" => {
                    a.vfx = true;
                    continue;
                }
                _ => {}
            }
            let val = it.next().ok_or_else(|| format!("{k} requires a value"))?;
            match k.as_str() {
                "--root" => a.root = Some(PathBuf::from(val)),
                "--cache" => a.cache = Some(PathBuf::from(val)),
                "--mods-dir" => a.mods_dirs.push(PathBuf::from(val)),
                "--overlay" => a.overlays.push(parse_overlay(&val)?),
                "--monster" => a.monster = val.trim().to_string(),
                "--compare" => a.compare = Some(val.trim().to_string()),
                "--level" => a.level = val.trim().to_string(),
                "--seed" => a.seed = parse_u32_radix(&val, "--seed")?,
                "--modes" => a.modes = parse_modes(&val)?,
                "--times" => a.times = Some(parse_times(&val)?),
                "--facings" => raw_facings = Some(val),
                "--size" | "--extent" => a.extent = parse_size(&val)?,
                "--zoom" => {
                    let z: f32 = val.trim().parse().map_err(|e| format!("--zoom: {e}"))?;
                    if !z.is_finite() || z <= 0.0 {
                        return Err("--zoom must be a positive finite number".into());
                    }
                    a.zoom = Some(z);
                }
                "--backend" => a.backend = val.trim().to_ascii_lowercase(),
                "--offset" => a.offset = parse_offset(&val)?,
                "--settle" => a.settle = val.trim().parse().map_err(|e| format!("--settle: {e}"))?,
                "--vfx-warmup" => {
                    let s: f32 = val.trim().parse().map_err(|e| format!("--vfx-warmup: {e}"))?;
                    if !s.is_finite() || s < 0.0 || s > MAX_VFX_WARMUP_S {
                        return Err(format!("--vfx-warmup must be within 0..={MAX_VFX_WARMUP_S} seconds"));
                    }
                    a.vfx_warmup = s;
                }
                "--out" => a.out = PathBuf::from(val),
                _ => return Err(format!("unknown option {k:?} (use --help for usage)")),
            }
        }
        if let Some(raw) = raw_facings {
            a.facings = parse_facings(&raw, a.dir8)?;
        }
        if a.monster.is_empty() {
            return Err("--monster <id|hcidx|token> is required (use --help for usage)".into());
        }
        Ok(Some(a))
    }

    fn mode_to_monmode(token: &str) -> Option<u8> {
        MONMODE_TOKENS.iter().position(|t| t.eq_ignore_ascii_case(token)).map(|i| i as u8)
    }

    // Inverse of heading64::heading64 (world_frame::facing_of_heading): dir64 0 faces straight toward the isometric camera.
    fn facing_of_dir64(dir64: u8) -> f32 {
        let f = f32::from(dir64 & 63) * std::f32::consts::PI / 32.0 + std::f32::consts::FRAC_PI_4;
        (f + std::f32::consts::PI).rem_euclid(2.0 * std::f32::consts::PI) - std::f32::consts::PI
    }

    fn default_times_for_mode(mode: UnitMode) -> Vec<SampleTime> {
        match mode {
            UnitMode::Dead => vec![SampleTime::Normalized(0.0)],
            UnitMode::Neutral | UnitMode::Walk | UnitMode::Run => {
                vec![SampleTime::Normalized(0.0), SampleTime::Normalized(0.5)]
            }
            _ => vec![
                SampleTime::Normalized(0.0),
                SampleTime::Normalized(0.35),
                SampleTime::Normalized(0.60),
                SampleTime::Normalized(0.95),
            ],
        }
    }

    fn resolve_sample_times_s(mode: UnitMode, duration_s: f32, spec: Option<&[SampleTime]>) -> Vec<f32> {
        let list: Vec<SampleTime> = match spec {
            Some(s) => s.to_vec(),
            None => default_times_for_mode(mode),
        };
        let dur = duration_s.max(0.0);
        let mut times: Vec<f32> = list
            .into_iter()
            .map(|t| match t {
                SampleTime::Normalized(f) => {
                    if mode == UnitMode::Dead {
                        0.0
                    } else {
                        (dur * f).clamp(0.0, (dur - 1e-4).max(0.0))
                    }
                }
                SampleTime::Millis(ms) => {
                    let s = ms as f32 / 1000.0;
                    if mode == UnitMode::Dead {
                        0.0
                    } else if mode.looped() || dur <= 0.0 {
                        s.max(0.0)
                    } else {
                        s.clamp(0.0, (dur - 1e-4).max(0.0))
                    }
                }
            })
            .collect();
        times.sort_by(|a, b| a.total_cmp(b));
        times.dedup_by(|a, b| ((*a - *b) * 1000.0).abs() < 0.5);
        if times.is_empty() {
            times.push(0.0);
        }
        times
    }

    fn collect_overlay_roots(mods_dirs: &[PathBuf], overlays: &[OverlaySpec]) -> Result<(Vec<d2_mod::ResolvedAssetOverlay>, Vec<String>), String> {
        let mut mod_entries: Vec<(i32, String, PathBuf, d2_mod::ModManifest)> = Vec::new();
        let mut mounted_summary = Vec::new();
        for dir in mods_dirs {
            if !dir.is_dir() {
                return Err(format!("--mods-dir {} is not a directory", dir.display()));
            }
            let direct_manifest = dir.join("mod.toml");
            if direct_manifest.is_file() {
                let m = d2_mod::ModManifest::load_from_file(&direct_manifest)
                    .map_err(|e| format!("{}: {e}", direct_manifest.display()))?;
                if m.enabled {
                    mod_entries.push((m.load_order, m.id.clone(), dir.clone(), m));
                }
                continue;
            }
            let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
                .map_err(|e| format!("{}: {e}", dir.display()))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_dir())
                .collect();
            subdirs.sort();
            for sub in subdirs {
                let manifest_path = sub.join("mod.toml");
                if !manifest_path.is_file() {
                    continue;
                }
                let m = d2_mod::ModManifest::load_from_file(&manifest_path)
                    .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
                if m.enabled {
                    mod_entries.push((m.load_order, m.id.clone(), sub, m));
                }
            }
        }
        mod_entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let mut roots = d2_mod::resolve_asset_overlays(
            mod_entries.iter().map(|(_, _, dir, manifest)| (dir.as_path(), manifest)),
        )
        .map_err(|e| format!("resolve mod asset overlays: {e}"))?;
        for (_, id, dir, manifest) in &mod_entries {
            if !manifest.asset_overlays.is_empty() {
                mounted_summary.push(format!("mod:{id}@{}", dir.display()));
            }
        }
        let base_priority = roots.iter().map(|r| r.priority).max().unwrap_or(0).saturating_add(1);
        let base_mod_order = mod_entries.len();
        for (i, ov) in overlays.iter().enumerate() {
            if !ov.dir.is_dir() {
                return Err(format!("--overlay {} is not a directory", ov.dir.display()));
            }
            let virtual_prefix = match &ov.prefix {
                Some(p) => p.clone(),
                None => {
                    if ov.dir.join("data").is_dir() || ov.dir.join("Data").is_dir() {
                        String::new()
                    } else if ov.dir.join("hd").is_dir()
                        || ov.dir.join("global").is_dir()
                        || ov.dir.join("local").is_dir()
                    {
                        "data".to_string()
                    } else {
                        "data".to_string()
                    }
                }
            };
            mounted_summary.push(format!(
                "overlay:{} (prefix={:?})",
                ov.dir.display(),
                virtual_prefix
            ));
            roots.push(d2_mod::ResolvedAssetOverlay {
                dir: ov.dir.clone(),
                virtual_prefix,
                priority: base_priority.saturating_add(i as i32),
                mod_order: base_mod_order + i,
                declaration_order: i,
            });
        }
        Ok((roots, mounted_summary))
    }

    fn resolve_monster(files: &GameFiles, catalog: &MonsterCatalog, query: &str) -> Result<ResolvedMonster, String> {
        let q = query.trim();
        if let Ok(hcidx) = q.parse::<u32>() {
            let entry = catalog
                .resolve_wire(hcidx)
                .map_err(|e| format!("monster hcidx {hcidx}: {e}"))?;
            let token = entry
                .hd_token
                .clone()
                .ok_or_else(|| format!("monster {q} ({}): missing monsters.json HD token", entry.id))?;
            let entity = catalog
                .entity(entry.class)
                .map_err(|e| format!("monster {q} ({}): {e}", entry.id))?;
            return Ok(ResolvedMonster {
                query: q.to_string(),
                monstats: entry.id.clone(),
                hcidx: Some(entry.class.0),
                hd_token: token,
                entity_path: entity.path,
                resolution: "monstats_hcidx",
            });
        }
        if let Some(entry) = catalog.by_id(q) {
            let token = entry
                .hd_token
                .clone()
                .ok_or_else(|| format!("monster {q}: missing monsters.json HD token"))?;
            let entity = catalog
                .entity(entry.class)
                .map_err(|e| format!("monster {q}: {e}"))?;
            return Ok(ResolvedMonster {
                query: q.to_string(),
                monstats: entry.id.clone(),
                hcidx: Some(entry.class.0),
                hd_token: token,
                entity_path: entity.path,
                resolution: "monstats_id",
            });
        }
        let lower = q.to_ascii_lowercase();
        for folder in [EntityFolder::Enemy, EntityFolder::Npc] {
            let path = monster_catalog::entity_path(folder, &lower);
            if files.contains(&path) {
                return Ok(ResolvedMonster {
                    query: q.to_string(),
                    monstats: lower.clone(),
                    hcidx: None,
                    hd_token: lower,
                    entity_path: path,
                    resolution: "direct_entity",
                });
            }
        }
        Err(format!(
            "monster {q:?}: not found in monstats.txt (by Id or *hcIdx) and no entity JSON at data/hd/character/{{enemy,npc}}/{lower}.json"
        ))
    }

    fn inspect_entity_and_lods(
        files: &GameFiles,
        entity_path: &str,
        lod_table: Option<&LodTable>,
    ) -> (Value, Vec<String>, Vec<String>) {
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        let raw = match files.read(entity_path) {
            Ok(b) => b,
            Err(e) => {
                errors.push(format!("failed to read entity JSON {entity_path}: {e}"));
                return (json!({"entity_path": entity_path, "error": e.to_string()}), errors, warnings);
            }
        };
        let doc: Value = match serde_json::from_slice(&raw) {
            Ok(v) => v,
            Err(e) => {
                errors.push(format!("invalid JSON in {entity_path}: {e}"));
                return (json!({"entity_path": entity_path, "error": e.to_string()}), errors, warnings);
            }
        };
        let mut model_paths = BTreeSet::new();
        let mut texture_paths = BTreeSet::new();
        let mut skeleton_paths = BTreeSet::new();
        let mut json_paths = BTreeSet::new();
        if let Some(deps) = doc.get("dependencies").and_then(Value::as_object) {
            let collect = |key: &str, target: &mut BTreeSet<String>| {
                if let Some(arr) = deps.get(key).and_then(Value::as_array) {
                    for entry in arr {
                        if let Some(p) = entry.get("path").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                            target.insert(p.to_string());
                        }
                    }
                }
            };
            collect("models", &mut model_paths);
            collect("textures", &mut texture_paths);
            collect("skeletons", &mut skeleton_paths);
            collect("json", &mut json_paths);
            collect("variantdata", &mut json_paths);
        }
        if let Some(entities) = doc.get("entities").and_then(Value::as_array) {
            for ent in entities {
                if let Some(comps) = ent.get("components").and_then(Value::as_array) {
                    for c in comps {
                        match c.get("type").and_then(Value::as_str) {
                            Some("ModelDefinitionComponent") => {
                                if let Some(p) = c.get("filename").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                                    model_paths.insert(p.to_string());
                                }
                            }
                            Some("SkeletonDefinitionComponent") => {
                                if let Some(p) = c.get("filename").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                                    skeleton_paths.insert(p.to_string());
                                }
                            }
                            Some("UnitRootComponent") => {
                                if let Some(p) = c.get("state_machine_filename").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                                    json_paths.insert(p.to_string());
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        let mut missing_textures = Vec::new();
        for p in &texture_paths {
            if !files.contains(p) {
                missing_textures.push(p.clone());
                errors.push(format!("missing declared texture {p}"));
            }
        }
        let mut missing_skeletons = Vec::new();
        for p in &skeleton_paths {
            if !files.contains(p) {
                missing_skeletons.push(p.clone());
                errors.push(format!("missing declared skeleton {p}"));
            }
        }
        let mut missing_json = Vec::new();
        for p in &json_paths {
            if !files.contains(p) {
                missing_json.push(p.clone());
                errors.push(format!("missing declared JSON {p}"));
            }
        }
        let mut model_lods = Vec::new();
        for m in &model_paths {
            let direct_exists = files.contains(m);
            let lod_entry = lod_table.and_then(|t| t.find(m));
            let mut present_lods = Vec::new();
            let mut missing_lods = Vec::new();
            if let Some(group) = lod_entry {
                for level in 0..=4u8 {
                    if group.has(level) {
                        let resolved = lod::resolve(lod_table.unwrap(), m, Some(level), 0, 0).path;
                        if files.contains(&resolved) {
                            present_lods.push(json!({"lod": level, "path": resolved, "overlay": files.is_overlay(&resolved)}));
                        } else {
                            missing_lods.push(json!({"lod": level, "path": resolved}));
                            warnings.push(format!("model_lod_desc.bin lists LOD {level} ({resolved}) for {m}, but file is absent"));
                        }
                    }
                }
            } else {
                for level in 0..=4u8 {
                    if let Some((stem, ext)) = m.rsplit_once('.') {
                        let cand = format!("{stem}_lod{level}.{ext}");
                        if files.contains(&cand) {
                            present_lods.push(json!({"lod": level, "path": cand, "overlay": files.is_overlay(&cand)}));
                        }
                    }
                }
                if !direct_exists && present_lods.is_empty() {
                    errors.push(format!("model {m} has neither direct file nor _lod0..4 files"));
                } else if !present_lods.is_empty() {
                    warnings.push(format!(
                        "model {m} has _lod files on disk but no entry in data/hd/model_lod_desc.bin"
                    ));
                }
            }
            model_lods.push(json!({
                "model": m,
                "direct_exists": direct_exists,
                "in_lod_desc": lod_entry.is_some(),
                "lod_desc_available_mask": lod_entry.map(|g| format!("{:#04x}", g.available)),
                "lod_desc_view_count": lod_entry.map(|g| g.view_count),
                "present_lods": present_lods,
                "missing_lods": missing_lods,
            }));
        }
        let info = json!({
            "entity_path": entity_path,
            "entity_from_overlay": files.is_overlay(entity_path),
            "model_count": model_paths.len(),
            "model_lods": model_lods,
            "skeletons": skeleton_paths,
            "missing_skeletons": missing_skeletons,
            "declared_textures": texture_paths.len(),
            "missing_textures": missing_textures,
            "missing_json": missing_json,
        });
        (info, errors, warnings)
    }

    fn present_into(
        grab: Rc<RefCell<Grab>>,
    ) -> impl FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture) {
        move |device, _queue, encoder, texture| {
            let mut g = grab.borrow_mut();
            if !g.want {
                return;
            }
            g.want = false;
            if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
                g.error = Some(format!("output texture has no COPY_SRC ({:?})", texture.usage()));
                return;
            }
            let (w, h) = (texture.width(), texture.height());
            let row = (w * 4).div_ceil(256) * 256;
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("monster-stage readback"),
                size: u64::from(row) * u64::from(h),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: Some(h),
                    },
                },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            g.pending = Some((buffer, w, h, row, texture.format()));
        }
    }

    fn readback_rgb(grab: &RefCell<Grab>, device: &wgpu::Device) -> Result<(u32, u32, Vec<u8>), String> {
        let mut g = grab.borrow_mut();
        if let Some(e) = g.error.take() {
            return Err(e);
        }
        let (buffer, w, h, row, format) = g.pending.take().ok_or("no frame was presented")?;
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let _ = device.poll(wgpu::PollType::Poll);
            match rx.try_recv() {
                Ok(r) => {
                    r.map_err(|e| e.to_string())?;
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return Err(format!("readback map: {e:?}")),
            }
        }
        let data = slice.get_mapped_range().map_err(|e| format!("readback range: {e:?}"))?;
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            let line = &data[(y * row) as usize..][..(w * 4) as usize];
            for px in line.chunks_exact(4) {
                match format {
                    wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => {
                        rgb.extend([px[0], px[1], px[2]]);
                    }
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => {
                        rgb.extend([px[2], px[1], px[0]]);
                    }
                    wgpu::TextureFormat::Rgb10a2Unorm => {
                        let v = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
                        rgb.extend([(v & 1023) >> 2, ((v >> 10) & 1023) >> 2, ((v >> 20) & 1023) >> 2].map(|c| c as u8));
                    }
                    f => return Err(format!("unsupported output texture format {f:?}")),
                }
            }
        }
        drop(data);
        buffer.unmap();
        Ok((w, h, rgb))
    }

    fn write_png(path: &Path, w: u32, h: u32, rgb: &[u8]) -> Result<(), String> {
        let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        enc.write_header().and_then(|mut wr| wr.write_image_data(rgb)).map_err(|e| e.to_string())
    }

    fn luma_stats(w: u32, h: u32, rgb: &[u8], rect: Option<[u32; 4]>) -> LumaStats {
        let [x0, y0, x1, y1] = rect.unwrap_or([0, 0, w, h]);
        let x0 = x0.min(w);
        let y0 = y0.min(h);
        let x1 = x1.min(w);
        let y1 = y1.min(h);
        if x1 <= x0 || y1 <= y0 {
            return LumaStats { mean: 0.0, min: 0, max: 0, stddev: 0.0, nonzero_ratio: 0.0 };
        }
        let mut sum = 0.0f64;
        let mut sum_sq = 0.0f64;
        let mut min_v = 255u8;
        let mut max_v = 0u8;
        let mut nonzero = 0u64;
        let mut count = 0u64;
        for y in y0..y1 {
            let row_off = (y * w) as usize;
            for x in x0..x1 {
                let idx = (row_off + x as usize) * 3;
                let r = f64::from(rgb[idx]);
                let g = f64::from(rgb[idx + 1]);
                let b = f64::from(rgb[idx + 2]);
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let q = luma.round().clamp(0.0, 255.0) as u8;
                sum += luma;
                sum_sq += luma * luma;
                min_v = min_v.min(q);
                max_v = max_v.max(q);
                if q > 0 {
                    nonzero += 1;
                }
                count += 1;
            }
        }
        let n = count.max(1) as f64;
        let mean = sum / n;
        let var = (sum_sq / n - mean * mean).max(0.0);
        LumaStats { mean, min: min_v, max: max_v, stddev: var.sqrt(), nonzero_ratio: nonzero as f64 / n }
    }

    fn make_unit(
        server_id: u32,
        m: &ResolvedMonster,
        monmode: u8,
        at: [f32; 2],
        facing: f32,
        token: u64,
    ) -> WorldUnit {
        let dead = monmode == 0 || monmode == 12;
        WorldUnit {
            server_id,
            generation: GENERATION,
            monstats: m.monstats.clone(),
            entity_path: m.entity_path.clone(),
            ground_xz: at,
            destination_xz: None,
            speed_xz: None,
            facing: Some(facing),
            monmode,
            corpse_hidden: false,
            mode_token: token,
            skill: None,
            life: if dead { 0.0 } else { 1.0 },
            hit_class: None,
            ghostly_mode: None,
            parts: None,
            color_shift: None,
            frozen: false,
            shattered: false,
        }
    }

    fn choose_plan_anchor(level_arg: &str, plan_start: [f32; 2], offset: [f32; 2], has_compare: bool) -> [f32; 2] {
        use d2r_game::walkability::CELL_HD_UNITS;
        use d2r_map::generation::seed_world::level_ref;
        use d2r_render::world_host::generated as g;

        let slug = |n: &str| n.trim().to_ascii_lowercase().replace(' ', "-");
        let want_level = level_ref(level_arg);
        let levels = g::plan_levels();
        let level_rect_tiles = want_level.and_then(|id| {
            levels.iter().find(|(n, _)| level_ref(&slug(n)) == Some(id)).map(|(_, r)| *r)
        });
        let raw_anchor = match level_rect_tiles {
            Some([tx, ty, tw, th]) => {
                let x0 = tx as f32 * 10.0;
                let z0 = ty as f32 * 10.0;
                let x1 = (tx + tw) as f32 * 10.0;
                let z1 = (ty + th) as f32 * 10.0;
                let start_inside = plan_start[0] >= x0 && plan_start[0] < x1 && plan_start[1] >= z0 && plan_start[1] < z1;
                if start_inside {
                    [plan_start[0] + offset[0], plan_start[1] + offset[1]]
                } else {
                    [(x0 + x1) * 0.5 + offset[0], (z0 + z1) * 0.5 + offset[1]]
                }
            }
            None => [plan_start[0] + offset[0], plan_start[1] + offset[1]],
        };
        if offset != [0.0, 0.0] {
            return raw_anchor;
        }
        let Ok((grid, _)) = g::plan_collision() else {
            return raw_anchor;
        };
        let (sx0, sz0, sx1, sz1) = match level_rect_tiles {
            Some([tx, ty, tw, th]) => (
                (tx * 5).clamp(0, grid.width as i64),
                (ty * 5).clamp(0, grid.height as i64),
                ((tx + tw) * 5).clamp(0, grid.width as i64),
                ((ty + th) * 5).clamp(0, grid.height as i64),
            ),
            None => (0, 0, grid.width as i64, grid.height as i64),
        };
        let ref_sx = raw_anchor[0] / CELL_HD_UNITS;
        let ref_sz = raw_anchor[1] / CELL_HD_UNITS;
        let radii: &[i64] = if has_compare { &[5, 4, 3, 2, 1] } else { &[4, 3, 2, 1] };
        let open_square = |cx: i64, cz: i64, r: i64| -> bool {
            for dz in -r..=r {
                for dx in -r..=r {
                    if !grid.cell_open(cx + dx, cz + dz) {
                        return false;
                    }
                }
            }
            true
        };
        for &r in radii {
            let mut best: Option<(f32, i64, i64)> = None;
            let step = if (sx1 - sx0) * (sz1 - sz0) > 250_000 { 2 } else { 1 };
            let mut sz = sz0 + r;
            while sz < sz1 - r {
                let mut sx = sx0 + r;
                while sx < sx1 - r {
                    if open_square(sx, sz, r) {
                        let d2 = (sx as f32 - ref_sx).powi(2) + (sz as f32 - ref_sz).powi(2);
                        if best.is_none_or(|b| d2 < b.0) {
                            best = Some((d2, sx, sz));
                        }
                    }
                    sx += step;
                }
                sz += step;
            }
            if let Some((_, sx, sz)) = best {
                return [(sx as f32 + 0.5) * CELL_HD_UNITS, (sz as f32 + 0.5) * CELL_HD_UNITS];
            }
        }
        raw_anchor
    }

    fn refine_plan_floor(host: &WorldScene, start_plan: [f32; 2], compare_dxz: Option<[f32; 2]>) -> [f32; 2] {
        let valid = |p: [f32; 2]| -> bool {
            match compare_dxz {
                Some([dx, dz]) => {
                    host.ground(p[0] - dx, p[1] - dz).is_some() && host.ground(p[0] + dx, p[1] + dz).is_some()
                }
                None => host.ground(p[0], p[1]).is_some(),
            }
        };
        if valid(start_plan) {
            return start_plan;
        }
        for radius in 1..=20 {
            let r = radius as f32 * 3.0;
            for step in 0..16 {
                let ang = step as f32 * std::f32::consts::TAU / 16.0;
                let cand = [start_plan[0] + r * ang.cos(), start_plan[1] + r * ang.sin()];
                if valid(cand) {
                    return cand;
                }
            }
        }
        start_plan
    }

    fn bbox_to_rect(bbox: [f32; 4], extent: [u32; 2]) -> [u32; 4] {
        let x0 = bbox[0].floor().clamp(0.0, extent[0] as f32) as u32;
        let y0 = bbox[1].floor().clamp(0.0, extent[1] as f32) as u32;
        let x1 = bbox[2].ceil().clamp(0.0, extent[0] as f32) as u32;
        let y1 = bbox[3].ceil().clamp(0.0, extent[1] as f32) as u32;
        [x0, y0, x1, y1]
    }

    fn wait_vfx_ready(
        host: &mut WorldScene,
        present: &mut impl FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture),
        timeout_s: f64,
    ) -> Result<(bool, f64), String> {
        let t0 = Instant::now();
        let deadline = t0 + Duration::from_secs_f64(timeout_s.max(1.0));
        host.set_fixed_dt(Some(1.0 / 30.0));
        // Always step at least two frames so late-bind requests enqueue and absorb into the catalogue.
        for _ in 0..2 {
            host.frame(present)?;
        }
        while !host.vfx_ready() {
            if Instant::now() >= deadline {
                return Ok((false, t0.elapsed().as_secs_f64()));
            }
            let ft = Instant::now();
            host.frame(present)?;
            let elapsed = ft.elapsed();
            if elapsed < Duration::from_millis(8) {
                std::thread::sleep(Duration::from_millis(8) - elapsed);
            }
        }
        Ok((true, t0.elapsed().as_secs_f64()))
    }

    const MAX_VFX_WARMUP_S: f32 = 60.0;
    const VFX_STEP_HZ: f32 = 30.0;
    const VFX_STEP_S: f32 = 1.0 / VFX_STEP_HZ;

    fn vfx_step_plan(duration_s: f32) -> (u32, f32) {
        let clamped = if duration_s.is_finite() { duration_s.clamp(0.0, MAX_VFX_WARMUP_S) } else { 0.0 };
        let full_steps = (clamped * VFX_STEP_HZ).floor() as u32;
        let rem = (clamped - (full_steps as f32) / VFX_STEP_HZ).max(0.0);
        (full_steps, if rem > 1e-6 { rem } else { 0.0 })
    }

    fn corpse_drop_outcome(saw_live_before_corpse: bool, clean_on_corpse: bool) -> (&'static str, Option<bool>) {
        if !clean_on_corpse {
            ("failed", Some(false))
        } else if saw_live_before_corpse {
            ("verified", Some(true))
        } else {
            ("inconclusive", None)
        }
    }

    fn step_vfx_duration(
        host: &mut WorldScene,
        present: &mut impl FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture),
        duration_s: f32,
    ) -> Result<(), String> {
        let (full_steps, rem) = vfx_step_plan(duration_s);
        if full_steps > 0 {
            host.set_fixed_dt(Some(VFX_STEP_S));
            for _ in 0..full_steps {
                host.frame(present)?;
            }
        }
        if rem > 0.0 {
            host.set_fixed_dt(Some(rem));
            host.frame(present)?;
        }
        Ok(())
    }

    fn log_vfx_snapshot(tag: &str, snap: &Value) {
        println!(
            "MONSTER_STAGE vfx [{tag}]: ready={} castbg={} lazy_gpu={} gpu_idle={} pending_binds={} ambient={}/{} casts={} particle_draws={}",
            snap["ready"].as_bool().unwrap_or(false),
            snap["castbg_active"].as_bool().unwrap_or(false),
            snap["lazy_gpu_pending"].as_bool().unwrap_or(false),
            snap["gpu_late_idle"].as_bool().unwrap_or(false),
            snap["pending_binds"].as_u64().unwrap_or(0),
            snap["live_ambient_slots"].as_u64().unwrap_or(0),
            snap["posed_ambient_slots"].as_u64().unwrap_or(0),
            snap["active_cast_count"].as_u64().unwrap_or(0),
            snap["last_particle_draws"].as_u64().unwrap_or(0),
        );
        if let Some(slots) = snap["slots"].as_array() {
            for s in slots {
                println!(
                    "  ambient slot={} part={} bone={:?} state={} started={} records={:?} live_ticks={} drawn_max={} live_recs={} withheld={:?} program={}",
                    s["slot_key"].as_str().unwrap_or(""),
                    s["part_entity"].as_str().unwrap_or(""),
                    s["target_bone"].as_str(),
                    s["bind_state"].as_str().unwrap_or(""),
                    s["started"].as_bool().unwrap_or(false),
                    s["template_records"].as_u64(),
                    s["live_ticks"].as_u64().unwrap_or(0),
                    s["drawn_max"].as_u64().unwrap_or(0),
                    s["live_records"].as_u64().unwrap_or(0),
                    s["withheld_reason"].as_str(),
                    s["program"].as_str().unwrap_or(""),
                );
            }
        }
        if let Some(casts) = snap["active_casts"].as_array() {
            for c in casts {
                let label = c["label"].as_str().unwrap_or("");
                if !label.starts_with("Actor ambient fx") {
                    println!(
                        "  active cast={} live_ticks={} drawn_max={} live_recs={} program={}",
                        label,
                        c["live_ticks"].as_u64().unwrap_or(0),
                        c["drawn_max"].as_u64().unwrap_or(0),
                        c["live_records"].as_u64().unwrap_or(0),
                        c["program"].as_str().unwrap_or(""),
                    );
                }
            }
        }
    }

    pub fn run() -> Result<i32, String> {
        let Some(a) = parse_args_from(std::env::args().skip(1))? else {
            return Ok(0);
        };
        let t0 = Instant::now();
        std::fs::create_dir_all(&a.out).map_err(|e| format!("{}: {e}", a.out.display()))?;

        // Single-threaded process startup: configure D2R_GAME and renderer caches before any worker threads spawn.
        if let Some(root) = &a.root {
            if !root.exists() {
                return Err(format!("--root {} does not exist", root.display()));
            }
            if root.join(".build.info").is_file() || root.join("Data").is_dir() {
                // SAFETY: called once at single-threaded process start before GameFiles or WorldScene opens.
                unsafe { std::env::set_var("D2R_GAME", root) };
            }
        } else if std::env::var_os("D2R_GAME").is_none() {
            return Err("provide --root <d2r-dir> or set D2R_GAME".into());
        }
        // SAFETY: single-threaded startup before any background threads exist.
        unsafe { WorldScene::process_caches() };

        let files = match &a.cache {
            Some(c) => gamefiles::init(c).map_err(|e| e.0)?,
            None => match gamefiles::init_from_env().map_err(|e| e.0)? {
                Some(g) => g,
                None => gamefiles::init(&d2r_assets::app_paths::cache_root()).map_err(|e| e.0)?,
            },
        };
        let (overlay_roots, mounted_summary) = collect_overlay_roots(&a.mods_dirs, &a.overlays)?;
        if !overlay_roots.is_empty() {
            files.mount_overlays(&overlay_roots).map_err(|e| e.0)?;
            println!("MONSTER_STAGE mounted {} overlay root(s): {:?}", overlay_roots.len(), mounted_summary);
        }

        let catalog = MonsterCatalog::load(files, "enUS");
        let target = resolve_monster(files, &catalog, &a.monster)?;
        let compare = match &a.compare {
            Some(q) => Some(resolve_monster(files, &catalog, q)?),
            None => None,
        };
        println!(
            "MONSTER_STAGE target={} (monstats={}, hcidx={:?}, token={}, entity={}, via={})",
            target.query, target.monstats, target.hcidx, target.hd_token, target.entity_path, target.resolution
        );
        if let Some(cmp) = &compare {
            println!(
                "MONSTER_STAGE compare={} (monstats={}, hcidx={:?}, token={}, entity={}, via={})",
                cmp.query, cmp.monstats, cmp.hcidx, cmp.hd_token, cmp.entity_path, cmp.resolution
            );
        }

        let lod_table = files
            .read(lod::PATH)
            .ok()
            .and_then(|b| LodTable::parse(&b).ok());
        let (target_entity_info, mut errors, mut warnings) =
            inspect_entity_and_lods(files, &target.entity_path, lod_table.as_ref());
        let compare_entity_info = compare.as_ref().map(|c| {
            let (info, _ce, cw) = inspect_entity_and_lods(files, &c.entity_path, lod_table.as_ref());
            for w in cw {
                warnings.push(format!("compare: {w}"));
            }
            info
        });

        if a.vfx {
            let enabled = d2r_render::world_host::item_fx::use_engine_item_fx();
            if !enabled {
                warnings.push("--vfx requested but D2R_CLIENT_ITEM_FX=0 disabled hostless engine item/actor FX".into());
            }
        }

        let world_root = std::env::var_os("D2R_CLIENT_WORLD_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let grab = Rc::new(RefCell::new(Grab::default()));
        let mut present = present_into(grab.clone());
        let mut host = WorldScene::open(WorldOpenOptions {
            root: world_root,
            extent: a.extent,
            backend: a.backend.clone(),
            seed: a.seed,
            level: a.level.clone(),
            difficulty: "0".into(),
        })?;

        let plan = d2r_render::world_host::generated::plan_start().ok_or("no plan start for level")?;
        let base_plan_anchor = choose_plan_anchor(&a.level, plan, a.offset, compare.is_some());
        let base_anchor = host.plan_to_act_hd(base_plan_anchor);
        host.set_focus(base_anchor);
        println!(
            "MONSTER_STAGE anchor level={} plan_hd=[{:.1}, {:.1}] act_hd=[{:.1}, {:.1}]",
            a.level, base_plan_anchor[0], base_plan_anchor[1], base_anchor[0], base_anchor[1]
        );

        let mut kinds = vec![WorldKind {
            monstats: target.monstats.clone(),
            hd_token: target.hd_token.clone(),
        }];
        if let Some(cmp) = &compare {
            if !kinds.iter().any(|k| k.monstats == cmp.monstats) {
                kinds.push(WorldKind {
                    monstats: cmp.monstats.clone(),
                    hd_token: cmp.hd_token.clone(),
                });
            }
        }
        let install = host.install_monsters(&kinds, 16)?;
        println!(
            "MONSTER_STAGE open level={} seed={:#x} backend={} {:.2}s; loaded={:?} withheld={:?}",
            a.level,
            a.seed,
            a.backend,
            t0.elapsed().as_secs_f32(),
            install.loaded,
            install.withheld
        );
        for (k, why) in &install.withheld {
            errors.push(format!("kind {k} withheld by engine: {why}"));
        }
        if !install.loaded.iter().any(|k| k == &target.monstats) {
            errors.push(format!("target kind {} was not loaded by WorldScene::install_monsters", target.monstats));
        }
        if let Some(cmp) = &compare {
            if !install.loaded.iter().any(|k| k == &cmp.monstats) {
                errors.push(format!("compare kind {} was not loaded by WorldScene::install_monsters", cmp.monstats));
            }
        }
        if !errors.is_empty() {
            let report = json!({
                "passed": false,
                "errors": errors,
                "warnings": warnings,
                "target": target_entity_info,
                "compare": compare_entity_info,
                "install": {"loaded": install.loaded, "withheld": install.withheld, "notes": install.notes},
                "wall_seconds": t0.elapsed().as_secs_f64(),
            });
            std::fs::write(a.out.join("report.json"), serde_json::to_vec_pretty(&report).unwrap())
                .map_err(|e| e.to_string())?;
            return Ok(2);
        }

        let deadline = Instant::now() + Duration::from_secs(240);
        while !host.resident() || !host.view_pending().terrain_complete() {
            host.frame(&mut present)?;
            if Instant::now() > deadline {
                return Err("world did not become resident within 240s".into());
            }
        }
        // Side-by-side placement along isometric screen-right (+0.707, -0.707) keeps both units at equal camera depth.
        let pair_half = compare.is_some().then_some([4.2f32, -4.2f32]);
        let plan_anchor = refine_plan_floor(&host, base_plan_anchor, pair_half);
        let anchor = host.plan_to_act_hd(plan_anchor);
        host.set_focus(anchor);
        let (target_xz, compare_xz) = match pair_half {
            Some([dx, dz]) => ([anchor[0] - dx, anchor[1] - dz], Some([anchor[0] + dx, anchor[1] + dz])),
            None => (anchor, None),
        };
        let expected_units = if compare.is_some() { 2 } else { 1 };

        if let Some(z) = a.zoom {
            d2r_render::camera::zoom::viewer::set_override(Some(z));
        } else {
            d2r_render::camera::zoom::viewer::reset();
        }
        host.set_deterministic_unit_clock(true);
        host.set_fixed_dt(Some(1.0 / 30.0));

        // Initial spawn to upload GPU actor resources and verify geometry/bone integrity before capturing frames.
        let mut init_cmds = vec![
            WorldUnitCommand::Reset,
            WorldUnitCommand::Spawn(make_unit(
                TARGET_SERVER_ID,
                &target,
                1,
                target_xz,
                facing_of_dir64(a.facings[0]),
                1,
            )),
        ];
        if let (Some(cmp), Some(cxz)) = (&compare, compare_xz) {
            init_cmds.push(WorldUnitCommand::Spawn(make_unit(
                COMPARE_SERVER_ID,
                cmp,
                1,
                cxz,
                facing_of_dir64(a.facings[0]),
                1,
            )));
        }
        host.feed_units(init_cmds);
        let draw_deadline = Instant::now() + Duration::from_secs(60);
        while host.unit_stage().drawn < expected_units {
            host.frame(&mut present)?;
            if Instant::now() > draw_deadline {
                return Err(format!("units were not drawn within 60s: {:?}", host.unit_stage()));
            }
        }
        for _ in 0..a.settle {
            host.frame(&mut present)?;
        }

        let mut vfx_bind_wait_s = 0.0f64;
        let mut vfx_ready_after_wait = false;
        let mut vfx_initial_snap: Option<Value> = None;
        let mut vfx_living_snap: Option<Value> = None;
        let mut vfx_corpse_snap: Option<Value> = None;
        let mut vfx_corpse_drop_verified: Option<bool> = None;
        let mut vfx_corpse_drop_status: Option<&'static str> = None;
        let mut vfx_saw_live_before_corpse = false;
        if a.vfx {
            let (ready, wait_s) = wait_vfx_ready(&mut host, &mut present, 20.0)?;
            vfx_bind_wait_s = wait_s;
            vfx_ready_after_wait = ready;
            if !ready {
                warnings.push(format!("vfx did not finish binding all ambient/cast programs within {wait_s:.2}s"));
            }
            let init_snap = host.vfx_report();
            log_vfx_snapshot("post-bind", &init_snap);
            if let Some(slots) = init_snap["slots"].as_array() {
                for s in slots {
                    if let Some(why) = s["withheld_reason"].as_str() {
                        warnings.push(format!(
                            "ambient fx {} ({}) withheld: {why}",
                            s["part_entity"].as_str().unwrap_or(""),
                            s["program"].as_str().unwrap_or("")
                        ));
                    }
                }
            }
            vfx_initial_snap = Some(init_snap);
            step_vfx_duration(&mut host, &mut present, a.vfx_warmup)?;
            let warmed_snap = host.vfx_report();
            log_vfx_snapshot("post-warmup", &warmed_snap);
            if warmed_snap["live_ambient_slots"].as_u64().unwrap_or(0) > 0
                || warmed_snap["active_cast_count"].as_u64().unwrap_or(0) > 0
            {
                vfx_saw_live_before_corpse = true;
            }
            vfx_living_snap = Some(warmed_snap);
        }

        let target_inspection = host
            .kind_inspection(&target.monstats)
            .ok_or_else(|| format!("missing Cows kind inspection for {}", target.monstats))?;
        let compare_inspection = compare.as_ref().and_then(|c| host.kind_inspection(&c.monstats));
        let mesh_count = target_inspection["mesh_count"].as_u64().unwrap_or(0);
        let skeleton_bones = target_inspection["skeleton_bones"].as_u64().unwrap_or(0);
        let bound_bones = target_inspection["bound_bones"].as_u64().unwrap_or(0);
        let texture_count = target_inspection["texture_count"].as_u64().unwrap_or(0);
        if mesh_count == 0 {
            errors.push(format!("target {} loaded 0 drawable meshes", target.monstats));
        }
        if skeleton_bones == 0 {
            errors.push(format!("target {} loaded 0 skeleton bones", target.monstats));
        }
        if bound_bones == 0 {
            errors.push(format!("target {} bound 0 mesh bones", target.monstats));
        }
        if texture_count == 0 {
            errors.push(format!("target {} loaded 0 textures", target.monstats));
        }
        if let Some(meshes) = target_inspection["meshes"].as_array() {
            for m in meshes {
                let verts = m["vertices"].as_u64().unwrap_or(0);
                let tris = m["triangles"].as_u64().unwrap_or(0);
                if verts == 0 || tris == 0 {
                    errors.push(format!(
                        "target {} mesh {:?} has empty geometry (verts={verts}, tris={tris})",
                        target.monstats,
                        m["name"].as_str().unwrap_or("")
                    ));
                }
            }
        }
        if let Some(wg) = target_inspection["withheld_groups"].as_array().filter(|v| !v.is_empty()) {
            errors.push(format!(
                "target {} has {} withheld material group(s): {}",
                target.monstats,
                wg.len(),
                serde_json::to_string(wg).unwrap_or_default()
            ));
        }
        if let Some(cw) = target_inspection["caster_withheld"].as_array().filter(|v| !v.is_empty()) {
            warnings.push(format!(
                "target {} has {} mesh(es) without shadow caster",
                target.monstats,
                cw.len()
            ));
        }

        // Validate every requested mode against the loaded clips before staging captures.
        let mut mode_plan: Vec<(String, u8, UnitMode, f32, Option<String>)> = Vec::new();
        let mut missing_clips: Vec<String> = Vec::new();
        for tok in &a.modes {
            let monmode = mode_to_monmode(tok).expect("validated mode token");
            let mode = mode_from_token(tok).expect("validated UnitMode");
            let clip_name = mode.clip();
            if let Some(dur) = host.clip_seconds(&target.monstats, clip_name) {
                mode_plan.push((tok.clone(), monmode, mode, dur, None));
            } else if mode == UnitMode::Dead {
                if let Some(death_dur) = host.clip_seconds(&target.monstats, UnitMode::Death.clip()) {
                    warnings.push(format!(
                        "target {} has no separate 'dead' clip; engine holds final frame of 'death' ({death_dur:.3}s)",
                        target.monstats
                    ));
                    mode_plan.push((tok.clone(), monmode, mode, 0.0, Some("death_end".into())));
                } else {
                    missing_clips.push(format!("{tok} ({clip_name})"));
                }
            } else {
                missing_clips.push(format!("{tok} ({clip_name})"));
            }
        }
        if !missing_clips.is_empty() {
            let msg = format!("target {} missing requested clip(s): {}", target.monstats, missing_clips.join(", "));
            if a.allow_missing_clips {
                warnings.push(msg);
            } else {
                errors.push(msg);
            }
        }

        let device = host.device().clone();
        let target_key = server_key(GENERATION, TARGET_SERVER_ID).ok_or("invalid target server key")?;
        let mut frames_report = Vec::new();
        let mut mode_token = 10u64;
        let mut last_vfx_facing: Option<u8> = a.vfx.then_some(a.facings[0]);
        let mut last_vfx_dead = false;

        for (tok, monmode, mode, dur_s, fallback) in &mode_plan {
            let samples_s = resolve_sample_times_s(*mode, *dur_s, a.times.as_deref());
            for &dir64 in &a.facings {
                let facing = facing_of_dir64(dir64);
                let build_cmds = |m_mode: u8, m_tok: u64, with_reset: bool| -> Vec<WorldUnitCommand> {
                    let mut cmds = Vec::with_capacity(3);
                    if with_reset {
                        cmds.push(WorldUnitCommand::Reset);
                    }
                    cmds.push(WorldUnitCommand::Spawn(make_unit(
                        TARGET_SERVER_ID,
                        &target,
                        m_mode,
                        target_xz,
                        facing,
                        m_tok,
                    )));
                    if let (Some(cmp), Some(cxz)) = (&compare, compare_xz) {
                        cmds.push(WorldUnitCommand::Spawn(make_unit(
                            COMPARE_SERVER_ID,
                            cmp,
                            m_mode,
                            cxz,
                            facing,
                            m_tok,
                        )));
                    }
                    cmds
                };
                if a.vfx {
                    if *mode == UnitMode::Dead {
                        mode_token += 1;
                        host.feed_units(build_cmds(*monmode, mode_token, false));
                        // Drain ambient hard_kill and any fading transient clip FX from the preceding mode.
                        step_vfx_duration(&mut host, &mut present, 0.25)?;
                        let mut drained_s = 0.25f32;
                        while drained_s < 4.0 {
                            let snap = host.vfx_report();
                            let live_amb = snap["live_ambient_slots"].as_u64().unwrap_or(0);
                            let live_casts = snap["active_cast_count"].as_u64().unwrap_or(0);
                            if live_amb == 0 && live_casts == 0 {
                                break;
                            }
                            step_vfx_duration(&mut host, &mut present, 0.1)?;
                            drained_s += 0.1;
                        }
                        let dd_snap = host.vfx_report();
                        log_vfx_snapshot(&format!("DD_d{dir64}"), &dd_snap);
                        let live_amb = dd_snap["live_ambient_slots"].as_u64().unwrap_or(0);
                        let live_casts = dd_snap["active_cast_count"].as_u64().unwrap_or(0);
                        let clean = live_amb == 0 && live_casts == 0;
                        let (status, verified) = corpse_drop_outcome(vfx_saw_live_before_corpse, clean);
                        if vfx_corpse_drop_verified != Some(false) {
                            vfx_corpse_drop_verified = verified;
                            vfx_corpse_drop_status = Some(status);
                        }
                        if !clean {
                            errors.push(format!(
                                "DD_d{dir64}: corpse still had living VFX (live_ambient_slots={live_amb}, active_cast_count={live_casts})"
                            ));
                        } else if !vfx_saw_live_before_corpse {
                            warnings.push(format!(
                                "DD_d{dir64}: corpse VFX drop inconclusive (no living VFX observed prior to DD)"
                            ));
                        }
                        vfx_corpse_snap = Some(dd_snap);
                        last_vfx_dead = true;
                        last_vfx_facing = Some(dir64);
                    } else {
                        let need_rewarm = last_vfx_dead || last_vfx_facing != Some(dir64);
                        if need_rewarm {
                            mode_token += 1;
                            host.feed_units(build_cmds(1, mode_token, false));
                            if last_vfx_dead {
                                let _ = wait_vfx_ready(&mut host, &mut present, 20.0)?;
                            }
                            step_vfx_duration(&mut host, &mut present, a.vfx_warmup)?;
                            let live_snap = host.vfx_report();
                            if live_snap["live_ambient_slots"].as_u64().unwrap_or(0) > 0
                                || live_snap["active_cast_count"].as_u64().unwrap_or(0) > 0
                            {
                                vfx_saw_live_before_corpse = true;
                            }
                            last_vfx_dead = false;
                            last_vfx_facing = Some(dir64);
                        }
                        mode_token += 1;
                        host.feed_units(build_cmds(*monmode, mode_token, false));
                    }
                } else {
                    mode_token += 1;
                    host.feed_units(build_cmds(*monmode, mode_token, true));
                }
                let mut cur_t = 0.0f32;
                for &sample_s in &samples_s {
                    let frame_t0 = Instant::now();
                    let delta = (sample_s - cur_t).max(0.0);
                    if delta > 1e-6 {
                        if a.vfx {
                            step_vfx_duration(&mut host, &mut present, delta)?;
                        } else {
                            host.set_fixed_dt(Some(delta));
                            host.frame(&mut present)?;
                        }
                        cur_t = sample_s;
                    }
                    // Freeze unit clock at exact target instant so shadows and post-processing settle cleanly.
                    host.set_fixed_dt(Some(0.0));
                    host.frame(&mut present)?;
                    grab.borrow_mut().want = true;
                    host.frame(&mut present)?;

                    let (w, h, rgb) = readback_rgb(&grab, &device)?;
                    let render_ms = frame_t0.elapsed().as_secs_f64() * 1e3;
                    let ms_tag = (sample_s * 1000.0).round() as u64;
                    let file_name = format!("{tok}_d{dir64}_t{ms_tag}.png");
                    let out_path = a.out.join(&file_name);
                    write_png(&out_path, w, h, &rgb)?;

                    let stage = host.unit_stage();
                    let bounds = host.external_bounds();
                    let target_bbox = bounds.iter().find(|(k, _)| *k == target_key).map(|(_, b)| *b);
                    let frame_stats = luma_stats(w, h, &rgb, None);
                    let bbox_stats = target_bbox.map(|b| luma_stats(w, h, &rgb, Some(bbox_to_rect(b, [w, h]))));
                    let frame_vfx = a.vfx.then(|| host.vfx_report());
                    if let Some(fv) = &frame_vfx
                        && *mode != UnitMode::Dead
                    {
                        let live_now = fv["live_ambient_slots"].as_u64().unwrap_or(0);
                        let casts_now = fv["active_cast_count"].as_u64().unwrap_or(0);
                        if live_now > 0 || casts_now > 0 {
                            vfx_saw_live_before_corpse = true;
                        }
                        let best_live = vfx_living_snap
                            .as_ref()
                            .and_then(|s| s["live_ambient_slots"].as_u64())
                            .unwrap_or(0);
                        let best_casts = vfx_living_snap
                            .as_ref()
                            .and_then(|s| s["active_cast_count"].as_u64())
                            .unwrap_or(0);
                        if (live_now, casts_now) >= (best_live, best_casts) {
                            vfx_living_snap = Some(fv.clone());
                        }
                    }
                    let mut frame_errors = Vec::new();
                    if stage.drawn < expected_units {
                        frame_errors.push(format!("expected >= {expected_units} drawn units, got {}", stage.drawn));
                    }
                    match target_bbox {
                        None => frame_errors.push("target unit had no drawn screen bounding box".into()),
                        Some(b) if (b[2] - b[0]) < 2.0 || (b[3] - b[1]) < 2.0 => {
                            frame_errors.push(format!("target screen bounding box collapsed: {b:?}"));
                        }
                        _ => {}
                    }
                    if frame_stats.max == 0 || frame_stats.stddev < 0.5 {
                        frame_errors.push(format!(
                            "frame luminance sanity failed (max={}, stddev={:.2})",
                            frame_stats.max, frame_stats.stddev
                        ));
                    }
                    for fe in &frame_errors {
                        errors.push(format!("{file_name}: {fe}"));
                    }
                    println!(
                        "MONSTER_STAGE shot {file_name}: {render_ms:.1} ms, drawn={}, mean_luma={:.1}, bbox={:?}",
                        stage.drawn, frame_stats.mean, target_bbox
                    );
                    frames_report.push(json!({
                        "file": file_name,
                        "mode": tok,
                        "monmode": monmode,
                        "clip": mode.clip(),
                        "fallback": fallback,
                        "dir64": dir64,
                        "time_ms": ms_tag,
                        "clip_duration_s": dur_s,
                        "render_ms": render_ms,
                        "units_drawn": stage.drawn,
                        "target_bbox_px": target_bbox,
                        "frame_luma": {
                            "mean": frame_stats.mean,
                            "min": frame_stats.min,
                            "max": frame_stats.max,
                            "stddev": frame_stats.stddev,
                            "nonzero_ratio": frame_stats.nonzero_ratio,
                        },
                        "target_bbox_luma": bbox_stats.map(|s| json!({
                            "mean": s.mean,
                            "min": s.min,
                            "max": s.max,
                            "stddev": s.stddev,
                            "nonzero_ratio": s.nonzero_ratio,
                        })),
                        "vfx": frame_vfx.map(|fv| json!({
                            "live_ambient_slots": fv["live_ambient_slots"],
                            "posed_ambient_slots": fv["posed_ambient_slots"],
                            "active_cast_count": fv["active_cast_count"],
                            "last_particle_draws": fv["last_particle_draws"],
                        })),
                        "errors": frame_errors,
                    }));
                }
            }
        }

        let final_target = host.kind_inspection(&target.monstats).unwrap_or(target_inspection);
        if final_target["skipped_no_donor"].as_u64().unwrap_or(0) > 0 {
            errors.push(format!(
                "target {} skipped_no_donor={}",
                target.monstats, final_target["skipped_no_donor"]
            ));
        }
        if final_target["dropped"].as_u64().unwrap_or(0) > 0 {
            errors.push(format!("target {} dropped={}", target.monstats, final_target["dropped"]));
        }

        let wall_s = t0.elapsed().as_secs_f64();
        let passed = errors.is_empty();
        let report = json!({
            "passed": passed,
            "wall_seconds": wall_s,
            "config": {
                "level": a.level,
                "seed": a.seed,
                "extent": a.extent,
                "zoom": a.zoom.unwrap_or(1.0),
                "backend": a.backend,
                "anchor_hd": anchor,
                "target_xz": target_xz,
                "compare_xz": compare_xz,
                "modes": a.modes,
                "facings_dir64": a.facings,
                "vfx": a.vfx,
                "vfx_warmup_s": a.vfx_warmup,
                "overlays_mounted": mounted_summary,
            },
            "ambient_fx": json!({
                "enabled": a.vfx,
                "warmup_s": a.vfx_warmup,
                "bind_wait_s": vfx_bind_wait_s,
                "ready_after_wait": vfx_ready_after_wait,
                "corpse_drop_verified": vfx_corpse_drop_verified,
                "corpse_drop_status": vfx_corpse_drop_status,
                "initial": vfx_initial_snap,
                "living": vfx_living_snap,
                "corpse_dd": vfx_corpse_snap,
            }),
            "target": {
                "query": target.query,
                "monstats": target.monstats,
                "hcidx": target.hcidx,
                "hd_token": target.hd_token,
                "entity_path": target.entity_path,
                "resolution": target.resolution,
                "entity_and_lods": target_entity_info,
                "actor": final_target,
            },
            "compare": compare.as_ref().map(|c| json!({
                "query": c.query,
                "monstats": c.monstats,
                "hcidx": c.hcidx,
                "hd_token": c.hd_token,
                "entity_path": c.entity_path,
                "resolution": c.resolution,
                "entity_and_lods": compare_entity_info,
                "actor": compare_inspection,
            })),
            "missing_clips": missing_clips,
            "warnings": warnings,
            "errors": errors,
            "frames": frames_report,
            "cows_receipt": host.cows_receipt(),
        });
        let report_path = a.out.join("report.json");
        std::fs::write(&report_path, serde_json::to_vec_pretty(&report).unwrap())
            .map_err(|e| format!("{}: {e}", report_path.display()))?;
        println!(
            "MONSTER_STAGE done in {wall_s:.2}s: {} shots, passed={passed}, {} error(s), {} warning(s) -> {}",
            frames_report.len(),
            errors.len(),
            warnings.len(),
            report_path.display()
        );
        // Prevent driver teardown stalls on exit; all PNGs and report.json are already flushed and closed.
        std::mem::forget(host);
        Ok(if passed { 0 } else { 2 })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn parses_modes_times_and_facings() {
            let modes = parse_modes("nu,wl,A1,dt,dd").unwrap();
            assert_eq!(modes, vec!["NU", "WL", "A1", "DT", "DD"]);
            assert!(parse_modes("ZZ").is_err());

            let times = parse_times("0.0,0.35,250ms,0.95").unwrap();
            assert_eq!(
                times,
                vec![
                    SampleTime::Normalized(0.0),
                    SampleTime::Normalized(0.35),
                    SampleTime::Millis(250),
                    SampleTime::Normalized(0.95),
                ]
            );
            assert!(parse_times("1.5").is_err());

            assert_eq!(parse_facings("0,8,16,32,48,56", false).unwrap(), vec![0, 8, 16, 32, 48, 56]);
            assert_eq!(parse_facings("d8:0,2,4,6", false).unwrap(), vec![0, 16, 32, 48]);
            assert_eq!(parse_facings("0,1,4", true).unwrap(), vec![0, 8, 32]);
            assert!(parse_facings("64", false).is_err());
            assert!(parse_facings("8", true).is_err());
        }

        #[test]
        fn dir64_zero_faces_isometric_camera() {
            let f = facing_of_dir64(0);
            assert!((f - std::f32::consts::FRAC_PI_4).abs() < 1e-6);
            assert_eq!(d2r_render::heading64::heading64(f.cos(), f.sin()), 0);
            for d in 0..64u8 {
                let rad = facing_of_dir64(d);
                assert_eq!(d2r_render::heading64::heading64(rad.cos(), rad.sin()), d);
            }
        }

        #[test]
        fn resolves_sample_times_sorted_and_clamped() {
            let t = resolve_sample_times_s(UnitMode::Attack1, 0.48, None);
            assert_eq!(t.len(), 4);
            assert!((t[0] - 0.0).abs() < 1e-5);
            assert!((t[1] - 0.168).abs() < 1e-3);
            assert!((t[2] - 0.288).abs() < 1e-3);
            assert!((t[3] - 0.456).abs() < 1e-3);

            let dd = resolve_sample_times_s(UnitMode::Dead, 0.04, Some(&[SampleTime::Normalized(0.5)]));
            assert_eq!(dd, vec![0.0]);
        }

        #[test]
        fn computes_luma_stats_accurately() {
            let rgb = vec![0, 0, 0, 255, 255, 255, 100, 100, 100, 200, 200, 200];
            let s = luma_stats(2, 2, &rgb, None);
            assert_eq!(s.min, 0);
            assert_eq!(s.max, 255);
            assert!((s.nonzero_ratio - 0.75).abs() < 1e-6);
            assert!(s.stddev > 80.0);
        }

        #[test]
        fn parses_full_cli() {
            let args = parse_args_from(
                [
                    "--root", "/games/d2r",
                    "--mods-dir", "/tmp/mods",
                    "--overlay", "/tmp/ov1",
                    "--overlay", "data=/tmp/ov2",
                    "--monster", "1068",
                    "--compare", "smith",
                    "--level", "8",
                    "--seed", "0x2026",
                    "--modes", "NU,A1,DT",
                    "--times", "0.0,0.5,0.95",
                    "--facings", "0,16,32",
                    "--size", "2560x1440",
                    "--zoom", "2.25",
                    "--out", "/tmp/out",
                ]
                .into_iter()
                .map(String::from),
            )
            .unwrap()
            .unwrap();
            assert_eq!(args.monster, "1068");
            assert_eq!(args.compare.as_deref(), Some("smith"));
            assert_eq!(args.level, "8");
            assert_eq!(args.seed, 0x2026);
            assert_eq!(args.extent, [2560, 1440]);
            assert_eq!(args.zoom, Some(2.25));
            assert_eq!(args.overlays.len(), 2);
            assert_eq!(args.overlays[0].prefix, None);
            assert_eq!(args.overlays[1].prefix.as_deref(), Some("data"));
            assert!(!args.vfx);
            assert!((args.vfx_warmup - 1.5).abs() < 1e-6);
        }

        #[test]
        fn parses_vfx_flags_and_validates_warmup() {
            let args = parse_args_from(
                ["--monster", "firewizard1", "--vfx", "--vfx-warmup", "2.25"]
                    .into_iter()
                    .map(String::from),
            )
            .unwrap()
            .unwrap();
            assert!(args.vfx);
            assert!((args.vfx_warmup - 2.25).abs() < 1e-6);

            let zero = parse_args_from(
                ["--monster", "firewizard1", "--vfx", "--vfx-warmup", "0"]
                    .into_iter()
                    .map(String::from),
            )
            .unwrap()
            .unwrap();
            assert!(zero.vfx);
            assert_eq!(zero.vfx_warmup, 0.0);

            assert!(parse_args_from(
                ["--monster", "firewizard1", "--vfx-warmup", "-0.5"].into_iter().map(String::from)
            )
            .is_err());
            assert!(parse_args_from(
                ["--monster", "firewizard1", "--vfx-warmup", "NaN"].into_iter().map(String::from)
            )
            .is_err());
            assert!(parse_args_from(
                ["--monster", "firewizard1", "--vfx-warmup", "1048576"].into_iter().map(String::from)
            )
            .is_err());
            assert!(parse_args_from(
                ["--monster", "firewizard1", "--vfx-warmup", "60.0"].into_iter().map(String::from)
            )
            .is_ok());

            assert_eq!(vfx_step_plan(0.0), (0, 0.0));
            assert_eq!(vfx_step_plan(1.5).0, 45);
            assert_eq!(vfx_step_plan(1_048_576.0).0, 1800);
            assert_eq!(corpse_drop_outcome(true, true), ("verified", Some(true)));
            assert_eq!(corpse_drop_outcome(false, true), ("inconclusive", None));
            assert_eq!(corpse_drop_outcome(false, false), ("failed", Some(false)));
            assert_eq!(corpse_drop_outcome(true, false), ("failed", Some(false)));
        }
    }
}
