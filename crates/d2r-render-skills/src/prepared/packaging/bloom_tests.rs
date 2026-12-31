//! The depetrify `Glow` (Default_Billboard, SoftParticles, `T_FX_ParaboloidGradient_Padded`) of the
//! Ancients awakening on the original soft default pair `vs_popcorn_default_v` #37 / `ps_popcorn_default_p` #253,
//! plus a report on statue materials targeted by `AnimateMaterialProperty` fades.
use super::{
    default_pair0_props, default_pair_ps, default_soft_glow_from, default_soft_pair, depetrify_program, omits_default_billboard_from,
    renderer_props, COLOSSAL_DEPETRIFY, DEFAULT_BILLBOARD_FAMILY, DEFAULT_PS, DEFAULT_SOFT_PS, DEPETRIFY, ORB_BURST,
};
use d2r_particles::pvm::EffectProgram;

const PROGRAMS: [&str; 2] = [DEPETRIFY, COLOSSAL_DEPETRIFY];
const POISON: &str = "data/hd/vfx/particles/overlays/common/poisonhit/fx_poison_hit.particles";
const SHRINE: &str = "data/hd/vfx/particles/overlays/common/shrine_mana_regen/vfx_shrine_mana_regen.particles";
/// The Glow's `Diffuse.DiffuseMap` (installed program).
const GRADIENT: &str = "data/hd/vfx/textures/gradient/t_fx_paraboloidgradient_padded.texture";
/// SHA-256 of `ps_popcorn_default_p` permutation 253 in the installed package.
const PS_SHA: &str = "bcd75345f3c60f19d27a3e87ca0abefd0c4be5e5670e973c68d029753edebb9a";

fn installed_game() -> &'static d2r_assets::gamefiles::GameFiles {
    d2r_assets::gamefiles::init_from_env()
        .expect("failed to initialize D2R_GAME_FILES for bloom tests")
        .expect("D2R_GAME_FILES must name a game cache for bloom tests")
}

#[test]
fn soft_glow_switch_and_scope() {
    assert!(default_soft_glow_from(None));
    assert!(default_soft_glow_from(Some("1")));
    assert!(!default_soft_glow_from(Some(" 0 ")));
    for p in PROGRAMS {
        assert!(depetrify_program(p) && depetrify_program(&p.to_ascii_uppercase()));
        assert!(default_soft_pair(p, true));
        assert!(!default_soft_pair(p, false));
    }
    for p in [POISON, SHRINE] {
        assert!(!depetrify_program(p));
        assert!(!default_soft_pair(p, true), "{p}: soft default pair is scoped to the depetrify programs");
    }
    assert!(default_soft_pair(ORB_BURST, true) && !depetrify_program(ORB_BURST));
    assert_eq!((default_pair_ps(false), default_pair_ps(true)), (DEFAULT_PS, DEFAULT_SOFT_PS));
    assert_eq!(DEFAULT_SOFT_PS, DEFAULT_PS + 72, "SOFT_PARTICLES multiplier 72");
}

/// The orb burst's flat quads (`Glow`, `flash_Center`) take the pair with their own texture.
#[test]
#[ignore = "reads the installed orb burst (D2R_GAME_FILES)"]
fn installed_orb_burst_quads_take_the_default_pair() {
    let program = EffectProgram::bind(&installed_game().read(ORB_BURST).unwrap()).unwrap();
    let mut soft = Vec::new();
    for layer in 0..program.layers.len() {
        for r in renderer_props(&program, layer).unwrap() {
            if r.feature_set == DEFAULT_BILLBOARD_FAMILY && r.props.num("General.BillboardingMode") == 0 {
                default_pair0_props(&r.props, true).unwrap();
                soft.push(r.props.num("SoftParticles") != 0);
            }
        }
    }
    soft.sort();
    assert_eq!(soft, [false, true]);
}

/// The declared registers `(kind, index)` of a DXBC blob's SHEX/SHDR program (the installed shaders carry no RDEF
/// reflection): kind 't' = dcl_resource, 's' = dcl_sampler, 'c' = dcl_constantbuffer.
fn declared_registers(dxbc: &[u8]) -> Vec<(char, u32)> {
    let u = |o: usize| u32::from_le_bytes(dxbc[o..o + 4].try_into().unwrap());
    assert_eq!(&dxbc[..4], b"DXBC");
    let count = u(28) as usize;
    let chunk = (0..count).map(|i| u(32 + 4 * i) as usize).find(|&o| matches!(&dxbc[o..o + 4], b"SHEX" | b"SHDR")).expect("shader program chunk");
    let start = chunk + 8;
    let words = u(start + 4) as usize;
    let mut out = Vec::new();
    let mut i = 2;
    while i < words {
        let tok = u(start + 4 * i);
        let op = tok & 0x7ff;
        let len = if op == 0x35 { u(start + 4 * (i + 1)) as usize } else { ((tok >> 24) & 0x7f) as usize };
        assert!(len > 0, "instruction length at {i}");
        let kind = match op {
            0x58 => Some('t'),
            0x5a => Some('s'),
            0x59 => Some('c'),
            _ => None,
        };
        if let Some(k) = kind {
            out.push((k, u(start + 4 * (i + 2))));
        }
        i += len;
    }
    out
}

/// Installed `ps_popcorn_default_p` (D2R_GAME_FILES): #253 is the #181 request with SOFT_PARTICLES=1 (same symbol
/// values otherwise), it binds the soft depth t38 / s3 that the 887 runtime binds for `source-soft11.d12` records, and
/// #181 does not. `vs_popcorn_default_v` has no SOFT_PARTICLES symbol (one VS #37 for both).
#[test]
#[ignore = "needs installed game files (D2R_GAME_FILES)"]
fn installed_default_soft_ps_is_the_soft_sibling() {
    use d2r_assets::shader_container::ShaderResource;
    let game = installed_game();
    let ps = game.read("data/hd/shaders/ps_popcorn_default_p.bin").unwrap();
    let vs = game.read("data/hd/shaders/vs_popcorn_default_v.bin").unwrap();
    let ps = ShaderResource::parse(&ps).unwrap();
    let vs = ShaderResource::parse(&vs).unwrap();
    for s in &ps.symbols {
        println!("depsoft ps symbol {} {:?}", s.name, s.values);
    }
    for s in &vs.symbols {
        println!("depsoft vs symbol {} {:?}", s.name, s.values);
    }
    assert!(!vs.symbols.iter().any(|s| s.name == "SOFT_PARTICLES"));
    let base = [("DRAW_MODE", "1"), ("UV_MODE", "0"), ("ALPHA_REMAP", "0"), ("POPCORN_LIGHTING", "0"), ("COLORS", "1"), ("POPCORN_ADDITIVE", "1")];
    let with = |soft: &'static str| base.iter().copied().chain([("SOFT_PARTICLES", soft)]).collect::<Vec<_>>();
    assert_eq!(ps.key(&with("0")).unwrap(), DEFAULT_PS);
    assert_eq!(ps.key(&with("1")).unwrap(), DEFAULT_SOFT_PS);
    let soft = ps.dxbc(DEFAULT_SOFT_PS).unwrap();
    let hard = ps.dxbc(DEFAULT_PS).unwrap();
    println!("depsoft ps #181 sha {} ps #253 sha {} vs #37 sha {}", d2r_assets::prepared::sha256_hex(hard), d2r_assets::prepared::sha256_hex(soft), d2r_assets::prepared::sha256_hex(vs.dxbc(37).unwrap()));
    assert_eq!(d2r_assets::prepared::sha256_hex(soft), PS_SHA);
    let (sd, hd) = (declared_registers(soft), declared_registers(hard));
    println!("depsoft ps #253 declares {sd:?}");
    println!("depsoft ps #181 declares {hd:?}");
    assert!(sd.contains(&('t', 38)) && sd.contains(&('s', 3)), "#253 declares the soft depth t38 / s3");
    assert!(sd.contains(&('c', 3)), "#253 declares cb3 (viewport reciprocals)");
    assert!(!hd.contains(&('t', 38)) && !hd.contains(&('s', 3)), "#181 has no soft depth");
    assert!(sd.contains(&('t', 10)) && hd.contains(&('t', 10)), "diffuse t10 in both");
}

/// Installed depetrify programs: the only Default_Billboard renderer of each is the `Glow` layer; it passes the soft
/// orb admission (and not the hard one), so with the soft pair on it is kept, with it off (or a pack without the
/// mode-0 default pair) the omission still drops it; other Default_Billboard programs keep the former rule.
#[test]
#[ignore = "needs installed game files (D2R_GAME_FILES)"]
fn installed_depetrify_glows_take_the_soft_pair() {
    let game = installed_game();
    for source in PROGRAMS {
        let program = EffectProgram::bind(&game.read(source).unwrap()).unwrap();
        let mut glows = 0;
        for li in 0..program.layers.len() {
            for r in renderer_props(&program, li).unwrap() {
                if r.feature_set != DEFAULT_BILLBOARD_FAMILY {
                    continue;
                }
                let p = &r.props;
                let keys: Vec<_> = p.numeric.iter().filter(|(_, w)| w.first().is_some_and(|x| x & 0xff != 0)).map(|(k, _)| k.clone()).collect();
                println!(
                    "depsoft {source} layer {li} renderer {} mode {} soft {:#x} distance {:?} map {} on {keys:?}",
                    r.ri,
                    p.num("General.BillboardingMode"),
                    p.num("SoftParticles"),
                    p.numeric.get("SoftParticles.SoftnessDistance").and_then(|w| w.first()).map(|w| f32::from_bits(*w)),
                    p.path("Diffuse.DiffuseMap"),
                );
                assert_eq!(p.num("General.BillboardingMode"), 0);
                assert_ne!(p.num("SoftParticles") & 0xff, 0);
                assert!(p.path("Diffuse.DiffuseMap").to_ascii_lowercase().contains("t_fx_paraboloidgradient_padded"));
                assert_eq!(default_pair0_props(p, true), Ok(()), "soft orb admission");
                assert!(default_pair0_props(p, false).is_err(), "hard admission refuses SoftParticles");
                assert!(!omits_default_billboard_from(&r.feature_set, source, p, true, true), "soft pair on: kept");
                assert!(omits_default_billboard_from(&r.feature_set, source, p, true, false), "soft pair off: omitted");
                assert!(!omits_default_billboard_from(&r.feature_set, source, p, false, false), "omission switch off: former binding");
                assert!(omits_default_billboard_from(&r.feature_set, POISON, p, true, true), "fx_poison_hit stays omitted");
                glows += 1;
            }
        }
        assert_eq!(glows, 1, "{source}");
    }
}

/// The installed depetrify programs packed as the cast object clips pack them (default_billboard_mode0 from
/// [`default_soft_pair`], soft PS on): the Glow records take VS37 / PS, the `source-soft11.d12` softness, the
/// own paraboloid gradient at t10 (not the 8x8 white default) and the mode-0 default marker; no Uber soft reselection.
#[test]
#[ignore = "packs the installed depetrify programs (D2R_GAME_FILES)"]
fn installed_depetrify_glow_packs_the_soft_pair() {
    use d2r_assets::prepared::{Cache, InstalledGame, Mode};
    use serde_json::Value;
    installed_game();
    let dir = std::env::temp_dir().join(format!("bloom-pack-{}", std::process::id()));
    if let Err(e) = std::fs::remove_dir_all(&dir) {
        assert_eq!(e.kind(), std::io::ErrorKind::NotFound, "cannot clear the bloom test cache: {e}");
    }
    let cache = Cache::open(&dir, Mode::On).expect("open a fresh bloom test cache");
    for (i, source) in PROGRAMS.iter().enumerate() {
        let pack = Pack(i);
        let e = cache.ensure(&pack, &InstalledGame).unwrap();
        let bundle = format!("bundles/fx-{}", pack.key());
        let json: Value = serde_json::from_slice(&e.read(&format!("{bundle}/effect.json")).unwrap()).unwrap();
        for n in json["notes"].as_array().into_iter().flatten() {
            println!("depsoft {source} note {n}");
        }
        // Inspect the packed records directly, independently of the runtime effect loader.
        let gradient = format!("{}.png", &super::sha1_hex(GRADIENT.as_bytes())[..16]);
        let mut seen = 0;
        for r in json["records"].as_array().unwrap().iter().filter(|r| r["featureSetPath"].as_str() == Some(DEFAULT_BILLBOARD_FAMILY)) {
            let folder = r["folder"].as_str().unwrap();
            let has = |n: &str| e.read(&format!("{folder}/{n}")).ok();
            let shaders: Vec<u64> = r["shaders"].as_array().unwrap().iter().map(|x| x["index"].as_u64().unwrap_or(u64::MAX)).collect();
            let shas: Vec<&str> = r["shaders"].as_array().unwrap().iter().map(|x| x["sha256"].as_str().unwrap_or("")).collect();
            let soft = has("source-soft11.d12").filter(|b| b.len() == 12 && &b[..8] == b"D2SOFT11").map(|b| f32::from_le_bytes(b[8..12].try_into().unwrap()));
            let t = has("textures.d12").unwrap_or_default();
            let t10 = if t.len() >= 4 {
                let n = u32::from_le_bytes(t[..4].try_into().unwrap()) as usize;
                String::from_utf8_lossy(&t[4..4 + n]).into_owned()
            } else {
                String::new()
            };
            let source_pair = has("billboard-source.d12").unwrap_or_default();
            println!(
                "depsoft {source} layer {} renderer {} part {} shaders {shaders:?} {shas:?} t10 {t10} soft {soft:?} axis {} bmode {} source-pair {} B marker {} additive {}",
                r["layer"], r["renderer"], r["part"], has("axis-camera.d12").is_some(), has("billboard-mode.d12").is_some(), source_pair.len(), r["defaultBillboard"], r["additive"]
            );
            assert_eq!(shaders, [37, u64::from(DEFAULT_SOFT_PS)], "soft default pair");
            assert_eq!(shas[1], PS_SHA);
            assert_eq!(soft, Some(1.0), "source-soft11.d12 = the Glow's SoftnessDistance");
            assert_eq!(r["additive"].as_bool(), Some(true));
            assert!(source_pair.starts_with(b"D2NVB101"), "billboard-source.d12 holds the default pair");
            assert!(has("axis-camera.d12").is_none() && has("billboard-mode.d12").is_none());
            assert_eq!(r["defaultBillboard"].as_str(), Some(super::DEFAULT_PAIR0));
            assert!(t10.ends_with(&gradient), "t10 {t10}: the paraboloid gradient, not the white default");
            seen += 1;
        }
        assert!(seen >= 1, "{source}: Glow records {seen}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

struct Pack(usize);
impl Pack {
    fn key(&self) -> String {
        format!("bloom_p{}", self.0)
    }
}
impl d2r_assets::prepared::Preparer for Pack {
    fn kind(&self) -> String {
        format!("bloom-test-{}", self.0)
    }
    fn version(&self) -> u32 {
        1
    }
    fn label(&self) -> String {
        "bloom depetrify pack".into()
    }
    fn params(&self) -> Vec<u8> {
        format!("program {}", PROGRAMS[self.0]).into_bytes()
    }
    fn prepare(&self, input: &d2r_assets::prepared::Inputs, out: &mut d2r_assets::prepared::Outputs) -> d2r_assets::Result<()> {
        use super::{pack_with, PackOptions, Session, EffectSpec};
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        let s = Session::new(input, "bloom")?;
        let source = PROGRAMS[self.0];
        let spec = EffectSpec {
            key: self.key(),
            source: source.into(),
            frames: 120,
            sim: InstanceConfig { seed: SeedPolicy::Native { root_word: 0 }, slot_rule: SlotRule::ReferenceAddsSlot, ..Default::default() },
            soft_ps: true,
            atlas_screen_aligned: false,
            lit: true,
            withhold_capsule_quads: false,
        };
        let opt = PackOptions {
            soft_all_records: true,
            painted_meshes: true,
            axial_quads: true,
            default_billboard_mode0: default_soft_pair(source, true),
            ..Default::default()
        };
        pack_with(&s, &spec, &opt, out)?;
        s.write_textures(out)
    }
}

// Read the authored fields independently. The imported block alone loses both absent and disabled values.
fn statue_thresholds(
    reader: &mut d2r_assets::gr2::Reader,
    binding: d2r_assets::gr2::Node,
    block: [u32; 4],
) -> d2r_assets::Result<String> {
    let field = reader.find(binding, "Material")?;
    let material = reader.object(field)?;
    if !material.data.valid() || !material.type_ref.valid() {
        return Err(d2r_assets::Error("null material binding".into()));
    }
    let ext = if reader.has(material, "ExtendedData")? {
        let field = reader.find(material, "ExtendedData")?;
        let node = reader.object(field)?;
        (node.data.valid() && node.type_ref.valid()).then_some(node)
    } else {
        None
    };
    let mut fields = Vec::new();
    for (word, name) in ["PrimaryAlphaThreshold", "SecondaryAlphaThreshold", "MaterialThreshold"].into_iter().enumerate() {
        let enabled_name = format!("{name}Enabled");
        let enabled = if let Some(ext) = ext && reader.has(ext, &enabled_name)? {
            let field = reader.find(ext, &enabled_name)?;
            Some(reader.bytes(field.data, 1)?[0])
        } else {
            None
        };
        let bits = if let Some(ext) = ext && reader.has(ext, name)? {
            let field = reader.find(ext, name)?;
            if field.member.size != 4 {
                return Err(d2r_assets::Error(format!("{name}: expected four bytes, found {}", field.member.size)));
            }
            Some(u32::from_le_bytes(reader.bytes(field.data, 4)?.try_into().unwrap()))
        } else {
            None
        };
        let value = bits.map(|b| format!("{:?} ({b:#010x})", f32::from_bits(b))).unwrap_or_else(|| "missing".into());
        let flag = match enabled {
            None => "missing".to_owned(),
            Some(0) => "0(disabled)".to_owned(),
            Some(byte) => format!("{byte}(enabled)"),
        };
        let report = format!("{enabled_name}={flag} {name}={value}");
        // Check model_import::scalar_block only. No timeline property ID is inferred from this layout.
        let expected = bits.filter(|_| enabled.is_some_and(|b| b != 0)).unwrap_or(0);
        if block[word] != expected {
            return Err(d2r_assets::Error(format!("{report}, imported scalar[{word}]={:#010x}, expected {expected:#010x}", block[word])));
        }
        fields.push(report);
    }
    Ok(fields.join(" "))
}

type StatueGroups = std::collections::BTreeMap<(String, usize), Vec<String>>;

fn statue_model(entity: &str, path: &str, bytes: &[u8], groups: &mut StatueGroups) -> Result<(), Box<dyn std::error::Error>> {
    use d2r_assets::{gr2::Reader, model::read_model};
    let imported = d2r_map::generation::model_import::import_model(path, bytes)?;
    let mut reader = Reader::new(bytes)?;
    let source = read_model(&mut reader)?;
    let field = reader.find(reader.root(), "Meshes")?;
    let nodes = reader.array(field)?;
    let mut first_row = 0;
    for (raw_mesh, mesh) in source.meshes.iter().enumerate() {
        let node = *nodes.get(raw_mesh).ok_or_else(|| format!("missing mesh {raw_mesh} {}", mesh.name))?;
        let field = reader.find(node, "MaterialBindings")?;
        let bindings = reader.array(field)?;
        // Enumerate the unfiltered source topology. MaterialIndex selects a binding, not the event ordinal.
        let parts: Vec<_> = imported.parts.iter().filter(|p| p.raw_mesh == raw_mesh).collect();
        if parts.len() != mesh.groups.len() {
            return Err(format!("mesh {raw_mesh} {}: {} imported parts for {} source groups", mesh.name, parts.len(), mesh.groups.len()).into());
        }
        for (ordinal, (group, part)) in mesh.groups.iter().zip(parts).enumerate() {
            let target = format!("{path} mesh {raw_mesh} {:?} ordinal {ordinal} binding {}", mesh.name, group.material);
            let range = (i64::from(group.material), i64::from(group.first_index / 3), i64::from(group.index_count / 3));
            if part.name != mesh.name || part.group != range || part.indices.is_empty() {
                return Err(format!("{target}: expected {range:?}, imported {:?} {:?} ({} indices)", part.name, part.group, part.indices.len()).into());
            }
            let binding = bindings.get(group.material as usize).ok_or_else(|| format!("{target}: missing source binding"))?;
            let row = first_row + group.material as usize;
            if part.material_row != Some(row) {
                return Err(format!("{target}: expected material row {row}, imported {:?}", part.material_row).into());
            }
            let mat = imported.materials.get(row).ok_or_else(|| format!("{target}: missing imported material row {row}"))?;
            let thresholds = statue_thresholds(&mut reader, *binding, mat.scalar_block).map_err(|e| format!("{target}: {e}"))?;
            let label = format!("{target} first_index {} index_count {} layer {} material {:?}", group.first_index, group.index_count, part.render_layer, mat.material);
            println!(
                "statue {entity} {label} technique {:?} scalar {:?} f32 {:?} {thresholds} generic AlphaThreshold(imported)={:#x} AlphaThresholdEnabled={:?} maps {:?}",
                mat.technique, mat.scalar_block, mat.scalar_block.map(f32::from_bits), mat.alpha_threshold, mat.alpha_threshold_enabled, mat.maps,
            );
            groups.entry((mesh.name.clone(), ordinal)).or_default().push(label);
        }
        first_row += bindings.len();
    }
    Ok(())
}

fn statue_definition(game: &d2r_assets::gamefiles::GameFiles, entity: &str) -> Result<(), String> {
    use d2r_map::generation::{object_anim::model_path, object_pose::mode_clip};
    use serde_json::Value;

    let mut read = |path: &str| game.read(path).map_err(|e| format!("{path}: {e}"));
    let json = |path: &str| -> Result<Value, String> {
        let bytes = read(path)?;
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).map_err(|e| format!("{path}: {e}"))
    };
    let def = json(&format!("data/hd/objects/characters/{entity}.json"))?;
    let components = def["entities"].as_array().ok_or("missing entities")?.iter()
        .flat_map(|e| e["components"].as_array().into_iter().flatten());
    let machine_path = components.clone().find(|c| c["type"] == "UnitRootComponent")
        .and_then(|c| c["state_machine_filename"].as_str()).ok_or("missing state machine")?;
    let machine = json(machine_path)?;
    // The colossal definitions reuse the curly, larry and moe state machines and timeline directories.
    let (dir, _) = machine_path.rsplit_once('/').ok_or_else(|| format!("invalid state machine path {machine_path}"))?;
    let timeline_path = format!("{dir}/animation/combined.timelines");
    let timelines = json(&timeline_path)?;
    let mut groups = StatueGroups::new();
    let mut models = std::collections::BTreeSet::new();
    for component in components.filter(|c| c["type"] == "ModelDefinitionComponent") {
        let file = component["filename"].as_str().ok_or("model component missing filename")?;
        if models.insert(file) {
            let (path, bytes) = model_path(file, &mut read).map_err(|e| format!("cannot read {file} or LOD0: {e}"))?;
            statue_model(entity, &path, &bytes, &mut groups).map_err(|e| format!("{path}: {e}"))?;
        }
    }
    if groups.is_empty() {
        return Err(format!("no imported groups from {models:?}"));
    }

    for mode in [0, 3, 1] {
        let (clip, _) = mode_clip(&machine, mode).map_err(|e| format!("{machine_path} mode {mode}: {e}"))?;
        let events = timelines["timelines"][&clip]["animationEvents"].as_array()
            .ok_or_else(|| format!("{timeline_path} mode {mode} clip {clip}: missing animationEvents"))?;
        let mut keys = 0;
        let mut changing = 0;
        for (i, event) in events.iter().enumerate().filter(|(_, e)| e["type"] == "AnimateMaterialProperty") {
            let context = format!("mode {mode} clip {clip} event {i}");
            let params = event["eventParams"].as_array().ok_or_else(|| format!("{context}: missing eventParams"))?;
            let param = |name: &str| params.iter().find(|p| p["parameterName"] == name).map(|p| &p["value"]);
            let (Some(mesh), Some(ordinal), Some(property), Some(start), Some(end), Some(easing), Some(at), Some(duration)) = (
                param("subMeshName").and_then(Value::as_str),
                param("materialGroupIndex").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()),
                param("materialProperty").and_then(Value::as_u64),
                param("startValue").and_then(Value::as_f64),
                param("endValue").and_then(Value::as_f64),
                param("easingFunction").and_then(Value::as_u64),
                event["eventTimestamp"].as_f64(),
                event["duration"].as_f64(),
            ) else {
                return Err(format!("{context}: malformed material event {event}"));
            };
            let targets = groups.get(&(mesh.to_owned(), ordinal)).map(Vec::as_slice).unwrap_or_default();
            let [target] = targets else {
                return Err(format!("{context}: mesh {mesh:?} ordinal {ordinal} matched {} groups {targets:?}, available {:?}", targets.len(), groups.keys()));
            };
            println!(
                "statue {entity} {context} critical={} self={:?} attachments={:?} at={at} duration={duration} property={property} {start}->{end} easing={easing} -> {target}",
                event["isCritical"], param("applyToSelf"), param("applyToAttachments"),
            );
            keys += 1;
            if start != end {
                // Check the installed keys independently of how the renderer interprets property zero.
                let (suffix, from, to, curves): (_, _, _, &[u64]) = match mode {
                    3 => ("stoneShape", 0.0, 1.0, &[3]),
                    1 => ("goldShape", 1.0, 0.0, &[2, 3]),
                    _ => return Err(format!("{context}: unexpected changing idle key")),
                };
                if !mesh.ends_with(suffix) || ordinal != 0 || property != 0 || (start, end) != (from, to)
                    || duration <= 0.0 || !curves.contains(&easing)
                {
                    return Err(format!("{context}: unexpected changing material key {event}"));
                }
                changing += 1;
            }
        }
        if keys == 0 || (mode != 0 && changing != 1) {
            return Err(format!("{timeline_path} mode {mode} clip {clip}: {keys} material keys, {changing} changing"));
        }
    }
    Ok(())
}

/// Installed source joins only. Neither the destination of property 0 nor the easing functions are established.
#[test]
#[ignore = "needs installed game files (D2R_GAME_FILES)"]
fn installed_statue_materials_report() {
    let game = installed_game();
    let mut failures = Vec::new();
    for entity in ["curly", "larry", "moe", "colossal_statue_1", "colossal_statue_2", "colossal_statue_3"] {
        if let Err(e) = statue_definition(game, entity) {
            failures.push(format!("{entity}: {e}"));
        }
    }
    assert!(failures.is_empty(), "statue material inventory failed:\n{}", failures.join("\n"));
}
