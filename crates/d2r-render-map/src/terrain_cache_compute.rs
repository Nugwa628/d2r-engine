//! 908 step C phase 2: the original terrain cache compute shader on the GPU.
//!
//! Program: `data/hd/shaders/cs_terrain_composite_c.bin` DXBC (offset 236, 63,944 B, SHA 4dc682f9...),
//! lifted by Iridia controlled compute (`prepare_controlled_compute`, the route of the original
//! grass placement CS). No shader text is authored. Bindings reproduce the D3D12 reference host
//! `blood-moor-map-worker/tiles23/BloodMoorComposite23.cpp`: CB4 (672 B) and one 400-B tile record
//! per dispatch, Texture2DArray SRVs t10..t13/t32/t34 from the BMTC1101 packet (RGBA8 UNORM or
//! UNORM_SRGB, all mips), declared-but-absent t30/t31 as 1x1 zero arrays (the program has no
//! resinfo/ld on them, so a null descriptor and a zero texel sample identically), static linear
//! samplers s0 wrap / s1, s3 clamp, UAVs u4/u5 2304^2 and u6/u7 1152^2, 324 x Dispatch(16,16,1) in
//! record order. Outputs `uN.d12` = magic, u32 w, u32 h, texel rows.
//!
//! terrain_packet A8: the UAVs have the game's ring format, R8G8B8A8_UNORM (engine format code 31 ->
//! DXGI 28 for the resource, its SRV and its UAVs, no sRGB view; STATIC), so the graphics card
//! quantises the shader's writes exactly where the game's does ([`RING_FORMAT`], magic `D2TCGPU8`).
//! The old RGBA32F target (`D2TCGPU1`, byte-equal to the from_window_sources DXBC captures) stays selectable
//! for those comparisons ([`RingFormat::Rgba32Float`]).
//!
//! Naga translates the WGSL payload to HLSL for D3D12. Without `precise`, the pinned Windows SDK
//! DXC uses fast-math flags. Its LLVM optimiser then reassociates arithmetic that the original
//! (already FXC-optimised) DXBC keeps, e.g. `add z,z,z; div 1,z; mul 1024` -> `512/z`. Skipping the
//! DXC optimiser (`-Od`; in wgpu-hal the only DX12 effect of `InstanceFlags::DEBUG`, with `-Zi`) keeps
//! the original operation sequence. On the same D3D12 driver, all four outputs for windows 288-16
//! and 224-16 matched the original DXBC byte for byte. `-Gis` (no fast flags) and the optimising
//! DXC/FXC builds did not match. Windows therefore uses SDK DXC `-Od`.
//! Vulkan submits the lifted Naga module directly to wgpu. Its output has a
//! distinct cache identity and has not been qualified against DXBC captures.
pub use d2r_map::generation::window_packets::RingFormat;
use d2r_map::generation::window_packets::RingOutputs;
use d2r_map::generation::window_producer::{ProducerError, TerrainCompute};
use d2r_shader_iridia::shader_payload::ShaderPayload;
use d2r_shader_iridia::resource_contract::{
    CallerContract, RESOURCE_REVISION, RegisterClass as C, ResourceContract, ResourceContractKind as K,
};
use d2r_shader_iridia::{ComputeLimits, PreparedShader, SourceIdentity, Stage, TargetContract, extract_original};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub type Result<T> = std::result::Result<T, String>;

pub const PROFILE: &str = "map-original-terrain-cache";
pub const SHADER_PATH: &str = "data/hd/shaders/cs_terrain_composite_c.bin";
pub const SHADER_RESOURCE_SHA: &str = "976074bbcf91e8fda24ed9037e579de534000c97e30173d0d2711c2920f93f88";
pub const DXBC_SHA: &str = "4dc682f9a1f307cbdfb2b686878f934a025db7210c41c2392b3cd36c51950efa";
/// WGSL payload of the qualified lift (Iridia adapter `d2r-iridia865d-r3r4-v1-precision32`).
pub const PAYLOAD_WGSL_SHA256: &str = "81950a62b721f926c7aa2836750281fc36778c87f0def5870c4b0eab857e74da";
/// The same lift with R8G8B8A8_UNORM storage images (terrain_packet A8): equal to the RGBA32F payload
/// except for the four storage formats (`lift_rgba8_differs_only_in_storage_formats`).
pub const PAYLOAD_WGSL_SHA256_RGBA8: &str = "b4291fb4128fdcad5e5e8bb402169e12f3e640224649357a90fd275f547066b0";
/// Revision of this compute's Rust side: bindings, samplers, dispatch, ring readback, format handling and
/// the passthrough-DXIL route (this file and `terrain_dxil`). [`GpuTerrainCompute`]'s
/// `device_identity` carries it into the Bestiary stage cache key, replacing the client version
/// (user decision 2026-12-09). **Bump it in the same commit as any change to the ring the compute
/// produces.** `scripts/merge_guard.py hunks` warns when a pick edits these files without touching
/// this line.
pub const TERRAIN_COMPUTE_REVISION: &str = "terrain-compute-v1";
/// Compile-time fingerprint of the compute program's pinned identity. The program is the game's own
/// `cs_terrain_composite_c`, lifted at run time, so no authored WGSL or HLSL file is `include_str!`ed and
/// there is no shader source to fingerprint at build time. Folded in instead: the profile, the source
/// path, the resource and DXBC SHA-256, and the qualified WGSL payload pins of both ring formats.
/// Re-qualifying the lift changes the pins and therefore the fingerprint. The compiler evaluates
/// it (`const fn`), so nothing is hashed at run time. With the lifter revisions, the DXC identity
/// (version resource, size, write time), shader model, DXC arguments and HLSL writer version in
/// `device_identity` it covers the produced program; neither the payload nor the DXIL is hashed
/// for the identity (user decision 2026-12-09).
pub const TERRAIN_SHADER_FINGERPRINT: u64 = d2r_map::generation::window_producer::fnv1a64_parts(&[
    PROFILE.as_bytes(),
    SHADER_PATH.as_bytes(),
    SHADER_RESOURCE_SHA.as_bytes(),
    DXBC_SHA.as_bytes(),
    PAYLOAD_WGSL_SHA256.as_bytes(),
    PAYLOAD_WGSL_SHA256_RGBA8.as_bytes(),
]);
/// Ring output format of the producer: the game's own (terrain_packet A8).
pub const RING_FORMAT: RingFormat = RingFormat::Rgba8Unorm;
/// Ring format of the viewer producer: [`RING_FORMAT`], or RGBA32F when `D2R_RING_FORMAT=rgba32f`
/// (A/B comparisons only; read once per process, an unknown value is reported and ignored).
pub fn selected_ring_format() -> RingFormat {
    static F: std::sync::OnceLock<RingFormat> = std::sync::OnceLock::new();
    *F.get_or_init(|| match std::env::var("D2R_RING_FORMAT").ok().as_deref() {
        None | Some("") | Some("rgba8") => RING_FORMAT,
        Some("rgba32f") => RingFormat::Rgba32Float,
        Some(other) => {
            eprintln!("terrain compute: D2R_RING_FORMAT={other}: expected `rgba8` or `rgba32f`; {RING_FORMAT:?} used");
            RING_FORMAT
        }
    })
}
/// Qualified payload pin of the lift for ring format `f`.
pub fn payload_pin(f: RingFormat) -> &'static str {
    match f {
        RingFormat::Rgba8Unorm => PAYLOAD_WGSL_SHA256_RGBA8,
        RingFormat::Rgba32Float => PAYLOAD_WGSL_SHA256,
    }
}
/// UAV texture format of ring format `f`.
pub fn uav_format(f: RingFormat) -> wgpu::TextureFormat {
    match f {
        RingFormat::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        RingFormat::Rgba32Float => wgpu::TextureFormat::Rgba32Float,
    }
}
fn storage_format_name(f: RingFormat) -> &'static str {
    match f {
        RingFormat::Rgba8Unorm => "Rgba8Unorm",
        RingFormat::Rgba32Float => "Rgba32Float",
    }
}
pub const SRV_SLOTS: [u32; 8] = [10, 11, 12, 13, 30, 31, 32, 34];
pub const SAMPLERS: [(u32, wgpu::AddressMode); 3] =
    [(0, wgpu::AddressMode::Repeat), (1, wgpu::AddressMode::ClampToEdge), (3, wgpu::AddressMode::ClampToEdge)];
const CB7_STRIDE: u64 = 512;
fn sha(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}

pub use crate::dxc::{DLL_IDENTITY_REVISION, DllIdentity, SDK_DXC_VERSION, dll_identity};

/// The prepared DXIL key must use the same compiler and API shader model as a cache miss.
pub fn sdk_dxc_facts() -> Result<(String, (u32, u32))> {
    let compiler = crate::dxc::qualified()?;
    Ok((compiler.terrain_key(), compiler.api))
}
/// [`sdk_dxc_facts`] identity key.
pub fn sdk_dxc_identity() -> Result<String> {
    sdk_dxc_facts().map(|f| f.0)
}

/// (major, minor) of the first VS_FIXEDFILEINFO (signature 0xFEEF04BD, dwFileVersionMS at +8).
pub fn pe_file_version(b: &[u8]) -> Option<(u32, u32)> {
    let at = b.windows(4).position(|w| w == [0xBD, 0x04, 0xEF, 0xFE])?;
    let ms = u32::from_le_bytes(b.get(at + 8..at + 12)?.try_into().ok()?);
    Some((ms >> 16, ms & 0xFFFF))
}

/// Candidate path for diagnostics. Every load checks the shared DXC pin first.
pub fn sdk_dxc() -> PathBuf {
    crate::dxc::selected_path().expect("invalid DXC configuration")
}

fn row(class: C, register: u32, group: u32, binding: u32, resource: K) -> ResourceContract {
    ResourceContract { class, register, space: 0, count: 1, group, binding, resource }
}
/// Reference host bind layout as the compiler caller contract: group 0 CBVs at binding =
/// register, group 1 samplers at 64 + register and SRVs at binding = register, group 2 UAVs
/// (storage format of [`RING_FORMAT`]).
pub fn contract() -> CallerContract {
    contract_for(RING_FORMAT)
}
/// [`contract`] with the UAV storage format of ring format `f`.
pub fn contract_for(f: RingFormat) -> CallerContract {
    let mut r = vec![
        row(C::ConstantBuffer, 4, 0, 4, K::ConstantBuffer { bound_bytes: 672 }),
        row(C::ConstantBuffer, 7, 0, 7, K::ConstantBuffer { bound_bytes: 400 }),
    ];
    for (s, _) in SAMPLERS {
        r.push(row(C::Sampler, s, 1, 64 + s, K::Sampler { comparison: false }));
    }
    for t in SRV_SLOTS {
        r.push(row(
            C::ShaderResource,
            t,
            1,
            t,
            K::Texture { dimension: "d2".into(), arrayed: true, multisampled: false, sample: "float".into() },
        ));
    }
    for u in 4..8 {
        r.push(row(
            C::UnorderedAccess,
            u,
            2,
            u,
            K::StorageImage { dimension: "d2".into(), arrayed: false, access: "write".into(), format: storage_format_name(f).into() },
        ));
    }
    CallerContract { revision: RESOURCE_REVISION.into(), resources: r }
}
/// Compiler target from the requested device limits (never raw adapter maxima).
pub fn target(l: &wgpu::Limits) -> TargetContract {
    TargetContract {
        revision: "d2r-iridia50-target-v1".into(),
        backend: if cfg!(windows) { "dx12" } else if cfg!(target_vendor = "apple") { "metal" } else { "vulkan" }.into(),
        max_bind_groups: l.max_bind_groups,
        max_bindings_per_bind_group: l.max_bindings_per_bind_group,
        max_uniform_buffer_binding_size: l.max_uniform_buffer_binding_size as u64,
        max_storage_buffer_binding_size: l.max_storage_buffer_binding_size as u64,
        compute: Some(ComputeLimits {
            max_invocations_per_workgroup: l.max_compute_invocations_per_workgroup,
            max_workgroup_size: [l.max_compute_workgroup_size_x, l.max_compute_workgroup_size_y, l.max_compute_workgroup_size_z],
            max_workgroup_storage_size: l.max_compute_workgroup_storage_size as u64,
        }),
    }
}
/// Requested device limits of [`TerrainCacheGpu`] (WebGPU defaults); the compiler target is built
/// from them, so the prepared lift (prep `lift::TerrainCsLift`) uses the same value.
pub fn cache_limits() -> wgpu::Limits {
    wgpu::Limits::default()
}
/// Source identity of the original program (3.3.93847 container bytes).
pub fn source_identity() -> SourceIdentity {
    SourceIdentity {
        path: SHADER_PATH.into(),
        resource_sha256: SHADER_RESOURCE_SHA.into(),
        resource_bytes: 64180,
        offset: 236,
        byte_count: 63944,
        dxbc_sha256: DXBC_SHA.into(),
        stage: Stage::Compute,
    }
}
/// Caller contract as the compute preparation stores it in the artifact (prep cached-lift check).
pub fn stored_contract() -> Value {
    stored_contract_for(RING_FORMAT)
}
/// [`stored_contract`] for ring format `f`.
pub fn stored_contract_for(f: RingFormat) -> Value {
    json!({"profile": PROFILE, "resources": contract_for(f), "draw": null, "catalogue_admission_required": true})
}
/// Lift the original program from `repo/.local/extracted` (no device needed).
pub fn prepare(repo: &Path, limits: &wgpu::Limits) -> Result<PreparedShader> {
    prepare_for(repo, limits, RING_FORMAT)
}
/// [`prepare`] for ring format `f`.
pub fn prepare_for(repo: &Path, limits: &wgpu::Limits, f: RingFormat) -> Result<PreparedShader> {
    let root = d2r_assets::gamefiles::root_or(repo.join(".local/extracted"));
    prepare_with_for(|name| Ok(d2r_assets::gamefiles::read_under(&root, name)?), limits, f)
}
/// Lift the original program from the container bytes `read(SHADER_PATH)` returns (prep entry).
pub fn prepare_with(read: impl FnOnce(&str) -> d2r_shader_iridia::Result<Vec<u8>>, limits: &wgpu::Limits) -> Result<PreparedShader> {
    prepare_with_for(read, limits, RING_FORMAT)
}
/// [`prepare_with`] for ring format `f`.
pub fn prepare_with_for(read: impl FnOnce(&str) -> d2r_shader_iridia::Result<Vec<u8>>, limits: &wgpu::Limits, f: RingFormat) -> Result<PreparedShader> {
    let source = extract_original(&source_identity(), read).map_err(|e| format!("{e:?}"))?;
    let p = d2r_shader_iridia::prepare_controlled_compute(PROFILE, &source, &contract_for(f), &target(limits))
        .map_err(|e| format!("CS_REFUSAL {e:?}"))?;
    p.validate_artifact().map_err(|e| format!("{e:?}"))?;
    Ok(p)
}
/// SHA-256 of the payload bytes (WGSL text or SPIR-V words).
pub fn payload_sha256(p: &PreparedShader) -> Result<String> {
    Ok(match p.payload() {
        ShaderPayload::Wgsl { .. } => sha(p.wgsl().map_err(|e| format!("{e:?}"))?.as_bytes()),
        ShaderPayload::ControlledSpirv { words, .. } => sha(&words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()),
        #[allow(unreachable_patterns)]
        _ => return Err("unexpected compute payload".into()),
    })
}
#[cfg(windows)]
fn shader_source(p: &PreparedShader) -> Result<wgpu::ShaderSource<'_>> {
    Ok(match p.payload() {
        ShaderPayload::ControlledSpirv { words, .. } => wgpu::ShaderSource::SpirV(Cow::Borrowed(words)),
        ShaderPayload::Wgsl { .. } => wgpu::ShaderSource::Wgsl(Cow::Borrowed(p.wgsl().map_err(|e| format!("{e:?}"))?)),
        #[allow(unreachable_patterns)]
        _ => return Err("unexpected compute payload".into()),
    })
}

/// Terrain compute routes. On D3D12 only [`Compiler::SdkDxcUnoptimized`] is byte-equal to the
/// original program; the others are kept for the diagnostic runner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compiler {
    #[cfg(all(not(windows), not(target_vendor = "apple")))]
    VulkanNagaIr,
    #[cfg(target_vendor = "apple")]
    MetalNagaIr,
    /// wgpu `Dx12Compiler::Auto` (resolved to FXC on the qualification machine).
    Auto,
    /// SDK DXC with optimisation (fast-math reassociation; not equal).
    SdkDxc,
    /// SDK DXC `-Zi -Od` via `InstanceFlags::DEBUG` (byte-equal).
    SdkDxcUnoptimized,
    /// The same compile done on the CPU (`terrain_dxil`), handed to the
    /// device as passthrough DXIL (`Features::PASSTHROUGH_SHADERS`). For the GPU gate against
    /// [`Compiler::SdkDxcUnoptimized`] before the render device gets this pipeline.
    SdkDxcOdPassthrough,
}
impl Compiler {
    pub fn parse(variant: &str) -> Result<Self> {
        match variant {
            #[cfg(all(not(windows), not(target_vendor = "apple")))]
            "vulkan-naga-ir" => Ok(Self::VulkanNagaIr),
            #[cfg(target_vendor = "apple")]
            "metal-naga-ir" => Ok(Self::MetalNagaIr),
            "default" => Ok(Self::Auto),
            "sdk-dxc" => Ok(Self::SdkDxc),
            "sdk-dxc-od" => Ok(Self::SdkDxcUnoptimized),
            "sdk-dxc-od-passthrough" => Ok(Self::SdkDxcOdPassthrough),
            v => Err(format!("unknown compiler variant {v}")),
        }
    }
    pub fn variant(self) -> &'static str {
        match self {
            #[cfg(all(not(windows), not(target_vendor = "apple")))]
            Self::VulkanNagaIr => "vulkan-naga-ir",
            #[cfg(target_vendor = "apple")]
            Self::MetalNagaIr => "metal-naga-ir",
            Self::Auto => "default",
            Self::SdkDxc => "sdk-dxc",
            Self::SdkDxcUnoptimized => "sdk-dxc-od",
            Self::SdkDxcOdPassthrough => "sdk-dxc-od-passthrough",
        }
    }
    #[cfg(not(windows))]
    pub fn instance_descriptor(self) -> Result<wgpu::InstanceDescriptor> {
        #[cfg(target_vendor = "apple")]
        let (expected, backends, wrong) = (Self::MetalNagaIr, wgpu::Backends::METAL, "DX12 terrain compute requires Windows");
        #[cfg(not(target_vendor = "apple"))]
        let (expected, backends, wrong) = (Self::VulkanNagaIr, wgpu::Backends::VULKAN, "DX12 terrain compute requires Windows");
        if self != expected {
            return Err(wrong.into());
        }
        Ok(wgpu::InstanceDescriptor {
            backends,
            flags: self.instance_flags(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        })
    }

    /// Instance descriptor for DX12. Fails if the SDK DXC is absent.
    #[cfg(windows)]
    ///
    /// terrain_packet: the instance flags come only from [`Self::instance_flags`], never from wgpu's
    /// build-config default (which in a release build is `VALIDATION_INDIRECT_CALL`: wgpu-core
    /// then builds its indirect-call validation pipelines at device creation, through this
    /// instance's DXC, although the terrain CS dispatches no indirect calls).
    pub fn instance_descriptor(self) -> Result<wgpu::InstanceDescriptor> {
        let compiler = match self {
            Self::Auto => None,
            _ => Some(crate::dxc::qualified()?.path.as_path()),
        };
        Ok(self.descriptor_for(compiler))
    }

    #[cfg(windows)]
    fn descriptor_for(self, compiler: Option<&Path>) -> wgpu::InstanceDescriptor {
        let mut desc = wgpu::InstanceDescriptor { backends: wgpu::Backends::DX12, ..wgpu::InstanceDescriptor::new_without_display_handle() };
        desc.flags = self.instance_flags();
        // Terrain keeps its normal arguments. Only precision enables explicit validation.
        if let Some(path) = compiler {
            desc.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::DynamicDxc { dxc_path: path.to_string_lossy().into_owned() };
        }
        desc
    }
    /// terrain_packet: the compute instance's flags. `DEBUG` only on the hal route
    /// ([`Self::SdkDxcUnoptimized`]), where it selects the hal's DXC `-Zi -Od` compile (the
    /// byte-equal program); the passthrough route compiles that program on the CPU and needs no
    /// flag. Anything else only from wgpu's own variables (`WGPU_DEBUG`, `WGPU_VALIDATION`,
    /// `WGPU_VALIDATION_INDIRECT_CALL`, `WGPU_GPU_BASED_VALIDATION`, ...), set explicitly.
    pub fn instance_flags(self) -> wgpu::InstanceFlags {
        let mut flags = wgpu::InstanceFlags::empty().with_env();
        if self == Self::SdkDxcUnoptimized {
            flags |= wgpu::InstanceFlags::DEBUG;
        }
        flags
    }
}

/// One window's outputs (`uN.d12` file bytes, N = 4..7) and timings.
pub struct ComputeRun {
    pub files: [Arc<[u8]>; 4],
    pub packet_sha256: String,
    pub null_srv_slots: Vec<u32>,
    pub dispatches: usize,
    pub prepare_ms: f64,
    pub submit_to_readback_ms: f64,
    /// Waiting for an in-flight slot on this device.
    pub wait_ms: f64,
    /// Readback copy into the output files.
    pub copy_ms: f64,
    /// The outputs stayed on the device (`files` are 16-byte headers only).
    pub resident: Option<Arc<ResidentRing>>,
}

/// Ring outputs kept on the device that computed them (the render device): t35 =
/// u4 at mip 0 and u6 at mip 1, t36 = u5 and u7, the two 2-mip textures the terrain packet slots
/// 35/36 describe. Nothing is read back. Registered under `id` until released.
pub struct ResidentRing {
    pub id: String,
    pub format: RingFormat,
    pub t35: wgpu::Texture,
    pub t36: wgpu::Texture,
    /// S1b: payload identities of t35 and t36 ([`resident_ids`]); all zero until named.
    pub ids: [[u8; 32]; 2],
}
/// b3ring S1b: content identity of a resident ring computed from the BMTC1101 packet with
/// SHA-256 `packet_sha256` (hex) in `format` (the outputs are a deterministic function of the
/// packet: B2/B3 GPU gates byte-equal), and the payload identities of t35 and t36 that the
/// packet slots 35/36 declare (`SHA-256(ring id || slot)`).
pub fn resident_ids(packet_sha256: &str, format: RingFormat) -> (String, [[u8; 32]; 2]) {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(b"d2rvs/b3ring1132/v1\0");
    h.update(format.magic());
    h.update(packet_sha256.as_bytes());
    let ring: [u8; 32] = h.finalize().into();
    let ids = [35u8, 36].map(|slot| {
        let mut h = sha2::Sha256::new();
        h.update(ring);
        h.update([slot]);
        <[u8; 32]>::from(h.finalize())
    });
    (ring.iter().map(|b| format!("{b:02x}")).collect(), ids)
}
/// Registry entry: held until the first bind takes the ring, then only weakly.
enum Held {
    Pending(Arc<ResidentRing>),
    Bound(std::sync::Weak<ResidentRing>),
}
impl Held {
    fn ring(&self) -> Option<Arc<ResidentRing>> {
        match self {
            Held::Pending(r) => Some(r.clone()),
            Held::Bound(w) => w.upgrade(),
        }
    }
}
/// AUTHORED host limit (b3ring S1b): resident rings waiting for their first bind; beyond it
/// the oldest waiting ring is dropped (its window then fails to bind and is produced again).
/// `D2R_TC_PENDING`, default 32 (32 x 53 MB RGBA8).
fn pending_cap() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::env::var("D2R_TC_PENDING").ok().and_then(|v| v.parse().ok()).filter(|n: &usize| *n > 0).unwrap_or(32))
}
static RESIDENT_DROPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
impl ResidentRing {
    /// Device bytes of both textures (mips 0 and 1).
    pub fn bytes(&self) -> u64 {
        let n = u64::from(self.t35.width()) * u64::from(self.t35.height());
        2 * (n + n / 4) * self.format.texel_bytes() as u64
    }
}
/// Registered resident rings in registration order (ring id, entry).
static RESIDENT: Mutex<Vec<(String, Held)>> = Mutex::new(Vec::new());
static RESIDENT_NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
fn register_resident(ring: Arc<ResidentRing>) -> Result<()> {
    let mut m = RESIDENT.lock().map_err(|_| "resident rings poisoned")?;
    m.retain(|(id, h)| *id != ring.id && h.ring().is_some());
    let waiting = m.iter().filter(|(_, h)| matches!(h, Held::Pending(_))).count();
    if waiting >= pending_cap() {
        if let Some(i) = m.iter().position(|(_, h)| matches!(h, Held::Pending(_))) {
            m.remove(i);
            RESIDENT_DROPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    m.push((ring.id.clone(), Held::Pending(ring)));
    Ok(())
}
/// The resident ring registered under `id` (waiting or still bound somewhere).
pub fn resident_ring(id: &str) -> Option<Arc<ResidentRing>> {
    RESIDENT.lock().ok()?.iter().find(|(i, _)| i == id).and_then(|(_, h)| h.ring())
}
/// Drops the registry's reference (users that still hold the textures keep them).
pub fn release_resident_ring(id: &str) -> bool {
    RESIDENT.lock().map(|mut m| m.iter().position(|(i, _)| i == id).map(|p| m.remove(p)).is_some()).unwrap_or(false)
}
/// Drops unbound pending resident rings and prunes expired weak entries on session teardown.
/// Bound rings still held by live consumers remain reachable until their last holder drops.
pub fn release_pending_rings() -> usize {
    let Ok(mut m) = RESIDENT.lock() else { return 0 };
    let before = m.len();
    m.retain(|(_, h)| match h {
        Held::Pending(_) => false,
        Held::Bound(w) => w.strong_count() > 0,
    });
    before.saturating_sub(m.len())
}
/// Drops every entry from the resident ring registry (used when retiring a standalone device).
pub fn release_resident_rings() -> usize {
    let Ok(mut m) = RESIDENT.lock() else { return 0 };
    let n = m.len();
    m.clear();
    n
}
/// Registered rings that are alive, their device bytes, and rings dropped unbound
/// at the [`pending_cap`].
pub fn resident_rings() -> (usize, u64, u64) {
    let (n, b) = RESIDENT.lock().map(|m| m.iter().filter_map(|(_, h)| h.ring()).fold((0, 0), |a, r| (a.0 + 1, a.1 + r.bytes()))).unwrap_or((0, 0));
    (n, b, RESIDENT_DROPPED.load(std::sync::atomic::Ordering::Relaxed))
}
/// The ring texture a packet slot 35/36 declares by payload identity `id`, for a
/// bind. The first bind takes the registry's hold (the caller keeps the returned ring alive);
/// later binds of the same identity find it while any holder lives.
pub fn bind_resident_texture(id: &[u8; 32]) -> Option<(wgpu::Texture, Arc<ResidentRing>)> {
    let mut m = RESIDENT.lock().ok()?;
    m.retain(|(_, h)| h.ring().is_some());
    let e = m.iter_mut().find(|(_, h)| h.ring().is_some_and(|r| r.ids.contains(id)))?;
    let ring = e.1.ring()?;
    e.1 = Held::Bound(Arc::downgrade(&ring));
    let t = if ring.ids[0] == *id { ring.t35.clone() } else { ring.t36.clone() };
    Some((t, ring))
}

/// Windows in flight on the compute device at once (`D2R_TC_INFLIGHT`, default 1; AUTHORED
/// host limit, A1 memory Stage A: was 2, each in-flight window owns its own resources). Each
/// window owns all of its resources (packet arrays, constants, UAVs, readback buffers) and
/// waits on its own submission, so concurrency changes scheduling only, never the dispatch
/// sequence or inputs of a window.
fn inflight_limit() -> usize {
    std::env::var("D2R_TC_INFLIGHT").ok().and_then(|v| v.parse().ok()).unwrap_or(1usize).clamp(1, 8)
}

/// loadperf build 9: windows in flight on the compute device while the seed windows of a join are produced.
/// With the steady limit of one, the five seed windows of a join went through the device one after the other
/// (165 ms each, 0.8 s end to end, while their threads waited 90 ms on average and 200-280 ms at worst for the
/// slot). The seed threads set this for the time of the seed production; the steady limit (memory Stage A)
/// applies again after it. `D2R_TC_LOADING_INFLIGHT=<n>`: up to n windows; 0: the steady limit, as before.
/// Default 2 since build 11. Measured on build 9 (five seed windows, RTX 5080) the seed took 1.30 s with the steady
/// limit and 1.39 to 1.57 s with four windows side by side. Since build 10 the windows reach the device together
/// (their sources are read side by side) and the one that waits spent 240 to 390 ms in the compute stage; with two
/// slots 170 to 295 ms (joins 3.62 and 3.57 s against 3.73 and 3.70 s, within the spread of the bench).
static LOADING_INFLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Holds the loading limit; dropping it restores the steady limit.
pub struct LoadingInflight(());
impl LoadingInflight {
    pub fn hold(threads: usize) -> Self {
        let def = if d2r_map::generation::terrain_cache::tc_base_cache_on() { 4usize } else { 2usize };
        let n = std::env::var("D2R_TC_LOADING_INFLIGHT").ok().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(def).min(threads.max(1)).min(8);
        LOADING_INFLIGHT.store(n, std::sync::atomic::Ordering::SeqCst);
        Self(())
    }
}
impl Drop for LoadingInflight {
    fn drop(&mut self) {
        LOADING_INFLIGHT.store(0, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Bytes of one upload ring chunk and chunks per device (AUTHORED host limits, bank_template
/// census: the whole-window "tc upload" buffer kept 434-446 MiB mapped on the upload heap).
/// A chunk holds whole rows; an array row longer than a chunk is refused (none in the packets).
pub const UPLOAD_CHUNK_BYTES: u64 = 16 << 20;
pub const UPLOAD_CHUNKS: usize = 3;

/// The packet arrays are uploaded through [`UploadRing`] unless `D2R_TC_UPLOAD_RING=0`
/// (the 928 whole-window upload buffer, kept for comparison).
pub fn upload_ring_on() -> bool {
    upload_ring_mode(std::env::var("D2R_TC_UPLOAD_RING").ok().as_deref())
}
fn upload_ring_mode(v: Option<&str>) -> bool {
    v != Some("0")
}

/// A fixed set of [`UPLOAD_CHUNKS`] persistently mapped upload chunks of
/// [`UPLOAD_CHUNK_BYTES`] per device. A chunk is filled with whole packet rows, its copies are
/// submitted, and it is mapped again; the map callback (after the GPU has read it) returns it.
/// Queue order puts every chunk's copies before the window's dispatches, so the arrays the
/// dispatches read hold the same bytes as with the whole-window buffer.
struct UploadRing<B = wgpu::Buffer> {
    free: Arc<Mutex<Vec<B>>>,
    created: Arc<Mutex<usize>>,
}

impl<B> Default for UploadRing<B> {
    fn default() -> Self {
        Self { free: Default::default(), created: Default::default() }
    }
}

impl<B> UploadRing<B> {
    fn try_take(&self, create: impl FnOnce() -> B) -> Result<Option<B>> {
        if let Some(b) = self.free.lock().map_err(|_| "upload ring poisoned")?.pop() {
            return Ok(Some(b));
        }
        let mut n = self.created.lock().map_err(|_| "upload ring poisoned")?;
        if *n < UPLOAD_CHUNKS {
            *n += 1;
            drop(n);
            return Ok(Some(create()));
        }
        Ok(None)
    }

    fn remapped(&self, back: B) -> impl FnOnce(std::result::Result<(), wgpu::BufferAsyncError>) + use<B> {
        let free = self.free.clone();
        let created = self.created.clone();
        move |r| {
            if r.is_ok() {
                if let Ok(mut f) = free.lock() {
                    f.push(back);
                }
            } else {
                // A failed map cannot return a writable chunk. Retire its reservation
                // once, without retrying the submission or reusing the failed buffer.
                drop(back);
                *created.lock().unwrap_or_else(|p| p.into_inner()) -= 1;
            }
        }
    }
}

#[cfg(test)]
mod upload_ring_owner_tests {
    use super::{UPLOAD_CHUNKS, UploadRing};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn late_callbacks_only_update_the_original_pool() {
        let old = UploadRing::default();
        let pending = old.remapped(old.try_take(|| 41).unwrap().unwrap());
        let success = old.remapped(old.try_take(|| 42).unwrap().unwrap());
        let count = old.created.clone();
        let free = old.free.clone();
        drop(old);
        let new = UploadRing::default();
        let held: Vec<_> = (0..UPLOAD_CHUNKS)
            .map(|id| new.try_take(|| id).unwrap().unwrap())
            .collect();
        assert_eq!(*count.lock().unwrap(), 2);
        success(Ok(()));
        assert_eq!(*free.lock().unwrap(), [42]);
        assert_eq!(*count.lock().unwrap(), 2);
        pending(Err(wgpu::BufferAsyncError));
        assert_eq!(*count.lock().unwrap(), 1);
        assert_eq!(*free.lock().unwrap(), [42]);
        assert_eq!(*new.created.lock().unwrap(), held.len());
        assert!(new.free.lock().unwrap().is_empty());
        assert!(new.try_take(|| panic!("wrong owner")).unwrap().is_none());
    }

    #[test]
    fn dropping_the_callback_drops_the_handle_without_retiring_the_slot() {
        struct Witness(Arc<AtomicUsize>);
        impl Drop for Witness {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let drops = Arc::new(AtomicUsize::new(0));
        let ring = UploadRing::default();
        let reserve = || ring.remapped(ring.try_take(|| Witness(drops.clone())).unwrap().unwrap());
        let abandoned = reserve();
        let delivered = reserve();
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        drop(abandoned);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert_eq!(*ring.created.lock().unwrap(), 2);
        delivered(Err(wgpu::BufferAsyncError));
        assert_eq!(drops.load(Ordering::SeqCst), 2);
        assert_eq!(*ring.created.lock().unwrap(), 1);
        assert!(ring.free.lock().unwrap().is_empty());
    }

    #[test]
    fn allocator_observes_a_reservation_and_neither_lock_is_held() {
        let ring = UploadRing::default();
        let got = ring.try_take(|| {
            assert!(ring.free.try_lock().expect("free held").is_empty());
            assert_eq!(*ring.created.try_lock().expect("counter held"), 1);
            17
        });
        assert_eq!(got.unwrap(), Some(17));
    }
}

#[cfg(test)]
mod upload_ring_tests {
    use super::{UPLOAD_CHUNKS, UploadRing};

    #[test]
    fn failed_remaps_allow_a_fresh_chunk_after_exhaustion() {
        let ring = UploadRing::default();
        let pending: Vec<_> = (0..UPLOAD_CHUNKS).map(|id| {
            let b = ring.try_take(|| id).unwrap().unwrap();
            ring.remapped(b)
        }).collect();
        assert_eq!(ring.try_take(|| panic!("still pending")).unwrap(), None);
        for finish in pending {
            finish(Err(wgpu::BufferAsyncError));
        }
        assert!(ring.free.lock().unwrap().is_empty());
        assert_eq!(ring.try_take(|| UPLOAD_CHUNKS).unwrap(), Some(UPLOAD_CHUNKS));
        assert_eq!(*ring.created.lock().unwrap(), 1);
    }

    #[test]
    fn one_refusal_releases_only_its_own_slot() {
        let ring = UploadRing::default();
        let held: Vec<_> = (0..UPLOAD_CHUNKS).map(|id| ring.try_take(|| id).unwrap().unwrap()).collect();
        let late = ring.remapped(held[0]);
        ring.remapped(held[1])(Err(wgpu::BufferAsyncError));
        assert_eq!(*ring.created.lock().unwrap(), UPLOAD_CHUNKS - 1);
        assert_eq!(ring.try_take(|| UPLOAD_CHUNKS).unwrap(), Some(UPLOAD_CHUNKS));
        assert_eq!(ring.try_take(|| panic!("over capacity")).unwrap(), None);
        late(Ok(()));
        assert_eq!(ring.try_take(|| panic!("reuse first")).unwrap(), Some(held[0]));
        assert_eq!(ring.try_take(|| panic!("double return")).unwrap(), None);
    }

    #[test]
    fn late_failure_cannot_release_a_replacement_rings_slot() {
        let old = UploadRing::default();
        let late = old.remapped(old.try_take(|| 1).unwrap().unwrap());
        drop(old);
        let new = UploadRing::default();
        for id in 0..UPLOAD_CHUNKS {
            assert_eq!(new.try_take(|| id).unwrap(), Some(id));
        }
        late(Err(wgpu::BufferAsyncError));
        assert_eq!(new.try_take(|| panic!("wrong ring")).unwrap(), None);
    }

    #[test]
    fn successful_remap_keeps_capacity_charged_and_prefers_reuse() {
        let ring = UploadRing::default();
        let b = ring.try_take(|| 7).unwrap().unwrap();
        ring.remapped(b)(Ok(()));
        assert_eq!(*ring.created.lock().unwrap(), 1);
        assert_eq!(ring.try_take(|| panic!("unexpected allocation")).unwrap(), Some(7));
        assert!(ring.free.lock().unwrap().is_empty());
    }
}

impl UploadRing {
    /// A mapped chunk: a free one, a new one while fewer than [`UPLOAD_CHUNKS`] exist, else the
    /// first one the GPU returns.
    fn take(&self, d: &wgpu::Device) -> Result<wgpu::Buffer> {
        let end = Instant::now() + std::time::Duration::from_secs(120);
        loop {
            if let Some(b) = self.try_take(|| d.create_buffer(&wgpu::BufferDescriptor { label: Some("tc upload"), size: UPLOAD_CHUNK_BYTES, usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: true }))? {
                return Ok(b);
            }
            if Instant::now() > end {
                return Err("upload ring: no chunk returned".into());
            }
            d.poll(wgpu::PollType::Poll).map_err(|e| format!("terrain compute poll: {e:?}"))?;
            std::thread::yield_now();
        }
    }
    /// Unmaps `b`, submits `enc` (its copies) and maps `b` again; the map callback returns it.
    fn submit(&self, q: &wgpu::Queue, b: wgpu::Buffer, enc: wgpu::CommandEncoder) -> Result<()> {
        b.unmap();
        let submission = q.submit([enc.finish()]);
        b.slice(..).map_async(wgpu::MapMode::Write, self.remapped(b.clone()));
        submission.ok_or("terrain upload ring submission failed")?;
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod upload_ring_native_tests {
    use super::{UPLOAD_CHUNKS, UploadRing};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    const SIZE: u64 = 64;

    fn chunk(device: &wgpu::Device) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terrain upload control"),
            size: SIZE,
            usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: true,
        })
    }

    fn write(buffer: &wgpu::Buffer, value: u8) {
        let mut view = buffer.slice(..).get_mapped_range_mut().unwrap();
        view.copy_from_slice(&[value; SIZE as usize]);
    }

    // Exercise submit and its successful write remap twice, overwriting the same allocation.
    fn round_trip(device: &wgpu::Device, queue: &wgpu::Queue, ring: &UploadRing, first: wgpu::Buffer) {
        let mut source = first.clone();
        for value in [0x35, 0xca] {
            write(&source, value);
            let dst = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("terrain upload readback"),
                size: SIZE,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut enc = device.create_command_encoder(&Default::default());
            enc.copy_buffer_to_buffer(&source, 0, &dst, 0, SIZE);
            ring.submit(queue, source, enc).expect("valid upload submission");
            let (tx, rx) = mpsc::channel();
            dst.slice(..).map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_secs(10)),
                })
                .expect("bounded readback poll");
            rx.try_recv().expect("read callback missing").expect("read map failed");
            assert_eq!(&dst.slice(..).get_mapped_range().unwrap()[..], &[value; SIZE as usize]);
            dst.unmap();
            assert_eq!(*ring.created.lock().unwrap(), 1);
            assert_eq!(ring.free.lock().unwrap().len(), 1);
            source = ring.try_take(|| panic!("expected reuse")).unwrap().expect("write remap missing");
            assert_eq!(source, first);
            assert!(ring.free.lock().unwrap().is_empty());
            eprintln!("upload control verified {SIZE} bytes of {value:#04x} and reused source");
        }
        write(&source, 0x7e);
        source.unmap();
    }

    #[test]
    #[ignore = "requires a discrete Windows DX12 GPU under gpu_run"]
    fn refused_write_maps_allow_a_fresh_writable_chunk() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = crate::block(instance.enumerate_adapters(wgpu::Backends::DX12))
            .into_iter()
            .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
            .expect("discrete DX12 adapter");
        eprintln!("upload control adapter {:?}", adapter.get_info());
        let (device, queue) = crate::block(adapter.request_device(&Default::default())).unwrap();
        let faults = Arc::new(Mutex::new(Vec::new()));
        let errors = faults.clone();
        device.on_uncaptured_error(Arc::new(move |e| errors.lock().unwrap().push(e.to_string())));
        let lost = faults.clone();
        device.set_device_lost_callback(move |reason, message| {
            lost.lock().unwrap().push(format!("{reason:?} {message}"));
        });

        assert_eq!(UPLOAD_CHUNKS, 3);
        let ring = UploadRing::default();
        let held: Vec<_> = (0..UPLOAD_CHUNKS)
            .map(|_| ring.try_take(|| chunk(&device)).unwrap().unwrap())
            .collect();
        assert_eq!(*ring.created.lock().unwrap(), UPLOAD_CHUNKS);
        assert!(ring.try_take(|| panic!("over capacity")).unwrap().is_none());
        for (i, buffer) in held.iter().enumerate() {
            write(buffer, i as u8);
            // Intentionally skip unmap and submit. The public wrapper refuses inline.
            let finish = ring.remapped(buffer.clone());
            let (tx, rx) = mpsc::channel();
            buffer.slice(..).map_async(wgpu::MapMode::Write, move |result| {
                let refused = result.is_err();
                finish(result);
                let _ = tx.send(refused);
            });
            assert!(rx.try_recv().expect("expected synchronous callback"));
            assert!(ring.free.lock().unwrap().is_empty());
            eprintln!("refusal {i} free=0 created={}", *ring.created.lock().unwrap());
            buffer.unmap();
        }
        let charged = *ring.created.lock().unwrap();
        let fourth = ring.try_take(|| chunk(&device)).unwrap();
        eprintln!("after refusals charged={charged} fourth={}", fourth.is_some());

        // Run even when the exhausted ring returned None.
        let control = UploadRing::default();
        let good = control.try_take(|| chunk(&device)).unwrap().unwrap();
        round_trip(&device, &queue, &control, good);
        let observed = faults.lock().unwrap().clone();
        assert!(observed.is_empty(), "{observed:?}");
        let fresh = fourth.expect("three delivered refusals stranded the fourth checkout");
        assert_eq!(charged, 0);
        assert!(!held.contains(&fresh));
        round_trip(&device, &queue, &ring, fresh);
        let observed = faults.lock().unwrap().clone();
        assert!(observed.is_empty(), "{observed:?}");
    }
}

/// Keep a finished window's resource set for reuse only while
/// `others` further calls are inside the compute (parsing, waiting for a slot or dispatching).
/// Otherwise the set and the pool are released: one set is about 0.95 GiB of device memory
/// (upload 0.43, packet arrays 0.42, readbacks 0.10 GiB; tagfg-1 MEMSTAT, 1.30 GiB reserved at exit
/// with no window left to compute). `release` false = the 928 rule (always pooled). With the
/// up upload ring the upload is not in the set (the ring keeps its fixed chunks).
fn pool_reuse(others: usize, release: bool) -> bool {
    !release || others > 0
}
/// `D2R_TC_IDLE_RELEASE=0` keeps the 928 pool between bursts (A/B); ON by default.
fn idle_release() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_TC_IDLE_RELEASE").map_or(true, |v| v != "0");
        println!(
            "tcidle: terrain compute resource sets {} (D2R_TC_IDLE_RELEASE=0 keeps them)",
            if on { "freed when no further window is on its way" } else { "kept between bursts (928 rule)" }
        );
        on
    })
}

/// The separate
/// terrain compute device suballocates from 16 MiB blocks instead of wgpu's Performance blocks.
/// gpu-allocator keeps the last empty block of each memory type, so with the Performance
/// default an idle compute device held 0.31 GiB reserved for 0.05 GiB allocated (hold12 4K,
/// 256 MiB device + 64 MiB upload block); with 16 MiB blocks the idle remainder is one small
/// block per type, and resources above 16 MiB get their own heap, freed with them.
/// `D2R_TC_BLOCK_MIB=<n>` sets the block size, `D2R_TC_BLOCK_MIB=0` = the former Performance hints.
fn compute_memory_hints() -> wgpu::MemoryHints {
    let mib: u64 = std::env::var("D2R_TC_BLOCK_MIB").ok().and_then(|v| v.parse().ok()).unwrap_or(16);
    println!(
        "cblock: terrain compute device memory blocks {} (D2R_TC_BLOCK_MIB=0 = wgpu Performance)",
        if mib == 0 { "wgpu Performance (former)".to_string() } else { format!("{mib} MiB") }
    );
    if mib == 0 {
        wgpu::MemoryHints::Performance
    } else {
        wgpu::MemoryHints::Manual { suballocated_device_memory_block_size: (mib << 20)..(mib << 20) }
    }
}

/// Reusable per-window resources of one device (928).
#[derive(Default)]
struct Reuse {
    /// Packet arrays: ((format, width, height, layers, mips), texture, D2Array view).
    #[allow(clippy::type_complexity)]
    textures: Vec<((wgpu::TextureFormat, u32, u32, u32, u32), wgpu::Texture, wgpu::TextureView)>,
    /// Upload buffer, mapped for writing while pooled (`D2R_TC_UPLOAD_RING=0` only).
    staging: Option<wgpu::Buffer>,
    constants: Option<(wgpu::Buffer, wgpu::Buffer)>,
    /// (dims, readback buffers).
    readbacks: Option<([(u32, u32); 4], Vec<wgpu::Buffer>)>,
}

/// Device, lifted program and pipeline for the original terrain cache CS. Up to
/// [`inflight_limit`] calls run concurrently.
pub struct TerrainCacheGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    layouts: [wgpu::BindGroupLayout; 3],
    samplers: Vec<wgpu::Sampler>,
    errors: Arc<Mutex<Vec<String>>>,
    /// Set by the device-lost callback of an own device.
    lost: Arc<std::sync::atomic::AtomicBool>,
    /// A device shared with the scene (no uncaptured-error handler of ours); each
    /// call captures its own errors in thread-local error scopes instead.
    scoped: bool,
    /// Keep the outputs on the device ([`ResidentRing`]); only on a scene device.
    pub resident: bool,
    slots: (Mutex<usize>, std::sync::Condvar),
    /// Resources of finished windows for reuse (928; at most one set per in-flight slot).
    reuse: Mutex<Vec<Reuse>>,
    /// loadperf Report 88: singleflight shared biome base texture arrays (`t10..t13, t34`)
    /// keyed by `BasePacket::base_id`, uploaded once per biome instead of per window.
    #[allow(clippy::type_complexity)]
    base_cache: Mutex<Option<(u64, Arc<std::sync::OnceLock<Result<Vec<(u32, Arc<(wgpu::Texture, wgpu::TextureView)>)>>>>)>>,
    /// The packet upload chunks of this device ([`upload_ring_on`]).
    ring: UploadRing,
    /// Calls inside [`Self::compute_unhashed`] now (packet parse, slot wait, dispatch).
    callers: std::sync::atomic::AtomicUsize,
    /// One zero texel, the stand-in for SRV slots the reference host leaves null.
    null_view: wgpu::TextureView,
    pub inflight: usize,
    pub compiler: Compiler,
    /// UAV / output texel form.
    pub format: RingFormat,
    /// SHA-256 of the lift payload where it is known without hashing at run time: read from the
    /// prepared DXIL entry (R1 hit) or computed while that entry is built (miss with the store on).
    /// `None` on the hal route and on a passthrough miss that stores nothing (no hashing of data at
    /// load or run time, user decision 2026-12-09).
    pub payload_sha256: Option<String>,
    /// The lift; `None` when the passthrough DXIL came from the prepared store (R1, no lift).
    pub prepared: Option<PreparedShader>,
    /// Adapter, driver, compiler and timing facts for receipts and labels.
    pub info: Value,
}

impl TerrainCacheGpu {
    /// Device for the producer's ring format [`RING_FORMAT`].
    pub fn new(repo: &Path, compiler: Compiler) -> Result<Self> {
        Self::new_for(repo, compiler, RING_FORMAT)
    }
    /// Device whose UAVs and outputs have ring format `format`.
    pub fn new_for(repo: &Path, compiler: Compiler, format: RingFormat) -> Result<Self> {
        let desc = compiler.instance_descriptor()?;
        #[cfg(not(windows))]
        let compiler_desc = compiler.variant();
        #[cfg(windows)]
        let compiler_desc = format!("{:?} flags {:?}", desc.backend_options.dx12.shader_compiler, desc.flags);
        let instance = wgpu::Instance::new(desc);
        #[cfg(not(windows))]
        let adapter = crate::block(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        })).map_err(|e| format!("{} terrain adapter: {e}", if cfg!(target_vendor = "apple") { "Metal" } else { "Vulkan" }))?;
        #[cfg(windows)]
        let adapter = crate::block(instance.enumerate_adapters(wgpu::Backends::DX12))
            .into_iter()
            .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
            .ok_or("discrete DX12 adapter absent")?;
        // WebGPU defaults cover 4 storage textures, 256 array layers, 2304^2 textures and 64-invocation
        // groups; the compiler target is built from these requested limits.
        let limits = cache_limits();
        if !limits.check_limits(&adapter.limits()) {
            return Err("default limits unavailable on adapter".into());
        }
        let required_features = match compiler {
            Compiler::SdkDxcOdPassthrough => wgpu::Features::PASSTHROUGH_SHADERS,
            _ => wgpu::Features::empty(),
        } | wgpu::Features::TEXTURE_COMPRESSION_BC; // terrain_packet: the game's terrain arrays are BC3/BC4 (stored blocks of the files)
        if !adapter.features().contains(required_features) {
            return Err(format!("adapter lacks {required_features:?}"));
        }
        let (device, queue) = crate::block(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("endless terrain cache"),
            required_features,
            required_limits: limits.clone(),
            memory_hints: compute_memory_hints(),
            ..Default::default()
        }))
        .map_err(|e| format!("request_device: {e}"))?;
        let errors = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = errors.clone();
        device.on_uncaptured_error(Arc::new(move |e| sink.lock().unwrap().push(e.to_string())));
        let lost = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = lost.clone();
        device.set_device_lost_callback(move |_, _| flag.store(true, std::sync::atomic::Ordering::Release));
        let compiler_desc = json!(compiler_desc);
        Self::from_device(repo, device, queue, adapter.get_info(), compiler, format, &limits, None, errors, compiler_desc).map(|gpu| Self { lost, ..gpu })
    }

    /// The producer on an existing device and queue (the scene device), with the
    /// module from `module` (the owner's allow-listed passthrough create): the terrain CS is
    /// compiled as on the compute device ([`crate::terrain_dxil`], `-Od`) at
    /// `shader_model` = (6, minor), the owner's min(device, DXC) model, and `module(label,
    /// entry, dxil)` creates it. The device must offer [`cache_limits`]. Errors are captured in
    /// error scopes per call (the scene keeps its own uncaptured-error handler). Any failure is
    /// an `Err`; the caller then stays on the own-device route.
    #[cfg(windows)]
    pub fn on_device(repo: &Path, device: wgpu::Device, queue: wgpu::Queue, adapter: wgpu::AdapterInfo, format: RingFormat, shader_model: (u32, u32), module: ModuleFn<'_>) -> Result<Self> {
        let limits = cache_limits();
        if !limits.check_limits(&device.limits()) {
            return Err("scene device limits below the terrain cache limits".into());
        }
        if shader_model.0 != 6 {
            return Err(format!("shader model {}.{}: expected 6.x", shader_model.0, shader_model.1));
        }
        let sm = crate::terrain_dxil::dxc_shader_model(1, shader_model.1);
        Self::from_device(repo, device, queue, adapter, Compiler::SdkDxcOdPassthrough, format, &limits, Some((sm, module)), Arc::new(Mutex::new(Vec::new())), json!("scene-device-passthrough"))
    }

    #[allow(clippy::too_many_arguments)]
    fn from_device(
        repo: &Path,
        device: wgpu::Device,
        queue: wgpu::Queue,
        i: wgpu::AdapterInfo,
        compiler: Compiler,
        format: RingFormat,
        limits: &wgpu::Limits,
        owner: Option<(naga::back::hlsl::ShaderModel, ModuleFn<'_>)>,
        errors: Arc<Mutex<Vec<String>>>,
        compiler_desc: Value,
    ) -> Result<Self> {
        let scoped = owner.is_some();
        let limits = limits.clone();
        let t = Instant::now();
        let (owner_model, module) = match owner {
            Some((sm, m)) => (Some(sm), Some(m)),
            None => (None, None),
        };
        let (prepared, payload_sha256, pass) = program(repo, &device, &i, compiler, format, &limits, owner_model)?;
        let prepare_ms = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        let scope = scoped.then(|| ErrorScopes::push(&device));
        let (pipeline, layouts, samplers, dxil) = build_pipeline(&device, prepared.as_ref(), pass, format, compiler, module)?;
        if let Some(scope) = scope {
            errors.lock().unwrap().extend(scope.pop());
        }
        device
            .poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(600)) })
            .map_err(|e| format!("pipeline poll: {e:?}"))?;
        let pipeline_ms = t.elapsed().as_secs_f64() * 1e3;
        let pipeline_errors = errors.lock().unwrap().clone();
        if !pipeline_errors.is_empty() {
            return Err(format!("pipeline creation errors: {pipeline_errors:?}"));
        }
        let info = json!({"variant":compiler.variant(),"scene_device":scoped,"ring_format":format!("{format:?}"),"compiler":compiler_desc,"passthrough_dxil":dxil,"adapter":i.name,"driver":i.driver,"driver_info":i.driver_info,
            "backend":format!("{:?}",i.backend),"payload_sha256":payload_sha256,"prepare_ms":prepare_ms,"pipeline_ms":pipeline_ms});
        let inflight = inflight_limit();
        let scope = scoped.then(|| ErrorScopes::push(&device));
        let null = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tc null srv"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &null, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &[0u8; 4],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let null_view = null.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        if let Some(scope) = scope {
            let e = scope.pop();
            if !e.is_empty() {
                return Err(format!("null SRV errors: {e:?}"));
            }
        }
        Ok(Self { device, queue, pipeline, layouts, samplers, errors, lost: Default::default(), scoped, resident: false, slots: (Mutex::new(0), std::sync::Condvar::new()), reuse: Mutex::new(Vec::new()), base_cache: Mutex::new(None), ring: UploadRing::default(), callers: Default::default(), null_view, inflight, compiler, format, payload_sha256, prepared, info })
    }

    /// False once the device is lost, reported an error or a call panicked.
    fn healthy(&self) -> bool {
        self.device.poll(wgpu::PollType::Poll).is_ok()
            && !self.lost.load(std::sync::atomic::Ordering::Acquire)
            && self.errors.lock().is_ok_and(|e| e.is_empty())
            && !self.slots.0.is_poisoned()
            && !self.reuse.is_poisoned()
            && !self.base_cache.is_poisoned()
    }

    /// Validation errors reported by the device so far.
    pub fn errors(&self) -> Vec<String> {
        self.errors.lock().unwrap().clone()
    }

    /// Run the 324 tile dispatches of one BMTC1101 ring packet and read back u4..u7.
    pub fn compute_files(&self, packet: &[u8]) -> Result<ComputeRun> {
        let mut run = self.compute_unhashed(packet)?;
        run.packet_sha256 = sha(packet);
        Ok(run)
    }
    /// [`Self::compute_files`] without hashing the packet (the producer hashes it already).
    pub fn compute_unhashed(&self, packet: &[u8]) -> Result<ComputeRun> {
        self.compute_unhashed_named(packet, None)
    }
    /// [`Self::compute_unhashed`]; `named` = the packet SHA-256 (hex) naming a resident ring.
    fn compute_unhashed_named(&self, packet: &[u8], named: Option<&str>) -> Result<ComputeRun> {
        let named = named.map(str::to_owned);
        struct Slot<'a>(&'a (Mutex<usize>, std::sync::Condvar));
        impl Drop for Slot<'_> {
            fn drop(&mut self) {
                if let Ok(mut n) = self.0.0.lock() {
                    *n -= 1;
                }
                self.0.1.notify_one();
            }
        }
        struct Caller<'a>(&'a std::sync::atomic::AtomicUsize);
        impl Drop for Caller<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        self.callers.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let _caller = Caller(&self.callers);
        let t0 = Instant::now();
        let packet_sha256 = String::new();
        let input = d2r_map::inputs::composite(&mut std::io::Cursor::new(packet)).map_err(|e| format!("BMTC1101: {e}"))?;
        // The in-flight slot bounds the windows holding device memory (packet arrays, UAVs,
        // readbacks); packet parsing above runs without it (scheduling only).
        let tw = Instant::now();
        let _slot = {
            let mut n = self.slots.0.lock().map_err(|_| "terrain compute lock poisoned")?;
            while *n >= self.inflight.max(LOADING_INFLIGHT.load(std::sync::atomic::Ordering::SeqCst)) {
                n = self.slots.1.wait(n).map_err(|_| "terrain compute lock poisoned")?;
            }
            *n += 1;
            Slot(&self.slots)
        };
        let wait_ms = tw.elapsed().as_secs_f64() * 1e3;
        let errors_before = self.errors.lock().unwrap().len();
        let (d, q) = (&self.device, &self.queue);
        // Shared device: this call's errors only (thread-local scopes; dropped scopes pop).
        let scope = self.scoped.then(|| ErrorScopes::push(d));
        // 928: resources of an earlier window on this device are reused when their shapes
        // match (packet arrays, readbacks, constant buffers, the persistently mapped
        // upload buffer); every byte the dispatches read is rewritten for this window (array
        // subresources from the packet, constants; UAVs are fresh per window as before),
        // so reuse changes allocation only, never the dispatch sequence or its inputs.
        let mut r = self.reuse.lock().map_err(|_| "terrain compute reuse poisoned")?.pop().unwrap_or_default();
        // Upload layout: each subresource at a 512-B aligned offset with 256-B aligned rows.
        let mut layout = vec![];
        let mut upload = 0u64;
        for t in &input.textures {
            // Every subresource is rewritten, so a reused array holds no earlier window's texels.
            if t.subresources.len() != (t.layers * t.mips) as usize {
                return Err("packet array without all subresources".into());
            }
            for (k, s) in t.subresources.iter().enumerate() {
                let mip = k as u32 % t.mips;
                let (mw, mh) = ((t.width >> mip).max(1), (t.height >> mip).max(1));
                let (row, rows) = texel_rows(t.format, mw, mh)?;
                if s.bytes != row * u64::from(rows) {
                    return Err("packet subresource size".into());
                }
                let pitch = row.next_multiple_of(256);
                upload = upload.next_multiple_of(512);
                layout.push((upload, pitch));
                upload += pitch * u64::from(rows);
            }
        }
        if upload_ring_on() {
            r.staging = None;
        } else if r.staging.as_ref().is_none_or(|b| b.size() < upload) {
            r.staging = Some(d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tc upload"),
                size: upload.max(512),
                usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: true,
            }));
        }
        let staging = r.staging.clone();
        if let Some(staging) = &staging {
            let mut m = staging.slice(..).get_mapped_range_mut().map_err(|e| format!("upload map: {e:?}"))?;
            let mut li = 0;
            for t in &input.textures {
                for (k, s) in t.subresources.iter().enumerate() {
                    let mip = k as u32 % t.mips;
                    let (row, rows) = texel_rows(t.format, (t.width >> mip).max(1), (t.height >> mip).max(1))?;
                    let (row, rows) = (row as usize, rows as usize);
                    let (off, pitch) = layout[li];
                    li += 1;
                    let bytes = packet.get(s.offset as usize..(s.offset + s.bytes) as usize).ok_or("packet subresource range")?;
                    for y in 0..rows {
                        let o = off as usize + y * pitch as usize;
                        m.slice(o..o + row).copy_from_slice(&bytes[y * row..(y + 1) * row]);
                    }
                }
            }
            drop(m);
            staging.unmap();
        }
        let mut enc = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("tc") });
        let mut views = std::collections::BTreeMap::new();
        let mut li = 0;
        // (chunk, its copy encoder, bytes used) being filled; submitted when full and at
        // the end, before the window's own submission.
        let mut chunk: Option<(wgpu::Buffer, wgpu::CommandEncoder, u64)> = None;
        r.textures.truncate(input.textures.len());
        for (ti, t) in input.textures.iter().enumerate() {
            let format = match t.format {
                d2r_map::inputs::Format::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
                d2r_map::inputs::Format::Rgba8Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
                // The game's views use the resource format (RE terrain_packet): t10 sRGB.
                d2r_map::inputs::Format::Bc3Unorm => wgpu::TextureFormat::Bc3RgbaUnorm,
                d2r_map::inputs::Format::Bc3Srgb => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
                d2r_map::inputs::Format::Bc4Unorm => wgpu::TextureFormat::Bc4RUnorm,
                f => return Err(format!("packet texture format {f:?}")),
            };
            if format.is_compressed() && !d.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC) {
                return Err(format!("packet texture t{} is {format:?}: the device lacks TEXTURE_COMPRESSION_BC", t.slot));
            }
            let shape = (format, t.width, t.height, t.layers, t.mips);
            if r.textures.get(ti).is_none_or(|e| e.0 != shape) {
                let tex = d.create_texture(&wgpu::TextureDescriptor {
                    label: Some("tc packet array"),
                    size: wgpu::Extent3d { width: t.width, height: t.height, depth_or_array_layers: t.layers },
                    mip_level_count: t.mips,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                });
                let view = tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
                let e = (shape, tex, view);
                if ti < r.textures.len() {
                    r.textures[ti] = e;
                } else {
                    r.textures.push(e);
                }
            }
            let tex = &r.textures[ti].1;
            for k in 0..t.subresources.len() {
                let (layer, mip) = (k as u32 / t.mips, k as u32 % t.mips);
                let (mw, mh) = ((t.width >> mip).max(1), (t.height >> mip).max(1));
                let (_, rows) = texel_rows(t.format, mw, mh)?;
                // BC copies cover whole 4x4 blocks: levels below 4x4 (down to 1x1) copy their physical size.
                let bc = !matches!(t.format, d2r_map::inputs::Format::Rgba8Unorm | d2r_map::inputs::Format::Rgba8Srgb);
                let (ew, eh) = if bc { (mw.next_multiple_of(4), mh.next_multiple_of(4)) } else { (mw, mh) };
                let (off, pitch) = layout[li];
                li += 1;
                let Some(staging) = &staging else {
                    // Whole rows of this subresource through the upload ring.
                    let s = &t.subresources[k];
                    let bytes = packet.get(s.offset as usize..(s.offset + s.bytes) as usize).ok_or("packet subresource range")?;
                    // terrain_packet: `row` bytes per copy row, `rows_all` copy rows (texel rows for RGBA8,
                    // 4x4 block rows for BC; `bh` texels per copy row).
                    let (row, rows_all) = texel_rows(t.format, mw, mh)?;
                    let (row, bh) = (row as usize, if bc { 4 } else { 1 });
                    if pitch > UPLOAD_CHUNK_BYTES {
                        return Err(format!("packet row of {pitch} B exceeds an upload chunk"));
                    }
                    let mut y = 0u32;
                    while y < rows_all {
                        if chunk.as_ref().is_some_and(|c| c.2 + pitch > UPLOAD_CHUNK_BYTES) {
                            let (b, e, _) = chunk.take().ok_or("upload chunk")?;
                            self.ring.submit(q, b, e)?;
                        }
                        if chunk.is_none() {
                            chunk = Some((self.ring.take(d)?, d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("tc upload chunk") }), 0));
                        }
                        let c = chunk.as_mut().ok_or("upload chunk")?;
                        let rows = (((UPLOAD_CHUNK_BYTES - c.2) / pitch) as u32).min(rows_all - y);
                        {
                            let mut m = c.0.slice(c.2..c.2 + pitch * u64::from(rows)).get_mapped_range_mut().map_err(|e| format!("upload map: {e:?}"))?;
                            for j in 0..rows as usize {
                                let src = (y as usize + j) * row;
                                m.slice(j * pitch as usize..j * pitch as usize + row).copy_from_slice(&bytes[src..src + row]);
                            }
                        }
                        c.1.copy_buffer_to_texture(
                            wgpu::TexelCopyBufferInfo { buffer: &c.0, layout: wgpu::TexelCopyBufferLayout { offset: c.2, bytes_per_row: Some(pitch as u32), rows_per_image: Some(rows) } },
                            wgpu::TexelCopyTextureInfo { texture: tex, mip_level: mip, origin: wgpu::Origin3d { x: 0, y: y * bh, z: layer }, aspect: wgpu::TextureAspect::All },
                            // BC: whole blocks, the last piece up to the level's physical (4-rounded) size.
                            wgpu::Extent3d { width: ew, height: if y + rows == rows_all { eh - y * bh } else { rows * bh }, depth_or_array_layers: 1 },
                        );
                        c.2 = (c.2 + pitch * u64::from(rows)).next_multiple_of(512);
                        y += rows;
                    }
                    continue;
                };
                enc.copy_buffer_to_texture(
                    wgpu::TexelCopyBufferInfo { buffer: staging, layout: wgpu::TexelCopyBufferLayout { offset: off, bytes_per_row: Some(pitch as u32), rows_per_image: Some(rows) } },
                    wgpu::TexelCopyTextureInfo { texture: tex, mip_level: mip, origin: wgpu::Origin3d { x: 0, y: 0, z: layer }, aspect: wgpu::TextureAspect::All },
                    wgpu::Extent3d { width: ew, height: eh, depth_or_array_layers: 1 },
                );
            }
            if views.insert(t.slot, r.textures[ti].2.clone()).is_some() {
                return Err(format!("packet slot {} twice", t.slot));
            }
        }
        if let Some((b, e, _)) = chunk.take() {
            self.ring.submit(q, b, e)?;
        }
        let extra: Vec<u32> = views.keys().copied().filter(|s| !SRV_SLOTS.contains(s)).collect();
        if !extra.is_empty() {
            return Err(format!("packet slots {extra:?} not declared by the original CS"));
        }
        // Null SRV stand-in (one zero texel, created with the device) for declared slots
        // the reference host leaves null.
        let null_view = &self.null_view;
        let null_srv_slots: Vec<u32> = SRV_SLOTS.iter().copied().filter(|s| !views.contains_key(s)).collect();
        // Constants: CB4 in a 768-B buffer (host size), CB7 records at 512-B strides (rest zero).
        if input.cb4.len() != 672 || input.tiles.is_empty() || input.tiles.len() > 324 {
            return Err(format!("packet constants: cb4 {} B, {} tiles", input.cb4.len(), input.tiles.len()));
        }
        let mut cb4 = vec![0u8; 768];
        cb4[..672].copy_from_slice(&input.cb4);
        let mut cb7 = vec![0u8; input.tiles.len() * CB7_STRIDE as usize];
        for (k, t) in input.tiles.iter().enumerate() {
            cb7[k * CB7_STRIDE as usize..k * CB7_STRIDE as usize + 400].copy_from_slice(t);
        }
        let buf = |label, size: u64| {
            d.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
        };
        // CB7 sized for the 324-tile maximum; dispatch k reads only record k (< tiles).
        let (b4, b7) = r.constants.get_or_insert_with(|| (buf("tc cb4", 768), buf("tc cb7", 324 * CB7_STRIDE))).clone();
        q.write_buffer(&b4, 0, &cb4);
        q.write_buffer(&b7, 0, &cb7);
        let tile = tile_texels_of(input.tiles.iter().map(|t| &t[..]))?;
        let dim = tile * 18;
        if input.width != input.height || (input.width != dim && input.width != d2r_map::generation::terrain_cache::RING_DIMENSION) {
            return Err(format!("ring header {}x{} against {tile} texels per tile", input.width, input.height));
        }
        let dims = [(dim, dim), (dim, dim), (dim / 2, dim / 2), (dim / 2, dim / 2)];
        let texel = self.format.texel_bytes() as u32;
        // UAVs are created per window (fresh, zero-initialised by wgpu exactly as before);
        // readback buffers are reused (every byte is overwritten by the copy).
        // Resident outputs are two 2-mip textures written through mip views.
        let resident: Option<[wgpu::Texture; 2]> = self.resident.then(|| {
            ["b3 ring t35", "b3 ring t36"].map(|label| {
                d.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: dims[0].0, height: dims[0].1, depth_or_array_layers: 1 },
                    mip_level_count: 2,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: uav_format(self.format),
                    // mixed: COPY_DST takes another biome's tile regions (`copy_ring_tiles`).
                    usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                })
            })
        });
        if resident.is_some() && (dims[2].0 * 2 != dims[0].0 || dims[2].1 * 2 != dims[0].1) {
            return Err("resident ring: u6/u7 are not mip 1 of u4/u5".into());
        }
        let outputs: Vec<wgpu::Texture> = if resident.is_some() { vec![] } else { dims
            .iter()
            .map(|&(w, h)| {
                d.create_texture(&wgpu::TextureDescriptor {
                    label: Some("tc uav"),
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: uav_format(self.format),
                    usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                })
            })
            .collect() };
        let out_views: Vec<_> = match &resident {
            // u4, u5, u6, u7 = t35 mip 0, t36 mip 0, t35 mip 1, t36 mip 1.
            Some([t35, t36]) => [(t35, 0), (t36, 0), (t35, 1), (t36, 1)]
                .map(|(t, mip)| t.create_view(&wgpu::TextureViewDescriptor { base_mip_level: mip, mip_level_count: Some(1), ..Default::default() }))
                .to_vec(),
            None => outputs.iter().map(|t| t.create_view(&Default::default())).collect(),
        };
        if resident.is_none() && r.readbacks.as_ref().is_none_or(|o| o.0 != dims) {
            let readbacks: Vec<wgpu::Buffer> = dims
                .iter()
                .map(|&(w, h)| {
                    d.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("tc readback"),
                        size: u64::from(padded_row(w * texel)) * h as u64,
                        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                })
                .collect();
            r.readbacks = Some((dims, readbacks));
        }
        let readbacks = if resident.is_some() { vec![] } else { r.readbacks.as_ref().map(|o| o.1.clone()).ok_or("readbacks")? };
        // Map callbacks to wait for: the readbacks and the upload buffer.
        let maps_expected = readbacks.len() + usize::from(staging.is_some());
        let g0 = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tc cb"),
            layout: &self.layouts[0],
            entries: &[
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &b4, offset: 0, size: std::num::NonZeroU64::new(672) }) },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &b7, offset: 0, size: std::num::NonZeroU64::new(400) }) },
            ],
        });
        let mut e1: Vec<wgpu::BindGroupEntry> = SAMPLERS
            .iter()
            .zip(&self.samplers)
            .map(|((s, _), smp)| wgpu::BindGroupEntry { binding: 64 + s, resource: wgpu::BindingResource::Sampler(smp) })
            .collect();
        for t in SRV_SLOTS {
            e1.push(wgpu::BindGroupEntry { binding: t, resource: wgpu::BindingResource::TextureView(views.get(&t).unwrap_or(null_view)) });
        }
        let g1 = d.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("tc srv"), layout: &self.layouts[1], entries: &e1 });
        let e2: Vec<_> = out_views
            .iter()
            .enumerate()
            .map(|(i, v)| wgpu::BindGroupEntry { binding: 4 + i as u32, resource: wgpu::BindingResource::TextureView(v) })
            .collect();
        let g2 = d.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("tc uav"), layout: &self.layouts[2], entries: &e2 });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("tc tiles"), timestamp_writes: None });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(1, &g1, &[]);
            pass.set_bind_group(2, &g2, &[]);
            for k in 0..input.tiles.len() as u32 {
                pass.set_bind_group(0, &g0, &[k * CB7_STRIDE as u32]);
                pass.dispatch_workgroups(tile / 8, tile / 8, 1);
            }
        }
        for (i, (t, b)) in outputs.iter().zip(&readbacks).enumerate() {
            let (w, h) = dims[i];
            enc.copy_texture_to_buffer(
                t.as_image_copy(),
                wgpu::TexelCopyBufferInfo { buffer: b, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded_row(w * texel)), rows_per_image: Some(h) } },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
        }
        let prepare_ms = t0.elapsed().as_secs_f64() * 1e3;
        let t1 = Instant::now();
        let submission = q.submit([enc.finish()]);
        if let Some(scope) = scope {
            self.errors.lock().unwrap().extend(scope.pop());
        }
        let submission = submission.ok_or_else(|| format!("terrain compute submission failed; device errors {:?}", &self.errors.lock().unwrap()[errors_before..]))?;
        let mapped = Arc::new(Mutex::new(Vec::<std::result::Result<(), String>>::new()));
        for (b, mode) in readbacks.iter().map(|b| (b, wgpu::MapMode::Read)).chain(staging.iter().map(|b| (b, wgpu::MapMode::Write))) {
            let m = mapped.clone();
            b.slice(..).map_async(mode, move |r| m.lock().unwrap().push(r.map_err(|e| e.to_string())));
        }
        // Wait for this window's submission; another thread may have polled the map
        // callbacks already, so poll until all five are in (four readbacks and the upload
        // buffer, mapped again for the next window).
        let end = Instant::now() + std::time::Duration::from_secs(120);
        d.poll(wgpu::PollType::Wait { submission_index: Some(submission), timeout: Some(std::time::Duration::from_secs(120)) })
            .map_err(|e| format!("terrain compute poll: {e:?}; device errors {:?}", self.errors.lock().map(|v| v[errors_before..].to_vec()).unwrap_or_default()))?;
        while mapped.lock().unwrap().len() < maps_expected {
            if Instant::now() > end {
                return Err("terrain compute readback map timeout".into());
            }
            d.poll(wgpu::PollType::Poll).map_err(|e| format!("terrain compute poll: {e:?}"))?;
            std::thread::yield_now();
        }
        let submit_to_readback_ms = t1.elapsed().as_secs_f64() * 1e3;
        let maps = mapped.lock().unwrap().clone();
        if maps.len() != maps_expected || maps.iter().any(|r| r.is_err()) {
            return Err(format!("readback map: {maps:?}"));
        }
        let new_errors: Vec<String> = self.errors.lock().unwrap()[errors_before..].to_vec();
        if !new_errors.is_empty() {
            return Err(format!("device validation errors: {new_errors:?}"));
        }
        let t2 = Instant::now();
        // Outputs go straight into (pooled) shared allocations: magic header + texels.
        let mut files: [Arc<[u8]>; 4] = Default::default();
        for (i, b) in readbacks.iter().enumerate() {
            let (wd, ht) = dims[i];
            let range = b.slice(..).get_mapped_range().map_err(|e| format!("readback map: {e:?}"))?;
            let (row, pitch) = ((wd * texel) as usize, padded_row(wd * texel) as usize);
            let mut file = d2r_map::generation::buffers::take_arc(16 + row * ht as usize);
            let f = Arc::get_mut(&mut file).ok_or("pooled output not unique")?;
            f[..8].copy_from_slice(self.format.magic());
            f[8..12].copy_from_slice(&wd.to_le_bytes());
            f[12..16].copy_from_slice(&ht.to_le_bytes());
            unpad_rows(&mut f[16..], &range[..], row, pitch);
            drop(range);
            b.unmap();
            files[i] = file;
        }
        drop(views);
        if let Ok(mut pool) = self.reuse.lock() {
            // The set is pooled only while another window is on its way to this
            // device; the last window of a burst frees it (and any pooled set), so the device
            // memory is not held between bursts.
            let others = self.callers.load(std::sync::atomic::Ordering::SeqCst).saturating_sub(1);
            if pool_reuse(others, idle_release()) {
                pool.push(r);
            } else {
                pool.clear();
                drop(r);
            }
        }
        let resident = match resident {
            Some([t35, t36]) => {
                for (i, &(wd, ht)) in dims.iter().enumerate() {
                    let mut h = [0u8; 16];
                    h[..8].copy_from_slice(self.format.magic());
                    h[8..12].copy_from_slice(&wd.to_le_bytes());
                    h[12..16].copy_from_slice(&ht.to_le_bytes());
                    files[i] = h.to_vec().into();
                }
                let (id, ids) = match &named {
                    Some(sha) => resident_ids(sha, self.format),
                    None => (format!("b3ring-{}", RESIDENT_NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)), [[0; 32]; 2]),
                };
                let ring = Arc::new(ResidentRing { id, format: self.format, t35, t36, ids });
                register_resident(ring.clone())?;
                Some(ring)
            }
            None => None,
        };
        let copy_ms = t2.elapsed().as_secs_f64() * 1e3;
        Ok(ComputeRun { files, packet_sha256, null_srv_slots, dispatches: input.tiles.len(), prepare_ms, submit_to_readback_ms, wait_ms, copy_ms, resident })
    }

    /// loadperf Report 88: upload one subresource sequence into `tex` via `self.ring`.
    fn upload_subresources_ring(
        &self,
        tex: &wgpu::Texture,
        format: d2r_map::inputs::Format,
        width: u32,
        height: u32,
        mips: u32,
        subresources: impl Iterator<Item = impl AsRef<[u8]>>,
        chunk: &mut Option<(wgpu::Buffer, wgpu::CommandEncoder, u64)>,
    ) -> Result<()> {
        let bc = !matches!(format, d2r_map::inputs::Format::Rgba8Unorm | d2r_map::inputs::Format::Rgba8Srgb);
        self.upload_rows(tex, bc, &|w, h| texel_rows(format, w, h), width, height, mips, subresources, chunk)
    }

    #[allow(clippy::too_many_arguments)]
    fn upload_rows(
        &self,
        tex: &wgpu::Texture,
        bc: bool,
        rows: &dyn Fn(u32, u32) -> Result<(u64, u32)>,
        width: u32,
        height: u32,
        mips: u32,
        subresources: impl Iterator<Item = impl AsRef<[u8]>>,
        chunk: &mut Option<(wgpu::Buffer, wgpu::CommandEncoder, u64)>,
    ) -> Result<()> {
        let (d, q) = (&self.device, &self.queue);
        let bh = if bc { 4u32 } else { 1u32 };
        for (k, bytes) in subresources.enumerate() {
            let bytes = bytes.as_ref();
            let (layer, mip) = (k as u32 / mips, k as u32 % mips);
            let (mw, mh) = ((width >> mip).max(1), (height >> mip).max(1));
            let (row_u64, rows_all) = rows(mw, mh)?;
            if bytes.len() as u64 != row_u64 * u64::from(rows_all) {
                return Err("packet subresource size".into());
            }
            let pitch = row_u64.next_multiple_of(256);
            if pitch > UPLOAD_CHUNK_BYTES {
                return Err(format!("packet row of {pitch} B exceeds an upload chunk"));
            }
            let (ew, eh) = if bc { (mw.next_multiple_of(4), mh.next_multiple_of(4)) } else { (mw, mh) };
            let row = row_u64 as usize;
            let mut y = 0u32;
            while y < rows_all {
                if chunk.as_ref().is_some_and(|c| c.2 + pitch > UPLOAD_CHUNK_BYTES) {
                    let (b, e, _) = chunk.take().ok_or("upload chunk")?;
                    self.ring.submit(q, b, e)?;
                }
                if chunk.is_none() {
                    *chunk = Some((self.ring.take(d)?, d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("tc upload chunk") }), 0));
                }
                let c = chunk.as_mut().ok_or("upload chunk")?;
                let rows = (((UPLOAD_CHUNK_BYTES - c.2) / pitch) as u32).min(rows_all - y);
                {
                    let mut m = c.0.slice(c.2..c.2 + pitch * u64::from(rows)).get_mapped_range_mut().map_err(|e| format!("upload map: {e:?}"))?;
                    for j in 0..rows as usize {
                        let src = (y as usize + j) * row;
                        m.slice(j * pitch as usize..j * pitch as usize + row).copy_from_slice(&bytes[src..src + row]);
                    }
                }
                c.1.copy_buffer_to_texture(
                    wgpu::TexelCopyBufferInfo { buffer: &c.0, layout: wgpu::TexelCopyBufferLayout { offset: c.2, bytes_per_row: Some(pitch as u32), rows_per_image: Some(rows) } },
                    wgpu::TexelCopyTextureInfo { texture: tex, mip_level: mip, origin: wgpu::Origin3d { x: 0, y: y * bh, z: layer }, aspect: wgpu::TextureAspect::All },
                    wgpu::Extent3d { width: ew, height: if y + rows == rows_all { eh - y * bh } else { rows * bh }, depth_or_array_layers: 1 },
                );
                c.2 = (c.2 + pitch * u64::from(rows)).next_multiple_of(512);
                y += rows;
            }
        }
        Ok(())
    }

    /// loadperf Report 88: singleflight upload/cache of `base.retained()` (`t10..t13, t34`).
    #[allow(clippy::type_complexity)]
    fn get_or_upload_base(
        &self,
        base: &Arc<d2r_map::generation::terrain_cache::BasePacket>,
    ) -> Result<Vec<(u32, Arc<(wgpu::Texture, wgpu::TextureView)>)>> {
        let base_id = base.base_id();
        let cell = {
            let mut g = self.base_cache.lock().map_err(|_| "terrain base cache poisoned")?;
            if let Some((id, existing)) = g.as_ref() {
                if *id == base_id {
                    existing.clone()
                } else {
                    let next = Arc::new(std::sync::OnceLock::new());
                    *g = Some((base_id, next.clone()));
                    next
                }
            } else {
                let next = Arc::new(std::sync::OnceLock::new());
                *g = Some((base_id, next.clone()));
                next
            }
        };
        let res = cell.get_or_init(|| {
            let (d, q) = (&self.device, &self.queue);
            let mut chunk: Option<(wgpu::Buffer, wgpu::CommandEncoder, u64)> = None;
            let mut out = Vec::new();
            for a in base.retained() {
                let (in_fmt, wgpu_fmt) = match a.srgb {
                    0 => (d2r_map::inputs::Format::Rgba8Unorm, wgpu::TextureFormat::Rgba8Unorm),
                    1 => (d2r_map::inputs::Format::Rgba8Srgb, wgpu::TextureFormat::Rgba8UnormSrgb),
                    77 => (d2r_map::inputs::Format::Bc3Unorm, wgpu::TextureFormat::Bc3RgbaUnorm),
                    78 => (d2r_map::inputs::Format::Bc3Srgb, wgpu::TextureFormat::Bc3RgbaUnormSrgb),
                    80 => (d2r_map::inputs::Format::Bc4Unorm, wgpu::TextureFormat::Bc4RUnorm),
                    f => return Err(format!("base packet texture format {f}")),
                };
                if wgpu_fmt.is_compressed() && !d.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC) {
                    return Err(format!("packet texture t{} is {wgpu_fmt:?}: the device lacks TEXTURE_COMPRESSION_BC", a.slot));
                }
                let tex = d.create_texture(&wgpu::TextureDescriptor {
                    label: Some("tc base biome array"),
                    size: wgpu::Extent3d { width: a.width, height: a.height, depth_or_array_layers: a.layers },
                    mip_level_count: a.mips,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu_fmt,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                });
                let arr = base.array_bytes(a);
                let mut at = 24usize;
                let total = (a.layers * a.mips) as usize;
                let mut slices = Vec::with_capacity(total);
                for _ in 0..total {
                    let n = u32::from_le_bytes(arr.get(at..at + 4).ok_or("truncated base subresource")?.try_into().unwrap()) as usize;
                    at += 4;
                    slices.push(arr.get(at..at + n).ok_or("truncated base subresource bytes")?);
                    at += n;
                }
                self.upload_subresources_ring(&tex, in_fmt, a.width, a.height, a.mips, slices.into_iter(), &mut chunk)?;
                let view = tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
                out.push((a.slot, Arc::new((tex, view))));
            }
            if let Some((b, e, _)) = chunk.take() {
                self.ring.submit(q, b, e)?;
            }
            Ok(out)
        });
        match res {
            Ok(v) => Ok(v.clone()),
            Err(e) => {
                if let Ok(mut g) = self.base_cache.lock() {
                    if g.as_ref().is_some_and(|(id, _)| *id == base_id) {
                        *g = None;
                    }
                }
                Err(e.clone())
            }
        }
    }

    /// loadperf Report 88: compute directly from a [`RingPacket`], sharing uploaded biome base
    /// arrays (`t10..t13, t34`) across windows and uploading only the per-window `t32` mask array.
    fn compute_ring_packet(
        &self,
        packet: &d2r_map::generation::terrain_cache::RingPacket,
        named: Option<&str>,
    ) -> Result<ComputeRun> {
        if !upload_ring_on() {
            let mut bytes = Vec::with_capacity(packet.byte_len() as usize);
            packet.write_to(&mut bytes).map_err(|e| e.to_string())?;
            return self.compute_unhashed_named(&bytes, named);
        }
        let named = named.map(str::to_owned);
        struct Slot<'a>(&'a (Mutex<usize>, std::sync::Condvar));
        impl Drop for Slot<'_> {
            fn drop(&mut self) {
                if let Ok(mut n) = self.0.0.lock() {
                    *n -= 1;
                }
                self.0.1.notify_one();
            }
        }
        struct Caller<'a>(&'a std::sync::atomic::AtomicUsize);
        impl Drop for Caller<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        self.callers.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let _caller = Caller(&self.callers);
        let t0 = Instant::now();
        let packet_sha256 = String::new();
        let base_arrays = self.get_or_upload_base(packet.base())?;
        let tw = Instant::now();
        let _slot = {
            let mut n = self.slots.0.lock().map_err(|_| "terrain compute lock poisoned")?;
            while *n >= self.inflight.max(LOADING_INFLIGHT.load(std::sync::atomic::Ordering::SeqCst)) {
                n = self.slots.1.wait(n).map_err(|_| "terrain compute lock poisoned")?;
            }
            *n += 1;
            Slot(&self.slots)
        };
        let wait_ms = tw.elapsed().as_secs_f64() * 1e3;
        let errors_before = self.errors.lock().unwrap().len();
        let (d, q) = (&self.device, &self.queue);
        let scope = self.scoped.then(|| ErrorScopes::push(d));
        let mut r = self.reuse.lock().map_err(|_| "terrain compute reuse poisoned")?.pop().unwrap_or_default();
        r.staging = None;
        let mut views = std::collections::BTreeMap::new();
        for (slot, tv) in &base_arrays {
            if views.insert(*slot, tv.1.clone()).is_some() {
                return Err(format!("packet slot {} twice", slot));
            }
        }
        // Upload ONLY the per-window mask array (`t32`) into `r.textures[0]`.
        let m = &packet.masks;
        let m_layers = m.paths.len() as u32;
        let red = m.red_levels();
        let m_format = if red.is_some() { wgpu::TextureFormat::R8Unorm } else { wgpu::TextureFormat::Rgba8Unorm };
        let m_shape = (m_format, m.width, m.height, m_layers, m.mips);
        r.textures.truncate(1);
        if r.textures.first().is_none_or(|e| e.0 != m_shape) {
            let tex = d.create_texture(&wgpu::TextureDescriptor {
                label: Some("tc mask array"),
                size: wgpu::Extent3d { width: m.width, height: m.height, depth_or_array_layers: m_layers },
                mip_level_count: m.mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: m_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                texture_binding_view_dimension: None,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
            if r.textures.is_empty() {
                r.textures.push((m_shape, tex, view));
            } else {
                r.textures[0] = (m_shape, tex, view);
            }
        }
        let mut chunk: Option<(wgpu::Buffer, wgpu::CommandEncoder, u64)> = None;
        match &red {
            Some(levels) => {
                self.upload_rows(
                    &r.textures[0].1,
                    false,
                    &|w, h| Ok((u64::from(w), h)),
                    m.width,
                    m.height,
                    m.mips,
                    levels.iter(),
                    &mut chunk,
                )?;
            }
            None => {
                self.upload_subresources_ring(
                    &r.textures[0].1,
                    d2r_map::inputs::Format::Rgba8Unorm,
                    m.width,
                    m.height,
                    m.mips,
                    m.mip_levels().map(|l| l.rgba()),
                    &mut chunk,
                )?;
            }
        }
        if let Some((b, e, _)) = chunk.take() {
            self.ring.submit(q, b, e)?;
        }
        if views.insert(d2r_map::generation::terrain_cache::MASK_SLOT, r.textures[0].2.clone()).is_some() {
            return Err("packet slot 32 twice".into());
        }
        let extra: Vec<u32> = views.keys().copied().filter(|s| !SRV_SLOTS.contains(s)).collect();
        if !extra.is_empty() {
            return Err(format!("packet slots {extra:?} not declared by the original CS"));
        }
        let null_view = &self.null_view;
        let null_srv_slots: Vec<u32> = SRV_SLOTS.iter().copied().filter(|s| !views.contains_key(s)).collect();
        let cb4_in = packet.base().cb4();
        let tiles_in = packet.tiles();
        if cb4_in.len() != 672 || tiles_in.is_empty() || tiles_in.len() > 324 {
            return Err(format!("packet constants: cb4 {} B, {} tiles", cb4_in.len(), tiles_in.len()));
        }
        let mut cb4 = [0u8; 768];
        cb4[..672].copy_from_slice(cb4_in);
        let mut cb7 = vec![0u8; tiles_in.len() * CB7_STRIDE as usize];
        for (k, t) in tiles_in.iter().enumerate() {
            cb7[k * CB7_STRIDE as usize..k * CB7_STRIDE as usize + 400].copy_from_slice(t);
        }
        let buf = |label, size: u64| {
            d.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
        };
        let (b4, b7) = r.constants.get_or_insert_with(|| (buf("tc cb4", 768), buf("tc cb7", 324 * CB7_STRIDE))).clone();
        q.write_buffer(&b4, 0, &cb4);
        q.write_buffer(&b7, 0, &cb7);
        let tile = tile_texels_of(tiles_in.iter().map(|t| &t[..]))?;
        let dim = tile * 18;
        let dims = [(dim, dim), (dim, dim), (dim / 2, dim / 2), (dim / 2, dim / 2)];
        let texel = self.format.texel_bytes() as u32;
        let resident: Option<[wgpu::Texture; 2]> = self.resident.then(|| {
            ["b3 ring t35", "b3 ring t36"].map(|label| {
                d.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: dims[0].0, height: dims[0].1, depth_or_array_layers: 1 },
                    mip_level_count: 2,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: uav_format(self.format),
                    usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                })
            })
        });
        let outputs: Vec<wgpu::Texture> = if resident.is_some() { vec![] } else { dims
            .iter()
            .map(|&(w, h)| {
                d.create_texture(&wgpu::TextureDescriptor {
                    label: Some("tc uav"),
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: uav_format(self.format),
                    usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                })
            })
            .collect() };
        let out_views: Vec<_> = match &resident {
            Some([t35, t36]) => [(t35, 0), (t36, 0), (t35, 1), (t36, 1)]
                .map(|(t, mip)| t.create_view(&wgpu::TextureViewDescriptor { base_mip_level: mip, mip_level_count: Some(1), ..Default::default() }))
                .to_vec(),
            None => outputs.iter().map(|t| t.create_view(&Default::default())).collect(),
        };
        if resident.is_none() && r.readbacks.as_ref().is_none_or(|o| o.0 != dims) {
            let readbacks: Vec<wgpu::Buffer> = dims
                .iter()
                .map(|&(w, h)| {
                    d.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("tc readback"),
                        size: u64::from(padded_row(w * texel)) * h as u64,
                        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                })
                .collect();
            r.readbacks = Some((dims, readbacks));
        }
        let readbacks = if resident.is_some() { vec![] } else { r.readbacks.as_ref().map(|o| o.1.clone()).ok_or("readbacks")? };
        let maps_expected = readbacks.len();
        let g0 = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tc cb"),
            layout: &self.layouts[0],
            entries: &[
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &b4, offset: 0, size: std::num::NonZeroU64::new(672) }) },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &b7, offset: 0, size: std::num::NonZeroU64::new(400) }) },
            ],
        });
        let mut e1: Vec<wgpu::BindGroupEntry> = SAMPLERS
            .iter()
            .zip(&self.samplers)
            .map(|((s, _), smp)| wgpu::BindGroupEntry { binding: 64 + s, resource: wgpu::BindingResource::Sampler(smp) })
            .collect();
        for t in SRV_SLOTS {
            e1.push(wgpu::BindGroupEntry { binding: t, resource: wgpu::BindingResource::TextureView(views.get(&t).unwrap_or(null_view)) });
        }
        let g1 = d.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("tc srv"), layout: &self.layouts[1], entries: &e1 });
        let e2: Vec<_> = out_views
            .iter()
            .enumerate()
            .map(|(i, v)| wgpu::BindGroupEntry { binding: 4 + i as u32, resource: wgpu::BindingResource::TextureView(v) })
            .collect();
        let g2 = d.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("tc uav"), layout: &self.layouts[2], entries: &e2 });
        let mut enc = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("tc") });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("tc tiles"), timestamp_writes: None });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(1, &g1, &[]);
            pass.set_bind_group(2, &g2, &[]);
            for k in 0..tiles_in.len() as u32 {
                pass.set_bind_group(0, &g0, &[k * CB7_STRIDE as u32]);
                pass.dispatch_workgroups(tile / 8, tile / 8, 1);
            }
        }
        for (i, (t, b)) in outputs.iter().zip(&readbacks).enumerate() {
            let (w, h) = dims[i];
            enc.copy_texture_to_buffer(
                t.as_image_copy(),
                wgpu::TexelCopyBufferInfo { buffer: b, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded_row(w * texel)), rows_per_image: Some(h) } },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
        }
        let prepare_ms = (t0.elapsed().as_secs_f64() * 1e3 - wait_ms).max(0.0);
        let t1 = Instant::now();
        let submission = q.submit([enc.finish()]);
        if let Some(scope) = scope {
            self.errors.lock().unwrap().extend(scope.pop());
        }
        let submission = submission.ok_or_else(|| format!("terrain compute submission failed; device errors {:?}", &self.errors.lock().unwrap()[errors_before..]))?;
        let mapped = Arc::new(Mutex::new(Vec::<std::result::Result<(), String>>::new()));
        for b in &readbacks {
            let m = mapped.clone();
            b.slice(..).map_async(wgpu::MapMode::Read, move |r| m.lock().unwrap().push(r.map_err(|e| e.to_string())));
        }
        let end = Instant::now() + std::time::Duration::from_secs(120);
        d.poll(wgpu::PollType::Wait { submission_index: Some(submission), timeout: Some(std::time::Duration::from_secs(120)) })
            .map_err(|e| format!("terrain compute poll: {e:?}; device errors {:?}", self.errors.lock().map(|v| v[errors_before..].to_vec()).unwrap_or_default()))?;
        while mapped.lock().unwrap().len() < maps_expected {
            if Instant::now() > end {
                return Err("terrain compute readback map timeout".into());
            }
            d.poll(wgpu::PollType::Poll).map_err(|e| format!("terrain compute poll: {e:?}"))?;
            std::thread::yield_now();
        }
        let submit_to_readback_ms = t1.elapsed().as_secs_f64() * 1e3;
        let maps = mapped.lock().unwrap().clone();
        if maps.len() != maps_expected || maps.iter().any(|r| r.is_err()) {
            return Err(format!("readback map: {maps:?}"));
        }
        let new_errors: Vec<String> = self.errors.lock().unwrap()[errors_before..].to_vec();
        if !new_errors.is_empty() {
            return Err(format!("device validation errors: {new_errors:?}"));
        }
        let t2 = Instant::now();
        let mut files: [Arc<[u8]>; 4] = Default::default();
        for (i, b) in readbacks.iter().enumerate() {
            let (wd, ht) = dims[i];
            let range = b.slice(..).get_mapped_range().map_err(|e| format!("readback map: {e:?}"))?;
            let (row, pitch) = ((wd * texel) as usize, padded_row(wd * texel) as usize);
            let mut file = d2r_map::generation::buffers::take_arc(16 + row * ht as usize);
            let f = Arc::get_mut(&mut file).ok_or("pooled output not unique")?;
            f[..8].copy_from_slice(self.format.magic());
            f[8..12].copy_from_slice(&wd.to_le_bytes());
            f[12..16].copy_from_slice(&ht.to_le_bytes());
            unpad_rows(&mut f[16..], &range[..], row, pitch);
            drop(range);
            b.unmap();
            files[i] = file;
        }
        drop(views);
        drop(base_arrays);
        if let Ok(mut pool) = self.reuse.lock() {
            let others = self.callers.load(std::sync::atomic::Ordering::SeqCst).saturating_sub(1);
            if pool_reuse(others, idle_release()) {
                pool.push(r);
            } else {
                pool.clear();
                drop(r);
                if LOADING_INFLIGHT.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                    if let Ok(mut bc) = self.base_cache.lock() {
                        *bc = None;
                    }
                }
            }
        }
        let resident = match resident {
            Some([t35, t36]) => {
                for (i, &(wd, ht)) in dims.iter().enumerate() {
                    let mut h = [0u8; 16];
                    h[..8].copy_from_slice(self.format.magic());
                    h[8..12].copy_from_slice(&wd.to_le_bytes());
                    h[12..16].copy_from_slice(&ht.to_le_bytes());
                    files[i] = h.to_vec().into();
                }
                let (id, ids) = match &named {
                    Some(sha) => resident_ids(sha, self.format),
                    None => (format!("b3ring-{}", RESIDENT_NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)), [[0; 32]; 2]),
                };
                let ring = Arc::new(ResidentRing { id, format: self.format, t35, t36, ids });
                register_resident(ring.clone())?;
                Some(ring)
            }
            None => None,
        };
        let copy_ms = t2.elapsed().as_secs_f64() * 1e3;
        Ok(ComputeRun { files, packet_sha256, null_srv_slots, dispatches: tiles_in.len(), prepare_ms, submit_to_readback_ms, wait_ms, copy_ms, resident })
    }
}

/// Bind group layout entries of the terrain cache CS (groups 0 CBVs b4 / dynamic b7, 1 samplers
/// at 64 + s and SRVs at t, 2 UAVs u4..u7 of ring format `format`). The passthrough DXIL of B2
/// derives its HLSL registers from the same entries (`terrain_dxil`).
pub fn layout_entries(format: RingFormat) -> [Vec<wgpu::BindGroupLayoutEntry>; 3] {
    let uniform = |binding, dynamic, size: u64| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: dynamic, min_binding_size: std::num::NonZeroU64::new(size) },
        count: None,
    };
    let e0 = vec![uniform(4, false, 672), uniform(7, true, 400)];
    let mut e1 = vec![];
    for (s, _) in SAMPLERS {
        e1.push(wgpu::BindGroupLayoutEntry {
            binding: 64 + s,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        });
    }
    for t in SRV_SLOTS {
        e1.push(wgpu::BindGroupLayoutEntry {
            binding: t,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        });
    }
    let e2: Vec<_> = (4..8)
        .map(|u| wgpu::BindGroupLayoutEntry {
            binding: u,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: uav_format(format),
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        })
        .collect();
    [e0, e1, e2]
}

/// Shader model of the passthrough DXIL (`D2R_TC_SHADER_MODEL`, e.g. `6_8`), required: the hal
/// compiles at min(device highest, DXC highest) and the device part is only known on the GPU (hal
/// trace), so the route refuses rather than guess (arrow review). Above the DXC's highest it
/// is clamped, as the hal does.
#[cfg(windows)]
fn passthrough_shader_model() -> Result<naga::back::hlsl::ShaderModel> {
    let v = std::env::var("D2R_TC_SHADER_MODEL").map_err(|_| "passthrough route needs D2R_TC_SHADER_MODEL (the device's profile from the hal trace)".to_string())?;
    let minor = v.strip_prefix("6_").and_then(|m| m.parse::<u32>().ok()).filter(|m| *m <= 9).ok_or(format!("D2R_TC_SHADER_MODEL {v}: expected 6_0..6_9"))?;
    Ok(crate::terrain_dxil::dxc_shader_model(1, minor))
}

/// The owner's module create for the scene device: (label, entry, DXIL) -> module.
pub type ModuleFn<'a> = &'a dyn Fn(&str, &str, &[u8]) -> std::result::Result<wgpu::ShaderModule, String>;

/// Validation, out-of-memory and internal error scopes on the calling thread (a shared device).
struct ErrorScopes([Option<wgpu::ErrorScopeGuard>; 3]);
impl ErrorScopes {
    fn push(d: &wgpu::Device) -> Self {
        Self([
            Some(d.push_error_scope(wgpu::ErrorFilter::Internal)),
            Some(d.push_error_scope(wgpu::ErrorFilter::OutOfMemory)),
            Some(d.push_error_scope(wgpu::ErrorFilter::Validation)),
        ])
    }
    /// Pops innermost first; the captured errors.
    fn pop(mut self) -> Vec<String> {
        let mut out = vec![];
        for g in self.0.iter_mut().rev() {
            if let Some(e) = g.take().and_then(|g| crate::block(g.pop())) {
                out.push(e.to_string());
            }
        }
        out
    }
}

/// Passthrough program (signed DXIL, its entry and receipt facts).
struct PassDxil {
    entry: String,
    dxil: Vec<u8>,
    facts: Value,
}

/// The lift lifted (or loaded from the prep lift entry) as before.
fn lift(repo: &Path, format: RingFormat, limits: &wgpu::Limits) -> Result<PreparedShader> {
    // The lift prepared at start when it passes every check, else the normal lift.
    // The prepared entry holds the RING_FORMAT lift; the other form is lifted here.
    let cached = if format == RING_FORMAT { crate::lift::terrain_cs(limits) } else { None };
    match cached {
        Some(p) => Ok(p),
        None => prepare_for(repo, limits, format),
    }
}

/// The program of a device: the lift (hal routes), or for [`Compiler::SdkDxcOdPassthrough`]
/// the passthrough DXIL. R1 (prep `dxil`): a stored DXIL for (lift entry, format,
/// shader model, SDK DXC, writer version, limits) is used without the lift parse and without
/// DXC; a miss lifts and compiles as before and stores the compile for later starts. Returns
/// (lift if parsed, payload SHA-256 if known without a run-time hash, passthrough program).
///
/// The payload
/// is hashed only while a prepared DXIL entry is built (a miss with the store on), where it is
/// stored and compared with the qualified pin before the entry is written; a hit compares the
/// stored payload SHA-256 with the pin (no hash). The hal route lifts without hashing; its payload
/// pin is qualified by the CPU tests (`terrain_cache_compute_tests` pins,
/// `terrain_dxil::tests::terrain_dxil_is_deterministic`).
#[allow(clippy::too_many_arguments)]
fn program(repo: &Path, d: &wgpu::Device, i: &wgpu::AdapterInfo, compiler: Compiler, format: RingFormat, limits: &wgpu::Limits, owner_model: Option<naga::back::hlsl::ShaderModel>) -> Result<(Option<PreparedShader>, Option<String>, Option<PassDxil>)> {
    if compiler != Compiler::SdkDxcOdPassthrough {
        let p = lift(repo, format, limits)?;
        return Ok((Some(p), None, None));
    }
    #[cfg(windows)]
    {
        use crate::prepared::dxil as store;
        use crate::terrain_dxil as t;
        let device_model = match owner_model {
            Some(sm) => sm,
            None => match t::device_shader_model(d) {
                Some(sm) => sm,
                None => passthrough_shader_model()?,
            },
        };
        let (dxc_identity, dxc_api_version) = sdk_dxc_facts()?;
        let sm = t::effective_shader_model(device_model, dxc_api_version);
        let key = store::DxilKey { format, shader_model: sm, dxc_identity: &dxc_identity, writer_version: t::WRITER_VERSION, limits };
        let facts = |c: &t::TerrainDxil, source: &str| json!({"source": source, "profile": c.args.get(4), "shader_model": format!("{:?}", c.shader_model), "device_shader_model": format!("{device_model:?}"),
            "hlsl_sha256": c.hlsl_sha256, "dxil_sha256": c.dxil_sha256, "dxil_bytes": c.dxil.len(), "args": c.args, "dxc_version": [c.dxc_version.0, c.dxc_version.1]});
        if std::env::var("D2R_TC_PREPARED_DXIL").as_deref() != Ok("0") {
            if let Some(h) = store::terrain_dxil(&key) {
                let pin = payload_pin(format);
                if h.payload_sha256 != pin {
                    return Err(format!("terrain compute payload {} is not the qualified {pin}", h.payload_sha256));
                }
                let f = facts(&h.dxil, "prepared");
                return Ok((None, Some(h.payload_sha256), Some(PassDxil { entry: h.dxil.entry, dxil: h.dxil.dxil, facts: f })));
            }
        }
        let p = lift(repo, format, limits)?;
        let dxc = t::Dxc::sdk()?;
        let c = t::compile_terrain(&dxc, p.wgsl().map_err(|e| format!("{e:?}"))?, p.entry_point().map_err(|e| format!("{e:?}"))?, format, device_model, limits)?;
        if !c.signed {
            return Err("passthrough DXIL is not signed".into());
        }
        // Building the prepared entry: the payload SHA-256 is computed here, stored with the entry and
        // compared with the qualified pin before anything is written.
        let pay = if std::env::var("D2R_TC_PREPARED_DXIL").as_deref() != Ok("0") {
            let pay = payload_sha256(&p)?;
            let pin = payload_pin(format);
            if pay != pin {
                return Err(format!("terrain compute payload {pay} is not the qualified {pin}"));
            }
            store::store_terrain_dxil(&key, &pay, &json!({"adapter": i.name, "driver": i.driver, "driver_info": i.driver_info, "backend": format!("{:?}", i.backend)}), &c);
            Some(pay)
        } else {
            None
        };
        let f = facts(&c, "compiled");
        Ok((Some(p), pay, Some(PassDxil { entry: c.entry, dxil: c.dxil, facts: f })))
    }
    #[cfg(not(windows))]
    {
        let _ = (d, i, owner_model);
        Err("passthrough DXIL needs Windows".into())
    }
}

/// The shader module: WGSL / SPIR-V through wgpu (hal compiles), or for
/// [`Compiler::SdkDxcOdPassthrough`] the passthrough DXIL of [`program`] (with its facts for
/// the receipt).
fn shader_module(d: &wgpu::Device, p: Option<&PreparedShader>, pass: Option<PassDxil>, compiler: Compiler, owner: Option<ModuleFn<'_>>) -> Result<(wgpu::ShaderModule, String, Value)> {
    let label = "tc original CS";
    if compiler != Compiler::SdkDxcOdPassthrough {
        let p = p.ok_or("hal route without its lift")?;
        let entry = p.entry_point().map_err(|e| format!("{e:?}"))?;
        #[cfg(not(windows))]
        let source = wgpu::ShaderSource::Naga(Cow::Owned(p.payload().module().map_err(|e| format!("terrain Naga IR: {e:?}"))?));
        #[cfg(windows)]
        let source = shader_source(p)?;
        return Ok((crate::shader_checks::game_module(d, wgpu::ShaderModuleDescriptor { label: Some(label), source }), entry.to_owned(), Value::Null));
    }
    let c = pass.ok_or("passthrough route without its DXIL")?;
    if let Some(module) = owner {
        // The scene device's owner creates it (allow list of DXIL shas).
        return Ok((module(label, &c.entry, &c.dxil)?, c.entry, c.facts));
    }
    let entry_points = [wgpu::PassthroughShaderEntryPoint { name: c.entry.clone().into(), workgroup_size: (0, 0, 0) }];
    let desc = wgpu::ShaderModuleDescriptorPassthrough { label: Some(label), entry_points: entry_points[..].into(), dxil: Some(c.dxil[..].into()), ..Default::default() };
    // SAFETY: the DXIL is the hal's own compile of this module for this pipeline layout
    // (terrain_dxil: same HLSL writer options, register map, compiler and arguments),
    // signed by the compiler (a stored one is checked signed and against its SHA-256 by
    // dxil); the GPU gate compares its outputs with the hal route.
    Ok((unsafe { d.create_shader_module_passthrough(desc) }, c.entry, c.facts))
}

fn build_pipeline(d: &wgpu::Device, p: Option<&PreparedShader>, pass: Option<PassDxil>, format: RingFormat, compiler: Compiler, owner: Option<ModuleFn<'_>>) -> Result<(wgpu::ComputePipeline, [wgpu::BindGroupLayout; 3], Vec<wgpu::Sampler>, Value)> {
    let [e0, e1, e2] = layout_entries(format);
    let l0 = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("tc cb"), entries: &e0 });
    let l1 = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("tc srv"), entries: &e1 });
    let l2 = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("tc uav"), entries: &e2 });
    let pl = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("tc"), bind_group_layouts: &[Some(&l0), Some(&l1), Some(&l2)], immediate_size: 0 });
    // The passthrough module's entry is the HLSL entry name the writer chose.
    let (module, entry, dxil) = shader_module(d, p, pass, compiler, owner)?;
    let pipeline = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("tc original CS"),
        layout: Some(&pl),
        module: &module,
        entry_point: Some(&entry),
        compilation_options: Default::default(),
        cache: None,
    });
    let samplers = SAMPLERS
        .iter()
        .map(|(_, a)| {
            d.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("tc static sampler"),
                address_mode_u: *a,
                address_mode_v: *a,
                address_mode_w: *a,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                lod_min_clamp: 0.0,
                lod_max_clamp: f32::MAX,
                compare: None,
                anisotropy_clamp: 1,
                border_color: None,
            })
        })
        .collect();
    Ok((pipeline, [l0, l1, l2], samplers, dxil))
}

/// D3D float -> UNORM8 write conversion (D3D11/12 functional spec, "FLOAT -> UNORM"): NaN -> 0,
/// clamp to 0..1, then `c * 255 + 0.5` truncated. The spec admits 0.6 ULP, so a graphics card
/// may write the other neighbouring step wherever `c * 255` is within 0.6 of it (fraction 0.4..0.6).
pub fn unorm8(c: f32) -> u8 {
    if c.is_nan() {
        return 0;
    }
    (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// An RGBA32F ring output (`D2TCGPU1`) quantised to the game's form (`D2TCGPU8`) with [`unorm8`]
/// (the CPU oracle of the RGBA8 UAV writes).
pub fn quantise_ring(f: &[u8]) -> Result<Vec<u8>> {
    if f.len() < 16 || RingFormat::of(f) != Some(RingFormat::Rgba32Float) || (f.len() - 16) % 16 != 0 {
        return Err("quantise_ring: not an RGBA32F ring output".into());
    }
    let mut out = Vec::with_capacity(16 + (f.len() - 16) / 4);
    out.extend_from_slice(RingFormat::Rgba8Unorm.magic());
    out.extend_from_slice(&f[8..16]);
    out.extend(f[16..].chunks_exact(4).map(|c| unorm8(f32::from_le_bytes([c[0], c[1], c[2], c[3]]))));
    Ok(out)
}

/// Compute devices of the producer (`D2R_TC_DEVICES`, default 1). Each device is its own
/// D3D12 device and queue with the same qualified program (SDK DXC `-Od`, pinned payload), so
/// windows on different devices run concurrently on the GPU; a window's dispatch sequence and
/// inputs never change (scheduling only).
pub fn device_count() -> usize {
    std::env::var("D2R_TC_DEVICES").ok().and_then(|v| v.parse().ok()).unwrap_or(1usize).clamp(1, 8)
}

/// Per-call timing samples (scheduling facts for receipts; never inputs).
#[derive(Default)]
struct Samples {
    calls: u64,
    per_device: Vec<u64>,
    recent: std::collections::VecDeque<[f64; 5]>,
}

/// GPU producer for the original terrain cache CS. Vulkan uses Naga IR.
/// On Windows, [`program`] checks prepared DXIL against the pinned payload.
/// With several devices ([`device_count`]) a call goes to the least busy device.
pub struct GpuTerrainCompute {
    gpus: Vec<TerrainCacheGpu>,
    busy: Mutex<Vec<usize>>,
    panicked: std::sync::atomic::AtomicBool,
    samples: Mutex<Samples>,
    label: String,
}
// Producer threads catch unwinds. Retire a failed pool even if no mutex was held.
struct DispatchGuard<'a> {
    busy: &'a Mutex<Vec<usize>>,
    index: usize,
    panicked: &'a std::sync::atomic::AtomicBool,
}
impl Drop for DispatchGuard<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.panicked.store(true, std::sync::atomic::Ordering::Release);
        }
        if let Ok(mut busy) = self.busy.lock() {
            busy[self.index] -= 1;
        }
    }
}

#[test]
fn terrain_dispatch_unwind_releases_load_and_retires_pool() {
    let busy = Mutex::new(vec![2usize]);
    let panicked = std::sync::atomic::AtomicBool::new(false);
    let guard = || DispatchGuard { busy: &busy, index: 0, panicked: &panicked };
    drop(guard());
    assert!(!panicked.load(std::sync::atomic::Ordering::Acquire));
    assert!(std::panic::catch_unwind(|| {
        let _active = guard();
        panic!("dispatch failed");
    }).is_err());
    assert!(panicked.load(std::sync::atomic::Ordering::Acquire));
    assert_eq!(busy.lock().unwrap()[0], 0);
}

impl GpuTerrainCompute {
    pub fn new(repo: &Path) -> Result<Self> {
        Self::with_devices(repo, device_count())
    }
    pub fn with_devices(repo: &Path, devices: usize) -> Result<Self> {
        Self::with_format(repo, devices, selected_ring_format())
    }
    /// Submit the lifted terrain module to Vulkan for the requested ring format.
    #[cfg(not(windows))]
    pub fn with_format(repo: &Path, devices: usize, format: RingFormat) -> Result<Self> {
        {
            #[cfg(target_vendor = "apple")]
            let compiler = Compiler::MetalNagaIr;
            #[cfg(not(target_vendor = "apple"))]
            let compiler = Compiler::VulkanNagaIr;
            Self::with_compiler(repo, devices, format, compiler)
        }
    }

    /// Producer whose ring outputs have format `format` ([`RING_FORMAT`] for the viewer;
    /// RGBA32F for comparisons with the from_window_sources captures).
    /// R1: the passthrough route (B2, byte-equal on the GPU) by default, so a stored DXIL
    /// (prep `dxil`) replaces the lift and the DXC compile at start; the loaded DXIL is
    /// the hal's own compile (gpu15: SHA-256 equal to the hal trace). `D2R_TC_PASSTHROUGH=0`
    /// restores the hal route.
    #[cfg(windows)]
    pub fn with_format(repo: &Path, devices: usize, format: RingFormat) -> Result<Self> {
        if std::env::var("D2R_TC_PASSTHROUGH").as_deref() == Ok("0") {
            return Self::with_compiler(repo, devices, format, Compiler::SdkDxcUnoptimized);
        }
        // Never refuses for the route: a device without passthrough shaders (or any setup
        // failure of that route) runs the hal route as before.
        Self::with_compiler(repo, devices, format, Compiler::SdkDxcOdPassthrough).or_else(|e| {
            eprintln!("terrain compute: passthrough route unavailable ({e}); hal route (SDK DXC -Od)");
            Self::with_compiler(repo, devices, format, Compiler::SdkDxcUnoptimized)
        })
    }
    /// Select an explicit platform-supported terrain compiler.
    pub fn with_compiler(repo: &Path, devices: usize, format: RingFormat, compiler: Compiler) -> Result<Self> {
        #[cfg(windows)]
        if !matches!(compiler, Compiler::SdkDxcUnoptimized | Compiler::SdkDxcOdPassthrough) {
            return Err(format!("terrain compute route {} is not byte-equal", compiler.variant()));
        }
        let gpus: Vec<TerrainCacheGpu> = std::thread::scope(|s| {
            let jobs: Vec<_> = (0..devices.max(1)).map(|_| s.spawn(|| TerrainCacheGpu::new_for(repo, compiler, format))).collect();
            jobs.into_iter().map(|j| j.join().unwrap_or_else(|_| Err("terrain compute device setup panicked".into()))).collect::<Result<Vec<_>>>()
        })?;
        // The payload pin is checked in `program` against the prepared entry (stored SHA-256) and
        // while one is built; the lift itself is not hashed here.
        let gpu = &gpus[0];
        #[cfg(not(windows))]
        let label = format!("gpu-original-terrain-cache-cs (dxbc {}, ring {format:?}, {}, {} {})",
            &DXBC_SHA[..16], compiler.variant(), gpu.info["adapter"], gpu.info["driver"]);
        #[cfg(windows)]
        let dxc = sdk_dxc_identity()?;
        #[cfg(windows)]
        let label = format!(
            "gpu-original-terrain-cache-cs (dxbc {}, payload {}, ring {format:?}, {} {}, {} {})",
            &DXBC_SHA[..16],
            &payload_pin(format)[..16],
            match compiler {
                Compiler::SdkDxcOdPassthrough => format!(
                    "passthrough DXIL {} ({}, {:.0} + {:.0} ms), SDK DXC -Od",
                    gpu.info["passthrough_dxil"]["dxil_sha256"].as_str().map(|s| &s[..16]).unwrap_or("?"),
                    gpu.info["passthrough_dxil"]["source"].as_str().unwrap_or("?"),
                    gpu.info["prepare_ms"].as_f64().unwrap_or(0.0),
                    gpu.info["pipeline_ms"].as_f64().unwrap_or(0.0)
                ),
                _ => "SDK DXC -Od".to_string(),
            },
            &dxc,
            gpu.info["adapter"].as_str().unwrap_or("?"),
            gpu.info["driver"].as_str().unwrap_or("?")
        );
        let n = gpus.len();
        Ok(Self { gpus, busy: Mutex::new(vec![0; n]), panicked: Default::default(), samples: Mutex::new(Samples { per_device: vec![0; n], ..Default::default() }), label })
    }
    /// The producer on the scene device ([`TerrainCacheGpu::on_device`]; one device).
    /// The payload pin is checked as on the compute device ([`program`]).
    #[cfg(windows)]
    pub fn on_device(repo: &Path, device: wgpu::Device, queue: wgpu::Queue, adapter: wgpu::AdapterInfo, format: RingFormat, shader_model: (u32, u32), module: ModuleFn<'_>) -> Result<Self> {
        let gpu = TerrainCacheGpu::on_device(repo, device, queue, adapter, format, shader_model, module)?;
        let pin = payload_pin(format);
        let dxc = sdk_dxc_identity()?;
        let label = format!(
            "gpu-original-terrain-cache-cs (dxbc {}, payload {}, ring {format:?}, scene-device passthrough DXIL {}, SDK DXC -Od {} {} {})",
            &DXBC_SHA[..16],
            &pin[..16],
            gpu.info["passthrough_dxil"]["dxil_sha256"].as_str().map(|s| &s[..16]).unwrap_or("?"),
            &dxc,
            gpu.info["adapter"].as_str().unwrap_or("?"),
            gpu.info["driver"].as_str().unwrap_or("?")
        );
        Ok(Self { gpus: vec![gpu], busy: Mutex::new(vec![0]), panicked: Default::default(), samples: Mutex::new(Samples { per_device: vec![0], ..Default::default() }), label })
    }
    /// Keep the ring outputs on the device ([`ResidentRing`]); only a producer made
    /// by [`Self::on_device`] (the device that draws them).
    pub fn resident(mut self) -> Result<Self> {
        if !self.gpus.iter().all(|g| g.scoped) {
            return Err("resident ring outputs need the scene device (on_device)".into());
        }
        self.gpus.iter_mut().for_each(|g| g.resident = true);
        self.label.push_str(" resident");
        Ok(self)
    }
    /// The first device (facts for receipts).
    pub fn gpu(&self) -> &TerrainCacheGpu {
        &self.gpus[0]
    }
    pub fn devices(&self) -> usize {
        self.gpus.len()
    }
    /// Whether another world may use these devices.
    pub fn healthy(&self) -> bool {
        !self.panicked.load(std::sync::atomic::Ordering::Acquire) && !self.busy.is_poisoned() && self.gpus.iter().all(TerrainCacheGpu::healthy)
    }
    /// Validation errors of every device.
    pub fn errors(&self) -> Vec<String> {
        self.gpus.iter().flat_map(|g| g.errors()).collect()
    }
    /// Calls so far and mean/p95 of the recent per-call timings (ms): slot wait, CPU
    /// preparation (parse, resources, uploads), submit to readback, readback copy, total.
    /// Compute devices' allocator totals (allocated, reserved bytes) for memory diagnosis.
    /// A scene device (`on_device`) is not counted here; its allocator belongs to the
    /// renderer's report (the producer's resources carry their "tc ..." labels there).
    pub fn allocator_bytes(&self) -> (u64, u64) {
        self.gpus.iter().filter(|g| !g.scoped).filter_map(|g| g.device.generate_allocator_report()).fold((0, 0), |a, r| (a.0 + r.total_allocated_bytes, a.1 + r.total_reserved_bytes))
    }
    /// arrow A0: compute devices' allocator bytes and allocation counts by resource label.
    pub fn allocator_labels(&self) -> std::collections::BTreeMap<String, (u64, usize)> {
        let mut by = std::collections::BTreeMap::new();
        for r in self.gpus.iter().filter(|g| !g.scoped).filter_map(|g| g.device.generate_allocator_report()) {
            for a in &r.allocations {
                let e: &mut (u64, usize) = by.entry(a.name.clone()).or_default();
                e.0 += a.size;
                e.1 += 1;
            }
        }
        by
    }
    pub fn stats(&self) -> Value {
        let s = self.samples.lock().unwrap_or_else(|p| p.into_inner());
        let col = |i: usize| -> Value {
            let mut v: Vec<f64> = s.recent.iter().map(|r| r[i]).collect();
            if v.is_empty() {
                return Value::Null;
            }
            v.sort_by(|a, b| a.total_cmp(b));
            let mean = v.iter().sum::<f64>() / v.len() as f64;
            json!({"mean":mean,"p95":v[((v.len() as f64 * 0.95).ceil() as usize).saturating_sub(1).min(v.len() - 1)]})
        };
        json!({"calls":s.calls,"devices":self.gpus.len(),"per_device":s.per_device,"inflight_per_device":self.gpus[0].inflight,"recent":s.recent.len(),
            "wait_ms":col(0),"prepare_ms":col(1),"submit_to_readback_ms":col(2),"copy_ms":col(3),"total_ms":col(4)})
    }
    fn run(&self, packet: &[u8]) -> Result<ComputeRun> {
        self.run_named(packet, None)
    }
    /// [`Self::run`]; `named`: the packet SHA-256 (hex) that names a resident ring (S1b).
    fn run_named(&self, packet: &[u8], named: Option<&str>) -> Result<ComputeRun> {
        let t = Instant::now();
        // Least busy device (lowest index on ties); the device's own slots bound its submissions.
        let d = {
            let mut busy = self.busy.lock().map_err(|_| "terrain compute pool poisoned")?;
            let i = (0..self.gpus.len()).min_by_key(|&i| (busy[i], i)).unwrap_or(0);
            busy[i] += 1;
            i
        };
        let pool_wait = t.elapsed().as_secs_f64() * 1e3;
        let active = DispatchGuard { busy: &self.busy, index: d, panicked: &self.panicked };
        let r = self.gpus[d].compute_unhashed_named(packet, named);
        drop(active);
        if let Ok(run) = &r {
            let mut s = self.samples.lock().unwrap_or_else(|p| p.into_inner());
            s.calls += 1;
            s.per_device[d] += 1;
            s.recent.push_back([pool_wait + run.wait_ms, run.prepare_ms, run.submit_to_readback_ms, run.copy_ms, t.elapsed().as_secs_f64() * 1e3]);
            if s.recent.len() > 128 {
                s.recent.pop_front();
            }
        }
        r
    }
    fn run_ring(&self, packet: &d2r_map::generation::terrain_cache::RingPacket, named: Option<&str>) -> Result<ComputeRun> {
        let t = Instant::now();
        let d = {
            let mut busy = self.busy.lock().map_err(|_| "terrain compute pool poisoned")?;
            let i = (0..self.gpus.len()).min_by_key(|&i| (busy[i], i)).unwrap_or(0);
            busy[i] += 1;
            i
        };
        let pool_wait = t.elapsed().as_secs_f64() * 1e3;
        let active = DispatchGuard { busy: &self.busy, index: d, panicked: &self.panicked };
        let r = self.gpus[d].compute_ring_packet(packet, named);
        drop(active);
        if let Ok(run) = &r {
            let mut s = self.samples.lock().unwrap_or_else(|p| p.into_inner());
            s.calls += 1;
            s.per_device[d] += 1;
            s.recent.push_back([pool_wait + run.wait_ms, run.prepare_ms, run.submit_to_readback_ms, run.copy_ms, t.elapsed().as_secs_f64() * 1e3]);
            if s.recent.len() > 128 {
                s.recent.pop_front();
            }
        }
        r
    }
}
impl TerrainCompute for GpuTerrainCompute {
    fn compute(&self, packet: &[u8]) -> d2r_map::generation::window_producer::Result<RingOutputs> {
        if self.gpus.iter().any(|g| g.resident) {
            return Err(ProducerError::Failed("resident ring outputs are named by the packet SHA (compute_named)".into()));
        }
        let run = self.run(packet).map_err(ProducerError::Failed)?;
        let [u4, u5, u6, u7] = run.files;
        RingOutputs::new(u4, u5, u6, u7).map_err(|e| ProducerError::Failed(e.to_string()))
    }
    fn compute_named(&self, packet: &[u8], packet_sha256: &str) -> d2r_map::generation::window_producer::Result<RingOutputs> {
        if !self.gpus.iter().any(|g| g.resident) {
            return self.compute(packet);
        }
        // b3ring S1b: the ring stays on the scene device, registered under its content
        // identity; the packets declare slots 35/36 by it with 0-byte levels.
        let run = self.run_named(packet, Some(packet_sha256)).map_err(ProducerError::Failed)?;
        let ring = run.resident.ok_or_else(|| ProducerError::Failed("resident run without a ring".into()))?;
        let [u4, u5, u6, u7] = run.files;
        RingOutputs::resident(u4, u5, u6, u7, ring.ids).map_err(|e| {
            release_resident_ring(&ring.id);
            ProducerError::Failed(e.to_string())
        })
    }
    /// mixed: resident rings are composited per biome on the scene device and the other biomes'
    /// tile regions are copied into the primary ring (both mips of t35 and t36) before the window is admitted (same
    /// queue, so the copy precedes every draw that binds the ring). The extra rings are released after the copy.
    fn compute_mixed(&self, packet: &[u8], name_sha256: &str, parts: &[d2r_map::generation::window_producer::MixedInput<'_>]) -> d2r_map::generation::window_producer::Result<RingOutputs> {
        if !self.gpus.iter().any(|g| g.resident) {
            let mut out = self.compute(packet)?;
            for part in parts {
                let other = self.compute(part.packet)?;
                d2r_map::generation::window_producer::merge_ring_tiles(&mut out, &other, part.slots)?;
            }
            return Ok(out);
        }
        let gpu = self.gpus.iter().find(|g| g.resident).ok_or_else(|| ProducerError::Failed("no resident device".into()))?;
        let run = self.run_named(packet, Some(name_sha256)).map_err(ProducerError::Failed)?;
        let ring = run.resident.ok_or_else(|| ProducerError::Failed("resident run without a ring".into()))?;
        for part in parts {
            let other = self.run_named(part.packet, Some(part.packet_sha256)).map_err(|e| {
                release_resident_ring(&ring.id);
                ProducerError::Failed(e)
            })?;
            let Some(src) = other.resident else {
                release_resident_ring(&ring.id);
                return Err(ProducerError::Failed("resident run without a ring".into()));
            };
            let copied = copy_ring_tiles(&gpu.device, &gpu.queue, &src, &ring, part.slots);
            release_resident_ring(&src.id);
            copied.map_err(|e| {
                release_resident_ring(&ring.id);
                ProducerError::Failed(e)
            })?;
        }
        let [u4, u5, u6, u7] = run.files;
        RingOutputs::resident(u4, u5, u6, u7, ring.ids).map_err(|e| {
            release_resident_ring(&ring.id);
            ProducerError::Failed(e.to_string())
        })
    }
    fn compute_ring(
        &self,
        packet: &d2r_map::generation::terrain_cache::RingPacket,
        packet_sha256: &str,
    ) -> d2r_map::generation::window_producer::Result<RingOutputs> {
        if !d2r_map::generation::terrain_cache::tc_base_cache_on() {
            let mut bytes = Vec::with_capacity(packet.byte_len() as usize);
            packet.write_to(&mut bytes).map_err(|e| ProducerError::Failed(e.to_string()))?;
            return self.compute_named(&bytes, packet_sha256);
        }
        if self.gpus.iter().any(|g| g.resident) {
            let run = self.run_ring(packet, Some(packet_sha256)).map_err(ProducerError::Failed)?;
            let ring = run.resident.ok_or_else(|| ProducerError::Failed("resident run without a ring".into()))?;
            let [u4, u5, u6, u7] = run.files;
            RingOutputs::resident(u4, u5, u6, u7, ring.ids).map_err(|e| {
                release_resident_ring(&ring.id);
                ProducerError::Failed(e.to_string())
            })
        } else {
            let run = self.run_ring(packet, None).map_err(ProducerError::Failed)?;
            let [u4, u5, u6, u7] = run.files;
            RingOutputs::new(u4, u5, u6, u7).map_err(|e| ProducerError::Failed(e.to_string()))
        }
    }
    fn label(&self) -> String {
        self.label.clone()
    }
    /// Every pool device's adapter and driver identity (wgpu `AdapterInfo`) and its
    /// shader route. No timing (unlike the label), so the same GPU and driver give the same bytes.
    /// The program is named by revisions and metadata only (user decision 2026-12-09): the lifter
    /// revisions, [`TERRAIN_SHADER_FINGERPRINT`] (the qualified payload pins), the SDK DXC identity
    /// (version resource, size, write time), and on the passthrough route the shader model, the DXC
    /// arguments and the HLSL writer version. No payload or DXIL SHA-256 (they were hashed at run time
    /// on the hal route and on a passthrough miss).
    fn device_identity(&self) -> Vec<u8> {
        #[cfg(windows)]
        let writer_version = Some(crate::terrain_dxil::WRITER_VERSION);
        #[cfg(not(windows))]
        let writer_version: Option<u32> = None;
        let gpus: Vec<Value> = self
            .gpus
            .iter()
            .map(|g| {
                let a = g.device.adapter_info();
                let pass = &g.info["passthrough_dxil"];
                let writer = if pass.is_null() { None } else { writer_version };
                json!({
                    "vendor": a.vendor, "device": a.device, "name": a.name, "device_type": format!("{:?}", a.device_type),
                    "driver": a.driver, "driver_info": a.driver_info, "backend": format!("{:?}", a.backend),
                    "compiler": g.compiler.variant(), "format": format!("{:?}", g.format),
                    "shader_model": pass["shader_model"], "dxc_args": pass["args"], "writer_version": writer,
                })
            })
            .collect();
        serde_json::to_vec(&json!({
            "terrain_compute_identity": gpus,
            "revision": TERRAIN_COMPUTE_REVISION,
            "shader_fingerprint": format!("{TERRAIN_SHADER_FINGERPRINT:016x}"),
            "lifter": [d2r_shader_iridia::ADAPTER_REVISION, d2r_shader_iridia::COMPUTE_REVISION],
            "dxc_identity": if cfg!(windows) { sdk_dxc_identity().ok() } else { None },
        }))
        .unwrap_or_default()
    }
}

/// mixed: copies the 18 x 18 ring's tile regions `slots` (mip 0: width / 18 texels per tile; mip 1: half) of t35
/// and t36 from `src` into `dst` and submits the copy.
fn copy_ring_tiles(device: &wgpu::Device, queue: &wgpu::Queue, src: &ResidentRing, dst: &ResidentRing, slots: &[[u32; 2]]) -> Result<()> {
    if src.t35.size() != dst.t35.size() || src.format != dst.format || dst.t35.width() % 18 != 0 {
        return Err("mixed: resident rings of different size or format".into());
    }
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("mixed ring tiles") });
    for (s, d) in [(&src.t35, &dst.t35), (&src.t36, &dst.t36)] {
        for mip in 0..2u32 {
            let tile = (d.width() >> mip) / 18;
            for &[x, z] in slots {
                if x >= 18 || z >= 18 {
                    return Err(format!("mixed: ring slot {x},{z} outside 18x18"));
                }
                let origin = wgpu::Origin3d { x: x * tile, y: z * tile, z: 0 };
                enc.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo { texture: s, mip_level: mip, origin, aspect: wgpu::TextureAspect::All },
                    wgpu::TexelCopyTextureInfo { texture: d, mip_level: mip, origin, aspect: wgpu::TextureAspect::All },
                    wgpu::Extent3d { width: tile, height: tile, depth_or_array_layers: 1 },
                );
            }
        }
    }
    queue.submit([enc.finish()]).ok_or("mixed1204 ring tile submission failed")?;
    Ok(())
}

#[cfg(test)]
#[path = "terrain_cache_compute_tests.rs"]
mod tests;

/// terrain_packet: bytes per copy row and copy rows of one `w` x `h` level (RGBA8: texel rows;
/// BC: rows of 4x4 blocks, 16 B per BC3 block and 8 B per BC4 block).
fn texel_rows(format: d2r_map::inputs::Format, w: u32, h: u32) -> Result<(u64, u32)> {
    use d2r_map::inputs::Format as F;
    Ok(match format {
        F::Rgba8Unorm | F::Rgba8Srgb => (u64::from(w) * 4, h),
        F::Bc3Unorm | F::Bc3Srgb => (u64::from(w.div_ceil(4)) * 16, h.div_ceil(4)),
        F::Bc4Unorm => (u64::from(w.div_ceil(4)) * 8, h.div_ceil(4)),
        f => return Err(format!("packet texture format {f:?}")),
    })
}

/// root 1209: the DXC identity is file metadata plus the version resource, not a content hash.
#[cfg(test)]
mod dll_identity_tests {
    use super::*;

    #[test]
    fn dll_identity_key_layout_and_missing_version() {
        let id = DllIdentity { version: [1, 8, 2502, 11], size: 14_316_920, modified_ns: 7 };
        assert_eq!(id.key(), "dll-identity-v1:1.8.2502.11:14316920:7");
        assert_eq!(id.major_minor(), (1, 8));
        let dir = std::env::temp_dir().join(format!("dll-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let plain = dir.join("no-version.dll");
        std::fs::write(&plain, b"MZ not a real image").unwrap();
        assert!(dll_identity(&plain).is_err(), "a file without a version resource has no identity");
        assert!(dll_identity(&dir.join("absent.dll")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// kernel32.dll always carries a version resource; the identity follows size and write time.
    #[cfg(windows)]
    #[test]
    fn dll_identity_reads_the_version_resource() {
        let sys = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:/Windows"));
        let k32 = sys.join("System32/kernel32.dll");
        let id = dll_identity(&k32).expect("kernel32.dll version resource");
        assert!(id.version[0] >= 6, "{id:?}");
        assert_eq!(id.size, std::fs::metadata(&k32).unwrap().len());
        assert_eq!(dll_identity(&k32).unwrap(), id);
    }
}

/// Texels per ring tile from the tile records' cb7 row 24 .y (all records must agree; a multiple of 8 for the
/// original 8 x 8 thread groups and even for the half-size u6 / u7).
fn tile_texels_of<'a>(tiles: impl Iterator<Item = &'a [u8]>) -> Result<u32> {
    let mut tile = None;
    for t in tiles {
        let v = u32::from_le_bytes(t[388..392].try_into().map_err(|_| "tile record")?);
        if tile.is_some_and(|w| w != v) {
            return Err(format!("tile records disagree on texels per tile ({tile:?} vs {v})"));
        }
        tile = Some(v);
    }
    match tile {
        Some(v) if v >= 8 && v % 8 == 0 => Ok(v),
        v => Err(format!("texels per tile {v:?}: not a multiple of 8")),
    }
}

/// A readback row padded to the 256-B copy pitch.
fn padded_row(row: u32) -> u32 {
    row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT
}

/// Copies `src` rows of `pitch` bytes into tight rows of `row` bytes.
fn unpad_rows(dst: &mut [u8], src: &[u8], row: usize, pitch: usize) {
    if row == pitch {
        dst.copy_from_slice(&src[..dst.len()]);
        return;
    }
    for (d, s) in dst.chunks_exact_mut(row).zip(src.chunks_exact(pitch)) {
        d.copy_from_slice(&s[..row]);
    }
}

#[cfg(test)]
mod ring_size_tests {
    use super::*;

    #[test]
    fn readback_rows_pad_and_unpad() {
        assert_eq!(padded_row(2304 * 4), 2304 * 4);
        assert_eq!(padded_row(3024 * 4), 12288);
        assert_eq!(padded_row(1512 * 4), 6144);
        let (row, pitch) = (6usize, 8usize);
        let src: Vec<u8> = (0..pitch as u8 * 3).collect();
        let mut dst = vec![0u8; row * 3];
        unpad_rows(&mut dst, &src, row, pitch);
        assert_eq!(dst, [0, 1, 2, 3, 4, 5, 8, 9, 10, 11, 12, 13, 16, 17, 18, 19, 20, 21]);
    }

    #[test]
    fn tile_texels_from_records() {
        let rec = |v: u32| {
            let mut b = [0u8; 400];
            b[388..392].copy_from_slice(&v.to_le_bytes());
            b
        };
        let a = [rec(168), rec(168)];
        assert_eq!(tile_texels_of(a.iter().map(|t| &t[..])), Ok(168));
        let b = [rec(128), rec(168)];
        assert!(tile_texels_of(b.iter().map(|t| &t[..])).is_err());
        let c = [rec(100)];
        assert!(tile_texels_of(c.iter().map(|t| &t[..])).is_err());
    }
}
