//! Original SMAA anti-aliasing for the streamed-map traversal (925).
//!
//! The shipped game's "Anti Aliasing" setting selects 0 off, 1 FXAA, 2 SMAA 1x
//! (edge + morph only, not offered by the menu) and 3 SMAA T2x. The High and
//! VeryHigh presets (`graphicspresetdata.json`) store 3 (widget "SMAAT2x").
//! STATIC:
//! - Frame order: ... atmosphere -> tonemap (writes the tonemapped image) ->
//!   SMAA. Every pass is the original `vs_fullscreen_v` + one original PS.
//! - Edge `ps_smaa_edge_detection_p`: t10 = tonemapped colour (`ld` only);
//!   RT0 R8G8 edges, RT1 RGBA8 neighbour colour + direction code, both cleared
//!   to 0; stencil ALWAYS/REPLACE ref 8, masks 8; pixels without an edge discard.
//! - Morph `ps_smaa_morphological_antialiasing_p`: t10 = the original
//!   `data/hd/global/textures/smaa/SMAA_Texture.dds` (80x196 RGBA8 area +
//!   search tables), t11 edges, t12 neighbour texture, s1 = CLAMP[Texture
//!   Anisotropy]; RT = the tonemapped colour in place, blend colour
//!   SRC_ALPHA/INV_SRC_ALPHA, alpha ONE/ZERO; stencil EQUAL 8.
//! - Resolve `ps_smaa_resolve_p` permutation 0 (T2x only): t10 current SMAA 1x,
//!   t11 previous SMAA 1x, t12 velocity, t13 linear depth, t14 previous linear
//!   depth, t15 previous velocity, t16..t18 luma history n-1..n-3; RT0 the AA
//!   output, RT1 luma[i] (R8). Then copies: colour, linear depth and velocity
//!   into the previous-frame textures; ring index i = (i+1)&3.
//! - CB4 = [(1/W,1/H,W,H), (1,s1/s,s2/s,s3/s), 1/row1, (0.1,16i,8i,0.25),
//!   (parity,0,0,0)]; at the fixed 100% render scale rows 1 and 2 are 1.
//!   CB10[51].w = HDR output flag (0: SDR; 1 on a float AA target, which exists
//!   only on a linear chain, `display_hdr::smaa_hdr_flag`), CB10[53] =
//!   (f-n, 1/(f-n), n, 0).
//! - Jitter (T2x): table[frame & 1] = (-0.25, +0.25), (+0.25, -0.25)
//!   pixels, applied as a clip translation (2jx/W, 2jy/H) on the projection.
//!
//! Labelled host differences (none of them changes a source value):
//! - Colour format. The original allocates the tonemap target f360 and the
//!   resolve target f410 with the same engine format 0x29 (R11G11B10_FLOAT),
//!   with no HDR condition. The previous-colour copy has f360's format.
//!   The host colour format follows the AA target:
//!   - SDR chain (default): RGBA8Unorm. This is a host difference.
//!   - Linear chain with the final stage on (perf OP4 hook):
//!     Rg11b10Ufloat = F360. The colour copies, the T2x history and the resolve
//!     RT0 are then all R11G11B10, as in the original.
//!   - Linear chain with the final stage off: the Rgba16Float output. This is a
//!     host difference with more precision than the original R11G11B10.
//!   The original resolve RT0 is NOT RGBA16F.
//!   The edge pass reads a copy of the AA target; the morph blends into the AA
//!   target itself (SMAA 1x) or into the copy, and the T2x resolve writes the AA
//!   target (the original writes the separate f410 of the same format).
//! - Stencil: a host Stencil8 target cleared to 0 each frame (the original
//!   uses bit 3 of the scene depth-stencil; its clear site is unresolved).
//! - Velocity (T2x): the original velocity pass is not ported. A HOST
//!   transport writes camera-only velocity from the hardware depth (current
//!   jittered and previous unjittered view-projection), the background gets
//!   the velocity-clear value J[n]*(1/W,-1/H). The resolve reads the current
//!   velocity and depth at texel (0,0) only (original bytecode), so this
//!   differs from the original only at moving objects (t15 term).
//! - Resolve sampler: bound as nearest/clamp. Every resolve sample lands on a
//!   texel centre (snapped coordinates at the 100% scale), so bilinear equals
//!   nearest there, and the R32Float linear depth (896 host) is not filterable.
//! - History right after creation is zero (original initial content unresolved).
//! - Not ported: the velocity programs. The -0.5 LOD bias of AA >= 3 is
//!   established (925b) only for the particle materials (particle
//!   CB4[6].y, read by `sample_b`); it is inert in the Rust particle port, which
//!   uploads single-mip particle textures, so it is not applied.
use crate::{Error, Result, need};
use d2r_shader_iridia::{
    PreparedGraphics, PreparedShader, SourceIdentity, SourceShader, Stage, extract_original,
    shader_payload::ShaderPayload, resource_contract::*,
};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

fn bad(e: impl ToString) -> Error {
    Error::Invalid(format!("map smaa925: {}", e.to_string()))
}
pub type M4 = [f32; 16];

pub const SHADER_ROOT: &str = "artifacts/rust-migration192/shader/corpus42/source";
/// Original SMAA_Texture.dds, extracted unchanged from the local CASC
/// (`data/hd/global/textures/smaa/smaa_texture.dds`, ckey 3b1b929f...).
pub const SMAA_TEXTURE_PATH: &str =
    "artifacts/aa925/source/data/hd/global/textures/smaa/smaa_texture.dds";
pub const SMAA_TEXTURE_SHA256: &str =
    "e39368b885544538402c67bdf218b16a6073bac77e126528b7cfc6e65625ad9c";
pub const SMAA_TEXTURE_BYTES: usize = 62848;
pub const SMAA_TEXTURE_SIZE: (u32, u32) = (80, 196);
pub const CB3_BYTES: usize = 256;
pub const CB4_BYTES: usize = 256;
pub const CB10_BYTES: usize = 1536;
/// Stencil value/masks of the original edge and morph pipelines.
pub const STENCIL_BIT: u32 = 8;
/// Jitter table (pixels), indexed by frame & 1.
pub const T2X_JITTER: [[f32; 2]; 2] = [[-0.25, 0.25], [0.25, -0.25]];

/// The original AA byte values the port hosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum AaMode {
    Off,
    Smaa1x,
    SmaaT2x,
}
impl AaMode {
    pub fn from_setting(v: u32) -> Result<Self> {
        match v {
            0 => Ok(Self::Off),
            2 => Ok(Self::Smaa1x),
            3 => Ok(Self::SmaaT2x),
            1 => Err(bad("AA 1 (FXAA) is not hosted")),
            _ => Err(bad(format!("AA setting {v} not hosted (0, 2, 3)"))),
        }
    }
    /// `D2R_ANTIALIASING` = original AA byte (0, 2, 3). Default 3 = the High/VeryHigh preset.
    /// dlsskeys UI11: a live value set by [`set_live_aa`] wins over the env (the env sets the start).
    pub fn from_env() -> Result<Self> {
        if let Some(v) = live_aa() {
            return Self::from_setting(v);
        }
        match std::env::var("D2R_ANTIALIASING") {
            Ok(v) => Self::from_setting(v.trim().parse().map_err(|_| bad("D2R_ANTIALIASING must be 0, 2 or 3"))?),
            Err(_) => Ok(Self::SmaaT2x),
        }
    }
    pub fn setting(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Smaa1x => 2,
            Self::SmaaT2x => 3,
        }
    }
}

/// dlsskeys UI11: live AA byte (0, 2, 3); u32::MAX = none (the env decides). Set by the viewer's live
/// video switch between two frames, read by every [`AaMode::from_env`] caller (SMAA, the display tonemap).
static LIVE_AA: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
pub fn set_live_aa(v: Option<u32>) -> Result<()> {
    if let Some(v) = v {
        AaMode::from_setting(v)?;
    }
    LIVE_AA.store(v.unwrap_or(u32::MAX), std::sync::atomic::Ordering::SeqCst);
    Ok(())
}
pub fn live_aa() -> Option<u32> {
    Some(LIVE_AA.load(std::sync::atomic::Ordering::SeqCst)).filter(|v| *v != u32::MAX)
}

// ------------------------------------------------------- original sources ----
fn ps(path: &str, sha: &str, bytes: u64, offset: u64, count: u64, dxbc: &str) -> SourceIdentity {
    SourceIdentity {
        path: path.into(),
        resource_sha256: sha.into(),
        resource_bytes: bytes,
        offset,
        byte_count: count,
        dxbc_sha256: dxbc.into(),
        stage: Stage::Fragment,
    }
}
pub fn vs_identity() -> SourceIdentity {
    SourceIdentity {
        path: "data/hd/shaders/vs_fullscreen_v.bin".into(),
        resource_sha256: "a266bd1a1ca6e1822b5841168b2ef518ffc2e87be2942f0e96713bc333195742".into(),
        resource_bytes: 720,
        offset: 236,
        byte_count: 484,
        dxbc_sha256: "1564f4db2b4f0b7dab1e4348b36a414f6c68ad8503775bc74b14b5af86c3e302".into(),
        stage: Stage::Vertex,
    }
}
pub fn edge_identity() -> SourceIdentity {
    ps(
        "data/hd/shaders/ps_smaa_edge_detection_p.bin",
        "7f7b1012f8f0f8d82e0cb22fa834641e610214cc46162e76bd02b1b489bdc621",
        16124,
        236,
        15888,
        "9618c2ab5e0e3d23eecad476eda1289f93a0adbc409e642a347e0944251f3f86",
    )
}
pub fn morph_identity() -> SourceIdentity {
    ps(
        "data/hd/shaders/ps_smaa_morphological_antialiasing_p.bin",
        "a68ee2cc3bc7e376aee8da55ba71fcb0f846dabb6d12ba91b103ee9f36089e06",
        17724,
        236,
        17488,
        "f0879d22664b0cf1bcf08050e382d92c19c1b1b68c09fc428ea9eeb710f885ba",
    )
}
/// Resolve permutation 0 (AA 3; 1/2 are the unreachable AA 4/5 upsample modes).
pub fn resolve_identity() -> SourceIdentity {
    ps(
        "data/hd/shaders/ps_smaa_resolve_p.bin",
        "e3bfb67ef6e6889c3c08beeae898a9aaefca04a115966ea7024435f05f4d79ed",
        30860,
        328,
        8940,
        "ee8f8e8244958f0cfe5b62afa3812192c550b70bd7d61da43b3ef59b79ae5acb",
    )
}
fn source(repo: &Path, id: &SourceIdentity) -> Result<SourceShader> {
    extract_original(id, |name| Ok(d2r_assets::gamefiles::read_under(&repo.join(SHADER_ROOT), name)?)).map_err(bad)
}
fn row(class: RegisterClass, register: u32, group: u32, binding: u32, resource: ResourceContractKind) -> ResourceContract {
    ResourceContract { class, register, space: 0, count: 1, group, binding, resource }
}
fn tex2d() -> ResourceContractKind {
    ResourceContractKind::Texture { dimension: "d2".into(), arrayed: false, multisampled: false, sample: "float".into() }
}
fn cb(bytes: usize) -> ResourceContractKind {
    ResourceContractKind::ConstantBuffer { bound_bytes: bytes as u32 }
}
fn sampler() -> ResourceContractKind {
    ResourceContractKind::Sampler { comparison: false }
}
/// VS b3 (group 0 binding 3); PS registers follow the 885 convention
/// (b n -> n, t n -> 32+n, s n -> 64+n) in group 1.
pub fn vertex_contract() -> CallerContract {
    CallerContract { revision: RESOURCE_REVISION.into(), resources: vec![row(RegisterClass::ConstantBuffer, 3, 0, 3, cb(CB3_BYTES))] }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Pass {
    Edge,
    Morph,
    Resolve,
}
pub fn pixel_contract(p: Pass) -> CallerContract {
    use RegisterClass::*;
    let resources = match p {
        Pass::Edge => vec![row(ConstantBuffer, 10, 1, 10, cb(CB10_BYTES)), row(ShaderResource, 10, 1, 42, tex2d())],
        Pass::Morph => vec![
            row(ConstantBuffer, 4, 1, 4, cb(CB4_BYTES)),
            row(ShaderResource, 10, 1, 42, tex2d()),
            row(ShaderResource, 11, 1, 43, tex2d()),
            row(ShaderResource, 12, 1, 44, tex2d()),
            row(Sampler, 1, 1, 65, sampler()),
        ],
        Pass::Resolve => {
            let mut r = vec![row(ConstantBuffer, 4, 1, 4, cb(CB4_BYTES)), row(ConstantBuffer, 10, 1, 10, cb(CB10_BYTES))];
            r.extend((10..=18).map(|t| row(ShaderResource, t, 1, 32 + t, tex2d())));
            r.push(row(Sampler, 1, 1, 65, sampler()));
            r
        }
    };
    CallerContract { revision: RESOURCE_REVISION.into(), resources }
}
fn identity(p: Pass) -> SourceIdentity {
    match p {
        Pass::Edge => edge_identity(),
        Pass::Morph => morph_identity(),
        Pass::Resolve => resolve_identity(),
    }
}
fn spirv(s: &PreparedShader) -> Result<&[u32]> {
    s.validate_artifact().map_err(bad)?;
    match s.payload() {
        ShaderPayload::ControlledSpirv { words, .. } => Ok(words),
        _ => Err(bad("controlled original SPIR-V payload required")),
    }
}

/// Immutable prepared original SMAA pairs (shared by every host instance).
pub struct SmaaPrograms {
    pairs: Vec<(Pass, PreparedGraphics)>,
    pub receipt: serde_json::Value,
}
impl SmaaPrograms {
    /// CPU-only Iridia controlled lift of the three original pairs.
    pub fn prepare(repo: &Path, limits: &wgpu::Limits) -> Result<Arc<Self>> {
        let started = std::time::Instant::now();
        let target = crate::map_display::target(limits, false);
        let vs = source(repo, &vs_identity())?;
        let mut pairs = vec![];
        let mut stages = serde_json::Map::new();
        for p in [Pass::Edge, Pass::Morph, Pass::Resolve] {
            let px = source(repo, &identity(p))?;
            let profile = format!("smaa925:{p:?}");
            let g = d2r_shader_iridia::prepare_controlled_graphics(
                &profile,
                &vs,
                &px,
                &vertex_contract(),
                &pixel_contract(p),
                &crate::map_display::draw_contract(),
                &target,
                None,
            )
            .map_err(|e| bad(format!("{p:?} pair: {e}")))?;
            g.validate_for_profile(&profile, vs.identity(), px.identity()).map_err(bad)?;
            for s in [&g.vertex, &g.fragment] {
                need(!crate::map_atmosphere::declares_float_controls2(spirv(s)?), "FloatControls2 payload needs the 882 precise owner")?;
            }
            stages.insert(format!("{p:?}"), serde_json::json!({
                "vertex_source": g.vertex.identity().source, "pixel_source": g.fragment.identity().source,
                "vertex_spirv_sha256": g.vertex.identity().payload_bytes_sha256, "pixel_spirv_sha256": g.fragment.identity().payload_bytes_sha256, // stored digests
            }));
            pairs.push((p, g));
        }
        let receipt = serde_json::json!({
            "schema": "map-smaa925-programs-v1",
            "iridia_adapter_revision": d2r_shader_iridia::ADAPTER_REVISION,
            "build_identity_note": "standalone reference-only Iridia build (same status as the 885 display programs)",
            "pairs": stages, "target": target,
            "preparation_ms": started.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Arc::new(Self { pairs, receipt }))
    }
    fn pair(&self, p: Pass) -> &PreparedGraphics {
        &self.pairs.iter().find(|(q, _)| *q == p).expect("all three original pairs prepared").1
    }
}

// --------------------------------------------------------- original data ----
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
/// RGBA8 payload of the original SMAA_Texture.dds (legacy 124-byte header,
/// 80x196, 1 mip, 32 bpp R/G/B/A masks 0xff.. = R8G8B8A8_UNORM).
pub fn smaa_texture(bytes: &[u8]) -> Result<Vec<u8>> {
    need(bytes.len() == SMAA_TEXTURE_BYTES && hex(&Sha256::digest(bytes)) == SMAA_TEXTURE_SHA256, "pinned original SMAA_Texture.dds bytes")?;
    let u = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    need(&bytes[..4] == b"DDS " && u(4) == 124, "DDS legacy header")?;
    need(u(12) == SMAA_TEXTURE_SIZE.1 && u(16) == SMAA_TEXTURE_SIZE.0, "80x196")?;
    need(u(88) == 32 && u(92) == 0xff && u(96) == 0xff00 && u(100) == 0xff0000 && u(104) == 0xff00_0000, "R8G8B8A8 masks")?;
    let n = (SMAA_TEXTURE_SIZE.0 * SMAA_TEXTURE_SIZE.1 * 4) as usize;
    Ok(bytes[128..128 + n].to_vec())
}
fn put(b: &mut [u8], row: usize, v: [f32; 4]) {
    for (i, x) in v.iter().enumerate() {
        b[row * 16 + i * 4..row * 16 + i * 4 + 4].copy_from_slice(&x.to_le_bytes());
    }
}
fn put_u(b: &mut [u8], row: usize, col: usize, v: u32) {
    b[row * 16 + col * 4..row * 16 + col * 4 + 4].copy_from_slice(&v.to_le_bytes());
}
/// CB4 as written at the fixed 100% render scale (stack-allocated).
fn cb4_array(size: (u32, u32), parity: u32) -> [u8; CB4_BYTES] {
    let mut b = [0u8; CB4_BYTES];
    let (w, h) = (size.0 as f32, size.1 as f32);
    put(&mut b, 0, [1. / w, 1. / h, w, h]);
    put(&mut b, 1, [1.; 4]);
    put(&mut b, 2, [1.; 4]);
    put(&mut b, 3, [0.1, 0., 0., 0.25]);
    put_u(&mut b, 3, 1, 16);
    put_u(&mut b, 3, 2, 8);
    put_u(&mut b, 4, 0, parity);
    b
}
/// CB4 as written at the fixed 100% render scale.
pub fn cb4(size: (u32, u32), parity: u32) -> Vec<u8> {
    cb4_array(size, parity).to_vec()
}
/// CB10 rows read by the SMAA programs: [51].w = HDR flag (SDR 0), [53].
pub fn cb10(projection: &M4) -> Result<Vec<u8>> {
    cb10_hdr(projection, 0)
}
fn cb10_hdr_from_nf((n, f): (f32, f32), hdr_flag: u32) -> [u8; CB10_BYTES] {
    let mut b = [0u8; CB10_BYTES];
    put_u(&mut b, 51, 3, hdr_flag);
    put(&mut b, 53, [f - n, 1. / (f - n), n, 0.]);
    b
}
/// [`cb10`] with [51].w = `hdr_flag` (the renderer's HDR byte;
/// 1 selects the PQ perception in the edge and resolve passes).
pub fn cb10_hdr(projection: &M4, hdr_flag: u32) -> Result<Vec<u8>> {
    Ok(cb10_hdr_from_nf(crate::map_atmosphere::near_far(projection)?, hdr_flag).to_vec())
}
/// Clip translation of the T2x jitter on a row-vector projection: P * T,
/// T = identity with row 3 = (2jx/W, 2jy/H, 0, 1).
pub fn jittered(projection: &M4, jitter_px: [f32; 2], size: (u32, u32)) -> M4 {
    let (tx, ty) = (2. * jitter_px[0] / size.0 as f32, 2. * jitter_px[1] / size.1 as f32);
    let mut p = *projection;
    for r in 0..4 {
        p[r * 4] += projection[r * 4 + 3] * tx;
        p[r * 4 + 1] += projection[r * 4 + 3] * ty;
    }
    p
}
fn mul(a: &M4, b: &M4) -> M4 {
    let mut o = [0f32; 16];
    for r in 0..4 {
        for c in 0..4 {
            o[r * 4 + c] = (0..4).map(|k| a[r * 4 + k] as f64 * b[k * 4 + c] as f64).sum::<f64>() as f32;
        }
    }
    o
}
fn inverse(m: &M4) -> Result<M4> {
    let mut s = [[0f64; 8]; 4];
    for r in 0..4 {
        for c in 0..4 {
            s[r][c] = m[r * 4 + c] as f64;
        }
        s[r][4 + r] = 1.;
    }
    for c in 0..4 {
        let p = (c..4).max_by(|x, y| s[*x][c].abs().total_cmp(&s[*y][c].abs())).unwrap();
        need(s[p][c].abs() > 1e-12, "singular view-projection")?;
        s.swap(c, p);
        let d = s[c][c];
        for k in 0..8 {
            s[c][k] /= d;
        }
        for r in 0..4 {
            if r != c {
                let f = s[r][c];
                for k in 0..8 {
                    s[r][k] -= f * s[c][k];
                }
            }
        }
    }
    let mut o = [0f32; 16];
    for r in 0..4 {
        for c in 0..4 {
            o[r * 4 + c] = s[r][4 + c] as f32;
        }
    }
    Ok(o)
}

/// HOST transport (T2x): camera-only velocity from the hardware depth.
pub const VELOCITY_TRANSPORT_WGSL: &str = r#"
// Authored HOST transport (925), not an original shader: the original
// ps_*_velocity_p pass is not ported. Encoding of the original velocity
// target: (SV_Position - previous pixel) / size, y down; background = the
// ps_velocity_clear_p value J[n] * (1/W, -1/H).
struct P { inv_cur: mat4x4<f32>, prev: mat4x4<f32>, size: vec4<f32>, background: vec4<f32> }
@group(0) @binding(0) var hardware: texture_depth_2d;
@group(0) @binding(1) var<uniform> p: P;
@vertex fn vertex(@builtin(vertex_index) id: u32) -> @builtin(position) vec4<f32> {
    var x: f32 = -1.0; var y: f32 = -1.0;
    if id == 2u { x = 3.0; }
    if id == 1u { y = 3.0; }
    return vec4<f32>(x, y, 0.0, 1.0);
}
@fragment fn fragment(@builtin(position) q: vec4<f32>) -> @location(0) vec2<f32> {
    let z = textureLoad(hardware, vec2<i32>(q.xy), 0);
    if z <= 0.0 { return p.background.xy; } // reversed-Z background
    let ndc = vec4<f32>(q.x * p.size.z * 2.0 - 1.0, 1.0 - q.y * p.size.w * 2.0, z, 1.0);
    let w = p.inv_cur * ndc;
    let c = p.prev * vec4<f32>(w.xyz / w.w, 1.0);
    let prev_px = vec2<f32>((c.x / c.w + 1.0) * 0.5 * p.size.x, (1.0 - c.y / c.w) * 0.5 * p.size.y);
    return (q.xy - prev_px) * p.size.zw;
}
"#;

// ------------------------------------------------------------ GPU timing ----
const TS_PASSES: usize = 4; // velocity, edge, morph, resolve
const TS_RING: usize = 4;
/// Opt-in GPU timestamp pairs (`<env>=1`), read back without stalling the frame.
/// 925b: off by default; the per-frame query resolve, copy and map_async add
/// host CPU time (wiki page, CPU frame cost).
pub(crate) struct Timing {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    ring: Vec<(wgpu::Buffer, Arc<AtomicU8>)>, // 0 free, 1 written, 2 mapping, 3 ready
    period_ns: f64,
    passes: usize,
    samples: Vec<Vec<f64>>,
    current: Option<usize>,
}
impl Timing {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue, passes: usize, env: &str, label: &str) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) || !std::env::var(env).is_ok_and(|v| v == "1") {
            return None;
        }
        let n = (2 * passes) as u64;
        Some(Self {
            set: device.create_query_set(&wgpu::QuerySetDescriptor { label: Some(&format!("{label} timestamps")), ty: wgpu::QueryType::Timestamp, count: n as u32 }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor { label: Some(&format!("{label} timestamp resolve")), size: n * 8, usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false }),
            ring: (0..TS_RING)
                .map(|_| (device.create_buffer(&wgpu::BufferDescriptor { label: Some(&format!("{label} timestamp readback")), size: n * 8, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }), Arc::new(AtomicU8::new(0))))
                .collect(),
            period_ns: queue.get_timestamp_period() as f64,
            passes,
            samples: vec![],
            current: None,
        })
    }
    /// Collect finished readbacks, start maps of earlier frames, pick a slot.
    pub(crate) fn begin(&mut self) {
        for (b, st) in &self.ring {
            if st.load(Ordering::Acquire) == 3 {
                let Ok(view) = b.slice(..).get_mapped_range() else {
                    st.store(0, Ordering::Release);
                    continue;
                };
                let v: Vec<u64> = view.chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
                drop(view);
                b.unmap();
                let row = (0..self.passes).map(|i| if v[2 * i + 1] > v[2 * i] { (v[2 * i + 1] - v[2 * i]) as f64 * self.period_ns * 1e-6 } else { f64::NAN }).collect();
                self.samples.push(row);
                st.store(0, Ordering::Release);
            }
        }
        for (b, st) in &self.ring {
            if st.load(Ordering::Acquire) == 1 {
                st.store(2, Ordering::Release);
                let s = st.clone();
                b.slice(..).map_async(wgpu::MapMode::Read, move |r| s.store(if r.is_ok() { 3 } else { 0 }, Ordering::Release));
            }
        }
        self.current = self.ring.iter().position(|(_, st)| st.load(Ordering::Acquire) == 0);
    }
    fn writes(&self, pass: usize) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.current.map(|_| wgpu::RenderPassTimestampWrites { query_set: &self.set, beginning_of_pass_write_index: Some(2 * pass as u32), end_of_pass_write_index: Some(2 * pass as u32 + 1) })
    }
    /// Start of a pair spanning several render passes (first pass).
    pub(crate) fn writes_begin(&self, pass: usize) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.current.map(|_| wgpu::RenderPassTimestampWrites { query_set: &self.set, beginning_of_pass_write_index: Some(2 * pass as u32), end_of_pass_write_index: None })
    }
    /// End of a pair spanning several render passes (last pass).
    pub(crate) fn writes_end(&self, pass: usize) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.current.map(|_| wgpu::RenderPassTimestampWrites { query_set: &self.set, beginning_of_pass_write_index: None, end_of_pass_write_index: Some(2 * pass as u32 + 1) })
    }
    pub(crate) fn end(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(k) = self.current.take() {
            let n = (2 * self.passes) as u32;
            encoder.resolve_query_set(&self.set, 0..n, &self.resolve, 0);
            encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.ring[k].0, 0, n as u64 * 8);
            self.ring[k].1.store(1, Ordering::Release);
        }
    }
    /// {name: {n, p50, p99}} per pair (ms).
    pub(crate) fn percentiles(&self, names: &[&str]) -> serde_json::Value {
        let mut o = serde_json::Map::new();
        for (i, n) in names.iter().enumerate() {
            let mut v: Vec<f64> = self.samples.iter().map(|s| s[i]).filter(|x| x.is_finite()).collect();
            v.sort_by(f64::total_cmp);
            let p = |q: f64| if v.is_empty() { serde_json::Value::Null } else { v[((v.len() - 1) as f64 * q).round() as usize].into() };
            o.insert(n.to_string(), serde_json::json!({"n": v.len(), "p50": p(0.5), "p99": p(0.99)}));
        }
        o.into()
    }
}

// ------------------------------------------------------------------ GPU -----
fn entry(binding: u32, visibility: wgpu::ShaderStages, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None }
}
fn ubo(size: usize) -> wgpu::BindingType {
    wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(size as u64) }
}
fn tex(filterable: bool) -> wgpu::BindingType {
    wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }
}
fn stencil_face(compare: wgpu::CompareFunction, pass: wgpu::StencilOperation) -> wgpu::StencilFaceState {
    wgpu::StencilFaceState { compare, fail_op: wgpu::StencilOperation::Keep, depth_fail_op: wgpu::StencilOperation::Keep, pass_op: pass }
}
fn stencil_state(compare: wgpu::CompareFunction, pass: wgpu::StencilOperation) -> wgpu::DepthStencilState {
    let f = stencil_face(compare, pass);
    wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Stencil8,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::Always),
        stencil: wgpu::StencilState { front: f, back: f, read_mask: STENCIL_BIT, write_mask: STENCIL_BIT },
        bias: Default::default(),
    }
}

/// Per-frame CPU state.
#[derive(Clone, Debug, serde::Serialize)]
pub struct SmaaFrame {
    pub frame: u64,
    pub jitter_px: [f32; 2],
    pub ring_index: u32,
    pub parity: u32,
}

/// Pure-CPU ping-pong parity tracker for SMAA T2x direct-tonemap handoff.
#[derive(Debug)]
pub(crate) struct TonemapSlotTracker {
    expected_slot: AtomicU8,
    direct_slot: AtomicU8,
}

const NO_DIRECT_SLOT: u8 = u8::MAX;

impl TonemapSlotTracker {
    pub(crate) const fn new() -> Self {
        Self {
            expected_slot: AtomicU8::new(0),
            direct_slot: AtomicU8::new(NO_DIRECT_SLOT),
        }
    }

    pub(crate) fn expected_slot(&self) -> usize {
        (self.expected_slot.load(Ordering::Acquire) & 1) as usize
    }

    pub(crate) fn mark_direct_slot(&self, slot: usize) {
        self.direct_slot.store((slot & 1) as u8, Ordering::Release);
    }

    pub(crate) fn take_direct_slot(&self) -> Option<usize> {
        let v = self.direct_slot.swap(NO_DIRECT_SLOT, Ordering::AcqRel);
        (v != NO_DIRECT_SLOT).then_some((v & 1) as usize)
    }

    pub(crate) fn set_expected_slot(&self, slot: usize) {
        self.expected_slot.store((slot & 1) as u8, Ordering::Release);
    }
}

/// Shared handoff letting `MapDisplay` tonemap directly into SMAA T2x's active `color[c]`
/// texture view, avoiding a full-resolution copy from the AA target before edge detection.
pub(crate) struct TonemapBridge {
    output: wgpu::Texture,
    color_views: [wgpu::TextureView; 2],
    slots: TonemapSlotTracker,
}

impl TonemapBridge {
    fn new(output: wgpu::Texture, color_views: [wgpu::TextureView; 2]) -> Arc<Self> {
        TONEMAP_BRIDGE_COUNT.fetch_add(1, Ordering::Relaxed);
        let arc = Arc::new(Self {
            output,
            color_views,
            slots: TonemapSlotTracker::new(),
        });
        let mut list = TONEMAP_BRIDGES.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|w| w.strong_count() > 0);
        list.push(Arc::downgrade(&arc));
        arc
    }

    /// Selects the active SMAA ping-pong colour view for tonemapping and records that it was
    /// written directly so SMAA skips the `output -> color[c]` copy on this frame.
    pub(crate) fn acquire_tonemap_view(&self) -> &wgpu::TextureView {
        let slot = self.slots.expected_slot();
        self.slots.mark_direct_slot(slot);
        &self.color_views[slot]
    }

    fn take_direct_slot(&self) -> Option<usize> {
        self.slots.take_direct_slot()
    }

    fn set_expected_slot(&self, slot: usize) {
        self.slots.set_expected_slot(slot);
    }
}

impl Drop for TonemapBridge {
    fn drop(&mut self) {
        TONEMAP_BRIDGE_COUNT.fetch_sub(1, Ordering::Relaxed);
    }
}

static TONEMAP_BRIDGES: Mutex<Vec<Weak<TonemapBridge>>> = Mutex::new(Vec::new());
static TONEMAP_BRIDGE_COUNT: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn has_tonemap_bridges() -> bool {
    TONEMAP_BRIDGE_COUNT.load(Ordering::Relaxed) > 0
}

pub(crate) fn lookup_tonemap_bridge(output: &wgpu::Texture) -> Option<Weak<TonemapBridge>> {
    if !has_tonemap_bridges() {
        return None;
    }
    let mut list = TONEMAP_BRIDGES.lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|w| w.strong_count() > 0);
    list.iter()
        .filter_map(|w| w.upgrade().map(|arc| (w, arc)))
        .find(|(_, arc)| arc.output == *output)
        .map(|(w, _)| w.clone())
}

fn overwrite_load_op() -> wgpu::LoadOp<wgpu::Color> {
    // SAFETY: full-screen passes cover every target pixel with blending disabled and no discard.
    wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() })
}

/// Pure-CPU ping-pong parity and ring index mapping for SMAA T2x frame scheduling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PingPongFrameIndices {
    pub ring: usize,
    pub parity: usize,
    pub color_current: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    pub color_previous: usize,
    pub depth_current: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    pub depth_previous: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    pub luma_history: [usize; 3],
}

pub(crate) fn ping_pong_frame_indices(ring: u32, parity: u32, pingpong: bool, depth_slot: usize) -> PingPongFrameIndices {
    let r = (ring & 3) as usize;
    let p = (parity & 1) as usize;
    let c = if pingpong { r & 1 } else { 0 };
    let d = depth_slot & 1;
    PingPongFrameIndices {
        ring: r,
        parity: p,
        color_current: c,
        color_previous: c ^ 1,
        depth_current: d,
        depth_previous: d ^ 1,
        luma_history: [(r + 3) & 3, (r + 2) & 3, (r + 1) & 3],
    }
}

pub struct MapSmaa {
    pub mode: AaMode,
    gpu: Option<Box<Gpu>>,
    view_proj: Option<(M4, M4)>,      // (current jittered VP, current unjittered VP)
    prev_view_proj: Option<M4>,       // previous unjittered VP
    cb10_nf: Option<(u32, u32)>,      // (near.to_bits(), far.to_bits())
    frame: u64,
    ring: u32,
    parity: u32,
    executions: u64,
    pub receipt: serde_json::Value,
}
/// Skip redundant per-frame `SMAA` `cb10`/`cb4` queue writes, avoid
/// per-frame heap allocs in `SMAA`/`ASSAO`, and cache `D2R_WEAPONCAST_SHADOW` + `root0`
/// writes in `weaponcast`. Off: `D2R_POST_FAST=0`.
pub const POST_FAST_ENV: &str = "D2R_POST_FAST";

pub fn post_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(POST_FAST_ENV).map_or(true, |v| v.trim() != "0"))
}

struct Gpu {
    size: (u32, u32),
    #[allow(dead_code)]
    edges: wgpu::Texture,
    output: wgpu::Texture,
    /// [current, previous] colour and velocity pairs. With the ping-pong on,
    /// frame `ring` writes index `ring & 1` and reads the other as the previous frame (no copies); off: index 0
    /// is current and index 1 receives the former end-of-frame copies.
    color: [wgpu::Texture; 2],
    linear_depth: wgpu::Texture,
    prev_depth: Option<wgpu::Texture>,
    depth_parity: Option<Arc<crate::map_atmosphere::DepthParity>>,
    velocity: [wgpu::Texture; 2],
    color_view: [wgpu::TextureView; 2],
    edges_view: wgpu::TextureView,
    neighbour_view: wgpu::TextureView,
    stencil_view: wgpu::TextureView,
    velocity_view: [wgpu::TextureView; 2],
    output_view: wgpu::TextureView,
    luma_views: Vec<wgpu::TextureView>,
    quad: wgpu::Buffer,
    _cb4: [wgpu::Buffer; 2],
    cb10: wgpu::Buffer,
    transport_params: wgpu::Buffer,
    vertex_group: wgpu::BindGroup,
    edge_group: [wgpu::BindGroup; 2],
    edge_group_output: Option<wgpu::BindGroup>,
    morph_group: [wgpu::BindGroup; 2],
    resolve_groups: [[wgpu::BindGroup; 2]; 4],
    transport_group: wgpu::BindGroup,
    tonemap_bridge: Option<Arc<TonemapBridge>>,
    edge: wgpu::RenderPipeline,
    morph: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    transport: wgpu::RenderPipeline,
    timing: Option<Timing>,
    /// CB10 [51].w for this AA target (`display_hdr::smaa_hdr_flag`).
    hdr_flag: u32,
    cb10_last_nf: Option<(u32, u32)>,
}

impl MapSmaa {
    /// Mode from `D2R_ANTIALIASING` (default 3 = SMAA T2x, the High/VeryHigh preset).
    /// `output`: the tonemapped display target (RENDER_ATTACHMENT | COPY_SRC);
    /// `depth`: the scene's hardware D32 view (reversed-Z); `linear_depth`:
    /// the 896 normalized linear depth (R32Float, COPY_SRC | TEXTURE_BINDING).
    pub fn from_env(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, output: &wgpu::Texture, depth: &wgpu::TextureView, linear_depth: &wgpu::Texture) -> Result<Self> {
        Self::new(device, queue, repo, AaMode::from_env()?, output, depth, linear_depth)
    }
    /// prep B12 (start-up time): [`Self::from_env`] with the programs prepared ahead (a start
    /// thread, against the limits the device is opened with); `None` = prepared here, as before.
    pub fn from_env_with(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, programs: Option<Arc<SmaaPrograms>>, output: &wgpu::Texture, depth: &wgpu::TextureView, linear_depth: &wgpu::Texture) -> Result<Self> {
        Self::new_with(device, queue, repo, AaMode::from_env()?, programs, output, depth, linear_depth)
    }
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, mode: AaMode, output: &wgpu::Texture, depth: &wgpu::TextureView, linear_depth: &wgpu::Texture) -> Result<Self> {
        Self::new_with(device, queue, repo, mode, None, output, depth, linear_depth)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn new_with(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, mode: AaMode, programs: Option<Arc<SmaaPrograms>>, output: &wgpu::Texture, depth: &wgpu::TextureView, linear_depth: &wgpu::Texture) -> Result<Self> {
        let mut s = Self { mode, gpu: None, view_proj: None, prev_view_proj: None, cb10_nf: None, frame: 0, ring: 0, parity: 0, executions: 0, receipt: serde_json::json!({"mode": mode, "aa_setting": mode.setting()}) };
        if mode == AaMode::Off {
            return Ok(s);
        }
        let started = std::time::Instant::now();
        let programs = match programs {
            Some(p) => p,
            None => SmaaPrograms::prepare(repo, &device.limits())?,
        };
        let area = smaa_texture(&d2r_assets::gamefiles::read_under(&repo.join("artifacts/aa925/source"), "data/hd/global/textures/smaa/smaa_texture.dds")?)?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let gpu = Gpu::new(device, queue, repo, mode, &programs, &area, output, depth, linear_depth)?;
        if let Some(e) = pollster_block(scope.pop()) {
            return Err(bad(format!("GPU objects: {e}")));
        }
        s.receipt = serde_json::json!({
            "schema": "map-smaa925-v1",
            "mode": mode, "aa_setting": mode.setting(),
            "preset_note": "graphicspresetdata.json High/VeryHigh store Anti Aliasing widget 3 = SMAAT2x",
            "size": [gpu.size.0, gpu.size.1],
            "programs": programs.receipt,
            "smaa_texture": {"original_path": "data/hd/global/textures/smaa/SMAA_Texture.dds", "sha256": SMAA_TEXTURE_SHA256, "size": [80, 196], "format": "Rgba8Unorm"},
            "jitter_px": T2X_JITTER,
            "host_differences": [
                "colour: the 885 RGBA8Unorm tonemap output (copied for the edge input) instead of f360/f410 R11G11B10_FLOAT; AA result lands in the same output",
                "stencil: host Stencil8 cleared to 0 per frame (original: bit 3 of the scene depth-stencil, clear site unresolved)",
                "velocity (T2x): HOST camera-only transport from the hardware depth; original velocity programs not ported",
                "resolve sampler s1 bound nearest/clamp: every resolve sample is texel-centred at the 100% scale; R32Float linear depth is not filterable",
                "history zero-initialized; -0.5 particle LOD bias of AA 3 (established, particle CB4[6].y) inert with the single-mip particle port, not applied"
            ],
            "gpu_timestamps": gpu.timing.is_some(),
            "creation_ms": started.elapsed().as_secs_f64() * 1e3,
        });
        s.gpu = Some(Box::new(gpu));
        Ok(s)
    }
    /// Jitter of the frame (pixels); zero unless T2x.
    pub fn jitter_px(&self, frame: u64) -> [f32; 2] {
        if self.mode == AaMode::SmaaT2x { T2X_JITTER[(frame & 1) as usize] } else { [0., 0.] }
    }

    /// A point in the new basis is the previous point plus this translation.
    /// Undo the translation before projecting into the previous frame.
    pub fn translate_history_xz(&mut self, [dx, dz]: [f32; 2]) {
        if let Some(previous) = &mut self.prev_view_proj {
            for i in 0..4 {
                previous[12 + i] -= dx * previous[i] + dz * previous[8 + i];
            }
        }
    }
    /// Call once per frame before any scene pass: jitters `projection` in place
    /// (T2x) and records the frame's view-projection for the velocity transport.
    pub fn begin_frame(&mut self, view: &M4, projection: &mut M4, frame: u64) -> Result<()> {
        let Some(g) = self.gpu.as_ref() else { return Ok(()) };
        self.frame = frame;
        let plain = mul(view, projection);
        if self.mode == AaMode::SmaaT2x {
            *projection = jittered(projection, self.jitter_px(frame), g.size);
        }
        let (n, f) = crate::map_atmosphere::near_far(projection)?;
        self.cb10_nf = Some((n.to_bits(), f.to_bits()));
        self.view_proj = Some((mul(view, projection), plain));
        Ok(())
    }
    /// Records the AA passes after the tonemap (display output complete).
    pub fn encode(&mut self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder) -> Result<Option<SmaaFrame>> {
        let jitter = self.jitter_px(self.frame);
        let Some(g) = self.gpu.as_mut() else { return Ok(None) };
        let (cur, plain) = self.view_proj.take().ok_or_else(|| bad("begin_frame not called for this frame"))?;
        let (w, h) = g.size;
        let fast_post = post_fast_on();
        let nf_bits = self.cb10_nf.expect("set by begin_frame");
        if !fast_post || g.cb10_last_nf != Some(nf_bits) {
            let cb10_bytes = cb10_hdr_from_nf((f32::from_bits(nf_bits.0), f32::from_bits(nf_bits.1)), g.hdr_flag);
            crate::frame_upload::write(queue, &g.cb10, 0, &cb10_bytes);
            if fast_post {
                g.cb10_last_nf = Some(nf_bits);
            }
        }
        if let Some(t) = g.timing.as_mut() {
            t.begin();
        }
        let extent = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let pingpong = pingpong_on();
        let depth_slot_raw = if g.prev_depth.is_none() {
            g.depth_parity.as_ref().map_or((self.ring & 1) as usize, |p| p.current_slot())
        } else {
            0
        };
        let idx = ping_pong_frame_indices(self.ring, self.parity, pingpong, depth_slot_raw);
        let c = idx.color_current;
        let t2x = self.mode == AaMode::SmaaT2x;
        let parity_idx = idx.parity;
        let edge_group = if !t2x {
            if let Some(ref eg) = g.edge_group_output {
                eg
            } else {
                encoder.copy_texture_to_texture(g.output.as_image_copy(), g.color[c].as_image_copy(), extent);
                &g.edge_group[c]
            }
        } else {
            let direct_hit = g.tonemap_bridge.as_ref().and_then(|b| b.take_direct_slot()) == Some(c);
            if !direct_hit {
                encoder.copy_texture_to_texture(g.output.as_image_copy(), g.color[c].as_image_copy(), extent);
            }
            &g.edge_group[c]
        };
        if t2x {
            let j = jitter;
            let mut b = [0u8; 160];
            let inv = inverse(&cur)?;
            let prev = self.prev_view_proj.unwrap_or(plain);
            for (i, v) in inv.iter().chain(prev.iter()).enumerate() {
                b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            for (i, v) in [w as f32, h as f32, 1. / w as f32, 1. / h as f32, j[0] / w as f32, -j[1] / h as f32, 0., 0.].iter().enumerate() {
                b[128 + i * 4..132 + i * 4].copy_from_slice(&v.to_le_bytes());
            }
            crate::frame_upload::write(queue, &g.transport_params, 0, &b);
            let colors = [Some(wgpu::RenderPassColorAttachment { view: &g.velocity_view[c], depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: overwrite_load_op(), store: wgpu::StoreOp::Store } })];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("925 HOST camera-only velocity"), color_attachments: &colors, timestamp_writes: g.timing.as_ref().and_then(|t| t.writes(0)), ..Default::default() });
            pass.set_pipeline(&g.transport);
            pass.set_bind_group(0, &g.transport_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let clear = wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store };
            let colors = [
                Some(wgpu::RenderPassColorAttachment { view: &g.edges_view, depth_slice: None, resolve_target: None, ops: clear }),
                Some(wgpu::RenderPassColorAttachment { view: &g.neighbour_view, depth_slice: None, resolve_target: None, ops: clear }),
            ];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("925 ORIGINAL smaa_edge_detection"),
                color_attachments: &colors,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &g.stencil_view, depth_ops: None, stencil_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0), store: wgpu::StoreOp::Store }) }),
                timestamp_writes: g.timing.as_ref().and_then(|t| t.writes(1)),
                ..Default::default()
            });
            g.draw(&mut pass, &g.edge, edge_group);
        }
        {
            // In-place blend target: the output itself for SMAA 1x (morph reads only
            // t10..t12), the colour slot for T2x (the resolve's current t10).
            let target = if t2x { &g.color_view[c] } else { &g.output_view };
            let colors = [Some(wgpu::RenderPassColorAttachment { view: target, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("925 ORIGINAL smaa_morphological_antialiasing"),
                color_attachments: &colors,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &g.stencil_view, depth_ops: None, stencil_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Discard }) }),
                timestamp_writes: g.timing.as_ref().and_then(|t| t.writes(2)),
                ..Default::default()
            });
            g.draw(&mut pass, &g.morph, &g.morph_group[parity_idx]);
        }
        if t2x {
            let depth_slot = if g.prev_depth.is_none() { idx.depth_current } else { 0 };
            {
                let ops = wgpu::Operations { load: overwrite_load_op(), store: wgpu::StoreOp::Store };
                let colors = [
                    Some(wgpu::RenderPassColorAttachment { view: &g.output_view, depth_slice: None, resolve_target: None, ops }),
                    Some(wgpu::RenderPassColorAttachment { view: &g.luma_views[idx.ring], depth_slice: None, resolve_target: None, ops }),
                ];
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("925 ORIGINAL smaa_resolve permutation 0"), color_attachments: &colors, timestamp_writes: g.timing.as_ref().and_then(|t| t.writes(3)), ..Default::default() });
                g.draw(&mut pass, &g.resolve, &g.resolve_groups[idx.ring][depth_slot]);
            }
            if !pingpong {
                encoder.copy_texture_to_texture(g.color[0].as_image_copy(), g.color[1].as_image_copy(), extent);
                encoder.copy_texture_to_texture(g.velocity[0].as_image_copy(), g.velocity[1].as_image_copy(), extent);
            }
            if let Some(prev_depth) = &g.prev_depth {
                encoder.copy_texture_to_texture(g.linear_depth.as_image_copy(), prev_depth.as_image_copy(), extent);
            }
            self.prev_view_proj = Some(plain);
        }
        if let Some(t) = g.timing.as_mut() {
            t.end(encoder);
        }
        let row = SmaaFrame { frame: self.frame, jitter_px: jitter, ring_index: self.ring, parity: self.parity };
        self.parity ^= 1;
        self.ring = (self.ring + 1) & 3;
        if let Some(bridge) = &g.tonemap_bridge {
            bridge.set_expected_slot((self.ring & 1) as usize);
        }
        self.executions += 1;
        Ok(Some(row))
    }
    /// Receipt with per-pass GPU timing percentiles (ms) when timestamps exist.
    pub fn report(&self) -> serde_json::Value {
        let mut r = self.receipt.clone();
        r["executions"] = self.executions.into();
        if let Some(t) = self.gpu.as_ref().and_then(|g| g.timing.as_ref()) {
            r["gpu_ms"] = t.percentiles(&["velocity_host", "edge", "morph", "resolve"]);
        }
        r
    }
}
fn pollster_block<F: std::future::Future>(f: F) -> F::Output {
    crate::map_display::block(f)
}

/// SMAA T2x keeps the previous frame's colour and velocity by alternating two
/// textures each (frame `ring` writes index `ring & 1`, the resolve reads the other), instead of copying both
/// full-size targets at the end of every frame. Same textures, same contents per frame. ON unless
/// `D2R_AA_PINGPONG=0` (former copies).
pub fn pingpong_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_AA_PINGPONG").map_or(true, |v| v.trim() != "0");
        println!("906 AA_PINGPONG {} (SMAA T2x previous colour / velocity by alternating textures, no end-of-frame copies; D2R_AA_PINGPONG=0 = copies)", if on { "on" } else { "off" });
        on
    })
}

impl Gpu {
    #[allow(clippy::too_many_arguments)]
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, mode: AaMode, programs: &SmaaPrograms, area: &[u8], output: &wgpu::Texture, depth: &wgpu::TextureView, linear_depth: &wgpu::Texture) -> Result<Self> {
        use wgpu::util::DeviceExt;
        let sz = output.size();
        let size = (sz.width, sz.height);
        // RGBA8 (SDR chain) or a float AA target on a linear chain (original F360 R11G11B10, or the RGBA16F output with the final stage off).
        need(matches!(output.format(), wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rg11b10Ufloat | wgpu::TextureFormat::Rgba16Float) && output.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC), "output: RGBA8Unorm, Rg11b10Ufloat or Rgba16Float, RENDER_ATTACHMENT | COPY_SRC")?;
        let hdr_flag = crate::display_hdr::smaa_hdr_flag(output.format());
        let pingpong = pingpong_on();
        let ls = linear_depth.size();
        let depth_pingpong = pingpong && linear_depth.depth_or_array_layers() >= 2;
        need(
            (ls.width, ls.height) == size
                && linear_depth.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING)
                && (depth_pingpong || linear_depth.usage().contains(wgpu::TextureUsages::COPY_SRC)),
            "linear depth: output size, TEXTURE_BINDING (and COPY_SRC when single-layer)",
        )?;
        let extent = wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 };
        let make = |label: &str, format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
            device.create_texture(&wgpu::TextureDescriptor { label: Some(label), size: extent, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, texture_binding_view_dimension: None, view_formats: &[] })
        };
        use wgpu::TextureUsages as U;
        let rt = U::RENDER_ATTACHMENT | U::TEXTURE_BINDING;
        // Colour and velocity pairs (the same two textures each as before: current + previous).
        let color = [0, 1].map(|i| make(if i == 0 { "925 SMAA colour A (tonemapped copy; perf ping-pong)" } else { "925 SMAA colour B (previous; perf ping-pong)" }, output.format() /* RGBA8 SDR, float linear */, rt | U::COPY_DST | U::COPY_SRC));
        let edges = make("925 SMAA edges R8G8", wgpu::TextureFormat::Rg8Unorm, rt | U::COPY_SRC);
        let neighbour = make("925 SMAA neighbour colour + code", wgpu::TextureFormat::Rgba8Unorm, rt); // original engine format 31 in SDR and HDR (perf OP4: a linear neighbour clamps to [0, 1] as in the original)
        let stencil = make("925 SMAA stencil (host)", wgpu::TextureFormat::Stencil8, U::RENDER_ATTACHMENT);
        let velocity = [0, 1].map(|i| make(if i == 0 { "925 velocity R16G16 A (HOST camera-only; perf ping-pong)" } else { "925 velocity R16G16 B (previous; perf ping-pong)" }, wgpu::TextureFormat::Rg16Float, rt | U::COPY_SRC | U::COPY_DST));
        let prev_depth = (!depth_pingpong).then(|| make("925 previous linear depth", linear_depth.format(), U::TEXTURE_BINDING | U::COPY_DST));
        let depth_parity = if depth_pingpong {
            crate::map_atmosphere::lookup_depth_parity(linear_depth)
        } else {
            None
        };
        let luma: Vec<_> = (0..4).map(|i| make(&format!("925 SMAA Luma History {i}"), wgpu::TextureFormat::R8Unorm, rt)).collect();
        let area_tex = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor { label: Some("925 original SMAA_Texture"), size: wgpu::Extent3d { width: SMAA_TEXTURE_SIZE.0, height: SMAA_TEXTURE_SIZE.1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: U::TEXTURE_BINDING, texture_binding_view_dimension: None, view_formats: &[] },
            wgpu::util::TextureDataOrder::LayerMajor,
            area,
        );
        let v = |t: &wgpu::Texture| t.create_view(&Default::default());
        let (vs, fs) = (wgpu::ShaderStages::VERTEX, wgpu::ShaderStages::FRAGMENT);
        let layout = |label: &str, entries: &[wgpu::BindGroupLayoutEntry]| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries });
        let vertex_layout = layout("925 fullscreen b3", &[entry(3, vs | fs, ubo(CB3_BYTES))]);
        let edge_layout = layout("925 edge PS", &[entry(10, fs, ubo(CB10_BYTES)), entry(42, fs, tex(false))]);
        let filtering = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let morph_layout = layout("925 morph PS", &[entry(4, fs, ubo(CB4_BYTES)), entry(42, fs, tex(true)), entry(43, fs, tex(true)), entry(44, fs, tex(false)), entry(65, fs, filtering)]);
        let mut re = vec![entry(4, fs, ubo(CB4_BYTES)), entry(10, fs, ubo(CB10_BYTES))];
        re.extend((42..=50).map(|b| entry(b, fs, tex(false))));
        re.push(entry(65, fs, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering)));
        let resolve_layout = layout("925 resolve PS", &re);
        let buf = |label: &str, contents: &[u8]| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        let cb3 = buf("925 fullscreen CB3", &crate::actor_resolve::constants());
        // Static pre-initialized CB4 constant buffers for parity 0 and parity 1: zero per-frame uploads.
        let cb4_pair = [0u32, 1].map(|p| {
            let bytes = cb4_array(size, p);
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(if p == 0 { "SMAA CB4 parity 0" } else { "SMAA CB4 parity 1" }),
                contents: &bytes,
                usage: wgpu::BufferUsages::UNIFORM,
            })
        });
        let cb10_zero = [0u8; CB10_BYTES];
        let cb10b = buf("925 SMAA CB10", &cb10_zero);
        let quad = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("925 original resolve quad"), contents: &crate::map_display::quad_bytes(), usage: wgpu::BufferUsages::VERTEX });
        // s1 = CLAMP[Texture Anisotropy] of the original common table (922 quality 4).
        let table = crate::map_environment::original_sampler_table(repo)?;
        let s1 = table.iter().find(|s| s.register == 1).ok_or_else(|| bad("original table s1"))?;
        let morph_sampler = device.create_sampler(&crate::map_environment::wgpu_sampler(s1)?);
        let nearest = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("925 resolve s1 (texel-centred, nearest)"), ..Default::default() });
        let bg = |layout: &wgpu::BindGroupLayout, label: &str, entries: &[wgpu::BindGroupEntry]| device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout, entries });
        fn be(binding: u32, resource: wgpu::BindingResource<'_>) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry { binding, resource }
        }
        let vertex_group = bg(&vertex_layout, "925 b3", &[be(3, cb3.as_entire_binding())]);
        let output_view = v(output);
        let (color_v, edges_v, neighbour_v, area_v) = (color.each_ref().map(v), v(&edges), v(&neighbour), v(&area_tex));
        let edge_group = [0, 1].map(|c| bg(&edge_layout, "925 edge", &[be(10, cb10b.as_entire_binding()), be(42, wgpu::BindingResource::TextureView(&color_v[c]))]));
        let edge_group_output = output
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING)
            .then(|| bg(&edge_layout, "SMAA edge direct output", &[be(10, cb10b.as_entire_binding()), be(42, wgpu::BindingResource::TextureView(&output_view))]));
        let morph_group = [0, 1].map(|p| {
            bg(
                &morph_layout,
                "925 morph",
                &[
                    be(4, cb4_pair[p].as_entire_binding()),
                    be(42, wgpu::BindingResource::TextureView(&area_v)),
                    be(43, wgpu::BindingResource::TextureView(&edges_v)),
                    be(44, wgpu::BindingResource::TextureView(&neighbour_v)),
                    be(65, wgpu::BindingResource::Sampler(&morph_sampler)),
                ],
            )
        });
        let velocity_v = velocity.each_ref().map(v);
        let depth_views = if depth_pingpong {
            [0u32, 1].map(|layer| {
                linear_depth.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
        } else {
            [v(linear_depth), v(prev_depth.as_ref().expect("single-layer prev_depth"))]
        };
        let luma_v: Vec<_> = luma.iter().map(v).collect();
        let resolve_groups: [[wgpu::BindGroup; 2]; 4] = std::array::from_fn(|i| {
            let c = if pingpong { i & 1 } else { 0 };
            let parity_buf = &cb4_pair[i & 1];
            std::array::from_fn(|d| {
                let (cur_depth, prev_depth_view) = if depth_pingpong {
                    (&depth_views[d], &depth_views[d ^ 1])
                } else {
                    (&depth_views[0], &depth_views[1])
                };
                let tv = [
                    &color_v[c],
                    &color_v[c ^ 1],
                    &velocity_v[c],
                    cur_depth,
                    prev_depth_view,
                    &velocity_v[c ^ 1],
                    &luma_v[(i + 3) & 3],
                    &luma_v[(i + 2) & 3],
                    &luma_v[(i + 1) & 3],
                ];
                let mut e = vec![be(4, parity_buf.as_entire_binding()), be(10, cb10b.as_entire_binding())];
                e.extend(tv.iter().enumerate().map(|(k, t)| be(42 + k as u32, wgpu::BindingResource::TextureView(t))));
                e.push(be(65, wgpu::BindingResource::Sampler(&nearest)));
                bg(&resolve_layout, "925 resolve", &e)
            })
        });
        let tonemap_bridge = (mode == AaMode::SmaaT2x && pingpong && std::env::var_os("D2R_BENCH_PASS_TRACE").is_none())
            .then(|| TonemapBridge::new(output.clone(), color_v.clone()));
        let attributes = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 12, shader_location: 3 },
        ];
        let pipeline = |p: Pass, pl: &wgpu::BindGroupLayout, targets: &[Option<wgpu::ColorTargetState>], ds: Option<wgpu::DepthStencilState>| -> Result<wgpu::RenderPipeline> {
            let pair = programs.pair(p);
            let module = |s: &PreparedShader| -> Result<(wgpu::ShaderModule, String)> {
                Ok((crate::shader_checks::game_module(&device, wgpu::ShaderModuleDescriptor { label: Some("925 original SMAA program"), source: wgpu::ShaderSource::SpirV(Cow::Borrowed(spirv(s)?)) }), s.entry_point().map_err(bad)?.to_owned()))
            };
            let (vm, ve) = module(&pair.vertex)?;
            let (fm, fe) = module(&pair.fragment)?;
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("925 SMAA layout"), bind_group_layouts: &[Some(&vertex_layout), Some(pl)], immediate_size: 0 });
            Ok(device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(&format!("925 original {p:?}")),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &vm, entry_point: Some(&ve), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attributes })] },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Ccw, cull_mode: None, ..Default::default() },
                depth_stencil: ds,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState { module: &fm, entry_point: Some(&fe), compilation_options: Default::default(), targets }),
                multiview_mask: None,
                cache: None,
            }))
        };
        let opaque = |f: wgpu::TextureFormat| Some(wgpu::ColorTargetState { format: f, blend: None, write_mask: wgpu::ColorWrites::ALL });
        let edge = pipeline(Pass::Edge, &edge_layout, &[opaque(wgpu::TextureFormat::Rg8Unorm), opaque(wgpu::TextureFormat::Rgba8Unorm)], Some(stencil_state(wgpu::CompareFunction::Always, wgpu::StencilOperation::Replace)))?;
        let morph_blend = wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::SrcAlpha, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
            alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::Zero, operation: wgpu::BlendOperation::Add },
        };
        let morph = pipeline(Pass::Morph, &morph_layout, &[Some(wgpu::ColorTargetState { format: output.format() /* Morph blends into F360 */, blend: Some(morph_blend), write_mask: wgpu::ColorWrites::ALL })], Some(stencil_state(wgpu::CompareFunction::Equal, wgpu::StencilOperation::Keep)))?;
        let resolve = pipeline(Pass::Resolve, &resolve_layout, &[opaque(output.format()), opaque(wgpu::TextureFormat::R8Unorm)], None)?;
        // HOST camera-only velocity transport.
        let tshader = crate::shader_checks::module(&device, wgpu::ShaderModuleDescriptor { label: Some("925 HOST velocity transport"), source: wgpu::ShaderSource::Wgsl(VELOCITY_TRANSPORT_WGSL.into()) });
        let tlayout = layout("925 velocity transport", &[entry(0, fs, wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }), entry(1, fs, ubo(160))]);
        let transport_params = device.create_buffer(&wgpu::BufferDescriptor { label: Some("925 velocity transport params"), size: 160, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let transport_group = bg(&tlayout, "925 velocity transport", &[be(0, wgpu::BindingResource::TextureView(&crate::scene_marks::depth_read_view(depth))), be(1, transport_params.as_entire_binding())]);
        let tpl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("925 velocity transport"), bind_group_layouts: &[Some(&tlayout)], immediate_size: 0 });
        let transport = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("925 HOST velocity transport"),
            layout: Some(&tpl),
            vertex: wgpu::VertexState { module: &tshader, entry_point: Some("vertex"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &tshader, entry_point: Some("fragment"), compilation_options: Default::default(), targets: &[opaque(wgpu::TextureFormat::Rg16Float)] }),
            multiview_mask: None,
            cache: None,
        });
        Ok(Self {
            hdr_flag,
            cb10_last_nf: None,
            size,
            edges: edges.clone(),
            output: output.clone(),
            output_view,
            color_view: color_v,
            edges_view: edges_v,
            neighbour_view: neighbour_v,
            stencil_view: v(&stencil),
            velocity_view: velocity_v,
            luma_views: luma_v,
            color,
            linear_depth: linear_depth.clone(),
            prev_depth,
            depth_parity,
            velocity,
            quad,
            _cb4: cb4_pair,
            cb10: cb10b,
            transport_params,
            vertex_group,
            edge_group,
            edge_group_output,
            morph_group,
            resolve_groups,
            transport_group,
            tonemap_bridge,
            edge,
            morph,
            resolve,
            transport,
            timing: Timing::new(device, queue, TS_PASSES, "D2R_ANTIALIASING_GPU", "925 SMAA"),
        })
    }
    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline, group: &wgpu::BindGroup) {
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.vertex_group, &[]);
        pass.set_bind_group(1, group, &[]);
        pass.set_vertex_buffer(0, self.quad.slice(..));
        pass.set_stencil_reference(STENCIL_BIT);
        pass.set_viewport(0., 0., self.size.0 as f32, self.size.1 as f32, 0., 1.);
        pass.set_scissor_rect(0, 0, self.size.0, self.size.1);
        pass.draw(0..6, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_handoff_preserves_t2x_previous_projection() {
        let mut aa = MapSmaa { mode: AaMode::SmaaT2x, gpu: None, view_proj: None, prev_view_proj: None,
            cb10_nf: None, frame: 0, ring: 0, parity: 0, executions: 0, receipt: serde_json::Value::Null };
        let delta = [-5760., 5760.];
        aa.translate_history_xz(delta);
        assert!(aa.prev_view_proj.is_none());

        use crate::map_viewer as viewer;
        let camera = viewer::FlyCamera::original_pose([3043., 0., -247.]);
        let p = viewer::perspective(viewer::ORIGINAL_VFOV_DEG, viewer::DepthConvention::ReversedInfinite);
        let old = mul(&camera.view(), &p);
        aa.prev_view_proj = Some(old);
        aa.translate_history_xz(delta);
        let clip = |point: [f32; 4], m: M4| -> [f32; 4] {
            std::array::from_fn(|i| (0..4).map(|row| point[row] * m[row * 4 + i]).sum())
        };
        let prev = clip([3049., -1., -250., 1.], old);
        let moved = clip([3049. + delta[0], -1., -250. + delta[1], 1.], aa.prev_view_proj.unwrap());
        for i in 0..3 { assert!((prev[i] / prev[3] - moved[i] / moved[3]).abs() < 0.0001); }
    }

    #[test]
    fn jitter_is_a_clip_translation_of_w() {
        // Reversed infinite gameplay projection (row-vector, w = z_view).
        let mut p = [0f32; 16];
        p[0] = 18.75;
        p[5] = 33.333;
        p[11] = 1.;
        p[14] = 10.;
        let j = jittered(&p, [0.25, -0.25], (1920, 1080));
        let v = [3f32, -2., 900., 1.];
        let clip = |m: &M4| -> [f32; 4] { std::array::from_fn(|c| (0..4).map(|r| v[r] * m[r * 4 + c]).sum()) };
        let (a, b) = (clip(&p), clip(&j));
        assert!(((b[0] - a[0]) / a[3] - 0.5 / 1920.).abs() < 1e-7);
        assert!(((b[1] - a[1]) / a[3] + 0.5 / 1080.).abs() < 1e-7);
        assert_eq!((a[2], a[3]), (b[2], b[3]));
    }
    #[test]
    fn cb4_rows_at_full_scale() {
        let b = cb4((3840, 2160), 1);
        let f = |i: usize| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        let u = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!([f(0), f(1), f(2), f(3)], [1. / 3840., 1. / 2160., 3840., 2160.]);
        assert_eq!([f(4), f(7), f(8), f(11)], [1.; 4]);
        assert_eq!((f(12), u(13), u(14), f(15), u(16)), (0.1, 16, 8, 0.25, 1));
    }
    #[test]
    fn modes_follow_the_original_setting() {
        assert_eq!(AaMode::from_setting(3).unwrap(), AaMode::SmaaT2x);
        assert_eq!(AaMode::from_setting(2).unwrap(), AaMode::Smaa1x);
        assert!(AaMode::from_setting(1).is_err());
    }
    #[test]
    #[ignore = "requires the extracted original SMAA_Texture.dds and the corpus42 shaders (D2R_MAP_FIXTURE_ROOT)"]
    fn original_data_and_programs() {
        let root = std::path::PathBuf::from(std::env::var("D2R_MAP_FIXTURE_ROOT").unwrap());
        let px = smaa_texture(&std::fs::read(root.join(SMAA_TEXTURE_PATH)).unwrap()).unwrap();
        assert_eq!(px.len(), 80 * 196 * 4);
        assert!(px.chunks(4).all(|c| c[2] == 0 && c[3] == 255));
        SmaaPrograms::prepare(&root, &wgpu::Limits::default()).unwrap();
    }

    /// WARP (CPU) check of the original edge + morph programs on a synthetic
    /// high-contrast slanted edge: edges must be found and the morph must blend.
    #[test]
    #[ignore = "requires D2R_MAP_FIXTURE_ROOT (original data) and the DX12 WARP adapter"]
    fn warp_smaa1x_slanted_edge() {
        let root = std::path::PathBuf::from(std::env::var("D2R_MAP_FIXTURE_ROOT").unwrap());
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::DX12, ..wgpu::InstanceDescriptor::new_without_display_handle() });
        let adapter = crate::map_display::block(instance.enumerate_adapters(wgpu::Backends::DX12)).into_iter().find(|a| a.get_info().device_type == wgpu::DeviceType::Cpu).expect("WARP");
        let (device, queue) = crate::map_display::block(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let (w, h) = (256u32, 128u32);
        let ext = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let mk = |f: wgpu::TextureFormat, u: wgpu::TextureUsages| device.create_texture(&wgpu::TextureDescriptor { label: None, size: ext, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: f, usage: u, texture_binding_view_dimension: None, view_formats: &[] });
        use wgpu::TextureUsages as U;
        let out = mk(wgpu::TextureFormat::Rgba8Unorm, U::RENDER_ATTACHMENT | U::COPY_SRC | U::COPY_DST);
        let depth = mk(wgpu::TextureFormat::Depth32Float, U::TEXTURE_BINDING | U::RENDER_ATTACHMENT);
        let lin = mk(wgpu::TextureFormat::R32Float, U::TEXTURE_BINDING | U::COPY_SRC | U::RENDER_ATTACHMENT);
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let v = if (x as f32) > 40. + 0.3 * y as f32 { 200u8 } else { 20u8 };
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        queue.write_texture(out.as_image_copy(), &px, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) }, ext);
        let mut s = MapSmaa::new(&device, &queue, &root, AaMode::Smaa1x, &out, &depth.create_view(&Default::default()), &lin).unwrap();
        let mut p = [0f32; 16];
        p[0] = 18.75;
        p[5] = 33.333;
        p[11] = 1.;
        p[14] = 10.;
        let view = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 900., 1.];
        s.begin_frame(&view, &mut p, 0).unwrap();
        let mut e = device.create_command_encoder(&Default::default());
        s.encode(&queue, &mut e).unwrap();
        let read = |t: &wgpu::Texture, bpp: u32, e: &mut wgpu::CommandEncoder| {
            let b = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (w * h * bpp) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
            e.copy_texture_to_buffer(t.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &b, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * bpp), rows_per_image: Some(h) } }, ext);
            b
        };
        let ob = read(&out, 4, &mut e);
        let eb = read(&s.gpu.as_ref().unwrap().edges, 2, &mut e);
        queue.submit([e.finish()]);
        let get = |b: &wgpu::Buffer| {
            b.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            b.slice(..).get_mapped_range().unwrap().to_vec()
        };
        let (o, ed) = (get(&ob), get(&eb));
        let edge_px = ed.chunks(2).filter(|c| c[0] > 0 || c[1] > 0).count();
        let changed = o.chunks(4).zip(px.chunks(4)).filter(|(a, b)| a[0] != b[0]).count();
        let mids = o.chunks(4).filter(|c| c[0] > 25 && c[0] < 195).count();
        eprintln!("edge pixels {edge_px}, changed {changed}, intermediate {mids}");
        assert!(edge_px > 100, "edge pass found edges");
        assert!(mids > 50, "morph blended along the edge");
    }

    /// Private diagnostic: WGSL view of the lifted SPIR-V (written outside the repo tree).
    #[test]
    #[ignore = "diagnostic; requires D2R_MAP_FIXTURE_ROOT and D2R_ANTIALIASING_DUMP (output directory)"]
    fn dump_lifted_wgsl() {
        let root = std::path::PathBuf::from(std::env::var("D2R_MAP_FIXTURE_ROOT").unwrap());
        let out = std::path::PathBuf::from(std::env::var("D2R_ANTIALIASING_DUMP").unwrap());
        let progs = SmaaPrograms::prepare(&root, &wgpu::Limits::default()).unwrap();
        for (p, g) in &progs.pairs {
            for (stage, s) in [("vs", &g.vertex), ("ps", &g.fragment)] {
                let words = spirv(s).unwrap();
                let m = naga::front::spv::parse_u8_slice(bytemuck_words(words).as_slice(), &Default::default()).unwrap();
                let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&m).unwrap();
                let text = naga::back::wgsl::write_string(&m, &info, naga::back::wgsl::WriterFlags::empty()).unwrap();
                std::fs::write(out.join(format!("{p:?}-{stage}.wgsl")), text).unwrap();
            }
        }
    }
    fn bytemuck_words(w: &[u32]) -> Vec<u8> {
        w.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    /// WARP check of the T2x chain: camera-only velocity of a static camera equals the
    /// jitter (J*(1/W,-1/H), same as the velocity-clear value) and the resolve runs.
    #[test]
    #[ignore = "requires D2R_MAP_FIXTURE_ROOT (original data) and the DX12 WARP adapter"]
    fn warp_t2x_static_velocity() {
        let root = std::path::PathBuf::from(std::env::var("D2R_MAP_FIXTURE_ROOT").unwrap());
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::DX12, ..wgpu::InstanceDescriptor::new_without_display_handle() });
        let adapter = crate::map_display::block(instance.enumerate_adapters(wgpu::Backends::DX12)).into_iter().find(|a| a.get_info().device_type == wgpu::DeviceType::Cpu).expect("WARP");
        let (device, queue) = crate::map_display::block(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let (w, h) = (128u32, 64u32);
        let ext = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let mk = |f: wgpu::TextureFormat, u: wgpu::TextureUsages| device.create_texture(&wgpu::TextureDescriptor { label: None, size: ext, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: f, usage: u, texture_binding_view_dimension: None, view_formats: &[] });
        use wgpu::TextureUsages as U;
        let out = mk(wgpu::TextureFormat::Rgba8Unorm, U::RENDER_ATTACHMENT | U::COPY_SRC | U::COPY_DST);
        let depth = mk(wgpu::TextureFormat::Depth32Float, U::TEXTURE_BINDING | U::RENDER_ATTACHMENT);
        let lin = mk(wgpu::TextureFormat::R32Float, U::TEXTURE_BINDING | U::COPY_SRC | U::RENDER_ATTACHMENT);
        let dv = depth.create_view(&Default::default());
        let mut s = MapSmaa::new(&device, &queue, &root, AaMode::SmaaT2x, &out, &dv, &lin).unwrap();
        let mut p = [0f32; 16];
        p[0] = 18.75;
        p[5] = 33.333;
        p[11] = 1.;
        p[14] = 10.;
        let view = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 900., 1.];
        let mut last = vec![];
        for frame in 0..3u64 {
            let mut e = device.create_command_encoder(&Default::default());
            e.begin_render_pass(&wgpu::RenderPassDescriptor { label: None, color_attachments: &[], depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &dv, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(10. / 900.), store: wgpu::StoreOp::Store }), stencil_ops: None }), ..Default::default() });
            let mut pj = p;
            s.begin_frame(&view, &mut pj, frame).unwrap();
            s.encode(&queue, &mut e).unwrap();
            let b = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (w * h * 4) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
            e.copy_texture_to_buffer(s.gpu.as_ref().unwrap().velocity[if pingpong_on() { ((s.ring + 3) & 1) as usize } else { 0 }].as_image_copy(), /* The index this frame wrote (ring already advanced) */ wgpu::TexelCopyBufferInfo { buffer: &b, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) } }, ext);
            queue.submit([e.finish()]);
            b.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            last = b.slice(..).get_mapped_range().unwrap().to_vec();
            let j = T2X_JITTER[(frame & 1) as usize];
            let f16 = |b: &[u8]| {
                let h = u16::from_le_bytes([b[0], b[1]]) as u32;
                let (sgn, e, m) = (if h >> 15 == 1 { -1f32 } else { 1. }, (h >> 10) & 31, h & 1023);
                sgn * if e == 0 { m as f32 * 2f32.powi(-24) } else { (1. + m as f32 / 1024.) * 2f32.powi(e as i32 - 15) }
            };
            let (vx, vy) = (f16(&last[0..2]), f16(&last[2..4]));
            let (ex, ey) = (j[0] / w as f32, -j[1] / h as f32);
            eprintln!("frame {frame}: velocity(0,0) = ({vx}, {vy}), expected ({ex}, {ey})");
            assert!((vx - ex).abs() < 2e-4 && (vy - ey).abs() < 2e-4);
        }
        assert!(!last.is_empty());
    }

    #[test]
    fn post_fast_gate() {
        assert_eq!(POST_FAST_ENV, "D2R_POST_FAST");
        assert!(post_fast_on());
    }

    #[test]
    fn ping_pong_parity_and_depth_indices_alternate_across_ring_cycle() {
        let depth_slots = crate::map_atmosphere::DepthSlotTracker::new();
        let tonemap_slots = TonemapSlotTracker::new();
        let mut ring = 0u32;
        let mut parity = 0u32;

        for step in 0..8usize {
            let written_depth = depth_slots.advance_write();
            assert_eq!(written_depth, step & 1);

            let expected_color = tonemap_slots.expected_slot();
            assert_eq!(expected_color, (ring & 1) as usize);
            tonemap_slots.mark_direct_slot(expected_color);

            let idx = ping_pong_frame_indices(ring, parity, true, depth_slots.current_slot());
            assert_eq!(idx.ring, step & 3);
            assert_eq!(idx.parity, step & 1);
            assert_eq!(idx.color_current, step & 1);
            assert_eq!(idx.color_previous, (step & 1) ^ 1);
            assert_eq!(idx.depth_current, step & 1);
            assert_eq!(idx.depth_previous, (step & 1) ^ 1);
            assert!(!idx.luma_history.contains(&idx.ring));
            assert_eq!(tonemap_slots.take_direct_slot(), Some(idx.color_current));
            assert_eq!(tonemap_slots.take_direct_slot(), None);

            parity ^= 1;
            ring = (ring + 1) & 3;
            tonemap_slots.set_expected_slot((ring & 1) as usize);
        }

        // If a frame skips the atmosphere depth write, the reader still targets the last written slice.
        let held_depth = depth_slots.current_slot();
        let skipped = ping_pong_frame_indices(ring, parity, true, held_depth);
        assert_eq!(skipped.depth_current, held_depth);
        assert_eq!(skipped.depth_previous, held_depth ^ 1);

        // With ping-pong disabled, colour stays on slot 0 (current) / slot 1 (copied previous).
        let legacy = ping_pong_frame_indices(1, 1, false, 0);
        assert_eq!((legacy.color_current, legacy.color_previous), (0, 1));
    }

    #[test]
    fn static_cb4_and_stack_cb10_match_public_builders() {
        let p0 = cb4_array((2560, 1440), 0);
        let p1 = cb4_array((2560, 1440), 1);
        assert_eq!(p0.as_slice(), cb4((2560, 1440), 0).as_slice());
        assert_eq!(p1.as_slice(), cb4((2560, 1440), 1).as_slice());
        let diff_offsets: Vec<usize> = p0.iter().zip(p1.iter()).enumerate().filter_map(|(i, (a, b))| (a != b).then_some(i)).collect();
        assert_eq!(diff_offsets, vec![64]);

        let mut proj = [0f32; 16];
        proj[0] = 18.75;
        proj[5] = 33.333;
        proj[11] = 1.0;
        proj[14] = 10.0;
        let nf = crate::map_atmosphere::near_far(&proj).unwrap();
        assert_eq!(cb10_hdr_from_nf(nf, 0).as_slice(), cb10_hdr(&proj, 0).unwrap().as_slice());
        assert_eq!(cb10_hdr_from_nf(nf, 1).as_slice(), cb10_hdr(&proj, 1).unwrap().as_slice());
    }
}
