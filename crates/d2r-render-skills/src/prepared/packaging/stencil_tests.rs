//! The stencil mask mesh rule ([`super::omits_stencil_mesh`]), the liquid ribbon census and installed renderer reports of the
//! programs whose layers drew white or light in our frames (Sand Maggot burrow, Nihlathak death, Town Portal).
use super::{omits_unported_default_billboard, DEFAULT_BILLBOARD_FAMILY, DEPETRIFY, omit_liquid_ribbon_from, omit_stencil_mesh_from, omits_stencil_mesh, renderer_props, LIQUID_RIBBON_FAMILY, STENCIL_MESH_FAMILY};
use d2r_particles::pvm::{self, EffectInstance, EffectProgram, InstanceConfig, SeedPolicy, SlotRule};
use std::sync::Arc;

const SANDMAGGOT_SKILL1: &str = "data/hd/vfx/particles/character/enemy/sandmaggot1/vfx_sandmaggot_skill1.particles";
const NIHLATHAK: [&str; 4] = [
    "data/hd/vfx/particles/character/enemy/nihlathakboss/vfx_nihlathakboss_death_eruption_crack.particles",
    "data/hd/vfx/particles/character/enemy/nihlathakboss/vfx_nihlathakboss_death_vortex.particles",
    "data/hd/vfx/particles/character/enemy/nihlathakboss/vfx_nihlathakboss_death_blood.particles",
    "data/hd/vfx/particles/character/enemy/nihlathakboss/vfx_nihlathakboss_death_lightrays.particles",
];
const TOWN_PORTAL: &str = "data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_newstuff.particles";
const ERUPTION_CRACK: &str = "data/hd/vfx/particles/missiles/expansion_eruption_crack/vfx_expansion_eruption_crack.particles";

#[test]
fn stencil_mesh_rule() {
    assert!(omit_stencil_mesh_from(None));
    assert!(omit_stencil_mesh_from(Some("1")));
    assert!(!omit_stencil_mesh_from(Some(" 0 ")));
    // On: every renderer of the stencil family, whatever the program; other families never.
    assert!(omits_stencil_mesh(STENCIL_MESH_FAMILY, SANDMAGGOT_SKILL1, true));
    assert!(omits_stencil_mesh(STENCIL_MESH_FAMILY, NIHLATHAK[0], true));
    assert!(!omits_stencil_mesh("vfx/materials/Diablo_Uber_Mesh.pkma", SANDMAGGOT_SKILL1, true));
    assert!(!omits_stencil_mesh("vfx/materials/Diablo_Default_Mesh.pkma", ERUPTION_CRACK, true));
    // Off: only the Eruption crack missile, as before the rule.
    assert!(omits_stencil_mesh(STENCIL_MESH_FAMILY, ERUPTION_CRACK, false));
    assert!(!omits_stencil_mesh(STENCIL_MESH_FAMILY, SANDMAGGOT_SKILL1, false));
    assert!(!omits_stencil_mesh(STENCIL_MESH_FAMILY, NIHLATHAK[0], false));
}

fn layer_name(program: &EffectProgram, li: usize) -> String {
    let model = program.model();
    let uid = &program.layers[li].source_uid;
    model.objects.iter().find(|o| o.uid_is(uid)).map(|o| o.string("LayerName").to_owned()).unwrap_or_default()
}

/// Every installed program with a stencil-family renderer: the rule omits each of them, and the two programs of
/// our frames (Sand Maggot burrow, Nihlathak death crack) are among them.
#[test]
fn installed_stencil_mesh_renderers_are_omitted() {
    let game = d2r_assets::gamefiles::require();
    let needle = b"Diablo_Stencil_Mesh.pkma";
    let mut paths: Vec<String> = game.paths().filter(|p| p.ends_with(".particles")).map(str::to_owned).collect();
    paths.sort();
    let mut found = Vec::new();
    for p in &paths {
        let Ok(bytes) = game.read(p) else { continue };
        if !bytes.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle)) {
            continue;
        }
        let program = EffectProgram::bind(&bytes).unwrap_or_else(|e| panic!("{p}: {e:?}"));
        for li in 0..program.layers.len() {
            for s in renderer_props(&program, li).unwrap_or_default() {
                if s.feature_set.eq_ignore_ascii_case(STENCIL_MESH_FAMILY) {
                    let mesh = s.props.path("General.Mesh");
                    let other: Vec<&str> = s.props.strings.iter().filter(|(k, _)| k.as_str() != "General.Mesh").map(|(_, v)| v.as_str()).collect();
                    println!("stencil {p} layer {li} {:?} renderer {} class {} mesh {mesh} strings {other:?}", layer_name(&program, li), s.ri, s.class);
                    assert!(omits_stencil_mesh(&s.feature_set, p, true));
                    found.push(p.to_ascii_lowercase());
                }
            }
        }
    }
    found.dedup();
    println!("stencil {} programs with stencil mask renderers", found.len());
    for want in [SANDMAGGOT_SKILL1, NIHLATHAK[0], ERUPTION_CRACK] {
        assert!(found.iter().any(|f| f == want), "{want} has no stencil renderer");
    }
}

/// Renderer report of the programs of the three frames: every source property of every renderer (words and the
/// f32 reading) with its layer name. A report, not a verdict.
#[test]
fn installed_vfx_layer_renderer_report() {
    let game = d2r_assets::gamefiles::require();
    for p in [SANDMAGGOT_SKILL1].into_iter().chain(NIHLATHAK).chain([TOWN_PORTAL]) {
        let program = EffectProgram::bind(&game.read(p).unwrap()).unwrap();
        println!("report {p}: {} layers", program.layers.len());
        for li in 0..program.layers.len() {
            let name = layer_name(&program, li);
            let rs = renderer_props(&program, li).unwrap_or_default();
            if rs.is_empty() {
                println!("report {p} layer {li} {name:?}: no renderers");
            }
            for r in rs {
                println!("report {p} layer {li} {name:?} renderer {} class {} {}", r.ri, r.class, r.feature_set);
                for (k, v) in &r.props.numeric {
                    let s = r.props.strings.get(k).map_or("", String::as_str);
                    if v.is_empty() && s.is_empty() {
                        continue;
                    }
                    let f: Vec<String> = v.iter().map(|w| format!("{:.4}", f32::from_bits(*w))).collect();
                    println!("report   {k} = {v:?} f32 {f:?} {s}");
                }
            }
        }
    }
}

/// The per-particle renderer inputs of the Town Portal layers that cover its inside (`portalBack` and the glow
/// cards) over the first two seconds, under the object effect simulation (Operating state, native seed). A report.
#[test]
fn installed_town_portal_inside_inputs() {
    let game = d2r_assets::gamefiles::require();
    let mut program = EffectProgram::bind(&game.read(TOWN_PORTAL).unwrap()).unwrap();
    let _ = program.bind_object_model();
    let program = Arc::new(program);
    let plans = pvm::capture::plan(&program).unwrap();
    let names: Vec<String> = (0..program.layers.len()).map(|li| layer_name(&program, li)).collect();
    let watch: Vec<usize> = names.iter().enumerate().filter(|(_, n)| {
        let n = n.to_ascii_lowercase();
        n.contains("portalback") || n.contains("glow") || n.contains("wave")
    }).map(|(i, _)| i).collect();
    println!("tp watched layers {:?}", watch.iter().map(|&i| (i, names[i].as_str())).collect::<Vec<_>>());
    for state in [1, 0] {
        let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 0 }, slot_rule: SlotRule::ReferenceAddsSlot, object_state: Some(state), allow_reference_stubs: true, ..Default::default() };
        let mut inst = EffectInstance::new(program.clone(), cfg).unwrap();
        for frame in 1..=120u64 {
            inst.tick_frame(1.0 / 60.0).unwrap();
            if ![6, 12, 15, 24, 36, 48, 60, 72, 96, 120].contains(&frame) {
                continue;
            }
            let v: serde_json::Value = serde_json::from_str(&inst.frame_json(&plans, frame, 4)).unwrap();
            for &li in &watch {
                let l = &v["layers"][li];
                let alive = l["alive"].as_u64().unwrap_or(0);
                if alive == 0 {
                    continue;
                }
                for p in l["particles"].as_array().into_iter().flatten().take(2) {
                    let mut row = Vec::new();
                    for i in p["inputs"].as_array().into_iter().flatten() {
                        let n = i["name"].as_str().unwrap_or("");
                        let w: Vec<u32> = i["words"].as_array().map(|a| a.iter().map(|x| x.as_u64().unwrap_or(0) as u32).collect()).unwrap_or_default();
                        let comps = i["components"].as_u64().unwrap_or(w.len() as u64) as usize;
                        let f: Vec<String> = w.iter().take(comps.max(1)).map(|x| format!("{:.4}", f32::from_bits(*x))).collect();
                        row.push(format!("{n}={}", f.join(",")));
                    }
                    println!("tp state {state} t {:.3} layer {li} {:?} alive {alive} life {} {}", frame as f32 / 60.0, names[li], p["lifeRatio"], row.join(" "));
                }
            }
        }
    }
}

/// Every installed liquid ribbon renderer (omitted by default, [`super::omit_liquid_ribbon_on`]): the Nihlathak
/// death "Blood stringy" ribbon is among them, and none binds an Uber `Blend.*` texture.
#[test]
fn installed_liquid_ribbon_renderers() {
    assert!(omit_liquid_ribbon_from(None));
    assert!(!omit_liquid_ribbon_from(Some("0")));
    let game = d2r_assets::gamefiles::require();
    let needle = b"Diablo_Liquid_Ribbon.pkma";
    let mut paths: Vec<String> = game.paths().filter(|p| p.ends_with(".particles")).map(str::to_owned).collect();
    paths.sort();
    let mut found = Vec::new();
    for p in &paths {
        let Ok(bytes) = game.read(p) else { continue };
        if !bytes.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle)) {
            continue;
        }
        let program = EffectProgram::bind(&bytes).unwrap_or_else(|e| panic!("{p}: {e:?}"));
        for li in 0..program.layers.len() {
            for s in renderer_props(&program, li).unwrap_or_default() {
                if s.feature_set.eq_ignore_ascii_case(LIQUID_RIBBON_FAMILY) {
                    let blend: Vec<&String> = s.props.strings.keys().filter(|k| k.starts_with("Blend.")).collect();
                    println!("liqrib {p} layer {li} {:?} renderer {} blend textures {blend:?}", layer_name(&program, li), s.ri);
                    assert!(blend.is_empty(), "{p} layer {li}: a liquid ribbon with Uber Blend textures");
                    found.push(p.to_ascii_lowercase());
                }
            }
        }
    }
    found.dedup();
    println!("liqrib {} programs with liquid ribbon renderers", found.len());
    assert!(found.iter().any(|f| f == NIHLATHAK[2]), "the Nihlathak death blood program has no liquid ribbon");
}

#[test]
fn soft_after_opaque_and_pack_drop_switches() {
    #[cfg(feature = "map-particles")]
    {
        use crate::map_particles::particle_gpu::soft_after_opaque_from;
        assert!(soft_after_opaque_from(None));
        assert!(soft_after_opaque_from(Some("1")));
        assert!(!soft_after_opaque_from(Some(" 0")));
    }
    // The pack drop diagnostic is off unless its variable is set: the default pack token is unchanged.
    if std::env::var(super::PACK_DROP_LAYERS_ENV).is_err() {
        assert_eq!(super::pack_drop_tag(), "");
        assert!(!super::pack_drops_layer(SANDMAGGOT_SKILL1, 1));
    }
    assert!(super::direct::drop_layers_from("sandmaggot_skill1:1,4", SANDMAGGOT_SKILL1, 4));
    assert!(!super::direct::drop_layers_from("sandmaggot_skill1:1,4", SANDMAGGOT_SKILL1, 3));
}

/// The Sand Maggot burrow mound (`anthill mesh`, layer 1, and the dirt piles of layers 3 and 4): every
/// Diablo_Default_Mesh renderer, its model's vertex colour declaration and the Default Mesh adapter's decision,
/// then the per-particle colour and exposure inputs of layer 1. A report.
#[test]
fn installed_sandmaggot_mound_binding() {
    let game = d2r_assets::gamefiles::require();
    let mut program = EffectProgram::bind(&game.read(SANDMAGGOT_SKILL1).unwrap()).unwrap();
    for li in [1usize, 3, 4] {
        for r in renderer_props(&program, li).unwrap_or_default() {
            let mesh_path = r.props.path("General.Mesh");
            let bytes = game.read(&mesh_path).or_else(|_| game.read(&format!("{}_lod0.model", mesh_path.trim_end_matches(".model"))));
            let parts = bytes.ok().and_then(|b| super::super::mesh::parts(&b).ok()).unwrap_or_default();
            let colors = parts.iter().any(|g| g.colors.is_some());
            let tint: Vec<[u8; 4]> = parts.iter().filter_map(|g| g.colors.as_ref()).flat_map(|c| c.iter().take(3).copied()).collect();
            let mode = super::source_transparency_mode(&r.props);
            let bound = crate::map_particles::default_mesh::bind(mode, &|n| r.props.num(n), &|n| r.props.path(n), colors, mesh_path.is_empty());
            println!(
                "mound layer {li} {:?} renderer {} {} mesh {mesh_path} parts {} colors {colors} first colours {tint:?} mode {mode} Diffuse {:#x} Lit {:#x} -> {}",
                layer_name(&program, li), r.ri, r.feature_set, parts.len(), r.props.num("Diffuse"), r.props.num("Lit"),
                match &bound { Ok(b) => format!("bound mode {} additive {} vs {:?} ps {:?} textures {:?}", b.mode, b.additive, b.vs, b.ps, &b.textures[..4]), Err(e) => format!("REFUSED {e}") }
            );
        }
    }
    // The input signature of the original mesh VS permutations (register, semantic, index, mask) against the
    // painted-mesh vertex layout (ATTR0 position, ATTR1 normal, ATTR2 tangent, ATTR3 colour, ATTR4 uv).
    let family = crate::map_particles::default_mesh::FAMILIES[0];
    let vs_bin = game.read(&format!("data/hd/shaders/{family}.bin")).unwrap();
    for (colors, alpha) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let f: super::Features = [("COLORS", colors), ("VERTEX_ALPHA", alpha), ("VERTEX_DISPLACEMENT", 1)].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        match crate::map_particles::default_mesh::select(&vs_bin, family, &f) {
            Ok((dxbc, sel)) => println!("mound {family} COLORS {colors} VERTEX_ALPHA {alpha} VD 1 index {} inputs {:?}", sel.index, input_signature(&dxbc)),
            Err(e) => println!("mound {family} COLORS {colors} VERTEX_ALPHA {alpha}: {e:?}"),
        }
    }
    let _ = program.bind_object_model();
    let program = Arc::new(program);
    let plans = pvm::capture::plan(&program).unwrap();
    let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 0 }, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() };
    let mut inst = EffectInstance::new(program.clone(), cfg).unwrap();
    for frame in 1..=90u64 {
        inst.tick_frame(1.0 / 60.0).unwrap();
        if ![6, 18, 30, 45, 60, 90].contains(&frame) {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(&inst.frame_json(&plans, frame, 4)).unwrap();
        let l = &v["layers"][1];
        for p in l["particles"].as_array().into_iter().flatten().take(1) {
            let mut row = Vec::new();
            for i in p["inputs"].as_array().into_iter().flatten() {
                let n = i["name"].as_str().unwrap_or("");
                if !(n.starts_with("Diffuse") || n.starts_with("Exposure") || n.is_empty()) {
                    continue;
                }
                let w: Vec<u32> = i["words"].as_array().map(|a| a.iter().map(|x| x.as_u64().unwrap_or(0) as u32).collect()).unwrap_or_default();
                let comps = i["components"].as_u64().unwrap_or(w.len() as u64) as usize;
                let f: Vec<String> = w.iter().take(comps.max(1)).map(|x| format!("{:.4}", f32::from_bits(*x))).collect();
                row.push(format!("{n}={}", f.join(",")));
            }
            println!("mound t {:.3} layer 1 alive {} life {} {}", frame as f32 / 60.0, l["alive"], p["lifeRatio"], row.join(" "));
        }
    }
}

/// (register, semantic name, semantic index, mask) of a DXBC `ISGN` chunk.
fn input_signature(dxbc: &[u8]) -> Vec<(u32, String, u32, u8)> {
    let u = |o: usize| u32::from_le_bytes(dxbc[o..o + 4].try_into().unwrap());
    let mut out = Vec::new();
    for c in 0..u(28) as usize {
        let off = u(32 + 4 * c) as usize;
        if &dxbc[off..off + 4] != b"ISGN" {
            continue;
        }
        let data = off + 8;
        for e in 0..u(data) as usize {
            let at = data + 8 + 24 * e;
            let name_at = data + u(at) as usize;
            let end = dxbc[name_at..].iter().position(|&b| b == 0).unwrap_or(0);
            out.push((u(at + 16), String::from_utf8_lossy(&dxbc[name_at..name_at + end]).into_owned(), u(at + 4), dxbc[at + 20]));
        }
    }
    out
}

/// Every installed Diablo_Default_Mesh renderer whose model declares `DiffuseColor0`: the records the Default Mesh
/// adapter binds with their vertex colour stream ([`crate::map_particles::default_mesh::bind_painted`])
/// instead of leaving them on the retained Uber binding. A census; the Sand Maggot burrow is among them.
#[test]
fn installed_default_mesh_color0_census() {
    let game = d2r_assets::gamefiles::require();
    let needle = b"Diablo_Default_Mesh.pkma";
    let mut paths: Vec<String> = game.paths().filter(|p| p.ends_with(".particles")).map(str::to_owned).collect();
    paths.sort();
    let mut models: std::collections::BTreeMap<String, Option<bool>> = Default::default();
    let mut found = Vec::new();
    for p in &paths {
        let Ok(bytes) = game.read(p) else { continue };
        if !bytes.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle)) {
            continue;
        }
        let Ok(program) = EffectProgram::bind(&bytes) else { continue };
        for li in 0..program.layers.len() {
            for r in renderer_props(&program, li).unwrap_or_default() {
                if !crate::map_particles::default_mesh::is_family(&r.feature_set) {
                    continue;
                }
                let mesh = r.props.path("General.Mesh");
                if mesh.is_empty() {
                    continue;
                }
                let colors = *models.entry(mesh.clone()).or_insert_with(|| {
                    let b = game.read(&mesh).or_else(|_| game.read(&format!("{}_lod0.model", mesh.trim_end_matches(".model")))).ok()?;
                    Some(super::super::mesh::parts(&b).ok()?.iter().any(|g| g.colors.is_some()))
                });
                if colors == Some(true) {
                    found.push(format!("{p} layer {li} {:?} renderer {} mode {} mesh {mesh}", layer_name(&program, li), r.ri, super::source_transparency_mode(&r.props)));
                }
            }
        }
    }
    for f in &found {
        println!("color0census {f}");
    }
    println!("color0census {} renderers", found.len());
    assert!(found.iter().any(|f| f.starts_with(SANDMAGGOT_SKILL1)), "the Sand Maggot burrow mound declares DiffuseColor0");
}

/// ancients-fx 1211: the unported Default_Billboard omission. fx_poison_hit is always omitted (the earlier rule);
/// the depetrify programs (ancients-bloom 1212: with the colossal copy) only with the switch on; other programs and
/// families never.
#[test]
fn unported_default_billboard_omission_rule() {
    const POISON: &str = "data/hd/vfx/particles/overlays/common/poisonhit/fx_poison_hit.particles";
    const COLOSSAL: &str = "data/hd/vfx/particles/character/enemy/colossal1/fx_colossal_depetrify_anyaver.particles";
    for on in [true, false] {
        assert!(omits_unported_default_billboard(DEFAULT_BILLBOARD_FAMILY, POISON, on));
        assert!(omits_unported_default_billboard(DEFAULT_BILLBOARD_FAMILY, super::POTION_SHARDS, on));
        assert_eq!(omits_unported_default_billboard(DEFAULT_BILLBOARD_FAMILY, DEPETRIFY, on), on);
        assert_eq!(omits_unported_default_billboard(DEFAULT_BILLBOARD_FAMILY, &DEPETRIFY.to_ascii_uppercase(), on), on);
        assert!(!omits_unported_default_billboard("vfx/materials/Diablo_Uber.pkma", DEPETRIFY, on));
        // ancients-bloom 1212: the colossal copy of the depetrify program follows the same rule.
        assert_eq!(omits_unported_default_billboard(DEFAULT_BILLBOARD_FAMILY, COLOSSAL, on), on);
        assert!(!omits_unported_default_billboard(DEFAULT_BILLBOARD_FAMILY, TOWN_PORTAL, on));
    }
}

/// The installed depetrify program: its only Default_Billboard renderer is the `Glow` layer, with SoftParticles on and
/// the paraboloid gradient diffuse map (outside the prepared Default sets), so the rule drops exactly that renderer.
#[test]
#[ignore = "needs installed game files (D2R_GAME_FILES)"]
fn installed_depetrify_glow_is_the_only_default_billboard() {
    let game = d2r_assets::gamefiles::require();
    let program = EffectProgram::bind(&game.read(DEPETRIFY).unwrap()).unwrap();
    let mut hits = Vec::new();
    for li in 0..program.layers.len() {
        for r in renderer_props(&program, li).unwrap() {
            println!("depglow layer {li} {:?} renderer {} {}", layer_name(&program, li), r.ri, r.feature_set);
            if r.feature_set == DEFAULT_BILLBOARD_FAMILY {
                hits.push((layer_name(&program, li), r.props.num("SoftParticles"), r.props.path("Diffuse.DiffuseMap").to_owned()));
            }
        }
    }
    assert_eq!(hits.len(), 1, "{hits:?}");
    let (name, soft, map) = &hits[0];
    assert_eq!(name, "Glow");
    assert_ne!(*soft, 0);
    assert!(map.to_ascii_lowercase().contains("t_fx_paraboloidgradient_padded"), "{map}");
}

/// The Sand Maggot burrow dirt piles take the lit Default_Mesh admission (the pack's
/// `is_necro_lit_program` branch): each of the four renderers authors Lit with the sand NRM / ORM maps, binds
/// `POPCORN_LIGHTING=1` with those maps at t11 / t12, and the installed bundles hold both selected permutations.
#[test]
fn installed_sandmaggot_mound_lit() {
    use crate::map_particles::default_mesh as dm;
    let game = d2r_assets::gamefiles::require();
    assert!(dm::is_necro_lit_program(SANDMAGGOT_SKILL1));
    assert_eq!(SANDMAGGOT_SKILL1, dm::SAND_MAGGOT_BURROW);
    let program = EffectProgram::bind(&game.read(SANDMAGGOT_SKILL1).unwrap()).unwrap();
    let bins = dm::FAMILIES.map(|f| game.read(&format!("data/hd/shaders/{f}.bin")).unwrap());
    let mut lit = 0;
    for li in [1usize, 3, 4] {
        for r in renderer_props(&program, li).unwrap_or_default() {
            if !dm::is_family(&r.feature_set) {
                continue;
            }
            let mode = super::source_transparency_mode(&r.props);
            let mut b = dm::bind(mode, &|n| r.props.num(n), &|n| r.props.path(n), true, false).unwrap();
            let (flag, nrm, orm) = (r.props.num("Lit"), r.props.path("Lit.NormalMap"), r.props.path("Lit.RoughMetalMap"));
            println!("mound-lit layer {li} renderer {} mode {mode} Lit {flag:#x} {nrm} {orm}", r.ri);
            assert!(matches!(b.mode, 2 | 3 | 4) && flag & 0xff != 0 && !nrm.is_empty() && !orm.is_empty(), "layer {li} renderer {}", r.ri);
            dm::bind_lit_surface(&mut b, flag, nrm.clone(), orm.clone()).unwrap();
            assert_eq!(b.ps.get("POPCORN_LIGHTING").map(String::as_str), Some("1"));
            assert_eq!([&b.textures[1], &b.textures[2]], [&nrm, &orm]);
            for (k, features) in [&b.vs, &b.ps].into_iter().enumerate() {
                let (_, sel) = dm::select(&bins[k], dm::FAMILIES[k], features).unwrap();
                println!("mound-lit   {} {features:?} index {}", dm::FAMILIES[k], sel.index);
            }
            lit += 1;
        }
    }
    assert_eq!(lit, 4);
}

/// Report actual source assignments separately from renderer admission.
/// A shader permutation alone cannot establish that a normal map is used.
#[test]
#[ignore = "scans installed particle assets"]
fn installed_uber_normal_map_assignments() {
    let game = d2r_assets::gamefiles::init_from_env().unwrap().unwrap();
    let mut counts = (0, 0, 0, 0);
    let mut maps = std::collections::BTreeMap::new();
    let needle = b"Lit.NormalMap";
    for path in game.paths().filter(|p| p.ends_with(".particles")) {
        let bytes = game.read(path).unwrap();
        counts.0 += 1;
        if !bytes.windows(needle.len()).any(|w| w == needle) {
            continue;
        }
        let Ok(program) = EffectProgram::bind(&bytes) else {
            counts.1 += 1;
            continue;
        };
        for li in 0..program.layers.len() {
            for r in renderer_props(&program, li).unwrap() {
                if !r.feature_set.eq_ignore_ascii_case("vfx/materials/Diablo_Uber.pkma")
                    || (r.props.num("FastLit") == 0 && r.props.num("FullLit") == 0) {
                    continue;
                }
                let normal = r.props.path("Lit.NormalMap");
                if normal.is_empty() { continue; }
                counts.2 += 1;
                let usable = *maps.entry(normal.clone()).or_insert_with(|| {
                    super::valid_normal_path(normal.clone(), |p| {
                        d2r_assets::texture::read_texture(&game.read(p).ok()?).ok()
                    }).is_some()
                });
                counts.3 += usize::from(usable);
                eprintln!("Uber {path} layer {li} renderer {} class {} normal {normal} usable {usable}", r.ri, r.class);
            }
        }
    }
    eprintln!("scanned {} programs, {} unbound candidates, {} assignments, {} usable, {} unique images",
        counts.0, counts.1, counts.2, counts.3, maps.len());
    assert!(counts.0 > 0);
}
