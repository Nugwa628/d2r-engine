//! The grass and Clutter placement in the game's
//! absolute HD world frame.
//!
//! STATIC (original grass placement CS and `clutter_placement_c`, private listings): the grid point is
//! `thread * 0.15625 + CB10[47].zw` (Clutter: `* 2.5`), and the jitter, rotation and type pick hash the
//! absolute position (`frac(sin(dot(p, (12.9898, 78.233))) * 43758.5469)`). The game's world is
//! 10 units per act tile; ours is 10 units per plan tile. **HYPOTHESIS** (to be shown against the game
//! capture): the game's grass square origin is in act tiles, so ours is off by
//! `(act tile - plan tile) * 10` = [`set_act_offset_tiles`] x 10.
//!
//! With the switch on (frame mode, [`super::frame_grass`] only), per frame:
//! - [`shift_constants`] adds the offset D to every world-space input of the two placement CSs:
//!   CB10 row 1 (eye), row 3 .zw (ring origin), row 47 .zw (square origin), CB2 row 3 .zw (square
//!   centre), and folds `-D` into the CB3 rows 21..24 view-projection (`row 24 -= Dx row 21 + Dz row
//!   23`), so the CSs cull exactly as before. Inputs addressed relative to rows 3/47 (t35, t36, t41,
//!   the ring cell mask) read the same texels. The t41 height square stays at our frame's origin
//!   ([`our_square`]).
//! - [`RecordShift`] then subtracts D from the stored world positions (HOST POLICY, not a game
//!   pass): grass records (160 B) at bytes 0/8, 16/24 and 64/72 (the three curve points: CS stores
//!   `r0.xyz` root, `r9.xyz` and `r7.xyz`, both root-based), Clutter records (32 B) at bytes 0/8
//!   (stored `r0.yxzw`, x and z of the jittered point). Every draw, light, shadow and volume input
//!   downstream stays in our frame, unchanged.
//!   When supported, the placement CSs apply this shift inline (`record_shift`); this pass is the fallback.
//!   Known difference: anything the draw shaders derive from the record position itself (not the
//!   layout) sees our frame; the placement-time hashes, noise and wind see the game frame.
//!
//! Default ON once an offset is known: the game's ring origin is the control unit's act tile minus 9,
//! so its grass square and Clutter grid run in act tiles. With the act-frame composite this puts the
//! Clutter pebbles, sticks and grass clumps where the game draws them (GPU result at the camp start).
//! `D2R_GRASS_ACT_FRAME=0` keeps the placement in the plan frame.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Off switch (default on).
pub const GRASS_FRAME_ENV: &str = "D2R_GRASS_ACT_FRAME";
/// World units per tile (game .rdata 10.0f, as `CELL`).
const CELL: f32 = 10.0;

/// The `D2R_GRASS_ACT_FRAME` value: "0" = off; unset or anything else = on.
pub fn parse_switch(v: Option<&str>) -> bool {
    v.is_none_or(|v| v.trim() != "0")
}

fn switch_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| parse_switch(std::env::var(GRASS_FRAME_ENV).ok().as_deref()))
}

/// (act tile - plan tile) of the loaded plan, packed (x in the low 32 bits); u64::MAX = unknown.
static ACT_OFFSET: AtomicU64 = AtomicU64::new(u64::MAX);

/// The loaded plan's act-tile offset: a level's `origin_tiles - offset_tiles` (joined plan) or
/// `origin_tiles` (single-level plan at plan origin).
pub fn set_act_offset_tiles(d: [i32; 2]) {
    // The terrain composite takes the same act frame (its own switch, D2R_GAME_FRAME=0 = plan frame).
    d2r_map::generation::game_frame::set_act_offset_tiles(d);
    let packed = u64::from(d[0] as u32) | (u64::from(d[1] as u32) << 32);
    ACT_OFFSET.store(packed, Ordering::SeqCst);
}

/// Forgets the act offset of an earlier plan (a plan without act levels): grass, Clutter and the
/// terrain composite stay in the plan frame.
pub fn clear_act_offset() {
    d2r_map::generation::game_frame::clear_act_offset();
    ACT_OFFSET.store(u64::MAX, Ordering::SeqCst);
}

/// The offset in tiles when known.
pub fn act_offset_tiles() -> Option<[i32; 2]> {
    let p = ACT_OFFSET.load(Ordering::SeqCst);
    (p != u64::MAX).then(|| [p as u32 as i32, (p >> 32) as u32 as i32])
}

/// The offset D in world units, when the switch is on and the plan's offset is known.
pub fn offset() -> Option<[f32; 2]> {
    if !switch_on() {
        return None;
    }
    act_offset_tiles().map(|d| d.map(|v| v as f32 * CELL))
}

/// One offset for every level of a joined plan: (act - plan) per level; the first level's value and
/// whether all levels agree.
pub fn joined_offset(levels: &[([i32; 2], [i32; 2])]) -> Option<([i32; 2], bool)> {
    let d: Vec<[i32; 2]> = levels.iter().map(|(o, p)| [o[0] - p[0], o[1] - p[1]]).collect();
    let first = *d.first()?;
    Some((first, d.iter().all(|v| *v == first)))
}

fn rd(b: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn wr(b: &mut [u8], at: usize, v: f32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn add(b: &mut [u8], at: usize, v: f32) {
    let x = rd(b, at) + v;
    wr(b, at, x);
}

/// Adds `d` to the world-space rows of the four placement CBs ([CB10, CB3, CB11, CB2]) after the
/// reference setters ran (see the module docs).
pub fn shift_constants(cbs: &mut [Vec<u8>; 4], d: [f32; 2]) {
    let [dx, dz] = d;
    let row = |r: usize, c: usize| r * 16 + c * 4;
    // CB10 row 1 (eye xyz), row 3 .zw, row 47 .zw.
    let c10 = &mut cbs[0];
    for (r, cx, cz) in [(1, 0, 2), (3, 2, 3), (47, 2, 3)] {
        add(c10, row(r, cx), dx);
        add(c10, row(r, cz), dz);
    }
    // CB2 row 3 .zw (square centre).
    let c2 = &mut cbs[3];
    add(c2, row(3, 2), dx);
    add(c2, row(3, 3), dz);
    // CB3 rows 21..24: clip = r21 x + r22 y + r23 z + r24 -> r24 -= dx r21 + dz r23.
    let c3 = &mut cbs[1];
    for c in 0..4 {
        let v = rd(c3, row(24, c)) - dx * rd(c3, row(21, c)) - dz * rd(c3, row(23, c));
        wr(c3, row(24, c), v);
    }
}

/// The t41 height square origin in our frame for the shifted CB10[47].zw `sq`.
pub fn our_square(sq: [f32; 2], d: Option<[f32; 2]>) -> [f32; 2] {
    match d {
        Some(d) => [sq[0] - d[0], sq[1] - d[1]],
        None => sq,
    }
}

/// Grass record stride and Clutter block size (original CSs).
const GRASS_STRIDE_WORDS: u32 = 40;
const CLUTTER_PER_TYPE: u32 = 5184;

const WGSL: &str = r#"
struct P { d: vec2<f32>, cap: u32, pad: u32 }
@group(0) @binding(0) var<storage, read_write> rec: array<f32>;
@group(0) @binding(1) var<storage, read> cnt: array<u32>;
@group(0) @binding(2) var<uniform> p: P;

@compute @workgroup_size(256)
fn grass(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = g.x;
    if (i >= min(cnt[1], p.cap)) { return; }
    let b = i * 40u;
    rec[b] = rec[b] - p.d.x;
    rec[b + 2u] = rec[b + 2u] - p.d.y;
    rec[b + 4u] = rec[b + 4u] - p.d.x;
    rec[b + 6u] = rec[b + 6u] - p.d.y;
    rec[b + 16u] = rec[b + 16u] - p.d.x;
    rec[b + 18u] = rec[b + 18u] - p.d.y;
}

@compute @workgroup_size(256)
fn clutter(@builtin(global_invocation_id) g: vec3<u32>) {
    let i = g.x;
    if (i >= p.cap) { return; }
    let t = i / 5184u;
    if (i % 5184u >= min(cnt[t], 5184u)) { return; }
    let b = i * 8u;
    rec[b] = rec[b] - p.d.x;
    rec[b + 2u] = rec[b + 2u] - p.d.y;
}
"#;

/// The record position shift (HOST POLICY, see the module docs). One per device.
pub struct RecordShift {
    layout: wgpu::BindGroupLayout,
    grass: wgpu::ComputePipeline,
    clutter: wgpu::ComputePipeline,
    /// [grass, clutter] parameters (separate buffers: both dispatches go into one encoder).
    params: [wgpu::Buffer; 2],
}

impl RecordShift {
    pub fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("grassref record frame shift"), source: wgpu::ShaderSource::Wgsl(WGSL.into()) });
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("grassref record frame shift"),
            entries: &[storage(0, false), storage(1, true), wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("grassref record frame shift"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipe = |entry| device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("grassref record frame shift"), layout: Some(&pl), module: &module, entry_point: Some(entry), compilation_options: Default::default(), cache: None });
        let param = || device.create_buffer(&wgpu::BufferDescriptor { label: Some("grassref record frame shift params"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        Self { grass: pipe("grass"), clutter: pipe("clutter"), layout, params: [param(), param()] }
    }

    /// Subtracts `d` from the positions of the first `counter[1]` (at most `capacity`) grass records.
    pub fn record_grass(&self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, records: &wgpu::Buffer, counter: &wgpu::Buffer, capacity: u32, d: [f32; 2]) {
        let cap = capacity.min((records.size() / (u64::from(GRASS_STRIDE_WORDS) * 4)) as u32);
        self.dispatch(device, queue, encoder, 0, records, counter, cap, d);
    }

    /// Subtracts `d` from the positions of every counted Clutter record (`counter[type]` per block of
    /// 5184).
    pub fn record_clutter(&self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, records: &wgpu::Buffer, counter: &wgpu::Buffer, d: [f32; 2]) {
        let types = (counter.size() / 4) as u32;
        let cap = (records.size() / 32).min(u64::from(types * CLUTTER_PER_TYPE)) as u32;
        self.dispatch(device, queue, encoder, 1, records, counter, cap, d);
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch(&self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, which: usize, records: &wgpu::Buffer, counter: &wgpu::Buffer, cap: u32, d: [f32; 2]) {
        if cap == 0 {
            return;
        }
        let mut p = [0u8; 16];
        p[0..4].copy_from_slice(&d[0].to_le_bytes());
        p[4..8].copy_from_slice(&d[1].to_le_bytes());
        p[8..12].copy_from_slice(&cap.to_le_bytes());
        queue.write_buffer(&self.params[which], 0, &p);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("grassref record frame shift"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: records.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: counter.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: self.params[which].as_entire_binding() },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("grassref record frame shift"), timestamp_writes: None });
        pass.set_pipeline(if which == 0 { &self.grass } else { &self.clutter });
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(cap.div_ceil(256), 1, 1);
    }
}

static SHARED: std::sync::Mutex<Option<std::sync::Arc<RecordShift>>> = std::sync::Mutex::new(None);

/// The open world's shift pipeline (one device per world).
pub fn shared(device: &wgpu::Device) -> std::sync::Arc<RecordShift> {
    SHARED.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(|| std::sync::Arc::new(RecordShift::new(device))).clone()
}

/// Forgets the pipeline with the world that made it; the next open's new
/// instance builds its own (`WorldScene::close`).
pub fn release() {
    *SHARED.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// One status line for the console (printed once by the caller).
pub fn status() -> String {
    let composite = d2r_map::generation::game_frame::status();
    match (switch_on(), act_offset_tiles()) {
        (false, _) => format!("grass frame: off ({GRASS_FRAME_ENV}=0: grass and Clutter placed in the plan frame); {composite}"),
        (true, None) => format!("grass frame: on, no act offset known (plan without act levels): grass stays in the plan frame; {composite}"),
        (true, Some(d)) => format!("grass frame: on, grass and Clutter placed in the act tile frame, offset {} {} tiles = {} {} world ({GRASS_FRAME_ENV}=0 = plan frame); {composite}", d[0], d[1], d[0] as f32 * CELL, d[1] as f32 * CELL),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cbs() -> [Vec<u8>; 4] {
        [vec![0u8; 928], vec![0u8; 400], vec![0u8; 64], vec![0u8; 64]]
    }

    #[test]
    fn switch_default_on() {
        assert!(parse_switch(None));
        assert!(parse_switch(Some("1")));
        assert!(!parse_switch(Some("0")));
        assert!(!parse_switch(Some(" 0 ")));
    }

    #[test]
    fn joined_offset_takes_act_minus_plan() {
        // seed 3101: camp origin [1104, 1080] at plan offset [40, 0].
        assert_eq!(joined_offset(&[([1104, 1080], [40, 0]), ([1064, 1120], [0, 40])]), Some(([1064, 1080], true)));
        assert_eq!(joined_offset(&[([1104, 1080], [40, 0]), ([1000, 1000], [0, 0])]), Some(([1064, 1080], false)));
        assert_eq!(joined_offset(&[]), None);
    }

    #[test]
    fn constants_move_and_projection_compensates() {
        let mut c = cbs();
        let put = |b: &mut Vec<u8>, r: usize, v: [f32; 4]| (0..4).for_each(|i| wr(b, r * 16 + i * 4, v[i]));
        put(&mut c[0], 1, [700.0, 20.0, 400.0, 0.0]);
        put(&mut c[0], 3, [0.0, 0.0, 540.0, 360.0]);
        put(&mut c[0], 47, [0.0, 0.0, 610.0, 330.0]);
        put(&mut c[3], 3, [0.0, 0.0, 700.0, 420.0]);
        let m = [[0.7, -0.4, 0.1, 0.2], [0.0, 0.8, 0.3, 0.1], [-0.7, -0.4, 0.2, 0.3], [5.0, 6.0, 7.0, 1.0]];
        for (i, r) in m.iter().enumerate() {
            put(&mut c[1], 21 + i, *r);
        }
        let clip = |c: &[Vec<u8>; 4], p: [f32; 3]| -> [f32; 4] { std::array::from_fn(|k| rd(&c[1], 21 * 16 + k * 4) * p[0] + rd(&c[1], 22 * 16 + k * 4) * p[1] + rd(&c[1], 23 * 16 + k * 4) * p[2] + rd(&c[1], 24 * 16 + k * 4)) };
        let before = clip(&c, [707.0, 3.0, 419.0]);
        let d = [10640.0, 10800.0];
        shift_constants(&mut c, d);
        assert_eq!([rd(&c[0], 16), rd(&c[0], 20), rd(&c[0], 24)], [11340.0, 20.0, 11200.0]);
        assert_eq!([rd(&c[0], 3 * 16 + 8), rd(&c[0], 3 * 16 + 12)], [11180.0, 11160.0]);
        assert_eq!([rd(&c[0], 47 * 16 + 8), rd(&c[0], 47 * 16 + 12)], [11250.0, 11130.0]);
        assert_eq!([rd(&c[3], 3 * 16 + 8), rd(&c[3], 3 * 16 + 12)], [11340.0, 11220.0]);
        let after = clip(&c, [707.0 + d[0], 3.0, 419.0 + d[1]]);
        for k in 0..4 {
            assert!((before[k] - after[k]).abs() < 0.02, "{before:?} {after:?}");
        }
        assert_eq!(our_square([11250.0, 11130.0], Some(d)), [610.0, 330.0]);
        assert_eq!(our_square([610.0, 330.0], None), [610.0, 330.0]);
    }

    #[test]
    fn act_offset_round_trips() {
        set_act_offset_tiles([1064, -3]);
        assert_eq!(act_offset_tiles(), Some([1064, -3]));
    }
}
