use super::{TextureQuality, gl, read_texture, upload_map};
use d2r_assets::{gamefiles::require, shader_container::ShaderResource};
use wgpu::TextureFormat::{self, Bc3RgbaUnorm, Bc3RgbaUnormSrgb};

const TIERS: [TextureQuality; 4] = [
    TextureQuality::VeryHigh,
    TextureQuality::High,
    TextureQuality::Medium,
    TextureQuality::Low,
];

fn lantern_maps() -> Vec<(String, TextureFormat, u32)> {
    let files = require();
    let path =
        "data/hd/env/model/global/prop/act2/town/act2_town_lights/street_lantern01_lod0.model";
    let model = gl::read_glass_env_model(path, &files.read(path).unwrap()).unwrap();
    assert!(model.withheld.is_empty());
    let mut groups = model.meshes.iter().flat_map(|mesh| &mesh.groups);
    let (group, maps) = groups.next().unwrap();
    assert!(groups.next().is_none());
    assert_eq!(group.ps_key(), 0);
    let shader = files.read(gl::PS_BIN).unwrap();
    let ps = ShaderResource::parse(&shader)
        .unwrap()
        .shader_code(group.ps_key())
        .unwrap();
    assert_eq!(maps.iter().map(|m| m.0).collect::<Vec<_>>(), [10, 11, 12]);
    maps.iter()
        .map(|(slot, path)| {
            assert!(ps.uses_srv(*slot));
            match slot {
                10 => (path.clone(), Bc3RgbaUnormSrgb, 1024),
                11 => (path.clone(), Bc3RgbaUnorm, 1024),
                12 => (path.clone(), Bc3RgbaUnorm, 512),
                _ => unreachable!(),
            }
        })
        .collect()
}

#[test]
#[ignore = "requires installed game files"]
fn installed_glass_material_mips() {
    let mut payload = [0usize; 4];
    for (path, format, side) in lantern_maps() {
        let full = read_texture(&require().read(&path).unwrap()).unwrap();
        assert_eq!((full.width, full.height), (side, side));
        assert_eq!(full.mips.len(), side.ilog2() as usize + 1);
        for (first, tier) in TIERS.into_iter().enumerate() {
            let image = tier.image(&path, &full);
            assert_eq!(
                image.source_view_format().unwrap().dxgi_format(),
                if format == Bc3RgbaUnormSrgb { 78 } else { 77 }
            );
            assert_eq!((image.width, image.height), (side >> first, side >> first));
            assert_eq!(image.mips.len(), full.mips.len() - first);
            for (mip, original) in image.mips.iter().zip(&full.mips[first..]) {
                assert_eq!((mip.width, mip.height), (original.width, original.height));
                assert!(std::sync::Arc::ptr_eq(&mip.bytes, &original.bytes));
                payload[first] += mip.bytes.len();
            }
        }
    }
    assert_eq!(payload, [3_145_808, 786_512, 196_688, 49_232]);
}

#[test]
#[ignore = "requires installed game files and DX12 under gpu_run"]
fn dx12_glass_material_upload_tiers() {
    use crate::map_terrain::pollster_block;
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .unwrap();
    assert_eq!(adapter.get_info().backend, wgpu::Backend::Dx12);
    let (device, queue) = pollster_block(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::TEXTURE_COMPRESSION_BC,
        ..Default::default()
    }))
    .unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut maps = lantern_maps();
    // This global fallback has an ALB name but a linear view. It must keep all three mips.
    maps.push((gl::FALLBACK_TEXTURE.to_owned(), Bc3RgbaUnorm, 4));
    let mut read = |path: &str| -> crate::Result<_> { Ok(require().read(path)?) };
    for (path, format, side) in maps {
        for (first, tier) in TIERS.into_iter().enumerate() {
            let view = upload_map(&device, &queue, &mut read, &path, tier).unwrap();
            let t = view.texture();
            let size = if path == gl::FALLBACK_TEXTURE {
                4
            } else {
                side >> first
            };
            assert_eq!(
                (t.width(), t.height(), t.depth_or_array_layers()),
                (size, size, 1)
            );
            assert_eq!(t.mip_level_count(), size.ilog2() + 1);
            assert_eq!(t.format(), format);
            println!(
                "GLASS_UPLOAD path={path} tier={tier:?} size={size} mips={} format={format:?}",
                t.mip_level_count()
            );
        }
    }
    let submission = queue.submit([]).expect("GPU test submission failed");
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(std::time::Duration::from_secs(30)),
        })
        .unwrap();
    if let Some(error) = pollster_block(scope.pop()) {
        panic!("glass material upload: {error}");
    }
}
