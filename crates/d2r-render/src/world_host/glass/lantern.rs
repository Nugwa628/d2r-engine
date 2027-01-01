//! Same-frame lantern replay. Keep the actual draw's mesh, constants, sampler,
//! donor and depth. Only its three original material views vary between draws.
use super::GlassPass;
use crate::map_actor::{
    glass::{self, GlassDraw, GlassMaterialGpu},
    upload_textures_at,
};
use crate::map_terrain::pollster_block;
use d2r_assets::texture::{TextureQuality, read_texture};
use d2r_map::generation::window_packets::glass::read_glass_env_model;
use std::sync::Arc;
use wgpu::{TextureFormat, TextureUsages as Usage};

const LANTERN: &str =
    "data/hd/env/model/global/prop/act2/town/act2_town_lights/street_lantern01_lod0.model";
type Images = Vec<(u32, wgpu::TextureView)>;

pub(crate) struct Probe {
    maps: [Images; 4],
    samples: Option<Samples>,
}

struct Samples {
    read: wgpu::Buffer,
    rgb_bytes: usize,
    draws: usize,
}

const WIDTH: usize = 1920;
const HEIGHT: usize = 1080;
const PIXELS: usize = WIDTH * HEIGHT;
const PASSES: usize = 6; // No glass, actual draw, full, Low, full view, raw tail.
const MIPS: usize = 8; // t10 and t11 have 8 Low levels, t12 has 7.
const MIP_BYTES: usize = MIPS * 8 * 4;

// Compare all decoded texels independently of filtering. Also probe s0 with
// a fractional LOD and two unequal footprints, including magnification near
// the view's top level. These gradients are diagnostic, not game inputs.
fn compare_maps(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    maps: &[Images; 4],
    read: &wgpu::Buffer,
    offset: u64,
) {
    use crate::map_environment::{original_sampler_table, wgpu_sampler};
    let s0 = original_sampler_table(std::path::Path::new(""))
        .unwrap()
        .into_iter()
        .find(|s| s.register == 0)
        .unwrap();
    println!("GLASS_LANTERN_S0 {s0:?}");
    let sampler = device.create_sampler(&wgpu_sampler(&s0).unwrap());
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("lantern material mip comparison"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
@group(0) @binding(0) var original: texture_2d<f32>;
@group(0) @binding(1) var low: texture_2d<f32>;
@group(0) @binding(2) var tail: texture_2d<f32>;
@group(0) @binding(3) var s0: sampler;
@group(0) @binding(5) var raw_tail: texture_2d<f32>;
@group(0) @binding(4) var<storage, read_write> stats: array<atomic<u32>>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let level = i32(id.z);
    let size = textureDimensions(low, level);
    if any(id.xy >= size) { return; }
    let base = id.z * 8u;
    let p = vec2<i32>(id.xy);
    let expected = textureLoad(original, p, level + 3);
    atomicAdd(&stats[base], 1u);
    if any(textureLoad(low, p, level) != expected) { atomicAdd(&stats[base+1u], 1u); }
    if any(textureLoad(tail, p, level) != expected) { atomicAdd(&stats[base+2u], 1u); }
    let inv = vec2<f32>(1.0) / vec2<f32>(size);
    let uv = (vec2<f32>(id.xy) + vec2<f32>(0.25, 0.75)) * inv;
    let lod = f32(level) + 0.375;
    if any(textureSampleLevel(low, s0, uv, lod) != textureSampleLevel(tail, s0, uv, lod)) {
        atomicAdd(&stats[base+3u], 1u);
    }
    for (var k = 0u; k < 2u; k++) {
        let dx = vec2<f32>(select(0.75, 4.5, k == 1u) * inv.x, 0.0);
        let dy = vec2<f32>(0.0, 0.375 * inv.y);
        let value = textureSampleGrad(low, s0, uv, dx, dy);
        if any(value != textureSampleGrad(raw_tail, s0, uv, dx, dy)) {
            atomicAdd(&stats[base+6u+k], 1u);
        }
        if any(value != textureSampleGrad(tail, s0, uv, dx, dy)) {
            atomicAdd(&stats[base+4u+k], 1u);
        }
    }
}
"#
            .into(),
        ),
    });
    let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: None,
        compilation_options: Default::default(),
        cache: None,
    });
    for (i, (_, low)) in maps[1].iter().enumerate() {
        let stats = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: MIP_BYTES as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let mut entries: Vec<_> = (0..3)
            .map(|j| wgpu::BindGroupEntry {
                binding: j as u32,
                resource: wgpu::BindingResource::TextureView(&maps[j][i].1),
            })
            .collect();
        entries.push(wgpu::BindGroupEntry {
            binding: 3,
            resource: wgpu::BindingResource::Sampler(&sampler),
        });
        entries.push(wgpu::BindGroupEntry {
            binding: 4,
            resource: stats.as_entire_binding(),
        });
        entries.push(wgpu::BindGroupEntry {
            binding: 5,
            resource: wgpu::BindingResource::TextureView(&maps[3][i].1),
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipe.get_bind_group_layout(0),
            entries: &entries,
        });
        let t = low.texture();
        assert!(t.mip_level_count() <= MIPS as u32);
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipe);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(
            t.width().div_ceil(8),
            t.height().div_ceil(8),
            t.mip_level_count(),
        );
        drop(pass);
        encoder.copy_buffer_to_buffer(
            &stats,
            0,
            read,
            offset + (i * MIP_BYTES) as u64,
            MIP_BYTES as u64,
        );
    }
}

fn replay(d: &GlassDraw, material: &Arc<GlassMaterialGpu>) -> GlassDraw {
    GlassDraw {
        vb: d.vb.clone(),
        ib: d.ib.clone(),
        first: d.first,
        count: d.count,
        material: Arc::clone(material),
        source: Arc::clone(&d.source),
        root0: d.root0,
        frame: d.frame,
        mirrored: d.mirrored,
    }
}

// The frame ring lacks COPY_SRC. Transfer only the actual PS b10 bias words.
// This does not touch the model or the installed shader pair.
fn read_bias(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    draws: &[GlassDraw],
    target: &wgpu::Buffer,
    start: u64,
) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("read glass b10 bias words"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
@group(0) @binding(0) var<uniform> bank: array<vec4<u32>, 67>;
@group(0) @binding(1) var<storage, read_write> words: vec2<u32>;
@compute @workgroup_size(1)
fn main() { words = vec2<u32>(bank[13].y, bank[66].w); }
"#
            .into(),
        ),
    });
    let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: None,
        compilation_options: Default::default(),
        cache: None,
    });
    let scratch = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 8,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    for (i, d) in draws.iter().enumerate() {
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipe.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &d.source.ring,
                        offset: u64::from(d.frame) + (14 + 10) * 1536,
                        size: wgpu::BufferSize::new(1536),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: scratch.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipe);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
        drop(pass);
        encoder.copy_buffer_to_buffer(&scratch, 0, target, start + i as u64 * 8, 8);
    }
}

impl Probe {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let files = d2r_assets::gamefiles::require();
        let model = read_glass_env_model(LANTERN, &files.read(LANTERN).unwrap()).unwrap();
        assert!(model.withheld.is_empty());
        let mut groups = model.meshes.iter().flat_map(|m| &m.groups);
        let (g, paths) = groups.next().unwrap();
        assert!(groups.next().is_none());
        assert_eq!((g.vs_key(), g.ps_key()), (0, 0));
        assert_eq!(paths.iter().map(|m| m.0).collect::<Vec<_>>(), [10, 11, 12]);
        let textures: Vec<_> = paths
            .iter()
            .map(|(_, p)| (p.clone(), read_texture(&files.read(p).unwrap()).unwrap()))
            .collect();
        let upload = |tier| -> Images {
            upload_textures_at(device, queue, &textures, tier)
                .unwrap()
                .into_iter()
                .zip(paths.iter())
                .map(|((name, v), (slot, path))| {
                    assert_eq!(&name, path);
                    (*slot, v)
                })
                .collect()
        };
        let full = upload(TextureQuality::VeryHigh);
        let low = upload(TextureQuality::Low);
        let reference = full
            .iter()
            .zip(&low)
            .map(|((slot, f), (slot_l, l))| {
                assert_eq!(slot, slot_l);
                let (t, s) = (f.texture(), l.texture());
                assert_eq!(t.format(), s.format());
                assert_eq!(
                    s.format(),
                    if *slot == 10 {
                        TextureFormat::Bc3RgbaUnormSrgb
                    } else {
                        TextureFormat::Bc3RgbaUnorm
                    }
                );
                assert_eq!(
                    (t.width() >> 3, t.height() >> 3, t.mip_level_count() - 3),
                    (s.width(), s.height(), s.mip_level_count())
                );
                (
                    *slot,
                    t.create_view(&wgpu::TextureViewDescriptor {
                        format: Some(s.format()),
                        base_mip_level: 3,
                        mip_level_count: Some(s.mip_level_count()),
                        ..Default::default()
                    }),
                )
            })
            .collect();
        // An independent physical Low allocation. Skip the tier selector and
        // concatenated upload. Write each retained BC3 level directly from
        // the installed file, including the final sub-block logical sizes.
        let raw_tail = low
            .iter()
            .zip(&textures)
            .map(|((slot, view), (_, original))| {
                let t = view.texture();
                let raw = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("lantern BC3 mip tail"),
                    size: t.size(),
                    mip_level_count: t.mip_level_count(),
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: t.format(),
                    usage: Usage::TEXTURE_BINDING | Usage::COPY_DST,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                });
                for (i, mip) in original.mips[3..].iter().enumerate() {
                    let columns = mip.width.div_ceil(4);
                    let rows = mip.height.div_ceil(4);
                    assert_eq!(mip.bytes.len(), (columns * rows * 16) as usize);
                    let mut dst = raw.as_image_copy();
                    dst.mip_level = i as u32;
                    queue.write_texture(
                        dst,
                        &mip.bytes,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(columns * 16),
                            rows_per_image: Some(rows),
                        },
                        wgpu::Extent3d {
                            width: columns * 4,
                            height: rows * 4,
                            depth_or_array_layers: 1,
                        },
                    );
                }
                (*slot, raw.create_view(&Default::default()))
            })
            .collect();
        Self {
            maps: [full, low, reference, raw_tail],
            samples: None,
        }
    }

    pub(super) fn capture(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        hdr: &wgpu::Texture,
        depth: &wgpu::Texture,
        pass: &mut GlassPass,
        mut env: Vec<GlassDraw>,
    ) {
        // GlassPass drains object draws in addition to the supplied environment list.
        drop(glass::take_frame());
        env.retain(|d| d.material.label.split_whitespace().next() == Some(LANTERN));
        let first = env.first().expect("no street lanterns staged");
        assert!(
            env.iter()
                .all(|d| Arc::ptr_eq(&d.material, &first.material))
        );
        assert_eq!((first.material.vs_key, first.material.ps_key), (0, 0));
        // Far-away derivatives can pick the same source levels at both tiers.
        // Require the real scene draw to bind the expected resident images too.
        let expected = match TextureQuality::startup() {
            TextureQuality::VeryHigh => &self.maps[0],
            TextureQuality::Low => &self.maps[1],
            _ => panic!("Use VeryHigh or Low to compare the live draw"),
        };
        assert_eq!(first.material.images.len(), expected.len());
        for ((slot, actual), (key, wanted)) in first.material.images.iter().zip(expected) {
            let (a, b) = (actual.texture(), wanted.texture());
            assert_eq!(slot, key);
            assert_eq!(a.format(), b.format());
            assert_eq!(a.size(), b.size());
            assert_eq!(a.mip_level_count(), b.mip_level_count());
        }
        assert_eq!(hdr.size(), depth.size());
        assert_eq!((hdr.width(), hdr.height()), (WIDTH as u32, HEIGHT as u32));
        assert!(matches!(depth.format(), TextureFormat::Depth32Float | TextureFormat::Depth32FloatStencil8));
        let rgb_bytes = match hdr.format() {
            TextureFormat::Rg11b10Ufloat => 4,
            TextureFormat::Rgba16Float => 8,
            f => panic!("unexpected HDR format {f:?}"),
        };
        let scratch = |format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("isolated lantern replay"),
                size: hdr.size(),
                format,
                dimension: wgpu::TextureDimension::D2,
                usage: Usage::RENDER_ATTACHMENT
                    | Usage::COPY_DST
                    | Usage::COPY_SRC
                    | Usage::TEXTURE_BINDING,
                sample_count: 1,
                mip_level_count: 1,
                texture_binding_view_dimension: None,
                view_formats: &[],
            })
        };
        let color = scratch(hdr.format());
        let z = scratch(depth.format());
        let color_v = color.create_view(&Default::default());
        let z_v = z.create_view(&Default::default());
        let stride = PIXELS * (rgb_bytes + 4);
        let bias_start = (stride * PASSES) as u64;
        let stats_start = bias_start + env.len() as u64 * 8;
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lantern pixels and sampled bias inputs"),
            size: stats_start + (3 * MIP_BYTES) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        read_bias(device, encoder, &env, &read, bias_start);
        compare_maps(device, encoder, &self.maps, &read, stats_start);
        for i in 0..PASSES {
            for (prev, dst) in [(hdr, &color), (depth, &z)] {
                encoder.copy_texture_to_texture(
                    prev.as_image_copy(),
                    dst.as_image_copy(),
                    prev.size(),
                );
            }
            if i != 0 {
                let m = &first.material;
                let material = if i == 1 {
                    m.clone()
                } else {
                    Arc::new(GlassMaterialGpu {
                        vs_key: m.vs_key,
                        ps_key: m.ps_key,
                        cb4: m.cb4.clone(),
                        images: self.maps[i - 2].clone(),
                        label: m.label.clone(),
                    })
                };
                let draws = env.iter().map(|d| replay(d, &material)).collect();
                let n = pass
                    .encode(device, encoder, &color, &color_v, &z_v, draws)
                    .unwrap();
                assert_eq!(n, env.len(), "missing or extra lantern draws");
            }
            for (src, bpp, offset) in [(&color, rgb_bytes, 0), (&z, 4, PIXELS * rgb_bytes)] {
                let mut copy = src.as_image_copy();
                if matches!(src.format(), TextureFormat::Depth32Float | TextureFormat::Depth32FloatStencil8) {
                    copy.aspect = wgpu::TextureAspect::DepthOnly;
                }
                encoder.copy_texture_to_buffer(
                    copy,
                    wgpu::TexelCopyBufferInfo {
                        buffer: &read,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: (stride * i + offset) as u64,
                            bytes_per_row: Some((WIDTH * bpp) as u32),
                            rows_per_image: Some(HEIGHT as u32),
                        },
                    },
                    src.size(),
                );
            }
        }
        self.samples = Some(Samples {
            read,
            rgb_bytes,
            draws: env.len(),
        });
    }

    pub(crate) fn check(self, device: &wgpu::Device, distance: f32) {
        let Samples {
            read,
            rgb_bytes,
            draws,
        } = self.samples.expect("glass pass unavailable");
        read.slice(..)
            .map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .unwrap();
        let data = read.slice(..).get_mapped_range().unwrap();
        let stride = PIXELS * (rgb_bytes + 4);
        let (frames, trailing) = data.split_at(stride * PASSES);
        let (biases, stats) = trailing.split_at(draws * 8);
        let mut texel_mismatch = 0;
        let mut gradient_delta = 0;
        let anisotropic = crate::map_environment::original_sampler_table(std::path::Path::new(""))
            .unwrap()
            .iter()
            .find(|s| s.register == 0)
            .unwrap()
            .filter
            == 0x55;
        for ((slot, image), levels) in self.maps[1].iter().zip(stats.chunks_exact(MIP_BYTES)) {
            let t = image.texture();
            for (level, counts) in levels
                .chunks_exact(8 * 4)
                .take(t.mip_level_count() as usize)
                .enumerate()
            {
                let [total, low, tail, lod, mag, aniso, raw_mag, raw_aniso] =
                    std::array::from_fn(|i| {
                        u32::from_le_bytes(counts[i * 4..i * 4 + 4].try_into().unwrap())
                    });
                assert_eq!(
                    total,
                    (t.width() >> level).max(1) * (t.height() >> level).max(1)
                );
                texel_mismatch += low + tail;
                assert_eq!(
                    (raw_mag, raw_aniso),
                    (0, 0),
                    "independent BC3 upload, t{slot} mip {level}"
                );
                assert_eq!(lod, 0, "explicit LOD, t{slot} mip {level}");
                gradient_delta += mag + aniso;
                println!(
                    "GLASS_LANTERN_MIP t{slot} {:?} mip={level} count={total} low_load={low} view_load={tail} level_delta={lod} mag_delta={mag} aniso_delta={aniso}",
                    t.format()
                );
            }
        }
        let mut unique = std::collections::BTreeSet::new();
        for row in biases.chunks_exact(8) {
            let base = f32::from_le_bytes(row[..4].try_into().unwrap());
            let normal = base + f32::from_le_bytes(row[4..].try_into().unwrap());
            assert!(base.is_finite() && normal.is_finite());
            if unique.insert((base.to_bits(), normal.to_bits())) {
                println!("GLASS_LANTERN_BIAS distance={distance} t10_t12={base} t11={normal}");
            }
        }
        let [before, live, full, low, reference, raw] = std::array::from_fn(|i| {
            frames[i * stride..(i + 1) * stride].split_at(PIXELS * rgb_bytes)
        });
        let tier = TextureQuality::startup();
        let expected = match tier {
            TextureQuality::VeryHigh => full,
            TextureQuality::Low => low,
            _ => panic!("Use VeryHigh or Low to compare the live draw"),
        };
        assert!(
            [live, low, reference, raw].iter().all(|v| v.1 == full.1),
            "tier changed depth coverage"
        );
        let mut covered = 0;
        let mut changed = [0; 7];
        for i in 0..PIXELS {
            let at = i * rgb_bytes;
            let rgb = |p: &[u8]| {
                let mut bytes = [0u8; 6];
                let n = rgb_bytes.min(6);
                bytes[..n].copy_from_slice(&p[at..at + n]);
                bytes
            };
            let mask = before.1[i * 4..i * 4 + 4] != full.1[i * 4..i * 4 + 4];
            covered += usize::from(mask);
            for (counter, (a, b)) in changed.iter_mut().zip([
                (before, full),
                (before, low),
                (full, low),
                (low, reference),
                (live, expected),
                (low, raw),
                (full, reference),
            ]) {
                if rgb(a.0) != rgb(b.0) {
                    assert!(mask, "RGB changed outside depth mask at {i}");
                    *counter += 1;
                }
            }
        }
        let [
            full_pixels,
            low_pixels,
            delta,
            view_mismatch,
            live_mismatch,
            raw_mismatch,
            full_view_delta,
        ] = changed;
        println!(
            "GLASS_LANTERN tier={tier:?} distance={distance} draws={draws} coverage={covered} full_rgb={full_pixels} low_rgb={low_pixels} full_low_delta={delta} view_mismatch={view_mismatch} live_mismatch={live_mismatch} raw_mismatch={raw_mismatch} full_view_delta={full_view_delta} texel_mismatch={texel_mismatch}"
        );
        assert!(
            covered > 0 && full_pixels > 0 && low_pixels > 0,
            "no visible lantern evidence"
        );
        assert_eq!(
            live_mismatch, 0,
            "startup draw versus explicitly loaded tier"
        );
        assert_eq!(raw_mismatch, 0, "Low versus directly uploaded BC3 mip tail");
        assert_eq!(texel_mismatch, 0, "decoded texels versus original chain");
        // A nonzero-base view can produce different anisotropic footprints
        // near its first mip. Keep the same-size BC3 upload as the exact
        // reference for both sampler modes. Only distinguish the view when
        // an independent gradient probe demonstrates the difference.
        if !anisotropic {
            assert_eq!(gradient_delta, 0, "linear gradient samples");
        }
        if gradient_delta == 0 {
            assert_eq!(view_mismatch, 0, "Low upload versus mip 3 view");
        }
        drop(data);
        read.unmap();
    }
}
