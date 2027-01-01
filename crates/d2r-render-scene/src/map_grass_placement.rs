//! Original grass placement runtime for streamed map windows (owner 881).
//!
//! Executes only the original placement CS (84ec08d1) with the reference host bindings of
//! `source_grass_runtime.h`: root CBVs b10/b3/b11/b2 from the window's four source constant
//! blocks, inputs t10 (2D array) and t35/t36/t41, static samplers s0 wrap / s3 clamp / s4 wrap
//! (linear, MaxLOD FLT_MAX), u0 = 160-byte records x capacity and u1 = a raw 8-word counter reset to
//! zero. The original CS appends with one `imm_atomic_iadd u1, l(4), l(1)`, so counter word 1 is the
//! record count. The indirect draw arguments are the reference host reset `{11,0,0,0}` with
//! InstanceCount copied from counter word 1 by a buffer copy (no authored shader).
//!
//! The reference host's crop (`grass_compact.hlsl`) and deterministic order
//! (`grass_order*.hlsl`) are authored programs and are NOT executed: every source record is kept and
//! record order is the GPU's atomic order. Native ordering/crop ownership stays unresolved.
//! The CS program text is the compiler's controlled-compute payload, pinned by SHA-256.
use crate::map_grass::{opcode, Declaration, Dxbc, ResourceDimension, ShaderStage};
use std::sync::Arc;

pub type Result<T> = std::result::Result<T, String>;

pub const CS_SHA256: &str = "84ec08d1897567a0d66eb13e34672d2774d214ef1258241ddb1a60d4df75d584";
/// `prepare_controlled_compute("map-original-grass-placement", ...)` WGSL (865e-final
/// compiler, adapter d2r-iridia865d-r3r4-v1-precision32, capacity view 1,327,104).
pub const CS_PAYLOAD_WGSL_SHA256: &str = "9d5e7e5c4d9806a6c9bab83c24850f98904c2bd04ef70f1e569e5eed511794b7";
pub const CB_REGISTERS: [u32; 4] = [10, 3, 11, 2];
pub const CB_BYTES: [u32; 4] = [928, 400, 56336, 64];
/// [`WindowPlacement::write_constants`] skips a CB whose bytes equal the ones it holds
/// (its creation contents, then the last write; nothing else writes these buffers). CB11 (56336 bytes) changes only
/// with the clutter domain, so it was re-uploaded every frame through `write_buffer` unchanged. The buffers hold the
/// same bytes before every dispatch and draw. The same switch makes the HOST ID mask bind group of
/// `map_grass_draw::WindowGrass` once per grass target set instead of every frame. Off with `D2R_GRASS_CB_SKIP=0`; in-run A/B name `grasscb`.
pub fn grass_cb_skip() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_GRASS_CB_SKIP").map_or(true, |v| v.trim() != "0")) && !AB_CB.load(std::sync::atomic::Ordering::Relaxed)
}
static AB_CB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The in-run A/B off block of `grasscb` (timing only).
pub fn set_ab(off: bool) {
    AB_CB.store(off, std::sync::atomic::Ordering::Relaxed);
}
/// Deterministic canonical ordering of emitted grass placement records (`D2R_GRASS_DETERMINISTIC=1`).
/// Off by default so steady-state gameplay pays zero extra GPU work or scratch memory.
pub fn deterministic_order() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_GRASS_DETERMINISTIC").is_ok_and(|v| v.trim() == "1"))
}
/// Power-of-two sort table length for a placement capacity (at least one 512-element local block).
pub fn canonical_sort_len(capacity: u32) -> u32 {
    capacity.max(1).next_power_of_two().max(512)
}
/// Step schedule `(k, j)` for hybrid bitonic sort over `pow2_n` elements.
/// Entry 0 is `(0, 0)` (used by init, initial 512-element local sort, gather and copy-back).
/// For each outer stage `k >= 1024`, `j > 256` runs global compare-exchange steps and `j == 0`
/// runs the fused 512-element shared-memory merge for `j = 256..1`.
pub fn bitonic_schedule(pow2_n: u32) -> Vec<(u32, u32)> {
    let mut steps = vec![(0u32, 0u32)];
    let mut k = 1024u32;
    while k <= pow2_n {
        let mut j = k >> 1;
        while j >= 512 {
            steps.push((k, j));
            j >>= 1;
        }
        steps.push((k, 0));
        match k.checked_shl(1) {
            Some(next) => k = next,
            None => break,
        }
    }
    steps
}

const CANONICAL_ORDER_WGSL: &str = r#"
struct SortKey {
    k0: u32,
    k1: u32,
    idx: u32,
    pad: u32,
};

struct SortParams {
    k: u32,
    j: u32,
    capacity: u32,
    pow2_n: u32,
};

@group(0) @binding(0) var<storage, read_write> records: array<u32>;
@group(0) @binding(1) var<storage, read> counter: array<u32>;
@group(0) @binding(2) var<storage, read_write> keys: array<SortKey>;
@group(0) @binding(3) var<storage, read_write> scratch: array<u32>;
@group(1) @binding(0) var<uniform> params: SortParams;

var<workgroup> tile: array<SortKey, 512>;

fn clamped_count(cap: u32) -> u32 {
    return min(counter[1u], cap);
}

fn active_pow2(n: u32, pow2_n: u32) -> u32 {
    if (n <= 1u) {
        return 0u;
    }
    let p = 1u << (32u - countLeadingZeros(n - 1u));
    return min(max(p, 512u), pow2_n);
}

fn record_hash(idx: u32) -> vec2<u32> {
    let base = idx * 40u;
    var h0: u32 = 2166136261u;
    var h1: u32 = 374761393u;
    for (var w: u32 = 0u; w < 40u; w = w + 1u) {
        let v = records[base + w];
        h0 = (h0 ^ v) * 16777619u;
        h1 = (h1 ^ (v + w * 2654435761u)) * 2246822519u;
        h1 = (h1 << 13u) | (h1 >> 19u);
    }
    return vec2<u32>(h0, h1);
}

fn less_than(a: SortKey, b: SortKey) -> bool {
    if (a.idx == 0xFFFFFFFFu) {
        return false;
    }
    if (b.idx == 0xFFFFFFFFu) {
        return true;
    }
    if (a.k0 != b.k0) {
        return a.k0 < b.k0;
    }
    if (a.k1 != b.k1) {
        return a.k1 < b.k1;
    }
    let ba = a.idx * 40u;
    let bb = b.idx * 40u;
    for (var w: u32 = 0u; w < 40u; w = w + 1u) {
        let wa = records[ba + w];
        let wb = records[bb + w];
        if (wa != wb) {
            return wa < wb;
        }
    }
    return false;
}

@compute @workgroup_size(256)
fn init_keys(@builtin(global_invocation_id) gid: vec3<u32>) {
    let n = clamped_count(params.capacity);
    let sort_len = active_pow2(n, params.pow2_n);
    let i = gid.x;
    if (i >= sort_len) {
        return;
    }
    if (i < n) {
        let h = record_hash(i);
        keys[i] = SortKey(h.x, h.y, i, 0u);
    } else {
        keys[i] = SortKey(0xFFFFFFFFu, 0xFFFFFFFFu, 0xFFFFFFFFu, 0u);
    }
}

@compute @workgroup_size(256)
fn local_sort_512(
    @builtin(workgroup_id) wgid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let n = clamped_count(params.capacity);
    let sort_len = active_pow2(n, params.pow2_n);
    let base = wgid.x * 512u;
    if (base >= sort_len) {
        return;
    }
    let t = lid.x;
    tile[t] = keys[base + t];
    tile[t + 256u] = keys[base + t + 256u];
    workgroupBarrier();

    for (var k: u32 = 2u; k <= 512u; k = k << 1u) {
        for (var j: u32 = k >> 1u; j > 0u; j = j >> 1u) {
            let low_mask = j - 1u;
            let lo = ((t & ~low_mask) << 1u) | (t & low_mask);
            let hi = lo | j;
            let asc = ((base + lo) & k) == 0u;
            let a = tile[lo];
            let b = tile[hi];
            let do_swap = select(less_than(a, b), less_than(b, a), asc);
            if (do_swap) {
                tile[lo] = b;
                tile[hi] = a;
            }
            workgroupBarrier();
        }
    }

    keys[base + t] = tile[t];
    keys[base + t + 256u] = tile[t + 256u];
}

@compute @workgroup_size(256)
fn global_step(@builtin(global_invocation_id) gid: vec3<u32>) {
    let n = clamped_count(params.capacity);
    let sort_len = active_pow2(n, params.pow2_n);
    let k = params.k;
    let j = params.j;
    if (k > sort_len) {
        return;
    }
    let t = gid.x;
    if (t >= (sort_len >> 1u)) {
        return;
    }
    let low_mask = j - 1u;
    let lo = ((t & ~low_mask) << 1u) | (t & low_mask);
    let hi = lo | j;
    let asc = (lo & k) == 0u;
    let a = keys[lo];
    let b = keys[hi];
    let do_swap = select(less_than(a, b), less_than(b, a), asc);
    if (do_swap) {
        keys[lo] = b;
        keys[hi] = a;
    }
}

@compute @workgroup_size(256)
fn local_merge_512(
    @builtin(workgroup_id) wgid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let n = clamped_count(params.capacity);
    let sort_len = active_pow2(n, params.pow2_n);
    let k = params.k;
    let base = wgid.x * 512u;
    if (k > sort_len || base >= sort_len) {
        return;
    }
    let t = lid.x;
    tile[t] = keys[base + t];
    tile[t + 256u] = keys[base + t + 256u];
    workgroupBarrier();

    let asc = (base & k) == 0u;
    for (var j: u32 = 256u; j > 0u; j = j >> 1u) {
        let low_mask = j - 1u;
        let lo = ((t & ~low_mask) << 1u) | (t & low_mask);
        let hi = lo | j;
        let a = tile[lo];
        let b = tile[hi];
        let do_swap = select(less_than(a, b), less_than(b, a), asc);
        if (do_swap) {
            tile[lo] = b;
            tile[hi] = a;
        }
        workgroupBarrier();
    }

    keys[base + t] = tile[t];
    keys[base + t + 256u] = tile[t + 256u];
}

@compute @workgroup_size(256)
fn gather_records(@builtin(global_invocation_id) gid: vec3<u32>) {
    let n = clamped_count(params.capacity);
    if (n <= 1u) {
        return;
    }
    let i = gid.x;
    if (i >= n) {
        return;
    }
    let src = keys[i].idx;
    if (src >= n) {
        return;
    }
    let dst_base = i * 40u;
    let src_base = src * 40u;
    for (var w: u32 = 0u; w < 40u; w = w + 1u) {
        scratch[dst_base + w] = records[src_base + w];
    }
}

@compute @workgroup_size(256)
fn copy_back_records(@builtin(global_invocation_id) gid: vec3<u32>) {
    let n = clamped_count(params.capacity);
    if (n <= 1u) {
        return;
    }
    let i = gid.x;
    if (i >= n) {
        return;
    }
    let base = i * 40u;
    for (var w: u32 = 0u; w < 40u; w = w + 1u) {
        records[base + w] = scratch[base + w];
    }
}
"#;

struct CanonicalOrderPipeline {
    init_keys: wgpu::ComputePipeline,
    local_sort_512: wgpu::ComputePipeline,
    global_step: wgpu::ComputePipeline,
    local_merge_512: wgpu::ComputePipeline,
    gather_records: wgpu::ComputePipeline,
    copy_back_records: wgpu::ComputePipeline,
    data_layout: wgpu::BindGroupLayout,
    params_layout: wgpu::BindGroupLayout,
    shared_scratch: std::sync::Mutex<Option<(u32, u64, wgpu::Buffer, wgpu::Buffer)>>,
}

impl CanonicalOrderPipeline {
    fn new(device: &wgpu::Device) -> Self {
        use wgpu::*;
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grass canonical record order"),
            source: ShaderSource::Wgsl(CANONICAL_ORDER_WGSL.into()),
        });
        let sbo = |binding, read_only| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::COMPUTE,
            ty: BindingType::Buffer { ty: BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let data_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grass canonical order data"),
            entries: &[sbo(0, false), sbo(1, true), sbo(2, false), sbo(3, false)],
        });
        let params_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grass canonical order params"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: std::num::NonZeroU64::new(16),
                },
                count: None,
            }],
        });
        let pl = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grass canonical order"),
            bind_group_layouts: &[Some(&data_layout), Some(&params_layout)],
            immediate_size: 0,
        });
        let mk = |entry| device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&pl),
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        });
        Self {
            init_keys: mk("init_keys"),
            local_sort_512: mk("local_sort_512"),
            global_step: mk("global_step"),
            local_merge_512: mk("local_merge_512"),
            gather_records: mk("gather_records"),
            copy_back_records: mk("copy_back_records"),
            data_layout,
            params_layout,
            shared_scratch: std::sync::Mutex::new(None),
        }
    }

    fn scratch_buffers(&self, device: &wgpu::Device, pow2_n: u32, scratch_bytes: u64) -> (wgpu::Buffer, wgpu::Buffer) {
        use wgpu::*;
        let mut g = self.shared_scratch.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((n, bytes, keys, scratch)) = g.as_ref()
            && *n >= pow2_n
            && *bytes >= scratch_bytes
        {
            return (keys.clone(), scratch.clone());
        }
        let keys = device.create_buffer(&BufferDescriptor {
            label: Some("grass canonical order keys"),
            size: u64::from(pow2_n) * 16,
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let scratch = device.create_buffer(&BufferDescriptor {
            label: Some("grass canonical order scratch"),
            size: scratch_bytes.max(RECORD_STRIDE),
            usage: BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        *g = Some((pow2_n, scratch_bytes, keys.clone(), scratch.clone()));
        (keys, scratch)
    }
}

struct WindowCanonicalOrder {
    pow2_n: u32,
    steps: Vec<(u32, u32)>,
    stride: u32,
    data_group: wgpu::BindGroup,
    params_group: wgpu::BindGroup,
    _keys: wgpu::Buffer,
    _scratch: wgpu::Buffer,
    _params: wgpu::Buffer,
}

impl WindowCanonicalOrder {
    fn new(
        device: &wgpu::Device,
        pipe: &CanonicalOrderPipeline,
        plan: &PlacementPlan,
        records: &wgpu::Buffer,
        counter: &wgpu::Buffer,
    ) -> Self {
        use wgpu::util::DeviceExt;
        use wgpu::*;
        let pow2_n = canonical_sort_len(plan.capacity);
        let steps = bitonic_schedule(pow2_n);
        let stride = device.limits().min_uniform_buffer_offset_alignment.max(256);
        let mut param_bytes = vec![0u8; steps.len() * stride as usize];
        for (idx, &(k, j)) in steps.iter().enumerate() {
            let at = idx * stride as usize;
            let words = [k, j, plan.capacity, pow2_n];
            param_bytes[at..at + 16].copy_from_slice(bytemuck::cast_slice(&words));
        }
        let (keys, scratch) = pipe.scratch_buffers(device, pow2_n, plan.record_bytes);
        let params = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("grass canonical order params"),
            contents: &param_bytes,
            usage: BufferUsages::UNIFORM,
        });
        let data_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grass canonical order data"),
            layout: &pipe.data_layout,
            entries: &[
                BindGroupEntry { binding: 0, resource: records.as_entire_binding() },
                BindGroupEntry { binding: 1, resource: counter.as_entire_binding() },
                BindGroupEntry { binding: 2, resource: keys.as_entire_binding() },
                BindGroupEntry { binding: 3, resource: scratch.as_entire_binding() },
            ],
        });
        let params_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grass canonical order params"),
            layout: &pipe.params_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer: &params,
                    offset: 0,
                    size: std::num::NonZeroU64::new(16),
                }),
            }],
        });
        Self { pow2_n, steps, stride, data_group, params_group, _keys: keys, _scratch: scratch, _params: params }
    }

    fn record(&self, pipe: &CanonicalOrderPipeline, encoder: &mut wgpu::CommandEncoder, capacity: u32) {
        let init_wg = self.pow2_n.div_ceil(256);
        let block_wg = self.pow2_n / 512;
        let copy_wg = capacity.div_ceil(256);
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("grass canonical record order"),
            timestamp_writes: None,
        });
        pass.set_bind_group(0, &self.data_group, &[]);
        pass.set_bind_group(1, &self.params_group, &[0]);
        pass.set_pipeline(&pipe.init_keys);
        pass.dispatch_workgroups(init_wg, 1, 1);
        pass.set_pipeline(&pipe.local_sort_512);
        pass.dispatch_workgroups(block_wg, 1, 1);
        for (idx, &(_, j)) in self.steps.iter().enumerate().skip(1) {
            let offset = (idx as u32) * self.stride;
            pass.set_bind_group(1, &self.params_group, &[offset]);
            if j == 0 {
                pass.set_pipeline(&pipe.local_merge_512);
            } else {
                pass.set_pipeline(&pipe.global_step);
            }
            pass.dispatch_workgroups(block_wg, 1, 1);
        }
        pass.set_bind_group(1, &self.params_group, &[0]);
        pass.set_pipeline(&pipe.gather_records);
        pass.dispatch_workgroups(copy_wg, 1, 1);
        pass.set_pipeline(&pipe.copy_back_records);
        pass.dispatch_workgroups(copy_wg, 1, 1);
    }
}
pub const INPUT_SLOTS: [u32; 4] = [10, 35, 36, 41];
pub const RECORD_STRIDE: u64 = 160;
pub const COUNTER_WORDS: u64 = 8;
pub const COUNTER_RESET: [u32; 8] = [0; 8];
/// Reference host draw-argument reset: VertexCountPerInstance 11 (VS `v0*0.1`), StartVertex 0,
/// StartInstance 0. InstanceCount is replaced by the counter copy each placement.
pub const ARGS_RESET: [u32; 4] = [11, 0, 0, 0];
pub const MAX_CAPACITY: u32 = 1_500_000;
/// Largest t35/t36/t41 extent: the terrain ring sized by the game formula reaches 5904 at 4K and
/// at most 8064 (the ring clamp), inside the 8192 two-dimensional texture limit every wgpu device has.
pub const MAX_INPUT_EXTENT: u32 = 8192;
/// Reference host placement bind layout (compiler caller contract): group 0 CBs at binding =
/// register, group 1 samplers at 64+register and textures at binding = register, group 2 u0/u1.
pub const SAMPLER_BINDINGS: [(u32, wgpu::AddressMode); 3] = [(64, wgpu::AddressMode::Repeat), (67, wgpu::AddressMode::ClampToEdge), (68, wgpu::AddressMode::Repeat)];

fn hex(s: &str) -> [u8; 32] { std::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()) }
fn sha(b: &[u8]) -> [u8; 32] { use sha2::Digest; sha2::Sha256::digest(b).into() }

/// One original input texture (mip 0 only, rows tightly packed): R32G32B32A32_FLOAT texels, or
/// R8G8B8A8_UNORM for the terrain ring slots t35/t36 (the game's ring format, terrain_packet A8).
#[derive(Clone)]
pub struct InputTexture { pub slot: u32, pub width: u32, pub height: u32, pub layers: u32, pub array: bool, pub texels: Arc<[u8]> }
impl InputTexture {
    /// True for a terrain ring slot (t35/t36) held as RGBA8 UNORM (4 B/texel in the container).
    pub fn ring8(&self) -> bool {
        let texels = u64::from(self.width) * u64::from(self.height) * u64::from(self.layers);
        matches!(self.slot, 35 | 36) && self.texels.len() as u64 == texels * 4
    }
    /// T41 held as R32Float (4 B/texel, DXGI 41) in the container.
    pub fn height32(&self) -> bool {
        let texels = u64::from(self.width) * u64::from(self.height) * u64::from(self.layers);
        self.slot == 41 && self.texels.len() as u64 == texels * 4
    }
    /// Container bytes per texel (D2GRASS1, plan, `from_grass`): 4 for an RGBA8 ring slot or an
    /// R32Float t41, else 16. The GPU texture can differ ([`input_texel_bytes`]).
    pub fn stride(&self) -> u32 {
        if self.ring8() || self.height32() { 4 } else { 16 }
    }
    /// A ring slot (t35/t36) with no texels is the window's resident
    /// terrain ring texture, bound at window bind ([`WindowPlacement::bind_ring`]) instead of an
    /// uploaded copy. The original CS reads t35/t36 toroidally (t36 `ld` at
    /// `frc((p - CB10[3].zw) / 180) * CB10[13].x`, t35/t36 `sample_l` through s0 = WRAP), so the
    /// container's CB10[3].zw must then be the ring origin (bank_template, grass.rs).
    pub fn ring_resident(&self) -> bool {
        matches!(self.slot, 35 | 36) && self.texels.is_empty()
    }
    /// grass B1: a t41 with no texels is the domain's resident height target, written by the
    /// GPU height pass ([`crate::map_grass`] height) and bound by a height-mode
    /// [`PlacementPipeline::with_height`] instead of an uploaded copy.
    pub fn height_resident(&self) -> bool {
        self.slot == 41 && self.texels.is_empty()
    }
}
/// Container bytes per texel of a renderer-prep grass input: RGBA32F, the RGBA8 ring (t35/t36,
/// terrain_packet A8) or an R32Float t41 (bank_template A5); None refuses the format.
fn container_texel_bytes(slot: u32, f: d2r_map::renderer_prep::TextureFormat) -> Option<u64> {
    use d2r_map::renderer_prep::TextureFormat as F;
    match (slot, f) {
        (_, F::Rgba32Float) => Some(16),
        (35 | 36, F::Rgba8Unorm) => Some(4),
        (41, F::R32Float) => Some(4),
        _ => None,
    }
}
/// Slots of `inputs` that the window uploads: every input slot except the ring-resident ones and,
/// for a height-mode pipeline (`height`) or a height-resident t41, t41.
fn uploaded_slots(inputs: &PlacementInputs, height: bool) -> impl Iterator<Item = u32> + '_ {
    INPUT_SLOTS.iter().copied().filter(move |s| {
        let t = inputs.texture(*s);
        !t.ring_resident() && !(*s == 41 && (height || t.height_resident()))
    })
}

/// The window's original placement inputs. Immutable; share one Arc between all consumers.
#[derive(Clone)]
pub struct PlacementInputs { pub extent: [u32; 2], pub capacity: u32, pub constants: [Arc<[u8]>; 4], pub textures: Vec<InputTexture> }

fn rd(b: &[u8], at: &mut usize, n: usize) -> Result<std::ops::Range<usize>> {
    let r = *at..at.checked_add(n).ok_or("input extent")?;
    if r.end > b.len() { return Err("truncated D2GRASS1 input".into()); }
    *at = r.end;
    Ok(r)
}
fn u(b: &[u8], at: &mut usize) -> Result<u32> { let r = rd(b, at, 4)?; Ok(u32::from_le_bytes(b[r].try_into().unwrap())) }

impl PlacementInputs {
    /// Parses the window's original `D2GRASS1` grass-input file (the same layout the reference host
    /// and `d2r_map::inputs::grass` read).
    pub fn parse_d2grass1(b: &[u8]) -> Result<Self> {
        let mut at = 0;
        if b[rd(b, &mut at, 8)?] != *b"D2GRASS1" { return Err("D2GRASS1 magic".into()); }
        let (w, h, capacity) = (u(b, &mut at)?, u(b, &mut at)?, u(b, &mut at)?);
        let constants = CB_BYTES.map(|n| rd(b, &mut at, n as usize).map(|r| Arc::<[u8]>::from(&b[r])));
        let constants = [constants[0].clone()?, constants[1].clone()?, constants[2].clone()?, constants[3].clone()?];
        let n = u(b, &mut at)?;
        if n != 4 { return Err("grass input texture count".into()); }
        let mut textures = Vec::new();
        for _ in 0..n {
            let (slot, width, height, layers, array, bytes) = (u(b, &mut at)?, u(b, &mut at)?, u(b, &mut at)?, u(b, &mut at)?, u(b, &mut at)?, u(b, &mut at)?);
            let texels = u64::from(width) * u64::from(height) * u64::from(layers);
            let four = u64::from(bytes) == texels * 4;
            if u64::from(bytes) != texels * 16 && !(matches!(slot, 35 | 36) && (four || bytes == 0)) && !(slot == 41 && (four || bytes == 0)) { return Err("grass input texture bytes".into()); }
            let r = rd(b, &mut at, bytes as usize)?;
            textures.push(InputTexture { slot, width, height, layers, array: array != 0, texels: b[r].into() });
        }
        if at != b.len() { return Err("trailing D2GRASS1 bytes".into()); }
        let inputs = Self { extent: [w, h], capacity, constants, textures };
        PlacementPlan::new(&inputs)?;
        Ok(inputs)
    }
    /// The same inputs from the streamed window's genuine renderer preparation.
    pub fn from_grass(g: &d2r_map::renderer_prep::Grass) -> Result<Self> {
        Self::from_grass_for(g, false)
    }
    /// As [`Self::from_grass`]; with `height` (grass B1 height pass) t41's texels are not read
    /// (the t41 input is height-resident).
    pub fn from_grass_for(g: &d2r_map::renderer_prep::Grass, height: bool) -> Result<Self> {
        use d2r_map::renderer_prep::{ByteView, TextureView};
        let read = |v: &ByteView| -> Result<Arc<[u8]>> { let mut b = vec![0u8; v.len() as usize]; v.read_exact_at(0, &mut b).map_err(|e| e.to_string())?; Ok(b.into()) };
        if g.constants().len() != 4 { return Err("grass CB count".into()); }
        let constants = [read(&g.constants()[0])?, read(&g.constants()[1])?, read(&g.constants()[2])?, read(&g.constants()[3])?];
        let mut textures = Vec::new();
        for b in g.inputs() {
            let t = b.texture();
            let d = t.descriptor();
            let Some(px) = container_texel_bytes(b.slot(), d.format) else { return Err("grass input texture format/mips".into()) };
            if d.mips != 1 || t.subresources().len() as u32 != d.layers { return Err("grass input texture format/mips".into()); }
            let skip = height && b.slot() == 41;
            let mut texels = Vec::with_capacity(if skip { 0 } else { (u64::from(d.width) * u64::from(d.height) * u64::from(d.layers) * px) as usize });
            if !skip { for s in t.subresources() { texels.extend_from_slice(&read(s)?); } }
            textures.push(InputTexture { slot: b.slot(), width: d.width, height: d.height, layers: d.layers, array: d.view == TextureView::Texture2dArray, texels: texels.into() });
        }
        let i = Self { extent: g.extent(), capacity: g.capacity(), constants, textures };
        PlacementPlan::new(&i)?;
        Ok(i)
    }
    fn texture(&self, slot: u32) -> &InputTexture { self.textures.iter().find(|t| t.slot == slot).unwrap() }
}

/// Exact placement domain derived from the inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacementPlan { pub dispatch: [u32; 3], pub capacity: u32, pub record_bytes: u64 }

impl PlacementPlan {
    fn last_thread(&self) -> [u32; 2] { [0, 1].map(|i| (self.dispatch[i] * 8).saturating_sub(1)) }
    pub fn new(i: &PlacementInputs) -> Result<Self> {
        let [w, h] = i.extent;
        if w == 0 || h == 0 || w % 8 != 0 || h % 8 != 0 { return Err("original 8x8 thread-group domain".into()); }
        if u64::from(i.capacity) != u64::from(w) * u64::from(h) || i.capacity > MAX_CAPACITY { return Err("grass capacity must equal one thread per record slot".into()); }
        if i.constants.iter().zip(CB_BYTES).any(|(c, n)| c.len() != n as usize) { return Err("grass CB extents".into()); }
        let mut slots: Vec<_> = i.textures.iter().map(|t| t.slot).collect();
        slots.sort();
        if slots != INPUT_SLOTS { return Err("grass input slots must be t10/t35/t36/t41".into()); }
        for t in &i.textures {
            if t.width == 0 || t.height == 0 || t.width > MAX_INPUT_EXTENT || t.height > MAX_INPUT_EXTENT || t.layers == 0 || t.layers > 16 { return Err("grass input texture extent".into()); }
            if (t.slot == 10) != t.array || (!t.array && t.layers != 1) { return Err("grass input view dimension (t10 is the only 2D array)".into()); }
            if !t.ring_resident() && !t.height_resident() && t.texels.len() as u64 != u64::from(t.width) * u64::from(t.height) * u64::from(t.layers) * u64::from(t.stride()) { return Err("grass input texel bytes".into()); }
        }
        Ok(Self { dispatch: [w / 8, h / 8, 1], capacity: i.capacity, record_bytes: u64::from(i.capacity) * RECORD_STRIDE })
    }
}

/// Checks the original CS bindings and its single u1 append against the facts this runtime relies on.
/// Under the game-version tolerance (`D2R_VERSION_TOLERANT=1`, set by the portable package) a CS whose
/// SHA-256 differs from the pinned original passes with a VERSION WARN: the GPU always runs the bundled
/// translation of the pinned program (`PlacementShader::from_compiler_wgsl` refuses any other payload).
/// Bindings and the single append are checked in both modes.
pub fn check_original_cs(cs: &Dxbc) -> Result<()> { check_original_cs_in(cs, d2r_shader::compiler::version_tolerant()) }

/// [`check_original_cs`] with the version tolerance given explicitly instead of read from the environment.
pub fn check_original_cs_in(cs: &Dxbc, version_tolerant: bool) -> Result<()> {
    if cs.stage != ShaderStage::Compute { return Err("exact original grass placement CS".into()); }
    if cs.sha256 != hex(CS_SHA256) {
        if !version_tolerant { return Err("exact original grass placement CS".into()); }
        eprintln!("VERSION WARN: grass placement: the window's grass CS differs from the pinned 84ec08d1 program; the bundled translation of the pinned program is used");
    }
    let mut cbs: Vec<_> = cs.declarations.iter().filter_map(|d| match d { Declaration::ConstantBuffer { register, vectors } => Some((*register, vectors * 16)), _ => None }).collect();
    cbs.sort();
    let mut want: Vec<_> = CB_REGISTERS.iter().copied().zip(CB_BYTES).collect();
    want.sort();
    if cbs != want { return Err("original CS constant buffers".into()); }
    let res: Vec<_> = cs.declarations.iter().filter_map(|d| match d { Declaration::Resource { register, dimension } => Some((*register, *dimension)), _ => None }).collect();
    if res != [(10, ResourceDimension::Texture2dArray), (35, ResourceDimension::Texture2d), (36, ResourceDimension::Texture2d), (41, ResourceDimension::Texture2d)] { return Err("original CS shader resources".into()); }
    let uavs: Vec<_> = cs.declarations.iter().filter_map(|d| match d { Declaration::Uav { register, structured_stride } => Some((*register, *structured_stride)), _ => None }).collect();
    if uavs != [(0, Some(160)), (1, None)] { return Err("original CS UAVs (u0 structured 160, u1 raw)".into()); }
    let count = |o: u32| cs.opcode_counts.get(&o).copied().unwrap_or(0);
    if count(opcode::IMM_ATOMIC_IADD) != 1 || opcode::RAW_UAV_ACCESS.iter().any(|o| *o != opcode::IMM_ATOMIC_IADD && count(*o) != 0) { return Err("u1 must be touched only by one atomic append".into()); }
    Ok(())
}

/// Reference host per-frame setters (`source_grass_runtime.h` Update/Initialize). These are host
/// policy: CB3 bytes 336..400 = world*viewProjection (row-major as
/// XMStoreFloat4x4), CB10 bytes 16..28 = camera eye in object space, CB10 bytes 44..48 = elapsed
/// seconds and CB10 rows 55/57 = source wind (only when source wind is enabled).
pub struct ReferenceSetters { pub world_view_projection: [f32; 16], pub eye_object: [f32; 3], pub wind: Option<([f32; 8], f32)> }
pub fn apply_reference_setters(cbs: &mut [Vec<u8>; 4], s: &ReferenceSetters) -> Result<()> {
    if cbs.iter().zip(CB_BYTES).any(|(c, n)| c.len() != n as usize) { return Err("grass CB extents".into()); }
    let put = |dst: &mut [u8], v: &[f32]| for (i, x) in v.iter().enumerate() { dst[i * 4..i * 4 + 4].copy_from_slice(&x.to_le_bytes()); };
    if s.world_view_projection.iter().chain(&s.eye_object).any(|v| !v.is_finite()) { return Err("nonfinite grass camera setter".into()); }
    put(&mut cbs[1][21 * 16..25 * 16], &s.world_view_projection);
    put(&mut cbs[0][16..28], &s.eye_object);
    if let Some((wind, elapsed)) = &s.wind {
        if !elapsed.is_finite() || wind.iter().any(|v| !v.is_finite()) { return Err("nonfinite grass wind setter".into()); }
        put(&mut cbs[0][55 * 16..56 * 16], &wind[..4]);
        put(&mut cbs[0][57 * 16..58 * 16], &wind[4..]);
        put(&mut cbs[0][2 * 16 + 12..3 * 16], &[*elapsed]);
    }
    Ok(())
}

/// The compiler's controlled-compute payload for the original CS, pinned by SHA-256.
pub struct PlacementShader { wgsl: Arc<str> }
impl PlacementShader {
    pub fn from_compiler_wgsl(text: &str) -> Result<Self> {
        if sha(text.as_bytes()) != hex(CS_PAYLOAD_WGSL_SHA256) { return Err("placement payload differs from the pinned compiler output".into()); }
        Ok(Self { wgsl: text.into() })
    }
}

/// Device features/limits the placement needs. Rgba32Float inputs are sampled with linear filters
/// (reference host static samplers), which WebGPU gates behind FLOAT32_FILTERABLE.
pub fn required_features() -> wgpu::Features { wgpu::Features::FLOAT32_FILTERABLE }
pub fn required_limits(plan: &PlacementPlan, base: wgpu::Limits) -> wgpu::Limits {
    wgpu::Limits { max_storage_buffer_binding_size: base.max_storage_buffer_binding_size.max(plan.record_bytes), max_buffer_size: base.max_buffer_size.max(plan.record_bytes), ..base }
}

/// Shared immutable pipeline (one per device; all windows reuse it).
/// grass B1: a height-mode pipeline binds t41 = the resident D16 height target (`height`).
pub struct PlacementPipeline { pipeline: wgpu::ComputePipeline, layouts: [wgpu::BindGroupLayout; 3], samplers: Vec<(u32, wgpu::Sampler)>, args_reset: wgpu::Buffer, height: Option<wgpu::TextureView>, canonical_order: Option<CanonicalOrderPipeline>, shifts: bool }

/// grass B1: the s3 register's sampler binding (67 = 64 + 3).
const S3_BINDING: u32 = 67;

impl PlacementPipeline {
    /// The reference host form: every static sampler linear, t41 uploaded.
    pub fn new(device: &wgpu::Device, shader: &PlacementShader) -> Self {
        Self::build(device, shader, None)
    }
    /// grass B1: t41 = `t41` (the resident Depth16Unorm height target, or an R32Float t41,
    /// bound as unfilterable float) and s3 = `s3`, the game's s3 (point, CLAMP; STATIC). The CS samples t41 and t10 through s3; s3 must not filter.
    pub fn with_height(device: &wgpu::Device, shader: &PlacementShader, s3: &wgpu::SamplerDescriptor<'_>, t41: wgpu::TextureView) -> Result<Self> {
        if s3.mag_filter != wgpu::FilterMode::Nearest || s3.min_filter != wgpu::FilterMode::Nearest || s3.mipmap_filter != wgpu::MipmapFilterMode::Nearest || s3.compare.is_some() || s3.anisotropy_clamp != 1 {
            return Err("height-mode s3 must be the point, non-comparison sampler".into());
        }
        // Depth16Unorm: the game's resident target. R32Float: the same unfilterable binding for a
        // packet-form t41 (the B1 A/B's sampler-only variant).
        if !matches!(t41.texture().format(), wgpu::TextureFormat::Depth16Unorm | wgpu::TextureFormat::R32Float) || t41.texture().dimension() != wgpu::TextureDimension::D2 || !t41.texture().usage().contains(wgpu::TextureUsages::TEXTURE_BINDING) {
            return Err("height-mode t41 must be a sampled 2D Depth16Unorm (or R32Float)".into());
        }
        Ok(Self::build(device, shader, Some((s3, t41))))
    }
    /// grass_clutter: the sampler bound at `binding` (64 + register).
    pub fn sampler(&self, binding: u32) -> Option<&wgpu::Sampler> { self.samplers.iter().find(|(b, _)| *b == binding).map(|(_, s)| s) }
    /// True for a height-mode pipeline ([`Self::with_height`]).
    pub fn height_pass(&self) -> bool {
        self.height.is_some()
    }
    fn build(device: &wgpu::Device, shader: &PlacementShader, height: Option<(&wgpu::SamplerDescriptor<'_>, wgpu::TextureView)>) -> Self {
        use wgpu::*;
        let label = "grass original CS 84ec08d1";
        let shifting = crate::record_shift::placement_wgsl(device, label, &shader.wgsl, &crate::record_shift::GRASS, true);
        let shifts = shifting.is_some();
        let module = shifting.unwrap_or_else(|| crate::shader_checks::game_module(&device, ShaderModuleDescriptor { label: Some(label), source: ShaderSource::Wgsl(shader.wgsl.as_ref().into()) }));
        let vis = ShaderStages::COMPUTE;
        let cb = CB_REGISTERS.iter().zip(CB_BYTES).map(|(r, n)| BindGroupLayoutEntry { binding: *r, visibility: vis, ty: BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: std::num::NonZeroU64::new(n.into()) }, count: None }).collect::<Vec<_>>();
        let hm = height.is_some();
        let mut g1: Vec<_> = SAMPLER_BINDINGS.iter().map(|(b, _)| BindGroupLayoutEntry { binding: *b, visibility: vis, ty: BindingType::Sampler(if hm && *b == S3_BINDING { SamplerBindingType::NonFiltering } else { SamplerBindingType::Filtering }), count: None }).collect();
        g1.extend(INPUT_SLOTS.iter().map(|s| BindGroupLayoutEntry { binding: *s, visibility: vis, ty: BindingType::Texture { sample_type: TextureSampleType::Float { filterable: !(hm && *s == 41) }, view_dimension: if *s == 10 { TextureViewDimension::D2Array } else { TextureViewDimension::D2 }, multisampled: false }, count: None }));
        let mut g2: Vec<_> = (0..2).map(|b| BindGroupLayoutEntry { binding: b, visibility: vis, ty: BindingType::Buffer { ty: BufferBindingType::Storage { read_only: false }, has_dynamic_offset: false, min_binding_size: None }, count: None }).collect();
        if shifts { g2.push(shift_layout()); }
        let layouts = [&cb, &g1, &g2].map(|e| device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some("grass placement"), entries: e }));
        let pl = device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some("grass placement"), bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1]), Some(&layouts[2])], immediate_size: 0 });
        let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor { label: Some("grass original CS"), layout: Some(&pl), module: &module, entry_point: Some("main"), compilation_options: Default::default(), cache: None });
        let samplers = SAMPLER_BINDINGS.iter().map(|(b, mode)| (*b, match &height {
            Some((s3, _)) if *b == S3_BINDING => device.create_sampler(&SamplerDescriptor { label: Some("grass original s3 (point, clamp)"), ..(*s3).clone() }),
            _ => device.create_sampler(&SamplerDescriptor { label: Some("grass reference host static sampler"), address_mode_u: *mode, address_mode_v: *mode, address_mode_w: *mode, mag_filter: FilterMode::Linear, min_filter: FilterMode::Linear, mipmap_filter: MipmapFilterMode::Linear, lod_min_clamp: 0.0, lod_max_clamp: f32::MAX, compare: None, anisotropy_clamp: 1, border_color: None }),
        })).collect();
        let args_reset = device.create_buffer(&BufferDescriptor { label: Some("grass args reset {11,0,0,0}"), size: 16, usage: BufferUsages::COPY_SRC, mapped_at_creation: true });
        args_reset.slice(..).get_mapped_range_mut().expect("buffer mapped at creation").copy_from_slice(bytemuck::cast_slice(&ARGS_RESET));
        args_reset.unmap();
        let canonical_order = deterministic_order().then(|| CanonicalOrderPipeline::new(device));
        Self { pipeline, layouts, samplers, args_reset, height: height.map(|(_, v)| v), canonical_order, shifts }
    }
}

pub(crate) fn shift_layout() -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding: crate::record_shift::PARAMS_BINDING,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: std::num::NonZeroU64::new(crate::record_shift::PARAMS_BYTES),
        },
        count: None,
    }
}

pub(crate) fn shift_buffer(device: &wgpu::Device, last: [u32; 2]) -> wgpu::Buffer {
    use wgpu::util::DeviceExt;
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("placement record shift"),
        contents: &crate::record_shift::params([0.; 2], last),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    })
}

/// 900: a texture upload staged in a buffer mapped at creation (no queue
/// write, so no queue lock or staging allocation on the calling thread's
/// behalf), copied into the texture by the first command encoder that records
/// the owner. Rows are padded to `COPY_BYTES_PER_ROW_ALIGNMENT`.
pub struct PendingTextureCopy { staging: Option<StagingSlot>, pool: Option<Arc<GrassPool>>, bytes_per_row: u32, rows: u32, texture: wgpu::Texture, mip: u32, origin_z: u32, extent: wgpu::Extent3d }
/// Padded row pitch and staging size of a staged texture copy.
fn staged_layout(row_bytes: u32, rows: u32, images: u32) -> (u32, u64) {
    let a = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let bytes_per_row = row_bytes.div_ceil(a) * a;
    (bytes_per_row, (u64::from(bytes_per_row) * u64::from(rows) * u64::from(images)).max(4))
}
impl PendingTextureCopy {
    /// `data`: tightly packed rows (`row_bytes` each), `rows` per image, `extent.depth_or_array_layers` images.
    pub fn stage(device: &wgpu::Device, texture: &wgpu::Texture, mip: u32, origin_z: u32, extent: wgpu::Extent3d, row_bytes: u32, data: &[u8]) -> Result<Self> {
        Self::stage_pooled(device, None, texture, mip, origin_z, extent, row_bytes, data)
    }
    /// As [`Self::stage`]; with a pool the staging buffer is a recycled
    /// MAP_WRITE buffer of the same size (same bytes, same copy).
    #[allow(clippy::too_many_arguments)]
    pub fn stage_pooled(device: &wgpu::Device, pool: Option<&Arc<GrassPool>>, texture: &wgpu::Texture, mip: u32, origin_z: u32, extent: wgpu::Extent3d, row_bytes: u32, data: &[u8]) -> Result<Self> {
        let rows = extent.height;
        let images = extent.depth_or_array_layers;
        if data.len() as u64 != u64::from(row_bytes) * u64::from(rows) * u64::from(images) { return Err("staged texture bytes".into()); }
        let (bytes_per_row, size) = staged_layout(row_bytes, rows, images);
        let slot = match pool {
            Some(pool) => pool.take_staging(device, size),
            None => StagingSlot { size, buffer: device.create_buffer(&wgpu::BufferDescriptor { label: Some("900 grass staged texture upload"), size, usage: wgpu::BufferUsages::COPY_SRC, mapped_at_creation: true }), mapped: Arc::new(std::sync::atomic::AtomicBool::new(true)) },
        };
        {
            // One padded image of rows (mapped memory is write-only: write it whole).
            let mut padded = vec![0u8; size as usize];
            for (i, row) in data.chunks_exact(row_bytes as usize).enumerate() {
                let at = i * bytes_per_row as usize;
                padded[at..at + row_bytes as usize].copy_from_slice(row);
            }
            slot.buffer.slice(..).get_mapped_range_mut().map_err(|e| format!("{e:?}"))?.copy_from_slice(&padded);
        }
        slot.buffer.unmap();
        Ok(Self { staging: Some(slot), pool: pool.cloned(), bytes_per_row, rows, texture: texture.clone(), mip, origin_z, extent })
    }
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(staging) = &self.staging else { return };
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo { buffer: &staging.buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(self.bytes_per_row), rows_per_image: Some(self.rows) } },
            wgpu::TexelCopyTextureInfo { texture: &self.texture, mip_level: self.mip, origin: wgpu::Origin3d { x: 0, y: 0, z: self.origin_z }, aspect: wgpu::TextureAspect::All },
            self.extent,
        );
    }
    /// 900e: this copy as row-range pieces of at most `max_bytes` of staging each
    /// (layer, first row, end row, bytes); a block-compressed texture keeps whole layers.
    pub fn pieces(&self, max_bytes: u64) -> Vec<(u32, u32, u32, u64)> {
        let bpr = u64::from(self.bytes_per_row);
        let per = if self.texture.format().block_dimensions() == (1, 1) { (max_bytes / bpr.max(1)).clamp(1, u64::from(self.rows)) as u32 } else { self.rows };
        let mut v = vec![];
        for layer in 0..self.extent.depth_or_array_layers {
            let mut y = 0;
            while y < self.rows {
                let e = (y + per).min(self.rows);
                v.push((layer, y, e, u64::from(e - y) * bpr));
                y = e;
            }
        }
        v
    }
    /// 900e: one piece of [`Self::pieces`] (the same bytes as the whole copy covers).
    pub fn encode_rows(&self, encoder: &mut wgpu::CommandEncoder, layer: u32, y0: u32, y1: u32) {
        let Some(staging) = &self.staging else { return };
        if y0 == 0 && y1 == self.rows && self.extent.depth_or_array_layers == 1 {
            return self.encode(encoder);
        }
        let offset = (u64::from(layer) * u64::from(self.rows) + u64::from(y0)) * u64::from(self.bytes_per_row);
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo { buffer: &staging.buffer, layout: wgpu::TexelCopyBufferLayout { offset, bytes_per_row: Some(self.bytes_per_row), rows_per_image: Some(y1 - y0) } },
            wgpu::TexelCopyTextureInfo { texture: &self.texture, mip_level: self.mip, origin: wgpu::Origin3d { x: 0, y: y0, z: self.origin_z + layer }, aspect: wgpu::TextureAspect::All },
            wgpu::Extent3d { width: self.extent.width, height: y1 - y0, depth_or_array_layers: 1 },
        );
    }
}
impl Drop for PendingTextureCopy {
    /// 900: the staging buffer goes back to the pool (re-mapped after the
    /// frame's submit, see [`GrassPool::after_submit`]).
    fn drop(&mut self) {
        if let (Some(pool), Some(slot)) = (&self.pool, self.staging.take()) {
            pool.give_staging(slot);
        }
    }
}

/// 900: a staging buffer of the grass pool (MAP_WRITE | COPY_SRC when pooled).
pub struct StagingSlot { size: u64, buffer: wgpu::Buffer, mapped: Arc<std::sync::atomic::AtomicBool> }
type TextureKey = (wgpu::Extent3d, u32, wgpu::TextureFormat, wgpu::TextureUsages, wgpu::TextureDimension);

/// 900: device resources of dropped grass windows, recycled for later windows.
///
/// A new grass window allocated ~0.3 GB (records 212 MB, Rgba32Float inputs,
/// the atlas and their upload staging) on the prebuild worker. On Vulkan each
/// such allocation stalled the frame: the GPU started the next frames 60-140 ms
/// late (900-vk-diag3: GPU timeline gaps exactly at the worker's
/// `Device::create_buffer` calls) and `CommandEncoder::finish` on the frame and
/// finisher threads blocked 40-90 ms meanwhile. Recycled resources make the
/// traversal allocation-free once the pool is warm ([`Self::prewarm`]).
///
/// Reuse does not change what is drawn: every recycled texture is fully
/// rewritten by the window's staged copies before first use (whole extent,
/// every mip/layer), recycled staging receives the whole padded image, and the
/// records buffer is read only below the counter the placement CS rewrites
/// each frame (counter reset, append, InstanceCount = counter word 1). All
/// work is on one queue, so a recycled resource's new use is ordered after its
/// previous use.
#[derive(Default)]
pub struct GrassPool {
    buffers: std::sync::Mutex<Vec<(u64, wgpu::BufferUsages, wgpu::Buffer)>>,
    textures: std::sync::Mutex<Vec<(TextureKey, wgpu::Texture)>>,
    /// Returned staging buffers (mapped, or with a map pending).
    staging: std::sync::Mutex<Vec<StagingSlot>>,
    /// Staging returned since the last [`Self::after_submit`] (possibly used by
    /// commands of the frame being recorded; mapped only after its submit).
    returned: std::sync::Mutex<Vec<StagingSlot>>,
    /// Staging beyond the retained sets, freed gradually by [`Self::trim_step`].
    excess: std::sync::Mutex<Vec<StagingSlot>>,
    /// 900c: staging buffers of each size in one window's staging set (measured at prewarm).
    per_size: std::sync::Mutex<std::collections::BTreeMap<u64, usize>>,
    /// 900c: returned staging sent to excess because [over budget, size cap, total cap].
    excess_why: [std::sync::atomic::AtomicU64; 3],
    hits: std::sync::atomic::AtomicU64,
    /// Allocations per kind: buffers, textures, staging.
    misses: [std::sync::atomic::AtomicU64; 3],
    miss_bytes: std::sync::atomic::AtomicU64,
    /// Rendering adapter (PCI vendor, device) for the video-memory budget query.
    adapter: std::sync::Mutex<Option<(u32, u32)>>,
    /// Device-local bytes of one window's destination set (measured at prewarm).
    set_bytes: std::sync::atomic::AtomicU64,
    /// Device-local bytes currently held free in the pool.
    retained: std::sync::atomic::AtomicU64,
    /// Bytes of one window's upload staging (measured at prewarm).
    staging_set_bytes: std::sync::atomic::AtomicU64,
    /// 933: the one records (u0) buffer of every pooled window (see [`Self::shared_records`]).
    shared_records: std::sync::Mutex<Option<wgpu::Buffer>>,
    /// Prewarm decision (budget, usage, set bytes, requested/granted sets).
    receipt: std::sync::Mutex<Option<serde_json::Value>>,
    /// Textures of each key in one window's destination set (largest seen;
    /// inputs at window creation, the atlas at its upload, both at prewarm).
    set_keys: std::sync::Mutex<Vec<(TextureKey, usize)>>,
    /// Returned destination textures / buffers beyond [`DEST_SETS`] sets, freed by
    /// [`Self::trim_step`] (on the host's dropper, after GPU completion).
    excess_dest: std::sync::Mutex<(Vec<wgpu::Texture>, Vec<wgpu::Buffer>)>,
    /// Bytes waiting in `excess_dest`.
    excess_dest_bytes: std::sync::atomic::AtomicU64,
    /// Explicit retained-staging budget set by the host, stored as bytes + 1 (0: unset,
    /// the rule of [`Self::staging_cap`]). AUTHORED host limit, not game evidence.
    staging_budget: std::sync::atomic::AtomicU64,
}
/// Viewer's retained grass
/// staging budget in bytes. AUTHORED host limit, not game evidence. 0 = staging is freed after its
/// upload: every return goes to the excess list and the next [`GrassPool::trim_step`] frees all of
/// it (on the host's dropper). Before: 384 MiB (the implicit cap; viewer never prewarms).
/// Risk: a staging allocation per upload again (900-vk-r9 measured GPU gaps from staging
/// allocations on Vulkan). `D2R_GRASS_STAGING_BUDGET=<bytes>` restores retention (402653184 = old).
pub const VIEWER_STAGING_BUDGET: u64 = 0;
/// [`VIEWER_STAGING_BUDGET`], or `D2R_GRASS_STAGING_BUDGET` (bytes, 0 allowed) when set.
pub fn viewer_staging_budget() -> u64 {
    std::env::var("D2R_GRASS_STAGING_BUDGET").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(VIEWER_STAGING_BUDGET)
}
/// Returned destination
/// resources (grass inputs, atlas, records) kept for later windows, in window sets. Returns beyond
/// it are freed regardless of the video-memory fraction (the earlier pool kept every return while
/// usage stayed under [`BUDGET_FRACTION`]: 3 x 84.9 MB per evicted window).
pub const DEST_SETS: usize = 2;
/// The pool holds or prewarms device-local memory only while this process's
/// video-memory usage stays at or below this fraction of the OS budget
/// (`vram_tracking::query`); above it, returned resources are freed.
const BUDGET_FRACTION: f64 = 0.70;
/// Frames between two trim steps (each frees at most one destination set's
/// bytes and one staging set's bytes, on the dropper thread).
pub const TRIM_EVERY_FRAMES: u64 = 120;
/// Staging buffers kept per size (later returns are freed): the atlas stages
/// one copy per layer (10 layers share each mip size), [`STAGING_SETS`] windows' worth (900c).
const STAGING_PER_SIZE: usize = 10 * STAGING_SETS as usize;
/// Staging sets (one window's upload staging) retained and prewarmed. Staging
/// allocations also stalled the GPU (900-vk-r9: 464 staging allocations during
/// the traversal, GPU gaps 50-100 ms at each window pair), so two windows'
/// staging (windows arrive in pairs) is kept, within the video-memory budget
/// check ([`BUDGET_FRACTION`]; staging can live in device-local BAR memory).
/// 900c: four windows' staging (900-vk-r12 still allocated ~114 staging buffers
/// per arriving pair with three: a prebuilt window holds its staging until its
/// first record, so two pairs can be in flight).
/// 4 -> 2 sets (about 0.5 GiB less
/// CPU-visible staging; risk: more staging allocations when two pairs are in flight).
const STAGING_SETS: u64 = 2;
impl GrassPool {
    fn count(&self, kind: Option<usize>, bytes: u64) {
        use std::sync::atomic::Ordering::Relaxed;
        match kind {
            None => {
                self.hits.fetch_add(1, Relaxed);
            }
            Some(k) => {
                self.misses[k].fetch_add(1, Relaxed);
                self.miss_bytes.fetch_add(bytes, Relaxed);
            }
        }
    }
    /// (reused, allocated [buffers, textures, staging], allocated bytes) since creation.
    pub fn stats(&self) -> (u64, [u64; 3], u64) {
        use std::sync::atomic::Ordering::Relaxed;
        (self.hits.load(Relaxed), std::array::from_fn(|k| self.misses[k].load(Relaxed)), self.miss_bytes.load(Relaxed))
    }
    /// The rendering adapter, for the budget checks (unset: no budget check).
    pub fn set_adapter(&self, vendor: u32, device: u32) {
        *self.adapter.lock().unwrap_or_else(|e| e.into_inner()) = Some((vendor, device));
    }
    pub fn memory(&self) -> Option<crate::vram_tracking::VideoMemory> {
        let a = *self.adapter.lock().unwrap_or_else(|e| e.into_inner());
        a.and_then(|(v, d)| crate::vram_tracking::query(v, d))
    }
    /// Retained staging bytes: the host's explicit budget ([`Self::set_staging_budget`]) when
    /// set, else [`STAGING_SETS`] windows' staging (384 MiB before the first prewarm).
    fn staging_cap(&self) -> u64 {
        use std::sync::atomic::Ordering::Relaxed;
        match (self.staging_budget.load(Relaxed), self.staging_set_bytes.load(Relaxed)) {
            (b, _) if b > 0 => b - 1,
            (_, 0) => 384 << 20,
            (_, n) => STAGING_SETS * n,
        }
    }
    /// Explicit retained-staging budget in bytes (AUTHORED by the host; 0 = retain
    /// none, staging is freed after its upload). The per-size cap ([`Self::size_cap`]) is unchanged.
    pub fn set_staging_budget(&self, bytes: u64) {
        self.staging_budget.store(bytes.saturating_add(1), std::sync::atomic::Ordering::Relaxed);
    }
    /// Back to the implicit cap of [`Self::staging_cap`].
    pub fn clear_staging_budget(&self) {
        self.staging_budget.store(0, std::sync::atomic::Ordering::Relaxed);
    }
    /// True when the host set a zero budget (staging freed after upload).
    fn staging_retain_none(&self) -> bool {
        self.staging_budget.load(std::sync::atomic::Ordering::Relaxed) == 1
    }
    /// The retained-staging cap in effect, in bytes.
    pub fn staging_cap_bytes(&self) -> u64 {
        self.staging_cap()
    }
    /// Retained staging per buffer size, largest bytes first:
    /// (size, kept, returned this frame, per-size cap).
    pub fn staging_sizes(&self) -> Vec<(u64, usize, usize, usize)> {
        let mut m: std::collections::BTreeMap<u64, (usize, usize)> = std::collections::BTreeMap::new();
        for s in self.staging.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            m.entry(s.size).or_default().0 += 1;
        }
        for s in self.returned.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            m.entry(s.size).or_default().1 += 1;
        }
        let mut v: Vec<(u64, usize, usize, usize)> = m.into_iter().map(|(size, (k, r))| (size, k, r, self.size_cap(size))).collect();
        v.sort_by(|a, b| (b.0 * (b.1 + b.2) as u64).cmp(&(a.0 * (a.1 + a.2) as u64)).then(b.0.cmp(&a.0)));
        v
    }
    /// Status-line text: cap in effect, then up to `top` sizes as
    /// `<MiB>x<kept>+<returned>/<cap>` (and how many sizes were left out).
    pub fn staging_sizes_status(&self, top: usize) -> String {
        let v = self.staging_sizes();
        let mut out = format!("cap {:.1} MiB sizes {}", self.staging_cap() as f64 / (1u64 << 20) as f64, v.len());
        for (size, k, r, cap) in v.iter().take(top) {
            out += &format!(" {:.2}x{k}+{r}/{cap}", *size as f64 / (1u64 << 20) as f64);
        }
        if v.len() > top {
            out += &format!(" +{} more", v.len() - top);
        }
        out
    }
    /// 900c: staging buffers of `size` kept: [`STAGING_SETS`] x its count in one window's
    /// set (a size can occur more than 10 times per set, e.g. inputs and atlas layers
    /// of equal padded size; with the fixed 10-per-set cap those returns were freed and
    /// re-allocated at the next pair: 900c-vk-r13 frames 854-868, +118 staging).
    fn size_cap(&self, size: u64) -> usize {
        match self.per_size.lock().unwrap_or_else(|e| e.into_inner()).get(&size) {
            Some(n) => n * STAGING_SETS as usize,
            None => STAGING_PER_SIZE,
        }
    }
    /// 900c: returned staging buffers sent to excess (freed later): [over budget, size cap, total cap].
    pub fn excess_stats(&self) -> [u64; 3] {
        std::array::from_fn(|k| self.excess_why[k].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// arrow A0: bytes held by the pool now: [device-local resources kept
    /// free (`retained`), staging kept, staging returned this frame, excess staging awaiting trim].
    pub fn held_bytes(&self) -> [u64; 4] {
        let sum = |m: &std::sync::Mutex<Vec<StagingSlot>>| m.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|s| s.size).sum::<u64>();
        [self.retained.load(std::sync::atomic::Ordering::Relaxed), sum(&self.staging), sum(&self.returned), sum(&self.excess)]
    }
    /// The prewarm decision, once made.
    pub fn receipt(&self) -> Option<serde_json::Value> {
        self.receipt.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// Records the texture keys of one window's destination set (the per-key
    /// return cap is [`DEST_SETS`] x the largest count seen) and its device bytes.
    pub fn note_set<'a>(&self, descs: impl IntoIterator<Item = &'a wgpu::TextureDescriptor<'a>>) {
        let mut set: Vec<(TextureKey, usize)> = vec![];
        let mut bytes = 0u64;
        for d in descs {
            bytes += texture_bytes(d);
            let k = Self::texture_key(d);
            match set.iter_mut().find(|(kk, _)| *kk == k) {
                Some(e) => e.1 += 1,
                None => set.push((k, 1)),
            }
        }
        let mut keys = self.set_keys.lock().unwrap_or_else(|e| e.into_inner());
        for (k, n) in set {
            match keys.iter_mut().find(|(kk, _)| *kk == k) {
                Some(e) => e.1 = e.1.max(n),
                None => keys.push((k, n)),
            }
        }
        drop(keys);
        self.set_bytes.fetch_max(bytes, std::sync::atomic::Ordering::Relaxed);
    }
    /// Textures of key `k` kept in the pool: [`DEST_SETS`] sets.
    fn texture_cap(&self, k: &TextureKey) -> usize {
        let n = self.set_keys.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(kk, _)| kk == k).map_or(1, |e| e.1);
        DEST_SETS * n
    }
    /// A returned resource beyond the cap; freed by [`Self::trim_step`] (dropping it
    /// here could be on the frame thread and stall the Vulkan queue).
    fn to_excess(&self, t: Option<wgpu::Texture>, b: Option<wgpu::Buffer>, bytes: u64) {
        let mut ex = self.excess_dest.lock().unwrap_or_else(|e| e.into_inner());
        ex.0.extend(t);
        ex.1.extend(b);
        self.excess_dest_bytes.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
    }
    /// Bytes [retained destination, destination waiting
    /// to be freed, retained staging, staging waiting to be freed].
    pub fn status_bytes(&self) -> [u64; 4] {
        use std::sync::atomic::Ordering::Relaxed;
        let staging: u64 = self.staging.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|s| s.size).sum::<u64>() + self.returned.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|s| s.size).sum::<u64>();
        let excess: u64 = self.excess.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|s| s.size).sum();
        [self.retained.load(Relaxed), self.excess_dest_bytes.load(Relaxed), staging, excess]
    }
    /// 900b: at most one destination set's bytes (while usage > BUDGET_FRACTION x
    /// budget) and one staging set's bytes of excess staging, for the caller to
    /// drop off the frame thread (the host's dropper, after GPU completion). Call
    /// every [`TRIM_EVERY_FRAMES`] frames.
    pub fn trim_step(&self) -> (Vec<wgpu::Buffer>, Vec<wgpu::Texture>, Vec<StagingSlot>) {
        use std::sync::atomic::Ordering::Relaxed;
        let set = self.set_bytes.load(Relaxed).max(1);
        let mut out = (vec![], vec![], vec![]);
        {
            // Destination returns beyond DEST_SETS, at most one set's bytes per step
            // (at least one resource), regardless of the video-memory fraction.
            let mut ex = self.excess_dest.lock().unwrap_or_else(|e| e.into_inner());
            let mut freed = 0u64;
            while freed < set {
                if let Some(t) = ex.0.pop() {
                    freed += texture_bytes(&wgpu::TextureDescriptor { label: None, size: t.size(), mip_level_count: t.mip_level_count(), sample_count: 1, dimension: t.dimension(), format: t.format(), usage: t.usage(), texture_binding_view_dimension: None, view_formats: &[] });
                    out.1.push(t);
                } else if let Some(b) = ex.1.pop() {
                    freed += b.size();
                    out.0.push(b);
                } else {
                    break;
                }
            }
            let _ = self.excess_dest_bytes.fetch_update(Relaxed, Relaxed, |r| Some(r.saturating_sub(freed)));
        }
        {
            let mut ex = self.excess.lock().unwrap_or_else(|e| e.into_inner());
            // With a zero budget (freed after upload) every excess staging buffer goes now.
            let cap = if self.staging_retain_none() { u64::MAX } else { self.staging_set_bytes.load(Relaxed).max(1) };
            let mut freed = 0u64;
            while freed < cap {
                let Some(slot) = ex.pop() else { break };
                freed += slot.size;
                out.2.push(slot);
            }
        }
        if !self.memory().is_some_and(|m| m.usage as f64 > m.budget as f64 * BUDGET_FRACTION) {
            return out;
        }
        let mut freed = 0u64;
        if let Some((s, _, b)) = self.buffers.lock().unwrap_or_else(|e| e.into_inner()).pop() {
            freed += s;
            self.held(s, false);
            out.0.push(b);
        }
        let mut tv = self.textures.lock().unwrap_or_else(|e| e.into_inner());
        while freed < set {
            let Some((k, t)) = tv.pop() else { break };
            let bytes = texture_bytes(&wgpu::TextureDescriptor { label: None, size: k.0, mip_level_count: k.1, sample_count: 1, dimension: k.4, format: k.2, usage: k.3, texture_binding_view_dimension: None, view_formats: &[] });
            freed += bytes;
            self.held(bytes, false);
            out.1.push(t);
        }
        out
    }
    fn held(&self, bytes: u64, add: bool) {
        use std::sync::atomic::Ordering::Relaxed;
        if add {
            self.retained.fetch_add(bytes, Relaxed);
        } else {
            let _ = self.retained.fetch_update(Relaxed, Relaxed, |r| Some(r.saturating_sub(bytes)));
        }
    }
    pub fn take_buffer(&self, device: &wgpu::Device, desc: &wgpu::BufferDescriptor<'_>) -> wgpu::Buffer {
        debug_assert!(!desc.mapped_at_creation);
        let mut v = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = v.iter().position(|(s, u, _)| *s == desc.size && *u == desc.usage) {
            self.count(None, 0);
            self.held(desc.size, false);
            return v.swap_remove(i).2;
        }
        drop(v);
        self.count(Some(0), desc.size);
        device.create_buffer(desc)
    }
    /// 933: one placement records (u0) buffer for every pooled window. Each drawn window's
    /// placement CS resets its counter, rewrites the records and its visibility/lighting draws
    /// read them (indirect InstanceCount = this dispatch's counter) next in the same encoder;
    /// both hosts record grass windows one after another, so the per-window records
    /// (1152^2 x 160 B = 212 MB each) were per-frame scratch. Exact size and usage only (the
    /// bindings stay byte-identical). `D2R_GRASS_SHARED_RECORDS=0` restores per-window buffers.
    pub fn shared_records(&self, device: &wgpu::Device, desc: &wgpu::BufferDescriptor<'_>) -> wgpu::Buffer {
        let mut g = self.shared_records.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(b) = g.as_ref().filter(|b| b.size() == desc.size && b.usage() == desc.usage) {
            return b.clone();
        }
        self.count(Some(0), desc.size);
        let b = device.create_buffer(desc);
        *g = Some(b.clone());
        b
    }
    pub fn give_buffer(&self, b: wgpu::Buffer) {
        let mut v = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        if v.iter().filter(|(s, u, _)| *s == b.size() && *u == b.usage()).count() >= DEST_SETS {
            drop(v);
            let n = b.size();
            return self.to_excess(None, Some(b), n);
        }
        self.held(b.size(), true);
        v.push((b.size(), b.usage(), b));
    }
    fn texture_key(d: &wgpu::TextureDescriptor<'_>) -> TextureKey {
        (d.size, d.mip_level_count, d.format, d.usage, d.dimension)
    }
    /// Recycled or new texture (sample count 1, no view formats).
    pub fn take_texture(&self, device: &wgpu::Device, desc: &wgpu::TextureDescriptor<'_>) -> wgpu::Texture {
        debug_assert!(desc.sample_count == 1 && desc.view_formats.is_empty());
        let k = Self::texture_key(desc);
        let mut v = self.textures.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = v.iter().position(|(kk, _)| *kk == k) {
            self.count(None, 0);
            self.held(texture_bytes(desc), false);
            return v.swap_remove(i).1;
        }
        drop(v);
        let t = device.create_texture(desc);
        self.count(Some(1), texture_bytes(desc));
        t
    }
    pub fn give_texture(&self, t: wgpu::Texture) {
        let k = (t.size(), t.mip_level_count(), t.format(), t.usage(), t.dimension());
        let bytes = texture_bytes(&wgpu::TextureDescriptor { label: None, size: k.0, mip_level_count: k.1, sample_count: 1, dimension: k.4, format: k.2, usage: k.3, texture_binding_view_dimension: None, view_formats: &[] });
        let cap = self.texture_cap(&k);
        let mut v = self.textures.lock().unwrap_or_else(|e| e.into_inner());
        if v.iter().filter(|(kk, _)| *kk == k).count() >= cap {
            drop(v);
            return self.to_excess(Some(t), None, bytes);
        }
        self.held(bytes, true);
        v.push((k, t));
    }
    /// A mapped staging buffer of exactly `size` bytes.
    pub fn take_staging(&self, device: &wgpu::Device, size: u64) -> StagingSlot {
        use std::sync::atomic::Ordering;
        let mut v = self.staging.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = v.iter().position(|s| s.size == size && s.mapped.load(Ordering::Acquire)) {
            self.count(None, 0);
            return v.swap_remove(i);
        }
        drop(v);
        self.count(Some(2), size);
        StagingSlot { size, buffer: device.create_buffer(&wgpu::BufferDescriptor { label: Some("900 grass staged texture upload (pooled)"), size, usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: true }), mapped: Arc::new(std::sync::atomic::AtomicBool::new(true)) }
    }
    /// Staging of a consumed (or dropped) copy; unmapped, possibly referenced
    /// by commands of the frame being recorded.
    pub fn give_staging(&self, slot: StagingSlot) {
        if slot.buffer.usage().contains(wgpu::BufferUsages::MAP_WRITE) {
            self.returned.lock().unwrap_or_else(|e| e.into_inner()).push(slot);
        }
    }
    /// After each queue submit: re-maps the staging returned before it (the
    /// map completes once the GPU finished its copies; any poll fires it).
    pub fn after_submit(&self) {
        use std::sync::atomic::Ordering;
        let returned = std::mem::take(&mut *self.returned.lock().unwrap_or_else(|e| e.into_inner()));
        if returned.is_empty() {
            return;
        }
        let mut v = self.staging.lock().unwrap_or_else(|e| e.into_inner());
        let mut retained: u64 = v.iter().map(|s| s.size).sum();
        let cap = self.staging_cap();
        let in_budget = self.memory().is_none_or(|m| m.usage as f64 <= m.budget as f64 * BUDGET_FRACTION);
        let mut excess = vec![];
        for slot in returned {
            let why = if !in_budget { Some(0) } else if v.iter().filter(|s| s.size == slot.size).count() >= self.size_cap(slot.size) { Some(1) } else if retained + slot.size > cap { Some(2) } else { None };
            if let Some(w) = why {
                self.excess_why[w].fetch_add(1, Ordering::Relaxed);
                // Freed gradually by trim_step (not on the frame thread).
                excess.push(slot);
                continue;
            }
            retained += slot.size;
            slot.mapped.store(false, Ordering::Release);
            let m = slot.mapped.clone();
            slot.buffer.slice(..).map_async(wgpu::MapMode::Write, move |r| {
                if r.is_ok() {
                    m.store(true, Ordering::Release)
                }
            });
            v.push(slot);
        }
        drop(v);
        if !excess.is_empty() {
            self.excess.lock().unwrap_or_else(|e| e.into_inner()).extend(excess);
        }
    }
    /// Fills the pool before the traversal: up to `dest` sets of a window's
    /// destination resources (inputs, records, atlas) and `staging` sets of
    /// its upload staging, created at the shapes of `inputs`/`atlas`. The set
    /// count is limited by the video-memory budget: sets x (measured bytes of
    /// one set) must keep usage <= BUDGET_FRACTION x budget.
    pub fn prewarm(self: &Arc<Self>, device: &wgpu::Device, inputs: &PlacementInputs, atlas: &wgpu::TextureDescriptor<'_>, dest: usize, staging: usize, height: bool) -> Result<()> {
        use std::sync::atomic::Ordering::Relaxed;
        let plan = PlacementPlan::new(inputs)?;
        let records = if shared_records_enabled() { 0 } else { plan.record_bytes };
        let set_bytes = uploaded_slots(inputs, height).map(|s| texture_bytes(&input_texture_desc(inputs.texture(s)))).sum::<u64>() + texture_bytes(atlas) + records;
        let descs: Vec<_> = uploaded_slots(inputs, height).map(|s| input_texture_desc(inputs.texture(s))).collect();
        self.note_set(descs.iter().chain(std::iter::once(atlas)));
        self.set_bytes.store(set_bytes, Relaxed);
        let mem = self.memory();
        let dest = match mem {
            Some(m) => dest.min(((m.budget as f64 * BUDGET_FRACTION - m.usage as f64).max(0.) / set_bytes as f64) as usize),
            None => dest,
        };
        *self.receipt.lock().unwrap_or_else(|e| e.into_inner()) = Some(serde_json::json!({
            "set_bytes": set_bytes, "budget_fraction": BUDGET_FRACTION, "trim_every_frames": TRIM_EVERY_FRAMES,
            "video_memory_before": mem, "sets_granted": dest, "staging_sets": staging,
        }));
        let mut sizes = vec![];
        for s in uploaded_slots(inputs, height) {
            let t = inputs.texture(s);
            sizes.push(staged_layout(t.width * input_texel_bytes(t), t.height, t.layers).1);
        }
        for layer in 0..atlas.size.depth_or_array_layers {
            let _ = layer;
            for mip in 0..atlas.mip_level_count {
                let (w, h) = ((atlas.size.width >> mip).max(1), (atlas.size.height >> mip).max(1));
                sizes.push(staged_layout(w * 4, h, 1).1);
            }
        }
        self.staging_set_bytes.store(sizes.iter().sum(), Relaxed);
        {
            let mut per = self.per_size.lock().unwrap_or_else(|e| e.into_inner());
            for s in &sizes {
                *per.entry(*s).or_default() += 1;
            }
        }
        if let Some(r) = self.receipt.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            r["staging_set_bytes"] = sizes.iter().sum::<u64>().into();
        }
        let staging = staging.min(STAGING_SETS as usize);
        // 900c: staging sets also within the budget room left after the destination sets.
        let staging_set: u64 = sizes.iter().sum::<u64>().max(1);
        let staging = match mem {
            Some(m) => staging.min(((m.budget as f64 * BUDGET_FRACTION - m.usage as f64 - (set_bytes * dest as u64) as f64).max(0.) / staging_set as f64) as usize),
            None => staging,
        };
        if let Some(r) = self.receipt.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            r["staging_sets"] = staging.into();
        }
        let mut held = (vec![], vec![], vec![]);
        for _ in 0..dest {
            for s in uploaded_slots(inputs, height) {
                held.0.push(self.take_texture(device, &input_texture_desc(inputs.texture(s))));
            }
            held.0.push(self.take_texture(device, atlas));
            if records != 0 {
                held.1.push(self.take_buffer(device, &records_desc(&plan)));
            }
        }
        for _ in 0..staging {
            for size in &sizes {
                held.2.push(self.take_staging(device, *size));
            }
        }
        // Prewarmed sets bypass the return cap (they are taken by the first windows).
        self.held(set_bytes * dest as u64, true);
        let mut tv = self.textures.lock().unwrap_or_else(|e| e.into_inner());
        for t in held.0 {
            tv.push(((t.size(), t.mip_level_count(), t.format(), t.usage(), t.dimension()), t));
        }
        drop(tv);
        let mut bv = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        for b in held.1 {
            bv.push((b.size(), b.usage(), b));
        }
        drop(bv);
        // Mapped at creation and never used: kept mapped (no map needed).
        let mut v = self.staging.lock().unwrap_or_else(|e| e.into_inner());
        let mut retained: u64 = v.iter().map(|s| s.size).sum();
        for slot in held.2 {
            if v.iter().filter(|s| s.size == slot.size).count() < self.size_cap(slot.size) && retained + slot.size <= self.staging_cap() {
                retained += slot.size;
                v.push(slot);
            }
        }
        Ok(())
    }
}
fn texture_bytes(d: &wgpu::TextureDescriptor<'_>) -> u64 {
    let px = d.format.block_copy_size(None).unwrap_or(4) as u64;
    (0..d.mip_level_count).map(|m| u64::from((d.size.width >> m).max(1)) * u64::from((d.size.height >> m).max(1)) * px).sum::<u64>() * u64::from(d.size.depth_or_array_layers)
}
/// bank_template (proposal, grass A/B): the original CS reads only `.x` of t41 (one
/// `sample_l ... t41.xyzw` whose result uses r1.x only, then Y = 512 - 4096 * x). R32Float holds
/// the identical 32-bit value in `.x`: -12 B/texel, ~63.7 MB of device memory per 2304^2 window.
/// `D2R_GRASS_T41_RGBA=1` restores the previous Rgba32Float upload for the A/B.
fn t41_r32() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("D2R_GRASS_T41_RGBA").is_ok_and(|v| v == "1"))
}
/// GPU texture format of `t`: RGBA8 UNORM for an RGBA8 ring slot (terrain_packet A8, the game's ring
/// format), R32Float for t41 (unless `D2R_GRASS_T41_RGBA=1`), else RGBA32F.
pub fn input_format(t: &InputTexture) -> wgpu::TextureFormat {
    if t.ring8() {
        wgpu::TextureFormat::Rgba8Unorm
    } else if t.slot == 41 && t41_r32() {
        wgpu::TextureFormat::R32Float
    } else {
        wgpu::TextureFormat::Rgba32Float
    }
}
/// Bytes per texel the GPU texture of `t` uses (the container stride is [`InputTexture::stride`]).
fn input_texel_bytes(t: &InputTexture) -> u32 {
    match input_format(t) {
        wgpu::TextureFormat::Rgba32Float => 16,
        _ => 4,
    }
}
/// The upload bytes of `t`: the container texels; for an R32Float t41 from a 16 B container the
/// `.x` of each texel; for a 4 B t41 into RGBA32F (`D2R_GRASS_T41_RGBA=1`) each texel as (x,0,0,0).
fn input_upload_texels(t: &InputTexture) -> std::borrow::Cow<'_, [u8]> {
    match (t.stride(), input_texel_bytes(t)) {
        (a, b) if a == b => std::borrow::Cow::Borrowed(&t.texels),
        (16, 4) => std::borrow::Cow::Owned(t.texels.chunks_exact(16).flat_map(|c| [c[0], c[1], c[2], c[3]]).collect()),
        _ => std::borrow::Cow::Owned(t.texels.chunks_exact(4).flat_map(|c| [c[0], c[1], c[2], c[3], 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).collect()),
    }
}
fn input_texture_desc(t: &InputTexture) -> wgpu::TextureDescriptor<'static> {
    use wgpu::*;
    let format = input_format(t);
    TextureDescriptor { label: Some("grass original input"), size: Extent3d { width: t.width, height: t.height, depth_or_array_layers: t.layers }, mip_level_count: 1, sample_count: 1, dimension: TextureDimension::D2, format, usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] }
}
/// 933: pooled windows share one records buffer unless `D2R_GRASS_SHARED_RECORDS=0`.
pub fn shared_records_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_GRASS_SHARED_RECORDS").map_or(true, |v| v != "0"))
}
fn records_desc(plan: &PlacementPlan) -> wgpu::BufferDescriptor<'static> {
    // perf sprint: one reserved record after the capacity (never written by the CS: one thread per
    // slot below it) for the full-screen lighting form, and COPY_DST for its biome word.
    wgpu::BufferDescriptor { label: Some("grass records u0"), size: plan.record_bytes + RECORD_STRIDE, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }
}

/// Per-window placement resources: uploaded inputs, records, counter and indirect args.
/// The input bind group (t10/t35/t36/t41 + samplers) is made at creation, or at
/// [`WindowPlacement::bind_ring`] when t35/t36 are the window's resident ring textures.
pub struct WindowPlacement { pub plan: PlacementPlan, pub records: wgpu::Buffer, pub counter: wgpu::Buffer, pub args: wgpu::Buffer, cbs: Vec<wgpu::Buffer>, groups: [wgpu::BindGroup; 2], inputs_group: std::sync::OnceLock<wgpu::BindGroup>, uploaded: Vec<(u32, wgpu::TextureView)>, ring_views: std::sync::OnceLock<Vec<(u32, wgpu::TextureView)>>, ring: Vec<(u32, u32, u32)>, _textures: Vec<wgpu::Texture>, pending: std::sync::Mutex<Vec<PendingTextureCopy>>, pool: Option<Arc<GrassPool>>, records_shared: bool, /** The bytes each CB holds (its creation contents, then the last write). */ last: std::sync::Mutex<Vec<Vec<u8>>>, canonical_order: Option<WindowCanonicalOrder>, shift: Option<wgpu::Buffer> }
impl Drop for WindowPlacement {
    /// 900: inputs and records go back to the pool.
    fn drop(&mut self) {
        if let Some(pool) = &self.pool {
            for t in self._textures.drain(..) {
                pool.give_texture(t);
            }
            if !self.records_shared {
                pool.give_buffer(self.records.clone());
            }
        }
    }
}

impl WindowPlacement {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, pipe: &PlacementPipeline, inputs: &PlacementInputs, constants: &[Vec<u8>; 4]) -> Result<Self> {
        Self::create(device, Some(queue), pipe, inputs, constants, None)
    }
    /// 900: as [`Self::new`] without any queue write (usable on worker threads
    /// without the queue's locks): CBs are created with their contents, input
    /// texels are staged and copied by the first [`Self::record_timed`].
    pub fn new_deferred(device: &wgpu::Device, pipe: &PlacementPipeline, inputs: &PlacementInputs, constants: &[Vec<u8>; 4]) -> Result<Self> {
        Self::create(device, None, pipe, inputs, constants, None)
    }
    /// 900: as [`Self::new_deferred`] with inputs, records and staging from
    /// (and on drop back to) `pool`.
    pub fn new_pooled(device: &wgpu::Device, pipe: &PlacementPipeline, inputs: &PlacementInputs, constants: &[Vec<u8>; 4], pool: &Arc<GrassPool>) -> Result<Self> {
        Self::create(device, None, pipe, inputs, constants, Some(pool))
    }
    fn create(device: &wgpu::Device, queue: Option<&wgpu::Queue>, pipe: &PlacementPipeline, inputs: &PlacementInputs, constants: &[Vec<u8>; 4], pool: Option<&Arc<GrassPool>>) -> Result<Self> {
        use wgpu::*;
        use wgpu::util::DeviceExt;
        let plan = PlacementPlan::new(inputs)?;
        if constants.iter().zip(CB_BYTES).any(|(c, n)| c.len() != n as usize) { return Err("grass CB extents".into()); }
        let height = pipe.height_pass();
        if inputs.texture(41).height_resident() && !height { return Err("grass t41 without texels needs the height pass (D2R_GRASS_HEIGHT_PASS=1)".into()); }
        let cbs: Vec<_> = constants.iter().map(|c| match queue {
            Some(queue) => { let b = device.create_buffer(&BufferDescriptor { label: Some("grass CB"), size: c.len() as u64, usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST, mapped_at_creation: false }); queue.write_buffer(&b, 0, c); b }
            None => device.create_buffer_init(&util::BufferInitDescriptor { label: Some("grass CB"), contents: c, usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST }),
        }).collect();
        let mut pending = vec![];
        let mut textures = vec![];
        if let Some(pool) = pool {
            let descs: Vec<_> = uploaded_slots(inputs, height).map(|s| input_texture_desc(inputs.texture(s))).collect();
            pool.note_set(descs.iter());
        }
        let ring: Vec<(u32, u32, u32)> = INPUT_SLOTS.iter().map(|s| inputs.texture(*s)).filter(|t| t.ring_resident()).map(|t| (t.slot, t.width, t.height)).collect();
        let up: Vec<u32> = uploaded_slots(inputs, height).collect();
        for s in up.iter() {
            let t = inputs.texture(*s);
            let tex = match pool {
                Some(pool) => pool.take_texture(device, &input_texture_desc(t)),
                None => device.create_texture(&input_texture_desc(t)),
            };
            let extent = Extent3d { width: t.width, height: t.height, depth_or_array_layers: t.layers };
            let (texels, row) = (input_upload_texels(t), t.width * input_texel_bytes(t));
            match queue {
                Some(queue) => queue.write_texture(TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: Origin3d::ZERO, aspect: TextureAspect::All }, &texels, TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(t.height) }, extent),
                None => pending.push(PendingTextureCopy::stage_pooled(device, pool, &tex, 0, 0, extent, row, &texels)?),
            }
            textures.push(tex);
        }
        let views: Vec<(u32, TextureView)> = textures.iter().zip(up.iter().copied()).map(|(t, s)| (s, t.create_view(&TextureViewDescriptor { dimension: Some(if s == 10 { TextureViewDimension::D2Array } else { TextureViewDimension::D2 }), ..Default::default() }))).collect();
        let records_shared = pool.is_some() && shared_records_enabled();
        let records = match pool {
            Some(pool) if records_shared => pool.shared_records(device, &records_desc(&plan)),
            Some(pool) => pool.take_buffer(device, &records_desc(&plan)),
            None => device.create_buffer(&records_desc(&plan)),
        };
        let counter = device.create_buffer(&BufferDescriptor { label: Some("grass counter u1"), size: COUNTER_WORDS * 4, usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST, mapped_at_creation: false });
        let args = device.create_buffer(&BufferDescriptor { label: Some("grass indirect args"), size: 16, usage: BufferUsages::INDIRECT | BufferUsages::COPY_DST | BufferUsages::COPY_SRC, mapped_at_creation: false });
        let g0: Vec<_> = CB_REGISTERS.iter().zip(&cbs).map(|(r, b)| BindGroupEntry { binding: *r, resource: b.as_entire_binding() }).collect();
        let shift = pipe.shifts.then(|| shift_buffer(device, plan.last_thread()));
        let mut g2 = vec![BindGroupEntry { binding: 0, resource: records.as_entire_binding() }, BindGroupEntry { binding: 1, resource: counter.as_entire_binding() }];
        g2.extend(shift.iter().map(|b| BindGroupEntry { binding: crate::record_shift::PARAMS_BINDING, resource: b.as_entire_binding() }));
        let groups = [device.create_bind_group(&BindGroupDescriptor { label: Some("grass CBs"), layout: &pipe.layouts[0], entries: &g0 }), device.create_bind_group(&BindGroupDescriptor { label: Some("grass UAVs"), layout: &pipe.layouts[2], entries: &g2 })];
        let canonical_order = pipe.canonical_order.as_ref().map(|co| WindowCanonicalOrder::new(device, co, &plan, &records, &counter));
        let w = Self { plan, records, counter, args, cbs, groups, inputs_group: std::sync::OnceLock::new(), uploaded: views, ring_views: std::sync::OnceLock::new(), ring, _textures: textures, pending: std::sync::Mutex::new(pending), pool: pool.cloned(), records_shared, last: std::sync::Mutex::new(constants.to_vec()), canonical_order, shift };
        if w.ring.is_empty() {
            let g = w.make_inputs_group(device, pipe, &[]);
            let _ = w.inputs_group.set(g);
        }
        Ok(w)
    }
    fn make_inputs_group(&self, device: &wgpu::Device, pipe: &PlacementPipeline, ring: &[(u32, wgpu::TextureView)]) -> wgpu::BindGroup {
        use wgpu::*;
        let mut g1: Vec<_> = pipe.samplers.iter().map(|(b, s)| BindGroupEntry { binding: *b, resource: BindingResource::Sampler(s) }).collect();
        g1.extend(self.uploaded.iter().chain(ring).map(|(s, v)| BindGroupEntry { binding: *s, resource: BindingResource::TextureView(v) }));
        if let Some(v) = &pipe.height { g1.push(BindGroupEntry { binding: 41, resource: BindingResource::TextureView(v) }); }
        device.create_bind_group(&BindGroupDescriptor { label: Some("grass inputs"), layout: &pipe.layouts[1], entries: &g1 })
    }
    /// True while t35/t36 wait for the window's resident ring textures.
    pub fn needs_ring(&self) -> bool {
        self.inputs_group.get().is_none()
    }
    /// Binds the window's resident terrain ring textures as t35 (u4)
    /// and t36 (u5): a 2D view of mip 0 (the ring textures carry the half-size u6/u7 as mip 1).
    /// Each must have the input's extent, one layer, TEXTURE_BINDING and a filterable float
    /// format (RGBA8 UNORM, the game's ring form, or RGBA32F). Once only.
    pub fn bind_ring(&self, device: &wgpu::Device, pipe: &PlacementPipeline, t35: &wgpu::Texture, t36: &wgpu::Texture) -> Result<()> {
        use wgpu::*;
        if self.ring.is_empty() { return Err("grass inputs carry t35/t36 (no resident ring to bind)".into()); }
        if !self.needs_ring() { return Err("grass resident ring already bound".into()); }
        let mut views = vec![];
        for (slot, w, h) in &self.ring {
            let t = if *slot == 35 { t35 } else { t36 };
            if t.width() != *w || t.height() != *h || t.depth_or_array_layers() != 1 || t.dimension() != TextureDimension::D2 { return Err(format!("grass resident ring t{slot}: extent {}x{}x{} for {w}x{h}", t.width(), t.height(), t.depth_or_array_layers())); }
            if !matches!(t.format(), TextureFormat::Rgba8Unorm | TextureFormat::Rgba32Float) || !t.usage().contains(TextureUsages::TEXTURE_BINDING) { return Err(format!("grass resident ring t{slot}: format {:?} usage {:?}", t.format(), t.usage())); }
            views.push((*slot, t.create_view(&TextureViewDescriptor { label: Some("grass resident ring mip 0"), dimension: Some(TextureViewDimension::D2), base_mip_level: 0, mip_level_count: Some(1), ..Default::default() })));
        }
        let g = self.make_inputs_group(device, pipe, &views);
        self.inputs_group.set(g).map_err(|_| "grass resident ring already bound".to_string())?;
        let _ = self.ring_views.set(views);
        Ok(())
    }
    /// The window's grass CB2 (CS CB11; lighting/visibility PS CB4 at root 18).
    pub fn grass_constants(&self) -> &wgpu::Buffer { &self.cbs[2] }
    /// grass_clutter: the CB10 / CB3 / CB11 buffers (the original clutter CS reads the same blocks).
    pub fn constant_buffer(&self, register: u32) -> Option<&wgpu::Buffer> { CB_REGISTERS.iter().position(|r| *r == register).map(|i| &self.cbs[i]) }
    /// grass_clutter: the view bound as input `slot` (uploaded, resident ring or the height pass's t41),
    /// once the inputs are bound.
    pub fn input_view(&self, pipe: &PlacementPipeline, slot: u32) -> Option<wgpu::TextureView> {
        if slot == 41 { if let Some(v) = &pipe.height { return Some(v.clone()); } }
        self.uploaded.iter().chain(self.ring_views.get().into_iter().flatten()).find(|(s, _)| *s == slot).map(|(_, v)| v.clone())
    }
    pub fn shift_positions(&self, queue: &wgpu::Queue, d: [f32; 2]) -> bool {
        let Some(b) = &self.shift else { return false };
        crate::frame_upload::write(queue, b, 0, &crate::record_shift::params(d, self.plan.last_thread()));
        true
    }
    /// Updates the four CBs (e.g. after reference setters). Same extents only.
    pub fn write_constants(&self, queue: &wgpu::Queue, constants: &[Vec<u8>; 4]) -> Result<()> {
        if constants.iter().zip(CB_BYTES).any(|(c, n)| c.len() != n as usize) { return Err("grass CB extents".into()); }
        // A CB whose bytes equal what it holds is not written again.
        let skip = grass_cb_skip();
        let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        for (i, (b, c)) in self.cbs.iter().zip(constants).enumerate() {
            if skip && last.get(i).is_some_and(|l| l == c) { continue; }
            crate::frame_upload::write(queue, b, 0, c);
            if let Some(l) = last.get_mut(i) { l.clone_from(c); }
        }
        Ok(())
    }
    /// Records: counter reset (zeros), args reset {11,0,0,0}, original CS dispatch, then
    /// InstanceCount = counter word 1 (bytes 4..8) by buffer copy.
    pub fn record(&self, pipe: &PlacementPipeline, encoder: &mut wgpu::CommandEncoder) { self.record_timed(pipe, encoder, None) }
    /// 900c: encodes the staged input uploads now (before any record). The caller keeps the returned copies
    /// until after the submit that carries them (900e: a copy dropped earlier
    /// returned its staging to the pool, whose next after_submit re-mapped it
    /// while still referenced by the unsubmitted commands: "still mapped").
    pub fn flush_pending(&self, encoder: &mut wgpu::CommandEncoder) -> Vec<PendingTextureCopy> {
        let copies = self.take_pending();
        for c in &copies { c.encode(encoder); }
        copies
    }
    /// 900e: the staged input copies, not yet encoded (the caller encodes and
    /// submits them before any record, keeping them until after that submit).
    pub fn take_pending(&self) -> Vec<PendingTextureCopy> {
        self.pending.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default()
    }
    /// As [`Self::record`], with optional pass timestamps around the original dispatch only.
    pub fn record_timed(&self, pipe: &PlacementPipeline, encoder: &mut wgpu::CommandEncoder, timestamp_writes: Option<wgpu::ComputePassTimestampWrites>) {
        // 900: staged input uploads of a deferred window, before their first use.
        for c in self.pending.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default() { c.encode(encoder); }
        encoder.clear_buffer(&self.counter, 0, None);
        encoder.copy_buffer_to_buffer(&pipe.args_reset, 0, &self.args, 0, 16);
        let mut dispatched = false;
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("grass original placement"), timestamp_writes });
            pass.set_pipeline(&pipe.pipeline);
            // Without its inputs (resident ring not bound yet) the dispatch is skipped:
            // the counter stays reset, so the window draws no grass.
            if let Some(inputs) = self.inputs_group.get() {
                pass.set_bind_group(0, &self.groups[0], &[]);
                pass.set_bind_group(1, inputs, &[]);
                pass.set_bind_group(2, &self.groups[1], &[]);
                pass.dispatch_workgroups(self.plan.dispatch[0], self.plan.dispatch[1], 1);
                dispatched = true;
            }
        }
        if dispatched && let (Some(co_pipe), Some(co_win)) = (&pipe.canonical_order, &self.canonical_order) {
            co_win.record(co_pipe, encoder, self.plan.capacity);
        }
        encoder.copy_buffer_to_buffer(&self.counter, 4, &self.args, 4, 4);
    }
}

#[cfg(test)]
#[path = "map_grass_placement_tests.rs"]
mod tests;
