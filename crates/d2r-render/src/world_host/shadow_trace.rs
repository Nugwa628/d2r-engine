//! Opt-in RF6 readback of existing shadow depths and final HDR inputs.
//! This diagnostic samples the rendered textures. It changes no caster or receiver program.
use crate::map_shadows::{FrameLight, ShadowTargets};
use serde_json::{Value, json};
use std::path::PathBuf;
use wgpu::util::DeviceExt;

const SHADER: &str = r#"
struct Probe { shadow: vec4<f32>, screen: vec4<f32> }
struct Result { shadow: vec4<f32>, color: vec4<f32> }
@group(0) @binding(0) var shadows: texture_depth_2d_array;
@group(0) @binding(1) var compare: sampler_comparison;
@group(0) @binding(2) var<storage, read> probes: array<Probe>;
@group(0) @binding(3) var<storage, read_write> results: array<Result>;
@group(0) @binding(4) var hdr: texture_2d<f32>;
@group(0) @binding(5) var depth: texture_depth_2d;
@group(0) @binding(6) var<storage, read_write> occupancy: array<atomic<u32>>;
@compute @workgroup_size(8, 8)
fn scan_secondary(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(shadows);
    if any(id.xy >= size) { return; }
    let value = textureLoad(shadows, vec2<i32>(id.xy), 1, 0);
    if value > 0.0 {
        atomicAdd(&occupancy[0], 1u);
        atomicMin(&occupancy[1], id.x);
        atomicMin(&occupancy[2], id.y);
        atomicMax(&occupancy[3], id.x);
        atomicMax(&occupancy[4], id.y);
        atomicMax(&occupancy[5], bitcast<u32>(value));
    }
}
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= arrayLength(&probes) { return; }
    let p = probes[i];
    let size = textureDimensions(shadows);
    let xy = vec2<i32>(floor(p.shadow.xy * vec2<f32>(size)));
    let layer = i32(p.shadow.w);
    var raw = 0.0;
    if all(xy >= vec2<i32>(0)) && all(xy < vec2<i32>(size)) {
        raw = textureLoad(shadows, xy, layer, 0);
    }
    let visibility = textureSampleCompareLevel(shadows, compare, p.shadow.xy, layer, p.shadow.z);
    results[i].shadow = vec4<f32>(raw, visibility, p.shadow.z, 0.0);
    let hsize = textureDimensions(hdr);
    let pixel = vec2<i32>(floor(p.screen.xy * vec2<f32>(hsize)));
    results[i].color = vec4<f32>(0.0);
    if all(pixel >= vec2<i32>(0)) && all(pixel < vec2<i32>(hsize)) {
        results[i].color = vec4<f32>(textureLoad(hdr, pixel, 0).rgb, textureLoad(depth, pixel, 0));
    }
}
"#;

pub struct Readback {
    buffer: wgpu::Buffer,
    path: PathBuf,
    metadata: Value,
    probe_bytes: usize,
}

fn project(point: [f32; 3], matrix: &[f32; 16]) -> [f32; 3] {
    let p: [f32; 4] = std::array::from_fn(|c| {
        point[0] * matrix[c] + point[1] * matrix[4 + c] + point[2] * matrix[8 + c] + matrix[12 + c]
    });
    [p[0] / p[3], p[1] / p[3], p[2] / p[3]]
}

/// loadperf Report 88: cached check for opt-in `D2R_RIVER_SHADOW_TRACE` diagnostic tracing.
pub(crate) fn shadow_trace_path() -> Option<&'static std::ffi::OsStr> {
    if !crate::map_actor_shadow::shadow_record_fast_on() {
        return None;
    }
    static PATH: std::sync::OnceLock<Option<std::ffi::OsString>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| std::env::var_os("D2R_RIVER_SHADOW_TRACE")).as_deref()
}

pub(crate) fn shadow_trace_enabled() -> bool {
    if crate::map_actor_shadow::shadow_record_fast_on() {
        shadow_trace_path().is_some()
    } else {
        std::env::var_os("D2R_RIVER_SHADOW_TRACE").is_some()
    }
}

pub fn player_caster_on() -> bool {
    if !crate::world_host::generated::plan_area().is_some_and(|(act, level)| act == 3 && matches!(level, 107 | 108)) {
        return true;
    }
    if crate::map_actor_shadow::shadow_record_fast_on() {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var("D2R_RIVER_PLAYER_CASTER").as_deref() != Ok("0"))
    } else {
        std::env::var("D2R_RIVER_PLAYER_CASTER").as_deref() != Ok("0")
    }
}

#[allow(clippy::too_many_arguments)]
pub fn record(
    device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder,
    targets: &ShadowTargets, light: Option<&FrameLight>,
    hdr: &wgpu::TextureView, depth: &wgpu::TextureView,
    view: &[f32; 16], projection: &[f32; 16], ground: [f32; 3],
    floor: impl Fn(f32, f32) -> Option<f32>, frame: u64, clock: u64,
    context: impl FnOnce() -> Value,
) -> Option<Readback> {
    let path_owned;
    let path: &std::ffi::OsStr = if crate::map_actor_shadow::shadow_record_fast_on() {
        shadow_trace_path()?
    } else {
        path_owned = std::env::var_os("D2R_RIVER_SHADOW_TRACE")?;
        &path_owned
    };
    if !matches!(clock, 120 | 540 | 960) { return None; }
    let light = light?;
    let camera = d2r_animation::multiply(view, projection);
    let mut inputs = Vec::<[f32; 8]>::new();
    let mut probes = Vec::new();
    // Ground samples around the boots and a ring of nearby lit controls, in world HD units.
    let sparse = [-45., -15., -10., -5., 0., 5., 10., 15., 45.];
    let mut points = Vec::new();
    for z in sparse { for x in sparse { points.push((x,z,false)); } }
    for z in -12..=12 { for x in -12..=12 { points.push((x as f32*0.5,z as f32*0.5,true)); } }
    for (x,z,dense) in points {
            let (px, pz) = (ground[0] + x, ground[2] + z);
            let y = floor(px, pz).unwrap_or(ground[1]);
            let point = [px, y + 0.05, pz];
            let screen = project([px, y, pz], &camera);
            let screen = [screen[0] * 0.5 + 0.5, 0.5 - screen[1] * 0.5, screen[2], 0.];
            for (layer, slice) in [&light.slice0, &light.slice1].into_iter().enumerate() {
                let sample = project(point, &slice.texture);
                let compare = sample[2].clamp(1e-5, 1.0);
                let offsets: &[i32] = if dense { &[0] } else { &[-1,0,1] };
                for &dy in offsets {
                    for &dx in offsets {
                        let resolution = crate::map_shadows::DIRECTIONAL_RESOLUTION as f32;
                        let uv = [sample[0] + dx as f32 / resolution, sample[1] + dy as f32 / resolution];
                        inputs.push([uv[0], uv[1], compare, layer as f32, screen[0], screen[1], screen[2], 0.]);
                        probes.push(json!({"world":[px,y,pz],"normal_assumption":[0,1,0],"receiver_offset":0.05,
                            "layer":layer,"uv":uv,"texel_offset":[dx,dy],"compare_depth":compare,"screen_uv":&screen[..2],"projected_main_depth":screen[2],"grid":if dense{"dense boots 0.5HD"}else{"sparse controls"}}));
                    }
                }
            }
    }
    let source = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("RF6 shadow probe inputs"), contents: bytemuck::cast_slice(&inputs), usage: wgpu::BufferUsages::STORAGE,
    });
    let size = (inputs.len() * 32) as u64;
    let output = device.create_buffer(&wgpu::BufferDescriptor { label: Some("RF6 shadow probe output"), size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
    let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("RF6 shadow readback"), size: size+32,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("RF6 texture inspection only"), source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("RF6 texture inspection only"), layout: None, module: &module, entry_point: Some("main"),
        compilation_options: Default::default(), cache: None,
    });
    let occupancy = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label:Some("RF6 whole secondary occupancy"),
        contents:bytemuck::cast_slice(&[0u32,u32::MAX,u32::MAX,0,0,0,0,0]),
        usage:wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_SRC,
    });
    let scan = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label:Some("RF6 secondary raw depth scan"),layout:None,module:&module,entry_point:Some("scan_secondary"),
        compilation_options:Default::default(),cache:None,
    });
    let scan_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label:Some("RF6 actual secondary depth scan"),layout:&scan.get_bind_group_layout(0),entries:&[
            wgpu::BindGroupEntry{binding:0,resource:wgpu::BindingResource::TextureView(&targets.array_view)},
            wgpu::BindGroupEntry{binding:6,resource:occupancy.as_entire_binding()},
        ],
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("RF6 actual shadow and HDR views"), layout: &pipeline.get_bind_group_layout(0), entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&targets.array_view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&targets.s6) },
            wgpu::BindGroupEntry { binding: 2, resource: source.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: output.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(hdr) },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&crate::scene_marks::depth_read_view(depth)) },
        ],
    });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("RF6 inspection"), ..Default::default() });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups((inputs.len() as u32).div_ceil(64), 1, 1);
        pass.set_pipeline(&scan);
        pass.set_bind_group(0,&scan_bind,&[]);
        pass.dispatch_workgroups(targets.texture.width().div_ceil(8),targets.texture.height().div_ceil(8),1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &buffer, 0, size);
    encoder.copy_buffer_to_buffer(&occupancy,0,&buffer,size,32);
    Some(Readback { buffer, path: PathBuf::from(path).join(format!("shadow-clock{clock:05}.json")),
        probe_bytes:size as usize,
        metadata: json!({"frame":frame,"clock":clock,"ground":ground,"player_caster_on":player_caster_on(),"context":context(),
            "camera_view":view,"camera_projection":projection,
            "fit":light.receipt(),"filter":crate::map_shadows::shadow_quality(),"comparison":"one actual s6 tap; terrain mode3 combines multiple taps",
            "probes":probes}) })
}

pub fn terrain_bank_receipt(key:&str,bounds:[f32;4],bank:&[u8])->Value {
    let row=|root:usize,index:usize|->[f32;4]{std::array::from_fn(|c|{
        let at=root*1536+index*16+c*4; f32::from_le_bytes(bank[at..at+4].try_into().unwrap())
    })};
    json!({"window":key,"bounds_xz":bounds,"path":"actual drawn terrain shadow pipeline bank staged into frame ring",
        "cb1_rows":(0..16).map(|i|row(15,i)).collect::<Vec<_>>(),
        "cb1_row_bits":(0..16).map(|i|row(15,i).map(f32::to_bits)).collect::<Vec<_>>(),
        "cb10_receiver_rows":(14..34).map(|i|json!({"row":i,"value":row(24,i)})).collect::<Vec<_>>(),
        "cb10_receiver_bits":(14..34).map(|i|json!({"row":i,"bits":row(24,i).map(f32::to_bits)})).collect::<Vec<_>>(),
        "cb10_49":row(24,49),"pixel_attribution":"draw candidate; no per-pixel material ID"})
}

impl Readback {
    pub fn finish(mut self, device: &wgpu::Device) -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| { let _ = tx.send(result); });
        let started = std::time::Instant::now();
        loop {
            device.poll(wgpu::PollType::Poll).map_err(|e| e.to_string())?;
            match rx.try_recv() {
                Ok(result) => { result.map_err(|e| e.to_string())?; break; }
                Err(_) if started.elapsed().as_secs() >= 10 => return Err("RF6 readback timeout".into()),
                Err(_) => std::thread::yield_now(),
            }
        }
        let values = self.buffer.slice(..).get_mapped_range().map_err(|e| e.to_string())?;
        let rows: &[[f32; 8]] = bytemuck::cast_slice(&values[..self.probe_bytes]);
        self.metadata["samples"] = json!(rows);
        let occupancy:&[u32] = bytemuck::cast_slice(&values[self.probe_bytes..]);
        self.metadata["secondary_occupancy"] = json!({"nonzero_texels":occupancy[0],
            "min_xy":[occupancy[1],occupancy[2]],"max_xy":[occupancy[3],occupancy[4]],
            "max_depth":f32::from_bits(occupancy[5]),"extent":4096});
        let parent = self.path.parent().ok_or("RF6 trace parent")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        std::fs::write(&self.path, serde_json::to_vec(&self.metadata).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        drop(values);
        self.buffer.unmap();
        Ok(())
    }
}
