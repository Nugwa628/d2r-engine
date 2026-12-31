//! Offscreen shader-contract checks only. The history target, source constants,
//! eligible mesh list and blend state must come from an observed frame.
use super::{ConstantBuffer, Dxbc, Resource, pl, shader};
use crate::{alpha_threshold, grass_translate, map_environment};
use d2r_assets::{gamefiles::require, shader_container::ShaderResource};
use d2r_shader_iridia::{self as compiler, Stage, resource_contract::ResourceContractKind};

const MODEL_PROFILE: &str = "grass-force-model";

#[path = "history.rs"]
mod history;
#[cfg(all(windows, feature = "iridia-adapter"))]
#[path = "contributors.rs"]
mod contributors;

/// (texture, sampler, array layer present) in the translated program. These
/// pairs have no function-parameter resources or comparison samples.
fn samples(module: &naga::Module) -> Vec<(u32, u32, bool)> {
    let mut result = Vec::new();
    for fun in module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|ep| &ep.function))
    {
        let binding = |expression| {
            let naga::Expression::GlobalVariable(handle) = fun.expressions[expression] else {
                panic!("unexpected indirect texture or sampler");
            };
            let binding = module.global_variables[handle].binding.as_ref().unwrap();
            assert_eq!(binding.group, 1);
            binding.binding
        };
        for (_, expr) in fun.expressions.iter() {
            if let naga::Expression::ImageSample {
                image,
                sampler,
                array_index,
                level,
                gather,
                depth_ref,
                ..
            } = expr
            {
                assert!(matches!(
                    level,
                    naga::SampleLevel::Zero | naga::SampleLevel::Exact(_)
                ));
                assert!(gather.is_none() && depth_ref.is_none());
                result.push((binding(*image), binding(*sampler), array_index.is_some()));
            }
        }
    }
    result.sort_unstable();
    result
}

fn stage(stem: &str, definitions: &[(&str, &str)], kind: Stage) -> compiler::SourceShader {
    let path = format!("data/hd/shaders/{stem}.bin");
    let bytes = require().read(&path).unwrap();
    let key = ShaderResource::parse(&bytes)
        .unwrap()
        .key(definitions)
        .unwrap();
    alpha_threshold::source(&path, &bytes, key, kind).unwrap()
}

fn caller(
    source: &compiler::SourceShader,
    group: u32,
) -> compiler::resource_contract::CallerContract {
    let mut contract = alpha_threshold::contract(source, group).unwrap();
    let dxbc = Dxbc::parse(source.bytes()).unwrap();
    // The map's usual 1536-byte root is too small for the skinned palettes.
    // Bind only the extent of each declaration. No synthesized constants.
    for r in &mut contract.resources {
        if let ResourceContractKind::ConstantBuffer { bound_bytes } = &mut r.resource {
            *bound_bytes = dxbc
                .declarations
                .iter()
                .find_map(|d| match d {
                    ConstantBuffer { register, vectors } if *register == r.register => {
                        Some(16 * vectors)
                    }
                    _ => None,
                })
                .unwrap();
        }
    }
    contract
}

fn verify_pair(
    profile: &str,
    vs: &compiler::SourceShader,
    ps: &compiler::SourceShader,
    expected: (u32, u32, bool),
) -> compiler::PreparedGraphics {
    // Every model VS carries precise operations on the world position fed to
    // the height comparison. Preserve their controls while linking the pair.
    let prepare = if profile == MODEL_PROFILE {
        compiler::prepare_controlled_graphics
    } else {
        compiler::prepare_graphics_pair
    };
    let pair = prepare(
        profile,
        vs,
        ps,
        &caller(vs, 0),
        &caller(ps, 1),
        &alpha_threshold::triangle_list(),
        &crate::map_display::target(&wgpu::Limits::default(), false),
        None,
    )
    .unwrap_or_else(|e| panic!("{profile} {}: {e}", vs.identity().dxbc_sha256));
    pair.validate_artifact().unwrap();
    if profile == MODEL_PROFILE {
        for (stage, source) in [(&pair.vertex, vs), (&pair.fragment, ps)] {
            assert_eq!(
                stage.payload().source_sha256(),
                Some(source.identity().dxbc_sha256.as_str()),
                "controlled payload must retain the installed source receipt"
            );
        }
    }
    let vertex = pair.vertex.payload().module().unwrap();
    let fragment = pair.fragment.payload().module().unwrap();
    assert_eq!(vertex.entry_points[0].stage, naga::ShaderStage::Vertex);
    assert_eq!(fragment.entry_points[0].stage, naga::ShaderStage::Fragment);
    assert!(samples(&vertex).is_empty());
    assert_eq!(samples(&fragment), [expected]);
    println!(
        "GRASS_FORCE_LINK {profile} vs={} ps={} sample={expected:?}",
        vs.identity().dxbc_sha256,
        ps.identity().dxbc_sha256
    );
    pair
}

#[test]
#[ignore = "installed game files and shader translator"]
fn installed_grass_force_update_and_models_translate() {
    // Check compatibility of the installed fullscreen input with the update
    // shader. This does not identify a particular renderer's submitted draw.
    let history = stage("ps_grass_force_update_p", &[], Stage::Fragment);
    let fullscreen = stage("vs_fullscreen_v", &[], Stage::Vertex);
    verify_pair(
        "grass-force-history",
        &fullscreen,
        &history,
        (32 + 10, 96 + 4, false),
    );
    let model = stage("ps_models_grass_force_p", &[], Stage::Fragment);
    for mode in ["0", "1", "4", "8"] {
        for colors in ["0", "1"] {
            let vertex = stage(
                "vs_models_grass_force_v",
                &[("COLORS", colors), ("SKINNING_MODE", mode)],
                Stage::Vertex,
            );
            verify_pair(MODEL_PROFILE, &vertex, &model, (32 + 41, 96 + 3, false));
        }
    }
}

#[test]
#[ignore = "installed game files and shader translator"]
fn installed_grass_force_placement_sampler_reads() {
    let files = require();
    let [cs, vs, vis, lit] = [
        grass_translate::CS_BIN,
        grass_translate::VS_BIN,
        grass_translate::VIS_BIN,
        grass_translate::LIT_BIN,
    ]
    .map(|p| files.read(p).unwrap());
    let original = grass_translate::dxbc_from_containers(&cs, &vs, &vis, &lit).unwrap();
    pl::check_original_cs_in(&Dxbc::parse(&original.cs).unwrap(), false).unwrap();
    let programs = grass_translate::translate(&original).unwrap();
    let code = &programs.files[4].1;
    pl::PlacementShader::from_compiler_wgsl(code).unwrap();
    let translated = naga::front::wgsl::parse_str(code).unwrap();
    let reads = samples(&translated);
    // Three point probes gate the base and two bent positions. A separate
    // filtered read contributes to the bend. All four use the array slice.
    assert_eq!(
        reads,
        [
            (10, 67, true),
            (10, 67, true),
            (10, 67, true),
            (10, 68, true),
            (35, 64, false),
            (36, 64, false),
            (41, 67, false)
        ]
    );
    let clutter = shader("cs_clutter_placement_c", &[]);
    assert!(!clutter.declarations.iter().any(|d| matches!(
        d,
        ConstantBuffer { register: 2, .. } | Resource { register: 10, .. }
    )));
    let table = map_environment::original_sampler_table(std::path::Path::new(".")).unwrap();
    let point = map_environment::wgpu_sampler(&table[3]).unwrap();
    let history = map_environment::wgpu_sampler(&table[4]).unwrap();
    assert_eq!(point.address_mode_u, wgpu::AddressMode::ClampToEdge);
    assert_eq!(point.min_filter, wgpu::FilterMode::Nearest);
    assert_eq!(history.address_mode_u, wgpu::AddressMode::ClampToBorder);
    assert_eq!(history.min_filter, wgpu::FilterMode::Linear);
    assert_eq!(
        history.border_color,
        Some(wgpu::SamplerBorderColor::TransparentBlack)
    );
    let (_, placement) = pl::SAMPLER_BINDINGS
        .into_iter()
        .find(|&(i, _)| i == 68)
        .unwrap();
    println!(
        "GRASS_FORCE_READS {reads:?} graphics_s4={:?} placement_s4={placement:?}",
        history.address_mode_u
    );
}
