//! Establish whether the primary cutout changes coverage on the visible
//! material group itself. A transparent texel outside the UV islands or a
//! hidden mesh is not evidence that an opaque draw would fill a hole.

use d2r_map::generation::model_import::{ImportedPart, MapBinding, import_model};

fn edge(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

// Locate one killed and one retained sample at mip-zero texel centres.
// Stay strictly inside each triangle and the source image, independent of
// the sampler's address mode. This is a source test, not a screen-space count.
fn witnesses(
    part: &ImportedPart,
    rgba: &[u8],
    [width, height]: [usize; 2],
    cutoff: f32,
) -> [Option<(usize, usize, usize, u8)>; 2] {
    assert_eq!(rgba.len(), width * height * 4);
    assert_eq!(part.uvs.len() / 2, part.positions.len() / 3);
    let uv = |i: u32| {
        let pair = &part.uvs[2 * i as usize..];
        [
            pair[0] as f64 * width as f64,
            pair[1] as f64 * height as f64,
        ]
    };
    let mut found = [None; 2];
    for (triangle, indices) in part.indices.chunks_exact(3).enumerate() {
        let [a, b, c] = [uv(indices[0]), uv(indices[1]), uv(indices[2])];
        let area = edge(a, b, c);
        assert!(area.is_finite());
        if area == 0.0 {
            continue;
        }
        let span = |axis: usize, limit: usize| {
            let min = a[axis].min(b[axis]).min(c[axis]).floor() as usize;
            let max = a[axis].max(b[axis]).max(c[axis]).ceil() as usize;
            min..max.min(limit)
        };
        for y in span(1, height) {
            for x in span(0, width) {
                let p = [x as f64 + 0.5, y as f64 + 0.5];
                if [edge(a, b, p), edge(b, c, p), edge(c, a, p)]
                    .iter()
                    .all(|d| d * area > 0.)
                {
                    let alpha = rgba[4 * (y * width + x) + 3];
                    let kept = f32::from(alpha) / 255.0 >= cutoff;
                    found[usize::from(kept)].get_or_insert((triangle, x, y, alpha));
                    if found.iter().all(Option::is_some) {
                        return found;
                    }
                }
            }
        }
    }
    found
}

#[test]
#[ignore = "installed Zombie actor, cloth geometry and original albedo mips"]
fn installed_zombie_cloth_threshold_coverage() {
    let game = d2r_assets::gamefiles::require();
    let entity = game.read("data/hd/character/enemy/zombie1.json").unwrap();
    let actor = d2r_assets::actor::read_actor_definition(&entity, "lit").unwrap();
    let mut mixed = 0;
    for (component, mesh) in [
        ("larm_lit", "wrist_cloth_litShape"),
        ("legs_lit", "pants_litShape"),
        ("special1_lit", "vest_lit_rightShape"),
        ("special2_lit", "vest_lit_leftShape"),
    ] {
        let file = format!("data/hd/character/enemy/zombie1/{component}.model");
        let definition = actor
            .models
            .iter()
            .find(|m| {
                m.logical_filename
                    .replace('\\', "/")
                    .eq_ignore_ascii_case(&file)
            })
            .unwrap_or_else(|| panic!("missing visible component {file}"));
        let path = format!("data/hd/character/enemy/zombie1/{component}_lod0.model");
        let model = import_model(&path, &game.read(&path).unwrap()).unwrap();
        let mut visible = 0;
        for part in &model.parts {
            if part.name != mesh || part.render_layer & definition.visible_layers == 0 {
                continue;
            }
            let material = &model.materials[part.material_row.unwrap()];
            assert_eq!(material.technique.as_deref(), Some("VariantMaterial"));
            let cutoff = f32::from_bits(material.scalar_block[0]);
            assert_eq!(cutoff, 0.5);
            assert_eq!(&material.scalar_block[1..3], &[0, 0]);
            for usage in [
                "AlbedoTexture",
                "NormalTexture",
                "ORMTexture",
                "MaskTexture",
            ] {
                let MapBinding::File(texture) = material.map_binding(usage) else {
                    panic!("{mesh} missing {usage}");
                };
                assert!(
                    part.material_maps
                        .iter()
                        .any(|(u, t)| u == usage && t == texture)
                );
            }
            let MapBinding::File(path) = material.map_binding("AlbedoTexture") else {
                unreachable!()
            };
            let texture = d2r_assets::texture::read_texture(&game.read(path).unwrap()).unwrap();
            let size = [
                texture.mips[0].width as usize,
                texture.mips[0].height as usize,
            ];
            let [killed, kept] = witnesses(part, &texture.rgba8(0).unwrap(), size, cutoff);
            println!(
                "{mesh} group={:?} {path} {size:?} cutoff={cutoff} (triangle,x,y,a) killed={killed:?} kept={kept:?}",
                part.group
            );
            visible += 1;
            mixed += usize::from(killed.is_some() && kept.is_some());
        }
        assert_eq!(visible, 1, "{mesh}");
    }
    assert!(
        mixed > 0,
        "no visible cloth group with both killed and retained texels"
    );
}
