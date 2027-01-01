//! grass_clutter: the original terrain-layer Clutter placement in the streamed-map grass path.
//!
//! Rule (STATED, `wiki/Technical/Clutter placement.md`): the game runs the placement CS
//! `clutter_placement_c` in the grass frame job over the grass square, with the grass constant
//! blocks (CB11 also holds the clutter rows), the same height texture t41 and layer ids t36. It
//! appends 32-byte records into one block of 5184 per model type and counts them with one u32
//! per type.
//!
//! Here, per grass window and right after that window's grass placement (same constants, same
//! t41 contents): reset the counters, dispatch 9 x 9 groups (72 x 72 points), then copy each
//! type's counter into its indexed indirect arguments (HOST POLICY, like the grass InstanceCount
//! copy; the game's argument construction is UNRESOLVED).
//!
//! Every window owns its records, counters and arguments (the draw runs later, in the frame's
//! foliage OIT pass, after every window has placed; nothing is staged into the shared ring_m).
//! The records hold the table's types only (types x 5184 x 32 bytes); the CS writes no record of
//! a higher type. `D2R_CLUTTER=0` turns Clutter off.
use crate::map_grass_placement as pl;
use crate::{Error, Result};
use d2r_map::clutter_table as ct;

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map clutter: {}", s.to_string()))
}

/// ON by default; `D2R_CLUTTER=0` turns it off.
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("D2R_CLUTTER").is_ok_and(|v| v.trim() == "0"))
}

/// Groups per side: 72 points / 8 threads.
pub const GROUPS: u32 = ct::GRID / 8;
/// Bytes of one indexed indirect argument set.
pub const ARGS_BYTES: u64 = 20;
/// The s3 sampler binding (64 + 3) and the CB registers the CS reads.
const S3: u32 = 67;
const CBS: [u32; 3] = [10, 3, 11];

/// The translated CS and its layouts.
pub struct ClutterPlacement {
    pipeline: wgpu::ComputePipeline,
    layouts: [wgpu::BindGroupLayout; 3],
    shifts: bool,
}

impl ClutterPlacement {
    /// `wgsl`: the translated CS; `height`: the grass pipeline reads t41 as the height pass's depth
    /// target (non-filterable, s3 non-filtering), as the grass layout does.
    pub fn new(device: &wgpu::Device, wgsl: &str, height: bool) -> Result<Self> {
        use wgpu::*;
        let label = "clutter original CS c490bf93";
        let shifting = crate::record_shift::placement_wgsl(device, label, wgsl, &crate::record_shift::CLUTTER, false);
        let shifts = shifting.is_some();
        let module = shifting.unwrap_or_else(|| crate::shader_checks::game_module(&device, ShaderModuleDescriptor { label: Some(label), source: ShaderSource::Wgsl(wgsl.into()) }));
        let vis = ShaderStages::COMPUTE;
        let g0: Vec<_> = CBS.iter().zip([928u64, 400, 56336]).map(|(r, n)| BindGroupLayoutEntry { binding: *r, visibility: vis, ty: BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: std::num::NonZeroU64::new(n) }, count: None }).collect();
        let mut g1 = vec![BindGroupLayoutEntry { binding: S3, visibility: vis, ty: BindingType::Sampler(if height { SamplerBindingType::NonFiltering } else { SamplerBindingType::Filtering }), count: None }];
        g1.extend([36u32, 41].map(|s| BindGroupLayoutEntry { binding: s, visibility: vis, ty: BindingType::Texture { sample_type: TextureSampleType::Float { filterable: !(height && s == 41) }, view_dimension: TextureViewDimension::D2, multisampled: false }, count: None }));
        let mut g2: Vec<_> = (0..2).map(|b| BindGroupLayoutEntry { binding: b, visibility: vis, ty: BindingType::Buffer { ty: BufferBindingType::Storage { read_only: false }, has_dynamic_offset: false, min_binding_size: None }, count: None }).collect();
        if shifts {
            g2.push(pl::shift_layout());
        }
        let layouts = [&g0, &g1, &g2].map(|e| device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some("clutter placement"), entries: e }));
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some("clutter placement"), bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1]), Some(&layouts[2])], immediate_size: 0 });
        let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor { label: Some("clutter original CS"), layout: Some(&layout), module: &module, entry_point: Some("main"), compilation_options: Default::default(), cache: None });
        Ok(Self { pipeline, layouts, shifts })
    }

    /// The window's bind groups (its grass CB buffers, the grass s3 and its t36 / t41 views) and
    /// its own records, counters and indirect arguments. `rows` = (type, args) of every draw the
    /// window will issue (index count, instance count, first index, base vertex, first instance);
    /// the instance count is copied from the type's counter after each dispatch. `None` while the
    /// window's grass inputs are not bound yet (resident ring pending).
    pub fn bind(&self, device: &wgpu::Device, grass: &pl::PlacementPipeline, w: &pl::WindowPlacement, record_elements: u64, rows: &[(u32, [u32; 5])]) -> Result<Option<ClutterWindow>> {
        use wgpu::util::DeviceExt;
        use wgpu::*;
        let (Some(t36), Some(t41)) = (w.input_view(grass, 36), w.input_view(grass, 41)) else { return Ok(None) };
        let cb = |r: u32| w.constant_buffer(r).ok_or_else(|| bad(format!("grass CB{r}")));
        let g0 = [BindGroupEntry { binding: 10, resource: cb(10)?.as_entire_binding() }, BindGroupEntry { binding: 3, resource: cb(3)?.as_entire_binding() }, BindGroupEntry { binding: 11, resource: cb(11)?.as_entire_binding() }];
        let s3 = grass.sampler(S3).ok_or_else(|| bad("grass s3"))?;
        let g1 = [BindGroupEntry { binding: S3, resource: BindingResource::Sampler(s3) }, BindGroupEntry { binding: 36, resource: BindingResource::TextureView(&t36) }, BindGroupEntry { binding: 41, resource: BindingResource::TextureView(&t41) }];
        let records = device.create_buffer(&BufferDescriptor { label: Some("clutter window records u0"), size: record_elements * u64::from(crate::clutter_translate::RECORD_STRIDE), usage: if std::env::var_os("D2R_CLUTREC").is_some_and(|v| !v.is_empty()) { BufferUsages::STORAGE | BufferUsages::COPY_SRC } else { BufferUsages::STORAGE }, mapped_at_creation: false });
        let counter = device.create_buffer(&BufferDescriptor { label: Some("clutter window counters u1"), size: u64::from(crate::clutter_translate::COUNTER_WORDS) * 4, usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut words: Vec<u8> = rows.iter().flat_map(|(_, a)| a.iter().flat_map(|w| w.to_le_bytes())).collect();
        if words.is_empty() {
            words = vec![0; ARGS_BYTES as usize];
        }
        let args = device.create_buffer_init(&util::BufferInitDescriptor { label: Some("clutter window indirect args"), contents: &words, usage: BufferUsages::INDIRECT | BufferUsages::COPY_DST | BufferUsages::COPY_SRC });
        let shift = self.shifts.then(|| pl::shift_buffer(device, [0; 2]));
        let mut g2 = vec![BindGroupEntry { binding: 0, resource: records.as_entire_binding() }, BindGroupEntry { binding: 1, resource: counter.as_entire_binding() }];
        g2.extend(shift.iter().map(|b| BindGroupEntry { binding: crate::record_shift::PARAMS_BINDING, resource: b.as_entire_binding() }));
        let uavs = device.create_bind_group(&BindGroupDescriptor { label: Some("clutter UAVs"), layout: &self.layouts[2], entries: &g2 });
        Ok(Some(ClutterWindow {
            groups: [device.create_bind_group(&BindGroupDescriptor { label: Some("clutter CBs"), layout: &self.layouts[0], entries: &g0 }), device.create_bind_group(&BindGroupDescriptor { label: Some("clutter inputs"), layout: &self.layouts[1], entries: &g1 })],
            uavs,
            records,
            counter,
            args,
            types: rows.iter().map(|(t, _)| *t).collect(),
            shift,
        }))
    }

    /// Counter reset, the 9 x 9 dispatch and the per-type instance-count copies.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder, w: &ClutterWindow) {
        encoder.clear_buffer(&w.counter, 0, None);
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("clutter original placement"), timestamp_writes: None });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &w.groups[0], &[]);
            pass.set_bind_group(1, &w.groups[1], &[]);
            pass.set_bind_group(2, &w.uavs, &[]);
            pass.dispatch_workgroups(GROUPS, GROUPS, 1);
        }
        for (i, t) in w.types.iter().enumerate() {
            encoder.copy_buffer_to_buffer(&w.counter, u64::from(*t) * 4, &w.args, i as u64 * ARGS_BYTES + 4, 4);
        }
    }
}

/// One window's placement bind groups, records, counters and indirect arguments.
pub struct ClutterWindow {
    groups: [wgpu::BindGroup; 2],
    uavs: wgpu::BindGroup,
    pub records: wgpu::Buffer,
    pub counter: wgpu::Buffer,
    /// One [`ARGS_BYTES`] set per draw row, in the order given to [`ClutterPlacement::bind`].
    pub args: wgpu::Buffer,
    types: Vec<u32>,
    shift: Option<wgpu::Buffer>,
}
impl ClutterWindow {
    pub fn shift_positions(&self, queue: &wgpu::Queue, d: [f32; 2]) -> bool {
        let Some(b) = &self.shift else { return false };
        crate::frame_upload::write(queue, b, 0, &crate::record_shift::params(d, [0; 2]));
        true
    }
    /// Device bytes of the window's own buffers.
    pub fn bytes(&self) -> u64 {
        self.records.size() + self.counter.size() + self.args.size()
    }
}

/// The clutter rows written into a window's CB11 (the shared grass/clutter table).
pub fn patch_constants(table: &ct::ClutterTable, c11: &mut [u8]) -> Result<()> {
    table.write(c11).map_err(bad)
}
