//! Adapted from d2r-render/source_pass.rs at 14b1cfae (SHA256 a285d30fda39ef2d4ad19da81eb65316864b4aa08b943fd9bb5decf98faf0f44).
//! One allocation of source09 inputs, shared by WGSL and original DXBC on DX12.
//! This component comparison is not a particle VM or a production material path.
use crate::{Result, need};
use d2r_shader::{cache::CacheIdentity, link::LinkedShaderPair};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use wgpu::util::DeviceExt;
const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const TARGET_BYTES: u64 = WIDTH as u64 * HEIGHT as u64 * 8;
const FIXTURE_SHA: &str = "dd25e387e673ebe6a9b18fee9e33a94e4e62073ea3d2122b406567ccf7b570dc";
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn invalid(error: impl std::fmt::Display) -> crate::Error {
    error.to_string().into()
}
fn read(path: &Path) -> Result<Vec<u8>> {
    let n = std::fs::metadata(path)?.len();
    need(n > 0 && n <= 64 * 1024 * 1024, "Fixture input length bound")?;
    Ok(std::fs::read(path)?)
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Input {
    name: String,
    bytes: usize,
    sha256: String,
}
/// Rendering consumes owned WGSL plus an explicit provider receipt. A new
/// converter never needs to impersonate the retained legacy cache identity.
#[derive(Clone)]
pub(crate) struct PairedPrograms {
    pub key: String,
    pub vertex_wgsl: String,
    pub fragment_wgsl: String,
    pub vertex_wgsl_sha256: String,
    pub fragment_wgsl_sha256: String,
    pub vertex_entry: String,
    pub fragment_entry: String,
    pub provider: serde_json::Value,
}
fn legacy_programs(
    data: &BTreeMap<String, Vec<u8>>,
    pair_path: &Path,
) -> Result<(PairedPrograms, String)> {
    let pair_bytes = read(pair_path)?;
    let pair: LinkedShaderPair = serde_json::from_slice(&pair_bytes)?;
    need(
        pair.identity.key()? == pair.key
            && hash(pair.vertex_wgsl.as_bytes()) == pair.vertex_wgsl_sha256
            && hash(pair.fragment_wgsl.as_bytes()) == pair.fragment_wgsl_sha256,
        "Paired shader cache/hash identity mismatch",
    )?;
    need(
        pair.cpu_validated
            && pair.executable_instructions_unchanged
            && pair.consumed_varyings == 11
            && pair.identity.topology == "triangle-list",
        "Paired source shader contract mismatch",
    )?;
    let stage_receipt: serde_json::Value = serde_json::from_slice(&read(
        &pair_path
            .parent()
            .ok_or_else(|| invalid("Pair directory missing"))?
            .join("receipt.json"),
    )?)?;
    for (i, name, expected_key) in [
        (0, "original-vs.dxbc", &pair.identity.vertex_stage_key),
        (1, "original-ps.dxbc", &pair.identity.fragment_stage_key),
    ] {
        let identity: CacheIdentity =
            serde_json::from_value(stage_receipt["stages"][i]["cache_identity"].clone())?;
        need(
            identity.key()? == *expected_key && identity.original_dxbc_sha256 == hash(&data[name]),
            "Original shader pair provenance mismatch",
        )?;
    }
    for source in [&pair.vertex_wgsl, &pair.fragment_wgsl] {
        let module = naga::front::wgsl::parse_str(source).map_err(invalid)?;
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .map_err(invalid)?;
    }
    let programs = PairedPrograms {
        key: pair.key,
        vertex_wgsl: pair.vertex_wgsl,
        fragment_wgsl: pair.fragment_wgsl,
        vertex_wgsl_sha256: pair.vertex_wgsl_sha256,
        fragment_wgsl_sha256: pair.fragment_wgsl_sha256,
        vertex_entry: "main".into(),
        fragment_entry: "main".into(),
        provider: serde_json::json!({"schema":"oracle45-retained-legacy-pair-v1","converter":"retained-vkd3d-reference","identity":pair.identity}),
    };
    Ok((programs, hash(&pair_bytes)))
}
pub struct Fixture {
    manifest: serde_json::Value,
    data: BTreeMap<String, Vec<u8>>,
    inputs: Vec<Input>,
    pair: PairedPrograms,
    pair_sha: String,
    oracle: serde_json::Value,
}
impl Fixture {
    fn logical_gpu_bytes(&self) -> u64 {
        let buffers: [&str; 8] = [
            "vertices76.bin",
            "indices32.bin",
            "particle-stream512.bin",
            "vs-b3.bin",
            "vs-b4.bin",
            "vs-b10.bin",
            "ps-b4.bin",
            "ps-b10.bin",
        ];
        let textures: u64 = self.manifest["textures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["width"].as_u64().unwrap() * t["height"].as_u64().unwrap() * 4)
            .sum();
        buffers
            .iter()
            .map(|n| self.data[*n].len() as u64)
            .sum::<u64>()
            + 16
            + textures
            + TARGET_BYTES * 4
            + WIDTH as u64 * HEIGHT as u64 * 4
    }
    pub fn load(dir: &Path, pair_path: &Path, oracle_dir: &Path) -> Result<Self> {
        Self::load_with_programs(dir, oracle_dir, |data| legacy_programs(data, pair_path))
    }
    pub(crate) fn load_with_programs(
        dir: &Path,
        oracle_dir: &Path,
        prepare: impl FnOnce(&BTreeMap<String, Vec<u8>>) -> Result<(PairedPrograms, String)>,
    ) -> Result<Self> {
        let bytes = read(&dir.join("fixture.json"))?;
        need(
            hash(&bytes) == FIXTURE_SHA,
            "Only reviewed immutable source08/fixture02 manifest accepted",
        )?;
        let manifest: serde_json::Value = serde_json::from_slice(&bytes)?;
        need(
            manifest["vertices"] == 209
                && manifest["indices"] == 1116
                && manifest["stride"] == 76
                && manifest["source_frame"] == 15,
            "Source fixture geometry/profile mismatch",
        )?;
        let mut data = BTreeMap::new();
        for value in manifest["outputs"]
            .as_array()
            .ok_or_else(|| invalid("Fixture outputs absent"))?
        {
            let record: Input = serde_json::from_value(value.clone())?;
            need(
                Path::new(&record.name).file_name().and_then(|s| s.to_str())
                    == Some(record.name.as_str()),
                "Unsafe fixture basename",
            )?;
            let bytes = read(&dir.join(&record.name))?;
            need(
                bytes.len() == record.bytes && hash(&bytes) == record.sha256,
                "Source fixture payload identity mismatch",
            )?;
            need(
                data.insert(record.name, bytes).is_none(),
                "Duplicate fixture input",
            )?;
        }
        need(data.len() == 21, "Exactly21 source payloads required")?;
        need(
            data["vertices76.bin"].len() == 209 * 76
                && data["indices32.bin"].len() == 1116 * 4
                && data["particle-stream512.bin"].len() == 512,
            "Source buffer bounds",
        )?;
        for index in data["indices32.bin"].chunks_exact(4) {
            need(
                u32::from_le_bytes(index.try_into().unwrap()) < 209,
                "Fixture index outside original vertex buffer",
            )?;
        }
        for (name, offset, length) in [
            ("vs-b3.bin", 0, 272),
            ("vs-b4.bin", 512, 288),
            ("vs-b10.bin", 1024, 16),
            ("ps-b4.bin", 1280, 112),
            ("ps-b10.bin", 1536, 224),
        ] {
            need(
                data[name].len() == length
                    && data[name] == data["constants-bank2048.bin"][offset..offset + length],
                "Original constant slice mismatch",
            )?;
        }
        let inputs: Vec<_> = data
            .iter()
            .map(|(name, b)| Input {
                name: name.clone(),
                bytes: b.len(),
                sha256: hash(b),
            })
            .collect();
        let oracle: serde_json::Value =
            serde_json::from_slice(&read(&oracle_dir.join("receipt.json"))?)?;
        let expected: Vec<Input> = serde_json::from_value(oracle["inputs"].clone())?;
        need(
            inputs == expected
                && oracle["draws"] == 1
                && oracle["width"] == WIDTH
                && oracle["height"] == HEIGHT,
            "Oracle does not use the exact same21 original inputs/draw/extent",
        )?;
        for (name, sha) in [
            (
                "accum.rgba16f",
                "770060a92579319cb6ce639305a7b3f93f99be423e9b9eaeeb4baba245eed5d4",
            ),
            (
                "reveal.rgba16f",
                "e6152d25a5a25bff4fe32c04acf675c74f657561a746fc5830c751bce5856e07",
            ),
        ] {
            let bytes = read(&oracle_dir.join(name))?;
            need(
                bytes.len() as u64 == TARGET_BYTES && hash(&bytes) == sha,
                "Original D3D12 oracle HDR identity mismatch",
            )?;
        }
        let (pair, pair_sha) = prepare(&data)?;
        Ok(Self {
            manifest,
            data,
            inputs,
            pair,
            pair_sha,
            oracle,
        })
    }
    pub fn cpu_receipt(&self) -> serde_json::Value {
        serde_json::json!({"stage":"rust_source09_same_input_cpu_preflight","gpu_used":false,"fixture_manifest_sha256":FIXTURE_SHA,"inputs":self.inputs,"pair_key":self.pair.key,"program_provider":self.pair.provider,"pair_json_sha256":self.pair_sha,"vertex_wgsl_sha256":self.pair.vertex_wgsl_sha256,"fragment_wgsl_sha256":self.pair.fragment_wgsl_sha256,"source_first_instance":0,"host_base_uniform_bytes":16,"source_t4_bound_bytes":512,"vertex_stride":76,"indices":1116,"draws":1,"width":WIDTH,"height":HEIGHT,"targets":["Rgba16Float","Rgba16Float"],"logical_gpu_resource_bytes":self.logical_gpu_bytes(),"memory_qualification":"Exact requested buffer/texture bytes; excludes driver allocation granularity, shader/compiler/backend overhead.128MiB logical-resource bound enforced; not a measured VRAM cap.","gpu_equivalence":false,"original_vm_executed":false,"projection":self.oracle["projection"],"limitations":"One unchanged source09 component fixture, no live VM/trail/resolve/material adoption/Metal claim"})
    }
}
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    struct Wake(std::thread::Thread);
    impl std::task::Wake for Wake {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = std::task::Waker::from(Arc::new(Wake(std::thread::current())));
    let mut context = std::task::Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            std::task::Poll::Ready(value) => return value,
            std::task::Poll::Pending => std::thread::park_timeout(Duration::from_millis(10)),
        }
    }
}
fn summary(bytes: &[u8], target: usize) -> Result<serde_json::Value> {
    need(bytes.len() as u64 == TARGET_BYTES, "FP16 readback extent")?;
    let mut changed = 0;
    let mut nonfinite = 0;
    for pixel in bytes.chunks_exact(8) {
        let mut different = false;
        for lane in pixel.chunks_exact(2) {
            let value = u16::from_le_bytes(lane.try_into().unwrap());
            different |= value != if target == 0 { 0 } else { 0x3c00 };
            nonfinite += usize::from(value & 0x7c00 == 0x7c00);
        }
        changed += usize::from(different);
    }
    Ok(serde_json::json!({"non_clear_pixels":changed,"nonfinite_components":nonfinite}))
}
pub fn execute(f: &Fixture, output: &Path) -> Result<()> {
    need(
        f.logical_gpu_bytes() <= 128 * 1024 * 1024,
        "Source fixture logical GPU resource bound exceeded",
    )?;
    crate::new_output(output)?;
    crate::write_receipt(&output.join("cpu-preflight.json"), &f.cpu_receipt())?;
    let started = Instant::now();
    let result = execute_inner(f, output, started);
    if let Err(error) = &result {
        crate::write_receipt(
            &output.join("failure.json"),
            &serde_json::json!({"error":error.to_string(),"elapsed_seconds":started.elapsed().as_secs_f64(),"no_retry":true}),
        )?;
    }
    result
}
fn execute_inner(f: &Fixture, output: &Path, started: Instant) -> Result<()> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::DX12;
    descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
    descriptor.flags = wgpu::InstanceFlags::VALIDATION | wgpu::InstanceFlags::DEBUG;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .map_err(invalid)?;
    let info = adapter.get_info();
    need(!info.name.is_empty(), "Missing actual adapter identity")?;
    let features = adapter.get_texture_format_features(wgpu::TextureFormat::Rgba16Float);
    need(
        features
            .allowed_usages
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
            && features
                .flags
                .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE),
        "FP16 independent blend target unavailable",
    )?;
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("source09 finite exact-input component"),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .map_err(invalid)?;
    if f.pair.provider["schema"] == crate::iridia::CASE {
        crate::iridia::validate_device(&device, &info)?;
    }
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let latch = errors.clone();
    device.on_uncaptured_error(Arc::new(move |error| {
        let message = format!("{error}");
        eprintln!("WGPU_UNCAPTURED_ERROR: {message}");
        latch.lock().unwrap().push(message);
    }));
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let vertex = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("original paired VS"),
        source: wgpu::ShaderSource::Wgsl(f.pair.vertex_wgsl.clone().into()),
    });
    let fragment = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("original paired PS"),
        source: wgpu::ShaderSource::Wgsl(f.pair.fragment_wgsl.clone().into()),
    });
    let uniform = |binding, size, stage| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: stage,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: std::num::NonZeroU64::new(size),
        },
        count: None,
    };
    let vlayout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("original VS + explicit lowerings"),
        entries: &[
            uniform(3, 272, wgpu::ShaderStages::VERTEX),
            uniform(4, 288, wgpu::ShaderStages::VERTEX),
            uniform(10, 16, wgpu::ShaderStages::VERTEX),
            wgpu::BindGroupLayoutEntry {
                binding: 36,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(512),
                },
                count: None,
            },
            uniform(127, 16, wgpu::ShaderStages::VERTEX),
        ],
    });
    let mut pentries = vec![
        uniform(4, 112, wgpu::ShaderStages::FRAGMENT),
        uniform(10, 224, wgpu::ShaderStages::FRAGMENT),
    ];
    for slot in [10, 11, 12, 13, 17] {
        pentries.push(wgpu::BindGroupLayoutEntry {
            binding: 32 + slot,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
    }
    for slot in [5, 6, 7, 8, 10] {
        pentries.push(wgpu::BindGroupLayoutEntry {
            binding: 64 + slot,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        });
    }
    let playout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("original PS used source slices"),
        entries: &pentries,
    });
    let buffer = |name: &str, usage| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(name),
            contents: &f.data[name],
            usage,
        })
    };
    let vertices = buffer("vertices76.bin", wgpu::BufferUsages::VERTEX);
    let indices = buffer("indices32.bin", wgpu::BufferUsages::INDEX);
    let raw = buffer("particle-stream512.bin", wgpu::BufferUsages::STORAGE);
    let cb: Vec<_> = [
        "vs-b3.bin",
        "vs-b4.bin",
        "vs-b10.bin",
        "ps-b4.bin",
        "ps-b10.bin",
    ]
    .iter()
    .map(|name| buffer(name, wgpu::BufferUsages::UNIFORM))
    .collect();
    const FIRST_INSTANCE: u32 = 0;
    let draw_bytes = d2r_shader::draw::uniform_bytes(FIRST_INSTANCE);
    let draw_base = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("actual first_instance uniform"),
        contents: &draw_bytes,
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let vgroup = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("exact source VS views"),
        layout: &vlayout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 3,
                resource: cb[0].as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: cb[1].as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: cb[2].as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 36,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &raw,
                    offset: 0,
                    size: std::num::NonZeroU64::new(512),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 127,
                resource: draw_base.as_entire_binding(),
            },
        ],
    });
    let mut texture_views = BTreeMap::new();
    let mut textures = BTreeMap::new();
    for value in f.manifest["textures"].as_array().unwrap() {
        let slot = value["slot"].as_u64().unwrap() as u32;
        let width = value["width"].as_u64().unwrap() as u32;
        let height = value["height"].as_u64().unwrap() as u32;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("original single-mip UNORM view"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            &f.data[&format!("t{slot}-unorm-rgba8.bin")],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            texture.size(),
        );
        texture_views.insert(slot, texture.create_view(&Default::default()));
        textures.insert(slot, texture);
    }
    let mut samplers = BTreeMap::new();
    let sm = &f.manifest["samplers"];
    for slot in [5, 6, 7, 8, 10] {
        let i = sm["slots"]
            .as_array()
            .unwrap()
            .iter()
            .position(|v| v.as_u64() == Some(slot as u64))
            .ok_or_else(|| invalid("Original sampler slot missing"))?;
        let address = match sm["address_modes"][i].as_u64() {
            Some(1) => wgpu::AddressMode::Repeat,
            Some(3) => wgpu::AddressMode::ClampToEdge,
            _ => return Err(invalid("Unsupported original sampler mode")),
        };
        samplers.insert(
            slot,
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("original fixture sampler"),
                address_mode_u: address,
                address_mode_v: address,
                address_mode_w: address,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                lod_min_clamp: 0.,
                lod_max_clamp: 16.,
                anisotropy_clamp: 1,
                ..Default::default()
            }),
        );
    }
    let mut entries = vec![
        wgpu::BindGroupEntry {
            binding: 4,
            resource: cb[3].as_entire_binding(),
        },
        wgpu::BindGroupEntry {
            binding: 10,
            resource: cb[4].as_entire_binding(),
        },
    ];
    for slot in [10, 11, 12, 13, 17] {
        entries.push(wgpu::BindGroupEntry {
            binding: 32 + slot,
            resource: wgpu::BindingResource::TextureView(&texture_views[&slot]),
        });
    }
    for slot in [5, 6, 7, 8, 10] {
        entries.push(wgpu::BindGroupEntry {
            binding: 64 + slot,
            resource: wgpu::BindingResource::Sampler(&samplers[&slot]),
        });
    }
    let pgroup = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("exact source PS bindings"),
        layout: &playout,
        entries: &entries,
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("source pair pipeline"),
        bind_group_layouts: &[Some(&vlayout), Some(&playout)],
        immediate_size: 0,
    });
    let sum = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    let reveal = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    };
    let targets = [
        Some(wgpu::ColorTargetState {
            format: wgpu::TextureFormat::Rgba16Float,
            blend: Some(wgpu::BlendState {
                color: sum,
                alpha: sum,
            }),
            write_mask: wgpu::ColorWrites::ALL,
        }),
        Some(wgpu::ColorTargetState {
            format: wgpu::TextureFormat::Rgba16Float,
            blend: Some(wgpu::BlendState {
                color: reveal,
                alpha: reveal,
            }),
            write_mask: wgpu::ColorWrites::ALL,
        }),
    ];
    let attrs = wgpu::vertex_attr_array![0=>Float32x4,1=>Float32x3,2=>Float32x4,3=>Float32x2];
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("original source09 TriangleList pair"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &vertex,
            entry_point: Some(&f.pair.vertex_entry),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 76,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attrs,
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Cw,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &fragment,
            entry_point: Some(&f.pair.fragment_entry),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    });
    if let Some(error) = block_on(scope.pop()) {
        return Err(invalid(format!(
            "Shader/pipeline validation failed: {error}"
        )));
    }
    let tex = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("source09 native1080 attachment"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            texture_binding_view_dimension: None,
            view_formats: &[],
        })
    };
    let colors = [
        tex(
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        ),
        tex(
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        ),
    ];
    let views = [
        colors[0].create_view(&Default::default()),
        colors[1].create_view(&Default::default()),
    ];
    let depth = tex(
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth_view = depth.create_view(&Default::default());
    let readbacks: Vec<_> = (0..2)
        .map(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("FP16 exact row readback"),
                size: TARGET_BYTES,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        })
        .collect();
    let depth_readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("D32 exact row readback"),
        size: (WIDTH * HEIGHT * 4) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let attachments = [
            Some(wgpu::RenderPassColorAttachment {
                view: &views[0],
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            }),
            Some(wgpu::RenderPassColorAttachment {
                view: &views[1],
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Store,
                },
            }),
        ];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("one unchanged original draw"),
            color_attachments: &attachments,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &vgroup, &[]);
        pass.set_bind_group(1, &pgroup, &[]);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..1116, 0, FIRST_INSTANCE..FIRST_INSTANCE + 1);
    }
    for i in 0..2 {
        encoder.copy_texture_to_buffer(
            colors[i].as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readbacks[i],
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(WIDTH * 8),
                    rows_per_image: Some(HEIGHT),
                },
            },
            colors[i].size(),
        );
    }
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &depth,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::DepthOnly,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &depth_readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(WIDTH * 4),
                rows_per_image: Some(HEIGHT),
            },
        },
        depth.size(),
    );
    let submission = queue
        .submit([encoder.finish()])
        .ok_or("paired draw submission failed")?;
    let mut receivers = vec![];
    for readback in &readbacks {
        let (tx, rx) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        receivers.push(rx);
    }
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(30)),
        })
        .map_err(invalid)?;
    let mut outputs = vec![];
    let mut successful = true;
    for (i, rx) in receivers.into_iter().enumerate() {
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(invalid)?
            .map_err(invalid)?;
        let bytes = readbacks[i]
            .slice(..)
            .get_mapped_range()
            .map_err(invalid)?
            .to_vec();
        readbacks[i].unmap();
        let stats = summary(&bytes, i)?;
        successful &=
            stats["non_clear_pixels"].as_u64().unwrap() > 0 && stats["nonfinite_components"] == 0;
        let name = if i == 0 {
            "accum.rgba16f"
        } else {
            "reveal.rgba16f"
        };
        std::fs::write(output.join(name), &bytes)?;
        outputs.push(serde_json::json!({"name":name,"sha256":hash(&bytes),"bytes":bytes.len(),"non_clear_pixels":stats["non_clear_pixels"],"nonfinite_components":stats["nonfinite_components"]}));
    }
    let (tx, rx) = std::sync::mpsc::channel();
    depth_readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(30)),
        })
        .map_err(invalid)?;
    rx.recv_timeout(Duration::from_secs(2))
        .map_err(invalid)?
        .map_err(invalid)?;
    let depth_bytes = depth_readback
        .slice(..)
        .get_mapped_range()
        .map_err(invalid)?
        .to_vec();
    depth_readback.unmap();
    std::fs::write(output.join("depth.d32f"), &depth_bytes)?;
    // No queue writes/submissions or destruction may overlap this native borrow.
    // All shared inputs remain alive here; native restores any touched states.
    #[cfg(windows)]
    crate::native::execute(
        &device,
        &queue,
        &vertices,
        &indices,
        &raw,
        &cb,
        &textures,
        &f.manifest,
        &f.data,
        output,
        &info,
    )?;
    #[cfg(not(windows))]
    return Err(invalid("Original DXBC oracle45 is Windows only"));
    let diagnostics = errors.lock().unwrap().clone();
    let error_count = diagnostics.len();
    successful &= diagnostics.is_empty();
    crate::write_receipt(
        &output.join("receipt.json"),
        &serde_json::json!({"api":"wgpu30 original paired WGSL","device":info.name,"backend":format!("{:?}",info.backend),"wgsl_dx12_compiler":"explicit Fxc (system d3dcompiler_47.dll, frozen by GPU plan)","driver":info.driver,"driver_info":info.driver_info,"vendor_id":info.vendor,"device_id":info.device,"width":WIDTH,"height":HEIGHT,"draws":1,"inputs":f.inputs,"outputs":outputs,"shader_pair":{"provider":f.pair.provider,"key":f.pair.key,"json_sha256":f.pair_sha,"vs_wgsl_sha256":f.pair.vertex_wgsl_sha256,"ps_wgsl_sha256":f.pair.fragment_wgsl_sha256},"actual_first_instance":FIRST_INSTANCE,"host_base_uniform_bytes":draw_bytes,"t4_storage_bound_bytes":512,"vertex_stride":76,"topology":"triangle-list","clear":[[0,0,0,0],[1,1,1,1]],"depth_clear":1,"depth_write":false,"depth_compare":"LessEqual","wgpu_validation_diagnostics":diagnostics,"errors":error_count,"error_count_scope":"wgpu uncaptured validation errors; loader/application log diagnostics retained separately by runner","enabled_features":format!("{:?}",device.features()),"required_limits":format!("{:?}",device.limits()),"elapsed_seconds":started.elapsed().as_secs_f64(),"nonempty_finite_draw":successful,"GPU_equivalence":false,"original_vm_executed":false,"visible_window":false,"audio_initialized":false,"limitations":"Exact immutable source09 component only. Original decoded w0/negative view-Z fixture/default-white choices retained. Numerical comparison is separate; no live VM/trail/resolve/material or Metal parity claim."}),
    )?;
    need(
        successful,
        "Source draw is empty/nonfinite or validation failed; preserve output and do not retry",
    )
}
pub fn command(args: &[String]) -> Result<()> {
    let mut fixture = None;
    let mut pair = None;
    let mut oracle = None;
    let mut output = None;
    let mut cpu = false;
    let mut i = 0;
    let mut seen = std::collections::BTreeSet::new();
    while i < args.len() {
        let key = &args[i];
        need(seen.insert(key.clone()), "Repeated source-pass option")?;
        if key == "--cpu-check" {
            cpu = true;
            i += 1;
            continue;
        }
        need(i + 1 < args.len(), "Missing source-pass option value")?;
        let value = Some(PathBuf::from(&args[i + 1]));
        match key.as_str() {
            "--fixture" => fixture = value,
            "--pair" => pair = value,
            "--oracle" => oracle = value,
            "--output" => output = value,
            _ => return Err(invalid("Unknown source-pass option")),
        }
        i += 2;
    }
    let f = Fixture::load(
        &fixture.ok_or_else(|| invalid("Missing --fixture"))?,
        &pair.ok_or_else(|| invalid("Missing --pair"))?,
        &oracle.ok_or_else(|| invalid("Missing --oracle"))?,
    )?;
    let output = output.ok_or_else(|| invalid("Missing --output"))?;
    if cpu {
        crate::new_output(&output)?;
        crate::write_receipt(&output.join("cpu-inputs.json"), &f.cpu_receipt())
    } else {
        execute(&f, &output)
    }
}
