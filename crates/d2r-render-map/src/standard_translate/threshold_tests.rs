//! Installed permutations are evidence of available programs, not a rule that
//! all callers should submit them. Check the original declarations separately
//! from the smaller set of opaque programs used by the map renderer.

use super::*;
use crate::alpha_threshold as at;
use d2r_assets::shader_container::ShaderResource;
use std::sync::Arc;

const VELOCITY: &str = "data/hd/shaders/ps_models_velocity_p.bin";
const SHADOW: &str = "data/hd/shaders/ps_models_shadows_p.bin";
const POINT: &str = "data/hd/shaders/ps_models_shadows_point_p.bin";
const DITHER: &str = "data/hd/shaders/ps_models_shadows_dither_p.bin";
const VALUES: [&str; 4] = ["0", "1", "2", "3"];

fn container(path: &str) -> Arc<[u8]> {
    d2r_assets::gamefiles::require()
        .read(path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

// Compare BTCD metadata with the original DXBC declarations, before the
// renderer removes typed-null images or assigns its own buffer sizes.
fn check_declarations(path: &str, data: &Arc<[u8]>, shader: &ShaderResource<'_>, key: u32, stage: Stage) {
    let code = shader.shader_code(key).unwrap();
    let source = at::source_shared(path, data, key, stage).unwrap();
    assert_eq!(source.identity().dxbc_sha256, compiler::sha256(code.code));
    let group = u32::from(stage == Stage::Fragment);
    let contract = at::contract(&source, group).unwrap_or_else(|e| panic!("{path}#{key}: {e}"));
    let (mut textures, mut samplers, mut cb) = (0u64, 0u64, 0u64);
    for r in contract.resources {
        assert_eq!((r.group, r.space, r.count), (group, 0, 1));
        let (mask, base) = match r.class {
            C::ConstantBuffer => (&mut cb, 0),
            C::ShaderResource => (&mut textures, 32),
            C::Sampler => (&mut samplers, 96),
            C::UnorderedAccess => panic!("{path}#{key}: unexpected UAV"),
        };
        assert!(r.register < 64);
        assert_eq!(r.binding, base + r.register);
        let bit = 1u64 << r.register;
        assert_eq!(*mask & bit, 0, "{path}#{key}: duplicate resource {r:?}");
        *mask |= bit;
    }
    assert_eq!(
        (code.resourceUseMask, code.samplerUseMask, code.cbUseMask, code.rwResourceUseMask),
        ([textures, 0], samplers, cb, 0),
        "{path}#{key}"
    );
}

#[test]
#[ignore = "installed Standard containers and matching translator for CPU reflection"]
fn installed_standard_threshold_matrix() {
    let data = container(PS_BIN);
    let shader = ShaderResource::parse(&data).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for i in 0..192 {
        // Independent expected SYM ordering, including both colour variants
        // and both blend modes. Threshold bits can be combined with either.
        let (material, alpha, colour, blend, skin, fresnel) = (i % 2, i / 2 % 4, i / 8 % 3, i / 24 % 2, i / 48 % 2, i / 96);
        let key = shader
            .key(&[
                ("MATERIAL_THRESHOLD", VALUES[material]),
                ("ALPHA_THRESHOLD", VALUES[alpha]),
                ("COLOR_VARIANT", VALUES[colour]),
                ("ALPHA_BLEND", VALUES[blend]),
                ("SKIN_LIGHTING", VALUES[skin]),
                ("FRESNEL", VALUES[fresnel]),
            ])
            .unwrap();
        assert_eq!(key as usize, i);
        assert!(seen.insert(key));
        let code = shader.shader_code(key).unwrap();
        for slot in 10..=24 {
            let expected = match slot {
                10..=12 => true,
                13 => colour != 0,
                14 => alpha & 2 != 0 || material != 0,
                15 | 16 => skin != 0,
                17..=19 => material != 0,
                20..=24 => fresnel != 0,
                _ => unreachable!(),
            };
            assert_eq!(code.uses_srv(slot), expected, "{PS_BIN}#{key}: t{slot}");
        }
        assert!(code.uses_cb(4) && code.uses_sampler(0));
        check_declarations(PS_BIN, &data, &shader, key, Stage::Fragment);
    }
    assert_eq!(seen.len(), shader.permutation_count());
    assert_eq!(weighted_key(&data).unwrap(), 24);
    for mode in [0, 4, 255] {
        assert!(threshold_key(&data, mode).is_err());
    }
    for mode in 1..=3 {
        assert_eq!(threshold_key(&data, mode).unwrap(), 2 * u32::from(mode));
    }

    for path in [VELOCITY, SHADOW, POINT, DITHER, DITHER_PS_BIN] {
        let data = container(path);
        let shader = ShaderResource::parse(&data).unwrap();
        assert_eq!(shader.permutation_count(), 4);
        assert_eq!(shader.symbols.len(), 1);
        for (alpha, value) in VALUES.into_iter().enumerate() {
            let key = shader.key(&[("ALPHA_THRESHOLD", value)]).unwrap();
            assert_eq!(key as usize, alpha);
            let code = shader.shader_code(key).unwrap();
            let textures = (((alpha & 1) as u64) << 10) | (((alpha >> 1) as u64) << 14);
            assert_eq!(code.resourceUseMask, [textures, 0], "{path}#{key}");
            assert_eq!(code.uses_cb(4), alpha != 0, "{path}#{key}");
            assert_eq!(code.uses_sampler(0), alpha != 0, "{path}#{key}");
            check_declarations(path, &data, &shader, key, Stage::Fragment);
        }
    }
    for path in [VS_BIN, SHADOWS_VS_BIN] {
        let data = container(path);
        let shader = ShaderResource::parse(&data).unwrap();
        assert_eq!(shader.permutation_count(), 8);
        assert_eq!(shader.symbols.len(), 2);
        for (ordinal, skin) in ["0", "1", "4", "8"].into_iter().enumerate() {
            for colour in ["0", "1"] {
                let key = shader.key(&[("COLORS", colour), ("SKINNING_MODE", skin)]).unwrap();
                assert_eq!(key as usize, 2 * ordinal + usize::from(colour == "1"));
                let code = shader.shader_code(key).unwrap();
                assert_eq!(code.resourceUseMask, [0; 2]);
                assert_eq!(code.uses_cb(2), ordinal != 0, "{path}#{key}");
                assert_eq!(code.uses_cb(10), key == 1, "{path}#{key}");
                check_declarations(path, &data, &shader, key, Stage::Vertex);
            }
        }
    }
}

#[cfg(feature = "map-traversal")]
#[test]
#[ignore = "installed Standard pair and matching translator for CPU translation"]
fn installed_standard_opaque_threshold_bindings() {
    d2r_assets::gamefiles::require();
    for variant in [StandardVariant::Typed, StandardVariant::Shadow, StandardVariant::Decal] {
        for alpha in 1..=3 {
            let (program, key) = threshold_program(alpha, variant).unwrap_or_else(|e| panic!("{variant:?} mode {alpha}: {e}"));
            assert_eq!(key, 2 * u32::from(alpha));
            let has = |binding| program.fragment.bindings.iter().any(|r| r.group == 1 && r.binding == binding);
            assert!(has(4) && has(42));
            assert_eq!(has(46), alpha & 2 != 0);
            assert!(!(49..=51).any(has));
            assert_eq!(has(71), variant.shadows());
            assert_eq!(has(62), variant.decals());
        }
    }
}

// Use the original enable bytes. A zero scalar is also a valid initial
// threshold, especially on objects animated by a material track.
fn bound_groups(path: &str, bytes: &[u8], mut check: impl FnMut(&str, u8, bool, bool)) {
    use d2r_assets::gr2::Reader;
    use d2r_map::generation::model_import::{MapBinding, import_model};
    let imported = import_model(path, bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut r = Reader::new(bytes).unwrap();
    let field = r.find(r.root(), "Meshes").unwrap();
    let meshes = r.array(field).unwrap();
    for part in &imported.parts {
        let Some(row) = part.material_row else { continue };
        let m = &imported.materials[row];
        let variant = match m.technique.as_deref() {
            Some("StandardMaterial") => false,
            Some("VariantMaterial") => true,
            _ => continue,
        };
        let field = r.find(meshes[part.raw_mesh], "MaterialBindings").unwrap();
        let binding = r.array(field).unwrap()[part.group.0 as usize];
        let field = r.find(binding, "Material").unwrap();
        let mat = r.object(field).unwrap();
        let field = r.find(mat, "ExtendedData").unwrap();
        let ext = r.object(field).unwrap();
        let mut mode = 0u8;
        for (i, name) in ["PrimaryAlphaThreshold", "SecondaryAlphaThreshold", "MaterialThreshold"]
            .into_iter()
            .enumerate()
        {
            let gate = format!("{name}Enabled");
            let enabled = r.has(ext, &gate).unwrap() && {
                let f = r.find(ext, &gate).unwrap();
                r.bytes(f.data, 1).unwrap()[0] != 0
            };
            if enabled {
                mode |= 1 << i;
            }
            let bits = if enabled && r.has(ext, name).unwrap() {
                let f = r.find(ext, name).unwrap();
                u32::from_le_bytes(r.bytes(f.data, 4).unwrap().try_into().unwrap())
            } else {
                0
            };
            assert_eq!(m.scalar_block[i], bits, "{path} {} {name}", part.name);
        }
        let (alpha, material) = (mode & 3, mode & 4 != 0);
        if alpha & 2 != 0 || material {
            assert_ne!(m.map_binding("ThresholdTexture"), MapBinding::Refused, "{path} {}", part.name);
        }
        println!(
            "Standard source {path} {} binding={} A={alpha} M={material} variant={variant} t14={:?}",
            part.name,
            part.group.0,
            m.map_binding("ThresholdTexture")
        );
        check(&part.name, alpha, material, variant);
    }
}

#[test]
#[ignore = "installed Zombie cloth and Summit statue models"]
fn installed_standard_actor_and_object_thresholds() {
    use d2r_map::generation::object_anim::model_path;
    let game = d2r_assets::gamefiles::require();
    let data_for_models = container(PS_BIN);
    let shader = ShaderResource::parse(&data_for_models).unwrap();
    let velocity = container(VELOCITY);
    let velocity = ShaderResource::parse(&velocity).unwrap();
    let zombie = "data/hd/character/enemy/zombie1/larm_lit_lod0.model";
    let mut cloth = false;
    bound_groups(zombie, &game.read(zombie).unwrap(), |name, alpha, material, variant| {
        if name == "wrist_cloth_litShape" {
            assert_eq!((alpha, material, variant), (1, false, true));
            let depth = velocity.key(&[("ALPHA_THRESHOLD", VALUES[alpha as usize])]).unwrap();
            let colour = shader.key(&[("COLOR_VARIANT", "1")]).unwrap();
            assert_eq!((depth, colour), (1, 8));
            assert!(velocity.shader_code(depth).unwrap().uses_srv(10));
            assert!(shader.shader_code(colour).unwrap().uses_srv(13));
            cloth = true;
        }
    });
    assert!(cloth, "missing Zombie primary cutout");

    let mut secondary = 0;
    for statue in ["curly", "larry", "moe"] {
        let data = game.read(&format!("data/hd/objects/characters/{statue}.json")).unwrap();
        let doc: serde_json::Value = serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data)).unwrap();
        let components = doc["entities"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|e| e["components"].as_array().into_iter().flatten());
        for c in components.filter(|c| c["type"] == "ModelDefinitionComponent") {
            let file = c["filename"].as_str().unwrap();
            let (path, bytes) = model_path(file, &mut |p| game.read(p).map_err(|e| e.to_string())).unwrap();
            bound_groups(&path, &bytes, |name, alpha, material, variant| {
                if alpha & 2 == 0 {
                    return;
                }
                let actual = threshold_key(&data_for_models, alpha).unwrap();
                let requested = shader
                    .key(&[
                        ("ALPHA_THRESHOLD", VALUES[alpha as usize]),
                        ("MATERIAL_THRESHOLD", VALUES[usize::from(material)]),
                        ("COLOR_VARIANT", VALUES[usize::from(variant)]),
                    ])
                    .unwrap();
                let program = shader.shader_code(actual).unwrap();
                assert!(program.uses_srv(14) && program.uses_cb(4));
                println!("object {path} {name} mode={alpha} actor_key={actual} with_material_and_variant={requested}");
                secondary += 1;
            });
        }
    }
    assert_ne!(secondary, 0, "no secondary threshold in the three installed Summit statues");
}
