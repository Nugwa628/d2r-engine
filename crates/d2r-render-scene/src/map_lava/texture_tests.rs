//! CPU checks for the source images of the forward lava material.
//! Tier sizes describe the ordinary material policy, not measured GPU allocations.
use super::{ARRAY_SLOTS, PS_BIN, l, wgpu_format};
use d2r_assets::{
    gamefiles::require,
    shader_container::ShaderResource,
    texture::{TextureQuality, read_texture},
};
use wgpu::TextureFormat::*;

/// Check the exact tail, including the two sub-block mips of the compressed image.
fn source_chain(path: &str, format: wgpu::TextureFormat, side: u32) -> [usize; 4] {
    use TextureQuality::*;
    let full = read_texture(&require().read(path).unwrap()).unwrap();
    assert_eq!(wgpu_format(&full).unwrap(), format, "{path}");
    assert_eq!((full.width, full.height), (side, side), "{path}");
    assert_eq!(full.mips.len(), side.ilog2() as usize + 1, "{path}");
    std::array::from_fn(|drop| {
        let quality = [VeryHigh, High, Medium, Low][drop];
        let selected = quality.image(path, &full);
        assert_eq!(wgpu_format(&selected).unwrap(), format);
        assert_eq!(
            (selected.width, selected.height),
            (side >> drop, side >> drop)
        );
        assert_eq!(selected.mips.len(), full.mips.len() - drop);
        for (mip, original) in selected.mips.iter().zip(&full.mips[drop..]) {
            assert_eq!((mip.width, mip.height), (original.width, original.height));
            assert!(std::sync::Arc::ptr_eq(&mip.bytes, &original.bytes));
        }
        selected.mips.iter().map(|m| m.bytes.len()).sum()
    })
}

#[test]
#[ignore = "requires installed game files"]
fn installed_lava_flow_and_layer_mips() {
    let files = require();
    let path = "data/hd/env/model/act4/lava/act4_lava_river_flow/lava_lavan_lod0.model";
    let model = l::read_lava_model(path, &files.read(path).unwrap()).unwrap();
    assert!(model.withheld.is_empty());
    let mut sections = model.meshes.iter().flat_map(|m| &m.sections);
    let section = sections.next().unwrap();
    assert!(sections.next().is_none());
    let shader = files.read(PS_BIN).unwrap();
    let ps = ShaderResource::parse(&shader)
        .unwrap()
        .shader_code(0)
        .unwrap();
    assert!(ps.uses_srv(10));
    let mut bytes = source_chain(&section.flow, Bc1RgbaUnorm, 256);
    for (slot, map) in ARRAY_SLOTS {
        assert!(ps.uses_srv(slot));
        let (format, side) = match slot {
            11 => (Bc3RgbaUnorm, 1024),
            12 => (Bc3RgbaUnormSrgb, 1024),
            13 => (Bc3RgbaUnorm, 512),
            14 => (Bc4RUnorm, 512),
            _ => unreachable!(),
        };
        // The three layers are distinct array slices even for a repeated noise texture.
        for layer in &section.maps {
            let sizes = source_chain(&layer[map], format, side);
            for (sum, n) in bytes.iter_mut().zip(sizes) {
                *sum += n;
            }
        }
    }
    assert_eq!(bytes, [10_005_456, 2_501_584, 625_616, 156_624]);
}
