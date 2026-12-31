//! Same physical original inputs, current measured domain, complete pixel stage.
use crate::{
    Result, need,
    terrain_prefix::{Inputs, block_on},
    terrain::{Fixture, hash},
};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use wgpu::util::DeviceExt;
pub const W: u32 = 1920;
pub const H: u32 = 1080;
pub const NAMES: [&str; 4] = [
    "hdr.rgba16f",
    "normal.rgba16f",
    "unwritten.rg32f",
    "depth.d32f",
];
pub const CLEAR_BITS: [u32; 4] = [1016527161, 1019770174, 1023259301, 1065353216];
pub const FORMATS: [wgpu::TextureFormat; 4] = [
    wgpu::TextureFormat::Rgba16Float,
    wgpu::TextureFormat::Rgba16Float,
    wgpu::TextureFormat::Rg32Float,
    wgpu::TextureFormat::Depth32Float,
];
pub struct Material {
    pub lights: BTreeMap<u32, wgpu::Buffer>,
    pub textures: BTreeMap<u32, wgpu::Texture>,
}
fn u(v: &serde_json::Value, k: &str) -> u32 {
    v[k].as_u64().expect("CPU validated image metadata") as u32
}
fn format(n: u32) -> Result<wgpu::TextureFormat> {
    Ok(match n {
        95 => wgpu::TextureFormat::Bc6hRgbUfloat,
        2 => wgpu::TextureFormat::Rgba32Float,
        10 => wgpu::TextureFormat::Rgba16Float,
        _ => return Err("Unsupported original texture format".into()),
    })
}
#[derive(Debug, Clone)]
pub struct MipCopy {
    pub slot: u32,
    pub mip: u32,
    pub layer: u32,
    pub width: u32,
    pub height: u32,
    pub rows: u32,
    pub row: u32,
    pub pitch: u32,
    pub source: std::ops::Range<usize>,
    pub audit: u64,
}
pub fn mip_copies(f: &Fixture) -> Result<(Vec<MipCopy>, u64)> {
    let mut copies = vec![];
    let mut end = 0u64;
    for image in f.ledger["images"].as_array().ok_or("Missing images")? {
        let slot = u(image, "slot");
        let mips = u(image, "mips");
        let compressed = u(image, "DXGI_format") == 95;
        for sub in image["subresources"].as_array().ok_or("Missing mips")? {
            let s = u(sub, "subresource");
            let mip = s % mips;
            let layer = s / mips;
            let width = (u(image, "width") >> mip).max(1);
            let height = (u(image, "height") >> mip).max(1);
            let block = if compressed { 4 } else { 1 };
            let bytes = if u(image, "DXGI_format") == 10 { 8 } else { 16 };
            let row = width.div_ceil(block) * bytes;
            let rows = height.div_ceil(block);
            let pitch = row.div_ceil(256) * 256;
            let start = sub["offset"].as_u64().ok_or("Mip offset")? as usize;
            let size = sub["bytes"].as_u64().ok_or("Mip size")? as usize;
            need(
                size == row as usize * rows as usize,
                "Exact native block/float mip extent",
            )?;
            end = end.div_ceil(512) * 512;
            copies.push(MipCopy {
                slot,
                mip,
                layer,
                width,
                height,
                rows,
                row,
                pitch,
                source: start..start + size,
                audit: end,
            });
            end += pitch as u64 * rows as u64;
        }
    }
    need(copies.len() == 59, "All59 source image mip/layer payloads")?;
    Ok((copies, end))
}
pub fn cpu_validate(f: &Fixture) -> Result<serde_json::Value> {
    let (copies, audit_bytes) = mip_copies(f)?;
    let payload: usize = copies.iter().map(|c| c.source.len()).sum();
    need(payload == 212992160, "Exact203.125MiB source image payload")?;
    let actual = |slot| copies.iter().filter(|c| c.slot == slot).count();
    need(
        [actual(34), actual(35), actual(36), actual(37)] == [54, 2, 2, 1],
        "Exact complete source views",
    )?;
    let source = f
        .files
        .iter()
        .find(|(p, _)| p.ends_with("source_bank45.h"))
        .ok_or("Source pass header absent")?
        .1;
    need(
        hash(source) == "21007827dddb55b6876967ba355139956ce450442caafe9032451e0f3a0b789f",
        "Exact authored native pass contract",
    )?;
    let logical = payload as u64
        + audit_bytes // Peak pending write_texture staging retained until submit.
        + audit_bytes
        + 218284 * 2
        + 4 * (W as u64 * H as u64 * 8) * 2
        + 8 * 1024 * 1024;
    need(logical <= 768 * 1024 * 1024, "Full logical resource budget")?;
    Ok(
        serde_json::json!({"device_created":false,"image_payload_bytes":payload,"image_mips":59,"GPU_texture_audit_padded_bytes":audit_bytes,"pending_texture_upload_staging_allowance_bytes":audit_bytes,"wgpu_logical_upper_bound":logical,"wgpu_cap":768*1024*1024,"native_committed_cap":256*1024*1024,"raw_CBs_full_bytes":1536,"native_source_bindings":"SourceBank45 root30, tables2x64, samplers8 diagnostic","PS_has_outputs_0_1_only":true,"unwritten_MRT2_velocity_claim":false,"fragment_program_key":f.fragment["identity"]["key"]}),
    )
}
fn map(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: wgpu::CommandEncoder,
    buffer: &wgpu::Buffer,
) -> Result<Vec<u8>> {
    let submission = queue
        .submit([encoder.finish()])
        .ok_or("terrain readback submission failed")?;
    let (tx, rx) = std::sync::mpsc::channel();
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(30)),
    })?;
    rx.recv_timeout(Duration::from_secs(2))??;
    let result = buffer.slice(..).get_mapped_range()?.to_vec();
    buffer.unmap();
    Ok(result)
}
pub fn execute(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    inputs: &Inputs,
    domains: &wgpu::Buffer,
    draw: &wgpu::Buffer,
    f: &Fixture,
    output: &Path,
    info: &wgpu::AdapterInfo,
    errors: &Arc<Mutex<Vec<String>>>,
) -> Result<()> {
    let (copies, audit_bytes) = mip_copies(f)?;
    // Explicit resource bound includes both audit buffers and both output paths'
    // wgpu texture/readback owners. Native committed allocations have their own cap.
    let source_textures: u64 = copies.iter().map(|c| c.source.len() as u64).sum();
    let logical = source_textures
        + audit_bytes // One padded copy of every pending mip upload.
        + audit_bytes
        + 218284 * 2
        + 4 * (W as u64 * H as u64 * 8) * 2
        + 8 * 1024 * 1024;
    need(
        source_textures == 212992160 && logical <= 768 * 1024 * 1024,
        "Terrain-specific768MiB logical resource bound",
    )?;
    let mut material = Material {
        lights: BTreeMap::new(),
        textures: BTreeMap::new(),
    };
    for (slot, bytes) in &f.lights {
        material.lights.insert(
            *slot,
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Exact final source light view"),
                contents: bytes,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            }),
        );
    }
    for image in f.ledger["images"].as_array().unwrap() {
        let slot = u(image, "slot");
        let fmt = format(u(image, "DXGI_format"))?;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(&format!("Original t{slot} all raw mip/layer bytes")),
            size: wgpu::Extent3d {
                width: u(image, "width"),
                height: u(image, "height"),
                depth_or_array_layers: u(image, "layers"),
            },
            mip_level_count: u(image, "mips"),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: fmt,
            usage: wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        for c in copies.iter().filter(|c| c.slot == slot) {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: c.mip,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: c.layer,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &f.packet[c.source.clone()],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(c.row),
                    rows_per_image: Some(c.rows),
                },
                wgpu::Extent3d {
                    width: c.width.max(if c.slot == 34 { 4 } else { 1 }),
                    height: c.height.max(if c.slot == 34 { 4 } else { 1 }),
                    depth_or_array_layers: 1,
                },
            );
        }
        material.textures.insert(slot, texture);
    }
    let audit = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("All59 native-format mip readbacks"),
        size: audit_bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let lights_audit = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Original real light byte audit"),
        size: 1192,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    for c in &copies {
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &material.textures[&c.slot],
                mip_level: c.mip,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: c.layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &audit,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: c.audit,
                    bytes_per_row: Some(c.pitch),
                    rows_per_image: Some(c.rows),
                },
            },
            wgpu::Extent3d {
                width: c.width.max(if c.slot == 34 { 4 } else { 1 }),
                height: c.height.max(if c.slot == 34 { 4 } else { 1 }),
                depth_or_array_layers: 1,
            },
        );
    }
    let mut at = 0;
    let mut light_offsets = vec![];
    for (slot, b) in &material.lights {
        let size = f.lights[slot].len() as u64;
        light_offsets.push((*slot, at, size));
        encoder.copy_buffer_to_buffer(b, 0, &lights_audit, at, size);
        at = (at + size).div_ceil(8) * 8;
    }
    // Light padding is an audit-buffer detail, never part of a source view.
    // Canonical compute may have narrowed the geometry read union; restore the
    // IA bits before the new native tessellated draw as well as audit COPY_SRC.
    let buffers = std::iter::once(wgpu::BufferTransition {
        buffer: &inputs.vertices,
        state: wgpu::BufferUses::VERTEX | wgpu::BufferUses::STORAGE_READ_ONLY,
    })
    .chain(std::iter::once(wgpu::BufferTransition {
        buffer: &inputs.indices,
        state: wgpu::BufferUses::INDEX | wgpu::BufferUses::STORAGE_READ_ONLY,
    }))
    .chain(inputs.constants.iter().map(|b| wgpu::BufferTransition {
        buffer: b,
        state: wgpu::BufferUses::UNIFORM,
    }))
    .chain(material.lights.values().map(|b| wgpu::BufferTransition {
        buffer: b,
        state: wgpu::BufferUses::STORAGE_READ_ONLY,
    }));
    encoder.transition_resources(
        buffers,
        material.textures.values().map(|t| wgpu::TextureTransition {
            texture: t,
            selector: None,
            state: wgpu::TextureUses::RESOURCE,
        }),
    );
    let audited = map(device, queue, encoder, &audit)?;
    let mut raw = Vec::with_capacity(source_textures as usize);
    let mut rows = vec![];
    let mut all_exact = true;
    for c in &copies {
        let start = raw.len();
        for row in 0..c.rows {
            let at = (c.audit + row as u64 * c.pitch as u64) as usize;
            raw.extend_from_slice(&audited[at..at + c.row as usize]);
        }
        let bytes = &raw[start..];
        let exact = bytes == &f.packet[c.source.clone()];
        all_exact &= exact;
        rows.push(serde_json::json!({"slot":c.slot,"mip":c.mip,"layer":c.layer,"raw_offset":start,"bytes":bytes.len(),"source_sha256":hash(&f.packet[c.source.clone()]),"GPU_sha256":hash(bytes),"byte_exact":exact}));
    }
    std::fs::write(output.join("all59-texture-mips.gpu.bin"), &raw)?;
    // The previous queue wait completes both audits; map the second without work.
    let light_bytes = map(
        device,
        queue,
        device.create_command_encoder(&Default::default()),
        &lights_audit,
    )?;
    std::fs::write(output.join("real-light-inputs.gpu.bin"), &light_bytes)?;
    let mut light_rows = vec![];
    for (slot, at, size) in light_offsets {
        let actual = &light_bytes[at as usize..(at + size) as usize];
        let exact = actual == f.lights[&slot].as_ref();
        all_exact &= exact;
        light_rows.push(serde_json::json!({"slot":slot,"audit_offset":at,"source_bytes":size,"byte_exact":exact,"GPU_sha256":hash(actual)}));
    }
    crate::write_receipt(
        &output.join("full-source-upload-audit.json"),
        &serde_json::json!({"source_texture_bytes":source_textures,"pending_texture_upload_staging_allowance_bytes":audit_bytes,"mip_count":copies.len(),"mips":rows,"lights":light_rows,"byte_exact_all":all_exact,"tracked_read_states_restored_in_same_encoder":true,"wgpu_logical_upper_bound":logical,"wgpu_cap":768*1024*1024,"CPU_packet_bytes":f.packet.len(),"driver_heap_overhead_excluded":true}),
    )?;
    need(
        all_exact,
        "Original full shader inputs changed during upload; preserve audit",
    )?;
    need(
        errors.lock().unwrap().is_empty(),
        "wgpu source upload validation failure",
    )?;
    crate::terrain_full_native::execute(device, queue, inputs, &material, f, output)?;
    raster(device, queue, inputs, &material, domains, draw, f, output)?;
    let result = crate::terrain_full_compare::compare(output)?;
    let diagnostics = errors.lock().unwrap().clone();
    let validation = crate::terrain_full_native::validation(device)?;
    crate::write_receipt(&output.join("all-D3D12-validation.json"), &validation)?;
    crate::write_receipt(
        &output.join("full-comparison.json"),
        &serde_json::json!({"same_process_device_queue_and_original_input_allocations":true,"device":info.name,"driver":info.driver,"driver_info":info.driver_info,"backend":format!("{:?}",info.backend),"result":result,"wgpu_errors":diagnostics,"original_PS_executed":true,"raster_executed":true,"original_game_sampler_table_recovered":false,"host_sampler_and_pass_qualification":"SourceBank45 diagnostic adapters, exact matched authored state","Bevy_asset_prepare_tested":false,"unwritten_MRT2_velocity_proof":false,"named_fixture_device_domain_only":true,"no_tolerance_or_input_tuning":true}),
    )?;
    need(
        diagnostics.is_empty()
            && validation["errors"] == 0
            && result["byte_exact_meaningful_finite_gate"] == true,
        "Original full terrain / WGSL comparison failed; preserve all raw output, no tuning/retry",
    )
}
fn entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    ty: wgpu::BindingType,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    }
}
fn buffer_ty(uniform: bool, min: u64) -> wgpu::BindingType {
    wgpu::BindingType::Buffer {
        ty: if uniform {
            wgpu::BufferBindingType::Uniform
        } else {
            wgpu::BufferBindingType::Storage { read_only: true }
        },
        has_dynamic_offset: false,
        min_binding_size: std::num::NonZeroU64::new(min),
    }
}
fn raster(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    inputs: &Inputs,
    m: &Material,
    domains: &wgpu::Buffer,
    draw: &wgpu::Buffer,
    f: &Fixture,
    output: &Path,
) -> Result<()> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let vs = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Canonical original402 vertex projection unchanged"),
        source: wgpu::ShaderSource::Wgsl(f.vertex.wgsl.clone().into()),
    });
    let ps = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Immutable admitted original Terrain40 pixel projection"),
        source: wgpu::ShaderSource::Wgsl(f.fragment_wgsl.clone().into()),
    });
    let v = wgpu::ShaderStages::VERTEX;
    let p = wgpu::ShaderStages::FRAGMENT;
    let l0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Exact VS source CBs"),
        entries: &[
            entry(0, v, buffer_ty(true, 1536)),
            entry(3, v, buffer_ty(true, 1536)),
        ],
    });
    let mut e1 = vec![];
    for b in [0, 1, 2, 3, 6, 10] {
        e1.push(entry(b, p, buffer_ty(true, 1536)));
    }
    for (b, size) in [(36, 4), (37, 1024), (40, 160)] {
        e1.push(entry(b, p, buffer_ty(false, size)));
    }
    for (b, dim) in [
        (66, wgpu::TextureViewDimension::Cube),
        (67, wgpu::TextureViewDimension::D2),
        (68, wgpu::TextureViewDimension::D2),
        (69, wgpu::TextureViewDimension::D2),
    ] {
        e1.push(entry(
            b,
            p,
            wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: dim,
                multisampled: false,
            },
        ));
    }
    for b in [128, 129] {
        e1.push(entry(
            b,
            p,
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        ));
    }
    let l1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Exact used original PS resource ABI"),
        entries: &e1,
    });
    let l2 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Same physical raw28/wholeIB and measured domain"),
        entries: &[
            entry(0, v, buffer_ty(false, 151900)),
            entry(1, v, buffer_ty(false, 22188)),
            entry(2, v, buffer_ty(false, 66564)),
            entry(3, v, buffer_ty(true, 32)),
        ],
    });
    let groups0 = [
        wgpu::BindGroupEntry {
            binding: 0,
            resource: inputs.constants[0].as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 3,
            resource: inputs.constants[3].as_entire_binding(),
        },
    ];
    let g0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &l0,
        entries: &groups0,
    });
    let mut views = BTreeMap::new();
    for (slot, t) in &m.textures {
        views.insert(
            *slot,
            t.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(if *slot == 34 {
                    wgpu::TextureViewDimension::Cube
                } else {
                    wgpu::TextureViewDimension::D2
                }),
                ..Default::default()
            }),
        );
    }
    let samplers: Vec<_> = (0..2)
        .map(|s| {
            let a = if s == 0 {
                wgpu::AddressMode::Repeat
            } else {
                wgpu::AddressMode::ClampToEdge
            };
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("SourceBank45 diagnostic sampler, no native-game recovery"),
                address_mode_u: a,
                address_mode_v: a,
                address_mode_w: a,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                lod_min_clamp: 0.,
                lod_max_clamp: f32::MAX,
                ..Default::default()
            })
        })
        .collect();
    let mut b1 = vec![];
    for b in [0, 1, 2, 3, 6, 10] {
        b1.push(wgpu::BindGroupEntry {
            binding: b,
            resource: inputs.constants[(14 + b) as usize].as_entire_binding(),
        });
    }
    for (slot, b) in [(4, 36), (5, 37), (8, 40)] {
        b1.push(wgpu::BindGroupEntry {
            binding: b,
            resource: m.lights[&slot].as_entire_binding(),
        });
    }
    for (slot, b) in [(34, 66), (35, 67), (36, 68), (37, 69)] {
        b1.push(wgpu::BindGroupEntry {
            binding: b,
            resource: wgpu::BindingResource::TextureView(&views[&slot]),
        });
    }
    for i in 0..2 {
        b1.push(wgpu::BindGroupEntry {
            binding: 128 + i as u32,
            resource: wgpu::BindingResource::Sampler(&samplers[i]),
        });
    }
    let g1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &l1,
        entries: &b1,
    });
    let g2 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &l2,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: inputs.vertices.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: inputs.indices.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: domains.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: draw.as_entire_binding(),
            },
        ],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&l0), Some(&l1), Some(&l2)],
        immediate_size: 0,
    });
    let targets: Vec<_> = FORMATS[..3]
        .iter()
        .map(|f| {
            Some(wgpu::ColorTargetState {
                format: *f,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })
        })
        .collect();
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Matched SourceBank45 diagnostic raster state"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &vs,
            entry_point: None,
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Cw,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &ps,
            entry_point: None,
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    });
    if let Some(e) = block_on(scope.pop()) {
        return Err(format!("Full canonical raster pipeline invalid: {e}").into());
    }
    let textures: Vec<_> = FORMATS
        .iter()
        .map(|f| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Independent portable full attachment"),
                size: wgpu::Extent3d {
                    width: W,
                    height: H,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: *f,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                texture_binding_view_dimension: None,
                view_formats: &[],
            })
        })
        .collect();
    let views: Vec<_> = textures
        .iter()
        .map(|t| t.create_view(&Default::default()))
        .collect();
    let mut encoder = device.create_command_encoder(&Default::default());
    let color = wgpu::Color {
        r: f32::from_bits(CLEAR_BITS[0]) as f64,
        g: f32::from_bits(CLEAR_BITS[1]) as f64,
        b: f32::from_bits(CLEAR_BITS[2]) as f64,
        a: 1.,
    };
    let attachments: Vec<_> = (0..3)
        .map(|i| {
            Some(wgpu::RenderPassColorAttachment {
                view: &views[i],
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(if i == 0 {
                        color
                    } else {
                        wgpu::Color::TRANSPARENT
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })
        })
        .collect();
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Full original material portable projection"),
            color_attachments: &attachments,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &views[3],
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &g0, &[]);
        pass.set_bind_group(1, &g1, &[]);
        pass.set_bind_group(2, &g2, &[]);
        pass.draw(0..5547, 0..1);
    }
    // Row strides at native1080 are already256-aligned for every attachment.
    let mut readbacks = vec![];
    for i in 0..4 {
        let bpp = if i == 3 { 4 } else { 8 };
        let size = W as u64 * H as u64 * bpp;
        let b = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(NAMES[i]),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &textures[i],
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: if i == 3 {
                    wgpu::TextureAspect::DepthOnly
                } else {
                    wgpu::TextureAspect::All
                },
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &b,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(W * bpp as u32),
                    rows_per_image: Some(H),
                },
            },
            wgpu::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
        readbacks.push(b);
    }
    let path = output.join("canonical-wgsl");
    crate::new_output(&path)?;
    let mut pending = Some(encoder);
    for (i, b) in readbacks.iter().enumerate() {
        let e = pending
            .take()
            .unwrap_or_else(|| device.create_command_encoder(&Default::default()));
        let bytes = map(device, queue, e, b)?;
        std::fs::write(path.join(NAMES[i]), bytes)?;
    }
    Ok(())
}
