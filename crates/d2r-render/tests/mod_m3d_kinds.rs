#![cfg(all(windows, feature = "map-viewer"))]

use d2r_assets::gamefiles;
use d2r_render::world_frame::{WorldFrameHost, WorldKind, WorldOpenOptions, WorldUnit, WorldUnitCommand};
use d2r_render::{map_cows, map_monsters, map_units::UnitKind};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn read(path: &str) -> Result<Vec<u8>, String> {
    gamefiles::require().read_io(path).map_err(|e| format!("{path}: {e}"))
}

fn json(path: &str) -> Result<Value, String> {
    serde_json::from_slice(&read(path)?).map_err(|e| format!("{path}: {e}"))
}

fn components(doc: &Value) -> impl Iterator<Item = &Value> {
    doc["entities"].as_array().into_iter().flatten().flat_map(|e| e["components"].as_array().into_iter().flatten())
}

fn discover() -> Result<Vec<WorldKind>, String> {
    let dir = PathBuf::from(std::env::var_os("D2R_MOD_DIR").expect("D2R_MOD_DIR"));
    let manifest = d2_mod::ModManifest::load_from_file(&dir.join("mod.toml")).map_err(|e| e.to_string())?;
    let roots = d2_mod::resolve_asset_overlays([(dir.as_path(), &manifest)]).map_err(|e| e.to_string())?;
    static MOUNT: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    MOUNT.get_or_init(|| gamefiles::require().mount_overlays(&roots).map_err(|e| e.to_string())).clone()?;
    let overlay = |p: &str| {
        roots.iter().any(|r| {
            p.to_ascii_lowercase().strip_prefix(&r.virtual_prefix.to_ascii_lowercase()).is_some_and(|rel| r.dir.join(rel.trim_start_matches('/')).is_file())
        })
    };
    let filter = std::env::var("D2R_TEST_KINDS").unwrap_or_default();
    let mut requested: BTreeSet<_> = filter.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_ascii_lowercase).collect();
    let filtered = !requested.is_empty();
    let mut kinds = BTreeMap::new();
    let tokens: BTreeMap<String, String> = serde_json::from_value(json("data/hd/character/monsters.json")?).map_err(|e| e.to_string())?;
    for (id, token) in tokens {
        if filtered && !requested.contains(&id.to_ascii_lowercase()) {
            continue;
        }
        let path = map_cows::entity_path(&token);
        if !overlay(&path) {
            continue;
        }
        let doc = json(&path)?;
        let local_state = components(&doc).any(|c| c["state_machine_filename"].as_str().is_some_and(overlay));
        let local_mesh = components(&doc)
            .any(|c| c["filename"].as_str().is_some_and(|p| p.ends_with(".model") && (overlay(p) || overlay(&p.replace(".model", "_lod0.model")))));
        if local_state && local_mesh {
            requested.remove(&id.to_ascii_lowercase());
            kinds.entry(if filtered { id.clone() } else { token.clone() }).or_insert(WorldKind { monstats: id, hd_token: token });
        }
    }
    if !requested.is_empty() || kinds.is_empty() {
        return Err(format!("unresolved overlay kinds: {requested:?}"));
    }
    Ok(kinds.into_values().collect())
}

fn timelines(path: &str) -> Result<(usize, usize), String> {
    let doc = json(path)?;
    let (mut releases, mut sounds) = (0, 0);
    for clip in doc["timelines"].as_object().ok_or("missing timelines")?.values() {
        for event in clip["animationEvents"].as_array().ok_or("missing events")? {
            let ty = event["type"].as_str().ok_or("missing event type")?;
            if !event["eventTimestamp"].as_f64().is_some_and(|t| t >= 0.) {
                return Err(format!("{path}: {event}"));
            }
            if ty == "AnimationReleasePoint" {
                releases += 1
            }
            if ty.starts_with("PlaySound") {
                if !event["eventParams"].as_array().is_some_and(|params| params.iter().any(|p| !p["value"].is_null())) {
                    return Err(format!("{path}: {event}"));
                }
                sounds += 1;
            }
        }
    }
    Ok((releases, sounds))
}

fn verify(k: &WorldKind, ms: &str, ms2: &str) -> Result<(), String> {
    let id = &k.monstats;
    let path = map_cows::entity_path(&k.hd_token);
    let bytes = read(&path)?;
    let doc = json(&path)?;
    let state = json(components(&doc).find_map(|c| c["state_machine_filename"].as_str()).ok_or("no state machine")?)?;
    let skel = components(&doc).find(|c| c["type"] == "SkeletonDefinitionComponent").and_then(|c| c["filename"].as_str()).ok_or("no skeleton")?;
    let mut source = d2r_assets::gr2::Reader::new(&read(skel)?).map_err(|e| e.to_string())?;
    let skeleton = d2r_assets::skeleton::read_skeleton(&mut source).map_err(|e| e.to_string())?;
    let (kind, _) = map_monsters::kind_from_tables(UnitKind::blank(id, &k.hd_token), ms, ms2);
    let palette = map_cows::variant_identity(&bytes, &read, kind.trans_lvl)?;
    for c in components(&doc).filter(|c| c["type"] == "VariantDefinitionComponent") {
        let table = c["filename"].as_str().ok_or("missing variant filename")?;
        let shifts = d2r_render::map_cold::custom_shifts(&read(table)?)?;
        println!("{id}: table={table} custom shifts={}", shifts.len());
    }
    let (actors, loaded) = map_cows::Cows::load_kinds_selectable(&read, vec![kind], 1);
    let mut errors = Vec::new();
    if loaded.is_empty() {
        errors.push(format!("{:?}", actors.withheld));
    }
    let required = ["neutral", "walk", "attack1", "gethit", "death", "dead"];
    if !loaded.is_empty() {
        for clip in required {
            if !actors.clip_seconds(id, clip).is_some_and(|t| t.is_finite() && t >= 0.) {
                errors.push(format!("missing loaded mode {clip}"));
            }
        }
    }
    let states = state["states"].as_array().ok_or("no states")?;
    let mut dirs = BTreeSet::new();
    for item in state["animations"].as_array().ok_or("no animations")? {
        let file = item["filename"].as_str().ok_or("no filename")?;
        dirs.insert(file.rsplit_once('/').ok_or("bad clip path")?.0);
    }
    let mut clips = 0;
    for dir in dirs {
        let bundle = read(&format!("{dir}/combined.animations"))?;
        let mut reader = d2r_assets::gr2::Reader::new(&bundle).map_err(|e| e.to_string())?;
        let names = d2r_animation::decode::animation_names(&mut reader).map_err(|e| e.to_string())?;
        if names.is_empty() {
            return Err(format!("{dir}: empty bundle"));
        }
        clips += names.len();
        for name in names {
            let sample = d2r_animation::decode::read_animation(&mut reader, &name).and_then(|a| {
                for t in [0., a.duration * 0.5, a.duration] {
                    d2r_animation::pose_original(&skeleton, &a, t)?;
                }
                Ok(())
            });
            if let Err(e) = sample {
                errors.push(format!("{name}: {e}"));
            }
        }
        let timeline = format!("{dir}/combined.timelines");
        if gamefiles::require().contains(&timeline) {
            let (releases, sounds) = timelines(&timeline)?;
            println!("{id}: releases={releases} sounds={sounds}");
        } else {
            println!("{id}: no {timeline}");
        }
    }
    if clips == 0 {
        return Err("no clip bundles".into());
    }
    let textures = doc["dependencies"]["textures"].as_array().ok_or("no textures")?;
    for t in textures {
        let p = t["path"].as_str().ok_or("bad texture")?;
        d2r_assets::texture::read_texture(&read(p)?).map_err(|e| format!("{p}: {e}"))?;
    }
    let specs = map_cows::actor_ambient_specs(&path);
    for c in components(&doc).filter(|c| matches!(c["type"].as_str(), Some("ObjectEffectDefinitionComponent" | "VfxDefinitionComponent"))) {
        let p = c["filename"].as_str().ok_or("missing program")?;
        let spec = specs.iter().find(|s| s.program == p).ok_or_else(|| format!("unregistered {p}"))?;
        let mut effect = d2r_particles::pvm::EffectProgram::bind(&read(p)?).map_err(|e| format!("{p}: {e}"))?;
        if spec.context_override {
            effect.bind_object_model().map_err(|e| format!("{p}: {e}"))?;
        }
        println!("{id}: bound {p}");
    }
    println!("{id}: states={} clips={} textures={} variant={palette:?} fx={}", states.len(), clips, textures.len(), specs.len());
    if errors.is_empty() { Ok(()) } else { Err(errors.join(", ")) }
}

#[test]
#[ignore = "requires installed game and D2R_MOD_DIR"]
fn mod_m3d_kinds() -> Result<(), String> {
    let kinds = discover()?;
    let ms = read("data/global/excel/monstats.txt")?;
    let ms2 = read("data/global/excel/monstats2.txt")?;
    let mut failures = Vec::new();
    for k in &kinds {
        if let Err(e) = verify(k, &String::from_utf8_lossy(&ms), &String::from_utf8_lossy(&ms2)) {
            failures.push(format!("{}: {e}", k.monstats));
        }
    }
    println!("{} kinds, {} failed", kinds.len(), failures.len());
    if !failures.is_empty() {
        return Err(failures.join("\n"));
    }
    Ok(())
}

#[test]
#[ignore = "requires installed game, D2R_MOD_DIR, D2R_STILLS_DIR and DX12"]
fn mod_m3d_stills() -> Result<(), String> {
    use d2r_render::map_display::{Plane, write_png};
    use d2r_render::world_host::client::WorldScene;
    let kinds = discover()?;
    let out = PathBuf::from(std::env::var_os("D2R_STILLS_DIR").expect("D2R_STILLS_DIR"));
    if !d2r_render::world_host::item_fx::use_engine_item_fx() {
        return Err("stage requires actor effects".into());
    }
    let mut host = WorldScene::open(WorldOpenOptions {
        root: PathBuf::from(std::env::var_os("D2R_GAME").expect("D2R_GAME")),
        extent: [800, 450],
        backend: "dx12".into(),
        seed: 0x1210,
        level: "1".into(),
        difficulty: "0".into(),
    })?;
    let plan = d2r_render::world_host::generated::plan_start().ok_or("no plan start")?;
    let ground = host.plan_to_act_hd([plan[0] - 24., plan[1] + 24.]);
    host.set_focus(ground);
    host.stage_parts().ok_or("no rig")?.2.zoom(12.);
    let installed = host.install_monsters(&kinds, 16)?;
    if installed.loaded.is_empty() {
        return Err(format!("{:?}", installed.withheld));
    }
    let mut skip = |_: &wgpu::Device, _: &wgpu::Queue, _: &mut wgpu::CommandEncoder, _: &wgpu::Texture| {};
    let start = Instant::now();
    while !host.resident() {
        host.frame(&mut skip)?;
        if start.elapsed() > Duration::from_secs(240) {
            return Err("residency timeout".into());
        }
    }
    let mut failures = installed.withheld;
    for (i, k) in kinds.iter().filter(|k| installed.loaded.contains(&k.monstats)).enumerate() {
        let id = &k.monstats;
        let unit = WorldUnit {
            server_id: 100 + i as u32,
            generation: 1,
            monstats: id.clone(),
            entity_path: map_cows::entity_path(&k.hd_token),
            ground_xz: ground,
            destination_xz: None,
            speed_xz: None,
            facing: Some(std::f32::consts::FRAC_PI_2),
            monmode: 1,
            corpse_hidden: false,
            mode_token: 1,
            skill: None,
            life: 1.,
            hit_class: None,
            ghostly_mode: None,
            parts: None,
            color_shift: None,
            frozen: false,
            shattered: false,
        };
        host.feed_units(vec![WorldUnitCommand::Reset, WorldUnitCommand::Spawn(unit)]);
        let start = Instant::now();
        loop {
            host.frame(&mut skip)?;
            if host.unit_stage().drawn == 1 && start.elapsed() > Duration::from_secs(2) {
                break;
            }
            if start.elapsed() > Duration::from_secs(60) {
                return Err(format!("{id}: {:?}", host.unit_stage()));
            }
        }
        let mut shot = None;
        host.frame(&mut |device, _, enc, tex| {
            assert_eq!([tex.width(), tex.height()], [800, 450]);
            shot = Some((Plane::copy(device, enc, id, tex, 4), tex.format()));
        })?;
        let (plane, format) = shot.ok_or("frame not presented")?;
        let pixels = plane.read(host.device()).map_err(|e| e.to_string())?;
        let rgb: Vec<_> = pixels
            .chunks_exact(4)
            .flat_map(|p| match format {
                wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => [p[0], p[1], p[2]],
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => [p[2], p[1], p[0]],
                _ => panic!("unexpected output {format:?}"),
            })
            .collect();
        assert!(id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')));
        write_png(&out.join(format!("{id}.png")), &rgb, 800, 450).map_err(|e| e.to_string())?;
        let count = &host.stage_parts().ok_or("no scene")?.0.cows.as_ref().ok_or("no actors")?.count;
        if !count.rows.iter().any(|row| row.monstats == *id && row.ready == 1) {
            failures.push((id.clone(), count.line()));
        }
        println!("{id}: {}, ambient poses={}", count.line(), map_cows::actor_ambient_fx_poses().len());
    }
    host.close()?;
    if !failures.is_empty() {
        return Err(format!("{failures:?}"));
    }
    Ok(())
}
