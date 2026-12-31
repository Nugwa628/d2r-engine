//! Terrain prefix diagnostic: observe actual domain, compare all post-DS words.
//! Material/raster and Bevy preparation are deliberately separate unfinished gates.
use crate::{
    Result, need,
    terrain::{Fixture, hash},
};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use wgpu::util::DeviceExt;
pub struct Inputs {
    pub vertices: wgpu::Buffer,
    pub indices: wgpu::Buffer,
    pub constants: Vec<wgpu::Buffer>,
}
pub(crate) fn block_on<F: std::future::Future>(future: F) -> F::Output {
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
pub fn execute(f: &Fixture, probe: &[u8], output: &Path) -> Result<()> {
    crate::write_receipt(&output.join("cpu-preflight.json"), &f.cpu)?;
    let started = Instant::now();
    let result = inner(f, probe, output, started, false);
    if let Err(error) = &result {
        crate::write_receipt(
            &output.join("prefix-failure.json"),
            &serde_json::json!({"error":error.to_string(),"elapsed_seconds":started.elapsed().as_secs_f64(),"no_automatic_retry":true}),
        )?;
    }
    result
}
pub fn execute_full(f: &Fixture, probe: &[u8], output: &Path) -> Result<()> {
    crate::write_receipt(&output.join("cpu-preflight.json"), &f.cpu)?;
    let started = Instant::now();
    let result = inner(f, probe, output, started, true);
    if let Err(error) = &result {
        crate::write_receipt(
            &output.join("full-failure.json"),
            &serde_json::json!({"error":error.to_string(),"elapsed_seconds":started.elapsed().as_secs_f64(),"no_automatic_retry":true}),
        )?;
    }
    result
}
fn inner(f: &Fixture, probe: &[u8], output: &Path, started: Instant, full: bool) -> Result<()> {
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
    }))?;
    let info = adapter.get_info();
    need(
        info.backend == wgpu::Backend::Dx12,
        "Prefix requires actual DX12 backend",
    )?;
    let required_features = if full {
        wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::FLOAT32_FILTERABLE
    } else {
        wgpu::Features::empty()
    };
    need(
        adapter.features().contains(required_features),
        "Exact source BC6H and filterable RGBA32F features required; no conversion fallback",
    )?;
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Terrain45 authentic tile prefix only"),
        required_limits: wgpu::Limits::default(),
        required_features,
        ..Default::default()
    }))?;
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let capture = errors.clone();
    device.on_uncaptured_error(Arc::new(move |error| {
        eprintln!("TERRAIN45_WGPU_ERROR: {error}");
        capture.lock().unwrap().push(error.to_string());
    }));
    let buffer = |label: &str, bytes: &[u8], usage| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytes,
            usage,
        })
    };
    let inputs = Inputs {
        vertices: buffer(
            "exact authentic raw28",
            &f.packet[f.vertices.clone()],
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        ),
        indices: buffer(
            "whole authentic uint32 IB",
            &f.packet[f.indices.clone()],
            wgpu::BufferUsages::INDEX | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        ),
        constants: f
            .bank
            .chunks_exact(1536)
            .enumerate()
            .map(|(i, b)| {
                buffer(
                    &format!("source CB{i} exact1536"),
                    b,
                    wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_SRC,
                )
            })
            .collect(),
    };
    need(
        inputs.constants.len() == 28,
        "All28 actual source CB slices retained",
    )?;
    let logical_source_bytes = 151900 + 22188 + 43008;
    need(
        logical_source_bytes <= 1024 * 1024,
        "Prefix source allocation bound",
    )?;
    let mut transitions = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Known tracked native-interoperability states"),
    });
    let source_audit = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Independent source-byte GPU upload audit"),
        size: logical_source_bytes as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let audit_sources: Vec<(&wgpu::Buffer, &[u8], String)> = std::iter::once((
        &inputs.vertices,
        &f.packet[f.vertices.clone()],
        "raw28".to_string(),
    ))
    .chain(std::iter::once((
        &inputs.indices,
        &f.packet[f.indices.clone()],
        "wholeIB".to_string(),
    )))
    .chain(
        inputs
            .constants
            .iter()
            .zip(f.bank.chunks_exact(1536))
            .enumerate()
            .map(|(i, (buffer, bytes))| (buffer, bytes, format!("sourceCB{i}"))),
    )
    .collect();
    let mut audit_offset = 0u64;
    for (buffer, bytes, _) in &audit_sources {
        transitions.copy_buffer_to_buffer(
            buffer,
            0,
            &source_audit,
            audit_offset,
            bytes.len() as u64,
        );
        audit_offset += bytes.len() as u64;
    }
    need(
        audit_offset == logical_source_bytes as u64,
        "Complete source-byte audit extent",
    )?;
    // These tracked transitions follow the copies in the SAME encoder. No input
    // remains COPY_SOURCE when native begins; native never modifies input state.
    let buffer_states = std::iter::once(wgpu::BufferTransition {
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
    }));
    transitions.transition_resources(buffer_states, std::iter::empty());
    let submission = queue
        .submit([transitions.finish()])
        .ok_or("source audit submission failed")?;
    let (audit_tx, audit_rx) = std::sync::mpsc::channel();
    source_audit
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = audit_tx.send(result);
        });
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(30)),
    })?;
    audit_rx.recv_timeout(Duration::from_secs(2))??;
    let audited = source_audit.slice(..).get_mapped_range()?.to_vec();
    source_audit.unmap();
    std::fs::write(output.join("shared-source-inputs.gpu.bin"), &audited)?;
    let mut offset = 0usize;
    let mut audit_rows = vec![];
    let mut audit_exact = true;
    for (_, expected, name) in &audit_sources {
        let actual = &audited[offset..offset + expected.len()];
        let exact = actual == *expected;
        audit_exact &= exact;
        audit_rows.push(serde_json::json!({"name":name,"offset":offset,"bytes":expected.len(),"CPU_sha256":hash(expected),"GPU_sha256":hash(actual),"byte_exact":exact}));
        offset += expected.len();
    }
    crate::write_receipt(
        &output.join("shared-source-inputs.audit.json"),
        &serde_json::json!({"byte_exact_all":audit_exact,"bytes":audited.len(),"inputs":audit_rows,"before_native_shader_execution":true,"input_COPY_SOURCE_states_restored_by_tracked_api":true,"wgpu_errors_so_far":errors.lock().unwrap().clone()}),
    )?;
    need(
        audit_exact,
        "GPU uploaded original input bytes differ from independently pinned CPU bytes; preserve evidence",
    )?;
    // No wgpu call runs until native's explicit same-queue fence completes.
    let native =
        crate::terrain_prefix_native::capture(&device, &queue, &inputs, f, probe, output)?;
    let draw = d2r_shader::terrain::DrawParameters {
        vertex_word_base: 0,
        index_word_base: 0,
        first_index: 0,
        generated_first_vertex: 0,
        domain_word_base: 0,
        source_base_vertex: 0,
        vertex_count: 5425,
        generated_vertex_count: 5547,
    };
    draw.validate_ranges(
        &f.packet[f.vertices.clone()],
        &f.packet[f.indices.clone()],
        &native.domains,
    )?;
    let domains = buffer(
        "ACTUALLY observed per-device domain rawbits",
        &native.domains,
        wgpu::BufferUsages::STORAGE,
    );
    let draw_buffer = buffer(
        "explicit own45 diagnostic bounds",
        &draw.uniform_bytes(),
        wgpu::BufferUsages::UNIFORM,
    );
    let output_bytes = 5547 * 21 * 4u64;
    need(
        logical_source_bytes as u64 * 2 + native.domains.len() as u64 + 32 + output_bytes * 2
            <= 8 * 1024 * 1024,
        "Terrain prefix8MiB logical wgpu resource bound",
    )?;
    let numeric_output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Composed actual GPU output"),
        size: output_bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Composed rawword readback"),
        size: output_bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let read_resources: Vec<_> = std::iter::once(&inputs.vertices)
        .chain(std::iter::once(&inputs.indices))
        .chain(inputs.constants.iter())
        .chain([&domains, &draw_buffer])
        .collect();
    let nonalias =
        crate::terrain_prefix_native::validate_output_nonalias(&numeric_output, &read_resources)?;
    crate::write_receipt(&output.join("compute-output-nonalias.json"), &nonalias)?;
    let uniform = |binding, size| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: std::num::NonZeroU64::new(size),
        },
        count: None,
    };
    let layout0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("original source VS CBs unchanged"),
        entries: &[uniform(0, 1536), uniform(3, 1536)],
    });
    let empty = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("No fragment stage in prefix"),
        entries: &[],
    });
    let mut entries: Vec<_> = (0..3)
        .map(|binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: std::num::NonZeroU64::new(4),
            },
            count: None,
        })
        .collect();
    entries.push(uniform(3, 32));
    entries.push(wgpu::BindGroupLayoutEntry {
        binding: 4,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: false },
            has_dynamic_offset: false,
            min_binding_size: std::num::NonZeroU64::new(output_bytes),
        },
        count: None,
    });
    let layout2 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Own45 observed-domain compute transport"),
        entries: &entries,
    });
    let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Same physical original VS constants"),
        layout: &layout0,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: inputs.constants[0].as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: inputs.constants[3].as_entire_binding(),
            },
        ],
    });
    let group1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("No PS"),
        layout: &empty,
        entries: &[],
    });
    fn binding(b: &wgpu::Buffer, size: u64) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: b,
            offset: 0,
            size: std::num::NonZeroU64::new(size),
        })
    }
    let group2 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Same physical raw VB/IB plus observed domain ABI"),
        layout: &layout2,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: binding(&inputs.vertices, 151900),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: binding(&inputs.indices, 22188),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: binding(&domains, native.domains.len() as u64),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: draw_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: binding(&numeric_output, output_bytes),
            },
        ],
    });
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("UNCHANGED canonical numeric body with compute output transport"),
        source: wgpu::ShaderSource::Wgsl(f.compute.wgsl.clone().into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Own45 diagnostic call only; no Native08 Inputs permit"),
        bind_group_layouts: &[Some(&layout0), Some(&empty), Some(&layout2)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("Original full original numeric projection"),
        layout: Some(&layout),
        module: &module,
        entry_point: None,
        compilation_options: Default::default(),
        cache: None,
    });
    if let Some(error) = block_on(scope.pop()) {
        return Err(format!("Canonical compute GPU pipeline validation failed: {error}").into());
    }
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group0, &[]);
        pass.set_bind_group(1, &group1, &[]);
        pass.set_bind_group(2, &group2, &[]);
        pass.dispatch_workgroups(5547, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&numeric_output, 0, &readback, 0, output_bytes);
    let submission = queue
        .submit([encoder.finish()])
        .ok_or("terrain prefix submission failed")?;
    let (tx, rx) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(30)),
    })?;
    rx.recv_timeout(Duration::from_secs(2))??;
    let composed = readback.slice(..).get_mapped_range()?.to_vec();
    readback.unmap();
    std::fs::write(output.join("composed-gpu21.f32bits"), &composed)?;
    let mut nonfinite = 0;
    let mut different_words = 0;
    let mut abs = Vec::new();
    let mut rel = Vec::new();
    let mut ulp = Vec::new();
    let mut meaningful = false;
    let ordered = |b: u32| {
        if b & 0x80000000 != 0 {
            0x80000000i64 - (b & 0x7fffffff) as i64
        } else {
            0x80000000i64 + b as i64
        }
    };
    need(
        composed.len() == native.original_ds.len() && composed.len() == output_bytes as usize,
        "Exact full postDS GPU comparison extents",
    )?;
    for (a, b) in native
        .original_ds
        .chunks_exact(4)
        .zip(composed.chunks_exact(4))
    {
        let a = u32::from_le_bytes(a.try_into().unwrap());
        let b = u32::from_le_bytes(b.try_into().unwrap());
        different_words += (a != b) as usize;
        let x = f32::from_bits(a) as f64;
        let y = f32::from_bits(b) as f64;
        meaningful |= x.is_finite() && x != 0.;
        if !x.is_finite() || !y.is_finite() {
            nonfinite += 1;
            continue;
        }
        let d = (x - y).abs();
        abs.push(d);
        rel.push(d / x.abs().max(y.abs()).max(1e-20));
        ulp.push((ordered(a) - ordered(b)).unsigned_abs() as f64);
    }
    fn stats(mut v: Vec<f64>) -> serde_json::Value {
        if v.is_empty() {
            return serde_json::Value::Null;
        }
        v.sort_by(f64::total_cmp);
        let q = |p: f64| {
            let x = p * (v.len() - 1) as f64;
            let i = x.floor() as usize;
            let j = (i + 1).min(v.len() - 1);
            v[i] + (v[j] - v[i]) * (x - i as f64)
        };
        serde_json::json!({"count":v.len(),"min":v[0],"max":v[v.len()-1],"p50":q(0.5),"p90":q(0.9),"p99":q(0.99),"p99_9":q(0.999)})
    }
    let diagnostics = errors.lock().unwrap().clone();
    let exact = different_words == 0 && nonfinite == 0 && meaningful && diagnostics.is_empty();
    let receipt = serde_json::json!({"scope":"One genuine Terrain40 full1849patch tile prefix only; full PS/raster/Bevy unfinished","device":info.name,"backend":format!("{:?}",info.backend),"driver":info.driver,"driver_info":info.driver_info,"vendor_id":info.vendor,"device_id":info.device,"same_process":true,"compute_output_actual_ranges_disjoint":true,"original_input_GPU_bytes_independently_verified":true,"source_input_audit_bytes":logical_source_bytes,"same_physical_original_inputs":true,"native":native.receipt,"actual_domain_sha256":hash(&native.domains),"domain_rawbits_from_current_device":true,"historical_cycle_used":false,"generated_vertices":5547,"words_per_record":21,"source_numeric_nodes_per_record":402,"dispatch_groups":[5547,1,1],"workgroup_size":[1,1,1],"diagnostic_call_bounds":draw,"Native08_Inputs_capability_minted":false,"original_DS_sha256":hash(&native.original_ds),"composed_GPU_sha256":hash(&composed),"different_f32_words":different_words,"nonfinite_component_pairs":nonfinite,"nonempty_original_numeric_output":meaningful,"absolute":stats(abs),"relative":stats(rel),"signed_order_f32_ULP":stats(ulp),"byte_exact_finite_gate":exact,"wgpu_errors":diagnostics,"no_tolerance_or_input_tuning":true,"full_PS_executed":false,"raster_executed":false,"elapsed_seconds":started.elapsed().as_secs_f64(),"missing":"Full originalVS/HS/DS/PS vs canonicalTerrain40 WGSLVSPS MRT/depth and actual Bevy preparation remain separate next gates"});
    crate::write_receipt(&output.join("prefix-comparison.json"), &receipt)?;
    need(
        exact,
        "Native original DS / composed GPU prefix mismatch or validation failure; preserve evidence, no retry",
    )?;
    if full {
        crate::terrain_full::execute(
            &device,
            &queue,
            &inputs,
            &domains,
            &draw_buffer,
            f,
            output,
            &info,
            &errors,
        )?;
    }
    Ok(())
}
