//! GPU compute posing for large animated map objects into their raw20 vertex buffers.
use crate::frame_upload;
use std::sync::Mutex;

pub const MIN_VERTICES: usize = 8192;
const GROUP: u32 = 64;
const ROW: u64 = 20;

#[derive(Clone)]
pub struct Poser {
    device: wgpu::Device,
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

enum State {
    Building(wgpu::Device),
    Ready(Poser),
    Refused(wgpu::Device),
}
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

// Lazily compiles the compute pipeline on a background thread so frame setup never stalls.
pub fn poser(device: &wgpu::Device) -> Option<Poser> {
    let mut s = state();
    match s.as_ref() {
        Some(State::Ready(p)) if p.device == *device => return Some(p.clone()),
        Some(State::Building(d) | State::Refused(d)) if d == device => return None,
        _ => {}
    }
    *s = Some(State::Building(device.clone()));
    drop(s);
    let owned = device.clone();
    let started = std::thread::Builder::new().name("gpu object poser".into()).spawn(move || {
        let made = Poser::new(&owned);
        let mut s = state();
        if !matches!(s.as_ref(), Some(State::Building(d)) if *d == owned) {
            return;
        }
        *s = Some(match made {
            Ok(p) => State::Ready(p),
            Err(why) => {
                println!("gpu_pose: falling back to CPU posing, compute pipeline failed ({why})");
                State::Refused(owned)
            }
        });
    });
    if let Err(e) = started {
        println!("gpu_pose: falling back to CPU posing, failed to spawn builder thread ({e})");
        *state() = Some(State::Refused(device.clone()));
    }
    None
}

pub fn release() {
    *state() = None;
}

impl Poser {
    fn new(device: &wgpu::Device) -> Result<Self, String> {
        let l = device.limits();
        if l.max_storage_buffers_per_shader_stage < 3
            || l.max_compute_invocations_per_workgroup < GROUP
            || l.max_compute_workgroup_size_x < GROUP
            || l.max_compute_workgroups_per_dimension == 0
        {
            return Err("device compute limits are too low".into());
        }
        let scopes = [wgpu::ErrorFilter::Validation, wgpu::ErrorFilter::OutOfMemory, wgpu::ErrorFilter::Internal]
            .map(|f| device.push_error_scope(f));
        let module = crate::shader_checks::module(device, wgpu::ShaderModuleDescriptor {
            label: Some("gpu object pose"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu_pose.wgsl").into()),
        });
        let entry = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gpu object pose"),
            entries: &[entry(0, true), entry(1, true), entry(2, false)],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gpu object pose"),
            bind_group_layouts: &[Some(&layout)],
            ..Default::default()
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("gpu object pose"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        // Pop error scopes in LIFO order.
        let errors: Vec<_> = scopes.into_iter().rev().filter_map(|s| crate::block_on(s.pop())).collect();
        match errors.first() {
            Some(e) => Err(e.to_string()),
            None => Ok(Self { device: device.clone(), pipeline, layout }),
        }
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn fits(&self, vertices: usize, source_words: usize) -> bool {
        let l = self.device.limits();
        let largest = (source_words as u64 * 4).max(vertices as u64 * ROW);
        largest <= l.max_storage_buffer_binding_size.into()
            && largest <= l.max_buffer_size
            && vertices.div_ceil(GROUP as usize) <= l.max_compute_workgroups_per_dimension as usize
    }

    pub fn source(&self, words: &[u32]) -> Option<wgpu::Buffer> {
        let size = words.len() as u64 * 4;
        let b = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu pose rest source"),
            size,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: true,
        });
        b.get_mapped_range_mut(..).ok()?.copy_from_slice(bytemuck::cast_slice(words));
        b.unmap();
        Some(b)
    }

    pub fn rows(&self, size: u64) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu posed raw20 vertices"),
            size,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        })
    }

    pub fn target(&self, source: &wgpu::Buffer, rows: &wgpu::Buffer, pose_words: usize) -> Target {
        let pose = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpu pose joints"),
            size: pose_words as u64 * 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gpu object pose"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: source.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: pose.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: rows.as_entire_binding() },
            ],
        });
        Target { pose, group }
    }

    pub fn pose(&self, target: &Target, vertices: usize, pose: &[u32]) -> bool {
        let dispatch = frame_upload::Dispatch {
            pipeline: self.pipeline.clone(),
            group: target.group.clone(),
            workgroups: vertices.div_ceil(GROUP as usize) as u32,
        };
        frame_upload::write_then_dispatch(&self.device, &target.pose, bytemuck::cast_slice(pose), dispatch)
    }
}

pub struct Target {
    pose: wgpu::Buffer,
    group: wgpu::BindGroup,
}

#[cfg(test)]
#[path = "gpu_pose_tests.rs"]
mod tests;
