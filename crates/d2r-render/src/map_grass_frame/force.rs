//! CPU checks for the installed grass interaction programs and the neutral
//! placement input. No substitute decay curve or collision geometry.

use super::{frame_constants, pl, ring_origin, row47};
use d2r_assets::shader_container::ShaderResource;
use d2r_render_skills::map_grass::{
    Declaration::{ConstantBuffer, Resource, Sampler},
    Dxbc,
    ResourceDimension::{Texture2d, Texture2dArray},
    ShaderStage, opcode,
};

#[cfg(feature = "map-viewer")]
#[path = "force/translated.rs"]
mod translated;

fn shader(stem: &str, defines: &[(&str, &str)]) -> Dxbc {
    let bytes = d2r_assets::gamefiles::require()
        .read(&format!("data/hd/shaders/{stem}.bin"))
        .unwrap();
    let container = ShaderResource::parse(&bytes).unwrap();
    let key = container.key(defines).unwrap();
    Dxbc::parse(container.dxbc(key).unwrap()).unwrap()
}

#[test]
#[ignore = "requires installed D2R_GAME_FILES"]
fn installed_grass_force_history_and_model_interfaces() {
    let update = shader("ps_grass_force_update_p", &[]);
    let model = shader("ps_models_grass_force_p", &[]);
    let placement = shader("cs_grass_placement_c", &[]);
    pl::check_original_cs_in(&placement, false).unwrap();
    // History reads one previous slice through a 2D view. Placement uses
    // the array view and selects the current slice with a word in CB2.
    assert!(placement.declarations.contains(&Resource {
        register: 10,
        dimension: Texture2dArray,
    }));
    assert_eq!(
        update.declarations,
        [
            ConstantBuffer {
                register: 4,
                vectors: 4
            },
            Sampler {
                register: 4,
                comparison: false
            },
            Resource {
                register: 10,
                dimension: Texture2d
            },
        ]
    );
    // The model PS has the height texture as its only sampled resource.
    // The mesh's albedo and an object's velocity are not force inputs.
    assert_eq!(
        model.declarations,
        [
            ConstantBuffer {
                register: 10,
                vectors: 48
            },
            ConstantBuffer {
                register: 13,
                vectors: 2
            },
            Sampler {
                register: 3,
                comparison: false
            },
            Resource {
                register: 41,
                dimension: Texture2d
            },
        ]
    );
    for (ps, semantic, mask) in [(&update, "TEXCOORD", 3), (&model, "POS_WS", 7)] {
        assert_eq!(ps.stage, ShaderStage::Pixel);
        assert_eq!(ps.opcode_counts.get(&opcode::SAMPLE_L), Some(&1));
        let mut used = ps.inputs.iter().filter(|v| v.rw_mask != 0);
        let input = used.next().unwrap();
        assert_eq!(
            (input.name.as_str(), input.register, input.rw_mask),
            (semantic, 1, mask)
        );
        assert!(used.next().is_none());
        assert_eq!(ps.outputs.len(), 1);
        assert_eq!((ps.outputs[0].register, ps.outputs[0].mask), (0, 1));
    }

    // Rigid actors and animated actors share the same world-position PS
    // input. A skinning variant alone cannot identify eligible models.
    for (mode, palette) in [
        ("0", None),
        ("1", Some(3)),
        ("4", Some(1536)),
        ("8", Some(1536)),
    ] {
        for colors in ["0", "1"] {
            let vs = shader(
                "vs_models_grass_force_v",
                &[("COLORS", colors), ("SKINNING_MODE", mode)],
            );
            assert_eq!(vs.stage, ShaderStage::Vertex);
            assert!(
                vs.outputs
                    .iter()
                    .any(|out| out.name == "POS_WS" && out.register == 1 && out.mask == 7)
            );
            let mut required = vec![
                ConstantBuffer {
                    register: 0,
                    vectors: 4,
                },
                ConstantBuffer {
                    register: 3,
                    vectors: 25,
                },
                ConstantBuffer {
                    register: 4,
                    vectors: 2,
                },
            ];
            if let Some(vectors) = palette {
                required.push(ConstantBuffer {
                    register: 2,
                    vectors,
                });
            }
            assert_eq!(vs.declarations.len(), required.len());
            assert!(required.iter().all(|d| vs.declarations.contains(d)));
        }
    }
}

#[test]
fn neutral_grass_force_placement_cannot_inherit_motion_or_another_slice() {
    let tables = d2r_map::grass::tables(&serde_json::json!([]), [0, 0]).unwrap();
    let mut at = 0;
    let template = pl::CB_BYTES.map(|n| {
        let start = at;
        at += n as usize;
        tables[start..at].to_vec()
    });
    assert_eq!(tables.len(), at);
    // The single zero texel has only slice zero. Camera and wind updates,
    // moving across a cell or a discontinuous jump must not supply a slice
    // index, recovery parameters or a UV displacement for that resource.
    let mut frame = template.clone();
    for position in [
        [0.0, 0.0],
        [0.0, 0.0],
        [0.3125, -0.3125],
        [160.3125, -160.3125],
        [-160.0, -160.3125],
        [0.0, 0.0],
    ] {
        let origin = ring_origin(position);
        frame = frame_constants(&frame, origin, [10.0, -10.0]).unwrap();
        pl::apply_reference_setters(
            &mut frame,
            &pl::ReferenceSetters {
                world_view_projection: glam::Mat4::IDENTITY.to_cols_array(),
                eye_object: [position[0], 24.0, position[1]],
                wind: Some(([1.0; 8], 13.0)),
            },
        )
        .unwrap();
        let force = &frame[3];
        assert_eq!(&force[..56], &[0; 56]);
        let center = origin.map(|c| (c * 10 + 90) as f32);
        assert_eq!(&force[56..60], &center[0].to_le_bytes());
        assert_eq!(&force[60..64], &center[1].to_le_bytes());
        // The shifted height square remains independent of this fallback.
        assert_eq!(row47(&frame[0]), [center[0] - 80.0, center[1] - 100.0]);
    }
}
