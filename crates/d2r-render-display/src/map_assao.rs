//! Original ASSAO ambient occlusion for the streamed-map traversal (925b).
//!
//! The shipped game's "Ambient Occlusion Quality" (0 off .. 5) drives an Intel
//! ASSAO (2016) backend with D2R changes; D2R quality q = Intel level q - 2.
//! The VeryHigh preset (`graphicspresetdata.json`, 922 table) and the user's
//! installed game store 4; High stores 3. STATIC:
//! - Frame step (task lambda 17), after the opaque pass: the
//!   original `vs/ps_linearize_depth` draws hardware depth F780 into the
//!   normalized linear depth F990; [three extra render lists draw into F990,
//!   UNRESOLVED, not drawn here]; ASSAO execute;
//!   then linearize again and the next module (HYPOTHESIS: the PPR
//!   family, which reads the linear depth), so the host runs ASSAO after the
//!   opaque passes (terrain, Standard props, grass) and before PPR / foliage.
//! - Pass sequence (three passes, then apply), every
//!   pass = the original `vs_fullscreen_v` + one original PS:
//!   1. `ps_assao_prepare_depths_p` v3 (LINEAR, PREPARE_DEPTH, no generated
//!      normals): F990 -> 4 deinterleaved half-res R16_FLOAT depths, mip 0.
//!   2. q >= 4: `ps_assao_prepare_depth_mip_p` for mips 1..3 of the four.
//!   3. per deinterleave pass p = 0..3: `ps_assao_generate_p` (q3: v2 LOD0 taps,
//!      q4: v3 mip taps) -> ping (R8G8 half); blurs = min(BlurPassCount, 6) = 3,
//!      wide = 1: `ps_assao_blur_p` v2 (SmartBlurWide) ping->pong, v1 (SmartBlur)
//!      pong->ping, v1 ping->AO array slice p.
//!   4. `ps_assao_apply_p` (q3: v1 NonSmart, q4: v2 Smart) at full resolution:
//!      RT0 = scene HDR colour F360 with blend (ZERO, SRC_COLOR) / (ZERO,
//!      SRC_ALPHA), mask RGB = multiply by f = 1 + w (ao - 1), w = F4C0.z (the
//!      opaque shaders' o1 AO weight); RT1 = FA40 (t42 of the alpha-blended
//!      foliage and hair variants), overwrite, mask R.
//! - Settings (renderer init, every quality): radius 3,
//!   shadow multiplier 1, power 3, clamp 1, horizon 0, fade 1e6..1.1e6,
//!   adaptive limit 1, 3 blur passes, sharpness 1, temporal offsets 0 / 1,
//!   detail 1, linear depth 1. CB4 formulas: [`cb4`].
//! - Samplers: s0 point clamp, s1 linear clamp, s2 point
//!   mirror, s3 point clamp ("viewport clamp").
//!
//! Labelled host differences (none changes a source value):
//! - F4C0 is the host's Rgba16Float "878 normal o1" target written by the
//!   original terrain and Standard prop programs (original: RGBA8_UNORM). The
//!   host grass pass does not bind o1, so grass pixels keep the normal and
//!   weight of the ground below (the original grass writes o1, z = 1).
//! - F990 / FA40 formats are
//!   UNRESOLVED: R32Float / R16Float here.
//! - Linear-depth rows: CB3[37] = (near, 0, 0, 0) of the host reversed
//!   infinite projection, CB10[53] = the gameplay linear-depth range (910
//!   item 2) as in the 893 PPR host. The generate pass undoes the same
//!   normalization, so only R16_FLOAT precision depends on it.
//! - AO (AUTHORED, labelled; precision only): the linear-depth range of
//!   CB10[53] is the game's (550, 1060) exactly when the frame projection is the
//!   original gameplay projection (the game's camera); every other camera (chase,
//!   free fly) uses (near plane of its projection, 1060) ([`depth_range`]).
//!   Reason (GPU A/B, light1124): with (550, 1060) a camera 30-45 HD from the ground
//!   normalises to about -1.0, where the R16_FLOAT half depths step by 2^-10 * 510
//!   = 0.498 HD of view depth; ASSAO reads each step as a crease (horizontal bands,
//!   measured spacing 0.485-0.512 HD). No pass of the chain saturates the value
//!   (linearize writes `(z - min) / (max - min)`, prepare only deinterleaves, the
//!   generate pass un-normalises with the same row), so values above 1.0 keep the
//!   fp16 relative precision and the upper bound stays 1060. `D2R_AO_RANGE=min,max`
//!   overrides (diagnostic), `D2R_AO_RANGE=game` forces the game's range.
//! - Zoom Z (a global, default 1.0, HYPOTHESIS: camera zoom) = 1.
//! - The three extra F990 render lists (flag 0x20000000) are not drawn.
//! - Full-screen passes use the host's 6-vertex quad (the original draws a
//!   3-vertex triangle); both cover the same pixels.
//! - The FA40 output is produced but not yet bound to the foliage t42 input
//!   (map_foliage owner).
use crate::{Error, Result, need};
use d2r_shader_iridia::{
    self as shader, PreparedGraphics, PreparedShader, SourceIdentity, SourceShader, Stage, extract_original,
    shader_payload::ShaderPayload, resource_contract::*,
};
use std::borrow::Cow;
use std::path::Path;

fn bad(e: impl ToString) -> Error {
    Error::Invalid(format!("map assao925: {}", e.to_string()))
}
pub type M4 = [f32; 16];

pub const SHADER_ROOT: &str = "artifacts/rust-migration192/shader/corpus42/source";
pub const CB3_BYTES: usize = 640; // CB3[38] declared
pub const CB4_BYTES: usize = 256; // 0xF0-byte original upload, CB4[15] declared
pub const CB10_BYTES: usize = 864; // CB10[54] declared
pub const VS_CB3_BYTES: usize = 256;

/// Original ASSAO settings written at renderer init.
#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Settings {
    pub radius: f32,
    pub shadow_multiplier: f32,
    pub shadow_power: f32,
    pub shadow_clamp: f32,
    pub horizon_angle_threshold: f32,
    pub fade_out_from: f32,
    pub fade_out_to: f32,
    pub adaptive_quality_limit: f32,
    pub blur_pass_count: u32,
    pub sharpness: f32,
    pub temporal_angle_offset: f32,
    pub temporal_radius_offset: f32,
    pub detail_shadow_strength: f32,
}
pub const SHIPPED: Settings = Settings {
    radius: 3.0,
    shadow_multiplier: 1.0,
    shadow_power: 3.0,
    shadow_clamp: 1.0,
    horizon_angle_threshold: 0.0,
    fade_out_from: 1_000_000.0,
    fade_out_to: 1_100_000.0,
    adaptive_quality_limit: 1.0,
    blur_pass_count: 3,
    sharpness: 1.0,
    temporal_angle_offset: 0.0,
    temporal_radius_offset: 1.0,
    detail_shadow_strength: 1.0,
};

/// Hosted original AO quality values (0 = Off, 1 = Low, 2 = Medium, 3 = High, 4 = VeryHigh).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum AoQuality {
    Off,
    Low,
    Medium,
    High,
    VeryHigh,
}
impl Default for AoQuality {
    fn default() -> Self {
        Self::DEFAULT
    }
}
impl AoQuality {
    /// Balanced default matching retail half-resolution AO budgets without paying VeryHigh's mip and wide-blur passes.
    pub const DEFAULT: Self = Self::Medium;

    pub fn from_setting(v: u32) -> Result<Self> {
        match v {
            0 => Ok(Self::Off),
            1 => Ok(Self::Low),
            2 => Ok(Self::Medium),
            3 => Ok(Self::High),
            4 => Ok(Self::VeryHigh),
            _ => Err(bad(format!("AO quality {v} not hosted (0..=4)"))),
        }
    }
    /// Parses a numeric (`0..=4`) or named (`off`, `low`, `medium`, `high`, `very_high`) AO quality value.
    pub fn parse(v: &str) -> Result<Self> {
        let s = v.trim();
        if let Ok(n) = s.parse::<u32>() {
            return Self::from_setting(n);
        }
        match s.to_ascii_lowercase().as_str() {
            "off" => Ok(Self::Off),
            "low" => Ok(Self::Low),
            "medium" | "med" => Ok(Self::Medium),
            "high" => Ok(Self::High),
            "very_high" | "very-high" | "veryhigh" => Ok(Self::VeryHigh),
            _ => Err(bad(format!("AO quality `{s}` must be 0..=4 or off|low|medium|high|very_high"))),
        }
    }
    /// Resolves AO quality from live UI override, `D2R_AO_QUALITY`, `D2R_AMBIENT_OCCLUSION`, or [`Self::DEFAULT`].
    pub fn from_env() -> Result<Self> {
        let ao_quality = std::env::var("D2R_AO_QUALITY").ok();
        let ambient = std::env::var("D2R_AMBIENT_OCCLUSION").ok();
        resolve_quality(live_ao(), ao_quality.as_deref(), ambient.as_deref())
    }
    pub fn setting(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
            Self::VeryHigh => 4,
        }
    }
}

/// Pure quality resolution helper: live value wins, then `D2R_AO_QUALITY`, then `D2R_AMBIENT_OCCLUSION`, then [`AoQuality::DEFAULT`].
pub fn resolve_quality(live: Option<u32>, ao_quality_env: Option<&str>, ambient_occlusion_env: Option<&str>) -> Result<AoQuality> {
    if let Some(v) = live {
        return AoQuality::from_setting(v);
    }
    if let Some(v) = ao_quality_env.map(str::trim).filter(|s| !s.is_empty()) {
        return AoQuality::parse(v);
    }
    if let Some(v) = ambient_occlusion_env.map(str::trim).filter(|s| !s.is_empty()) {
        return AoQuality::parse(v);
    }
    Ok(AoQuality::DEFAULT)
}

/// Parses a boolean environment flag such as `D2R_AO_HALF_RES`.
pub fn parse_half_res_flag(v: &str) -> Result<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => Err(bad(format!("D2R_AO_HALF_RES `{other}` must be 0|1|false|true"))),
    }
}

/// Returns true when `D2R_AO_HALF_RES` explicitly enables 2-slice half-resolution AO scaling.
pub fn half_res_from_env() -> bool {
    std::env::var("D2R_AO_HALF_RES")
        .ok()
        .and_then(|v| parse_half_res_flag(&v).ok())
        .unwrap_or(false)
}

/// Execution plan for one active ASSAO quality level and resolution mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct AoPassPlan {
    pub quality: AoQuality,
    /// True when ASSAO runs the retail 2-slice half-resolution path (slices 0 and 3,
    /// 2-target depth prepare, and half-res apply). Always true for `Low`, and opt-in
    /// via `D2R_AO_HALF_RES=1` for higher quality tiers.
    pub half_res: bool,
    /// Number of half-resolution depth targets prepared (2 in half-res, 4 in full-res).
    pub depth_targets: u32,
    /// Depth mip count per half-resolution target (4 for full-res VeryHigh, 1 otherwise).
    pub depth_mips: u32,
    /// Active deinterleaved slice count (2 in half-res, 4 in full-res).
    pub slice_count: usize,
    /// Blur passes executed per active slice.
    pub blur_passes: u32,
    /// True when the non-smart bilinear blur (`BLUR_V0`) is used instead of edge-aware `SmartBlur`.
    pub non_smart_blur: bool,
}
impl AoPassPlan {
    /// Active deinterleaved slice indices (`[0, 3]` in half-res, `[0, 1, 2, 3]` in full-res).
    pub fn slices(&self) -> &'static [usize] {
        if self.half_res { &[0, 3] } else { &[0, 1, 2, 3] }
    }
    /// Number of depth-mip generation passes executed per frame.
    pub fn depth_mip_passes(&self) -> u32 {
        self.depth_mips.saturating_sub(1)
    }
    /// Number of wide blur passes per slice (Intel schedule: `blur_passes.saturating_sub(2)` when smart blur is used).
    pub fn wide_blur_passes(&self) -> u32 {
        if self.non_smart_blur { 0 } else { self.blur_passes.saturating_sub(2) }
    }
    /// Number of ASSAO render passes per frame (excluding the upstream hardware-depth linearization pass).
    pub fn assao_pass_count(&self) -> u32 {
        1 + self.depth_mip_passes() + (self.slice_count as u32) * (1 + self.blur_passes) + 1
    }
    /// Total render passes recorded per frame including hardware-depth linearization.
    pub fn total_pass_count(&self) -> u32 {
        1 + self.assao_pass_count()
    }
    fn prepare_depths_prog(&self) -> Prog {
        if self.half_res { PREPARE_DEPTHS_V1 } else { PREPARE_DEPTHS_V3 }
    }
    fn generate_prog(&self) -> Prog {
        match self.quality {
            AoQuality::Off => unreachable!("pass plan is only built for active AO qualities"),
            AoQuality::Low => GENERATE_V0,
            AoQuality::Medium => GENERATE_V1,
            AoQuality::High => GENERATE_V2,
            AoQuality::VeryHigh => if self.half_res { GENERATE_V2 } else { GENERATE_V3 },
        }
    }
    fn apply_prog(&self) -> Prog {
        if self.half_res {
            APPLY_V0
        } else if self.quality == AoQuality::VeryHigh {
            APPLY_V2
        } else {
            APPLY_V1
        }
    }
}

/// Computes the deterministic ASSAO pass plan for `(quality, half_res_override)`.
pub fn pass_plan(quality: AoQuality, half_res_override: bool) -> Option<AoPassPlan> {
    let shipped_blurs = SHIPPED.blur_pass_count.min(6);
    match quality {
        AoQuality::Off => None,
        AoQuality::Low => Some(AoPassPlan {
            quality,
            half_res: true,
            depth_targets: 2,
            depth_mips: 1,
            slice_count: 2,
            blur_passes: 1,
            non_smart_blur: true,
        }),
        AoQuality::Medium => {
            let half_res = half_res_override;
            Some(AoPassPlan {
                quality,
                half_res,
                depth_targets: if half_res { 2 } else { 4 },
                depth_mips: 1,
                slice_count: if half_res { 2 } else { 4 },
                blur_passes: 1,
                non_smart_blur: false,
            })
        }
        AoQuality::High => {
            let half_res = half_res_override;
            Some(AoPassPlan {
                quality,
                half_res,
                depth_targets: if half_res { 2 } else { 4 },
                depth_mips: 1,
                slice_count: if half_res { 2 } else { 4 },
                blur_passes: shipped_blurs,
                non_smart_blur: false,
            })
        }
        AoQuality::VeryHigh => {
            let half_res = half_res_override;
            Some(AoPassPlan {
                quality,
                half_res,
                depth_targets: if half_res { 2 } else { 4 },
                depth_mips: if half_res { 1 } else { 4 },
                slice_count: if half_res { 2 } else { 4 },
                blur_passes: shipped_blurs,
                non_smart_blur: false,
            })
        }
    }
}

/// Live AO quality byte (`0..=4`); `u32::MAX` means unset (environment and default decide).
static LIVE_AO: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
pub fn set_live_ao(v: Option<u32>) -> Result<()> {
    if let Some(v) = v {
        AoQuality::from_setting(v)?;
    }
    LIVE_AO.store(v.unwrap_or(u32::MAX), std::sync::atomic::Ordering::SeqCst);
    Ok(())
}
pub fn live_ao() -> Option<u32> {
    Some(LIVE_AO.load(std::sync::atomic::Ordering::SeqCst)).filter(|v| *v != u32::MAX)
}

// ------------------------------------------------------- original sources ----
/// (path, package sha256, package bytes, offset, bytes, dxbc sha256).
type Prog = (&'static str, &'static str, u64, u64, u64, &'static str);
const PREPARE_DEPTHS_V1: Prog = ("data/hd/shaders/ps_assao_prepare_depths_p.bin", "f0ada94e513212a709fed3dbae1928f2af8d0f6336025aea725bac721a92f9d8", 38968, 1500, 468, "c7df628a0f156977909319845543eb7ed39c95e601b83d4e1c106b486b11f4f9");
const PREPARE_DEPTHS_V3: Prog = ("data/hd/shaders/ps_assao_prepare_depths_p.bin", "f0ada94e513212a709fed3dbae1928f2af8d0f6336025aea725bac721a92f9d8", 38968, 3780, 660, "730146f794a4a601cbd282a5bc369bc80dfc16da71b0948d5a6b584f707230a0");
/// The three DEPTH_MIP variants are byte-identical containers; v0 is used for every mip.
const DEPTH_MIP_V0: Prog = ("data/hd/shaders/ps_assao_prepare_depth_mip_p.bin", "66ff5b9893900f01abe5dd5981f9c571d7aff5d8d408000cd2c0757f1e52aa26", 10292, 316, 3264, "ff89078b3559a7a32e66ee95717b373871f6b44b66c3c7f4259d4dd7c026b18c");
const GENERATE_V0: Prog = ("data/hd/shaders/ps_assao_generate_p.bin", "918aa279e8cec290c6cd126c5d6555458dd54873af4126cd794c7358d28c9b77", 41364, 364, 4140, "8d861a5a1e01320534799137cce484a2f3de99b596608b581eb30264327e925b");
const GENERATE_V1: Prog = ("data/hd/shaders/ps_assao_generate_p.bin", "918aa279e8cec290c6cd126c5d6555458dd54873af4126cd794c7358d28c9b77", 41364, 4596, 5276, "ce766c0ac5612eca96bd8ff834d12274c363a4a2056ea7118ab39f16eb20a6fb");
const GENERATE_V2: Prog = ("data/hd/shaders/ps_assao_generate_p.bin", "918aa279e8cec290c6cd126c5d6555458dd54873af4126cd794c7358d28c9b77", 41364, 9964, 8580, "29bb9bb1a32c10b8f16931eb2a058e73cb892d6d9f1e2e1c160a78c99f66e83b");
const GENERATE_V3: Prog = ("data/hd/shaders/ps_assao_generate_p.bin", "918aa279e8cec290c6cd126c5d6555458dd54873af4126cd794c7358d28c9b77", 41364, 18636, 8708, "acfd04d802e01756e374d4e8d4f5244fd62ca74160321de1026fbaf2e99bb378");
const BLUR_V0: Prog = ("data/hd/shaders/ps_assao_blur_p.bin", "e8df153ecf99a10f05228a1e86145a84ce65439f3b7726f2687bf0eea8307146", 4300, 320, 744, "fba1e609c1a9832d7c83a251aa048e5dfd47526ca9411d08ea14b86ab602a3a4");
const BLUR_V1: Prog = ("data/hd/shaders/ps_assao_blur_p.bin", "e8df153ecf99a10f05228a1e86145a84ce65439f3b7726f2687bf0eea8307146", 4300, 1156, 1192, "4c3eee608b9e725bf2f703fa2c6c3b40e4c0a5557fbfc9d45fbeee8dced08153");
const BLUR_V2: Prog = ("data/hd/shaders/ps_assao_blur_p.bin", "e8df153ecf99a10f05228a1e86145a84ce65439f3b7726f2687bf0eea8307146", 4300, 2440, 1860, "5242d479f56f7a37b43e894b405a9e1d057145d9a9c58ed343edcba620504bf5");
const APPLY_V0: Prog = ("data/hd/shaders/ps_assao_apply_p.bin", "345c0688e2bfb5b457bc91b05f401c4f4e064af9dbf6eac707f5960e58f200bd", 4336, 320, 760, "789e284d4b71a926d27621d400d0b731b33d829f8189f05824a45a3c4f5044b8");
const APPLY_V1: Prog = ("data/hd/shaders/ps_assao_apply_p.bin", "345c0688e2bfb5b457bc91b05f401c4f4e064af9dbf6eac707f5960e58f200bd", 4336, 1172, 1000, "7cf3e412c50f7c0a74bfda7fdc151e6969af69d97649975b61265053082ec491");
const APPLY_V2: Prog = ("data/hd/shaders/ps_assao_apply_p.bin", "345c0688e2bfb5b457bc91b05f401c4f4e064af9dbf6eac707f5960e58f200bd", 4336, 2264, 2072, "531f870e071c2104bec8ee12bcbf5b041ec0072b120d7aded6ef363e864d0930");
const LINEARIZE_PS: Prog = ("data/hd/shaders/ps_linearize_depth.bin", "7fe8fc0867a3cd6b5c10c9c8707f520139dacacf0d0431096df57d470694ff9c", 864, 236, 628, "a6c75b5d63a38c94900d2a716d6382b0df9e3e9a7b68e98fd49b36474d91f5d2");
const LINEARIZE_VS: Prog = ("data/hd/shaders/vs_linearize_depth.bin", "0a36c37e85e19eaeadfeb100218cf1ff6c8aa6657897ad26dc1fafa081c85208", 664, 236, 428, "9f6f7828122a9304bfe64533f473b68c9f55541b112061d34383f453c57bc964");
const FULLSCREEN_VS: Prog = ("data/hd/shaders/vs_fullscreen_v.bin", "a266bd1a1ca6e1822b5841168b2ef518ffc2e87be2942f0e96713bc333195742", 720, 236, 484, "1564f4db2b4f0b7dab1e4348b36a414f6c68ad8503775bc74b14b5af86c3e302");

fn source(repo: &Path, p: &Prog, stage: Stage) -> Result<SourceShader> {
    let id = SourceIdentity { path: p.0.into(), resource_sha256: p.1.into(), resource_bytes: p.2, offset: p.3, byte_count: p.4, dxbc_sha256: p.5.into(), stage };
    extract_original(&id, |name| Ok(d2r_assets::gamefiles::read_under(&repo.join(SHADER_ROOT), name)?)).map_err(bad)
}

/// One declared original resource and its host binding (PS group 1: b n -> n,
/// t n -> 32 + n, s n -> 64 + n; VS group 0).
#[derive(Clone, Debug)]
struct Decl {
    class: RegisterClass,
    register: u32,
    binding: u32,
    bytes: u64,
    arrayed: bool,
}
fn binding(class: RegisterClass, register: u32) -> u32 {
    match class {
        RegisterClass::ConstantBuffer => register,
        RegisterClass::ShaderResource => 32 + register,
        RegisterClass::Sampler => 64 + register,
        RegisterClass::UnorderedAccess => 96 + register,
    }
}
/// Caller contract from the source inventory: every declaration bound.
fn contract(s: &SourceShader, group: u32, cb_bytes: impl Fn(u32, u64) -> u64) -> Result<(CallerContract, Vec<Decl>)> {
    let inv = shader::inspect_source(s).map_err(bad)?;
    let mut resources = vec![];
    let mut decls = vec![];
    for r in inv.interface["resources"].as_array().ok_or_else(|| bad("source resource inventory"))? {
        let reg = &r["provenance"]["d3d"];
        let register = reg["register"].as_u64().ok_or_else(|| bad("register"))? as u32;
        need(reg["space"] == 0 && r["count"] == 1, "ASSAO source resource space/array")?;
        let k = &r["kind"];
        let (class, resource, bytes, arrayed) = match reg["class"].as_str().unwrap_or("") {
            "constant_buffer" => {
                let size = k["constant_buffer"]["layout"]["size"].as_u64().ok_or_else(|| bad("CB size"))?;
                let bound = cb_bytes(register, size);
                need(bound >= size, "bound CB covers the declared rows")?;
                (RegisterClass::ConstantBuffer, ResourceContractKind::ConstantBuffer { bound_bytes: bound as u32 }, bound, false)
            }
            "shader_resource" => {
                let t = &k["texture"];
                let arrayed = t["arrayed"] == true;
                need(t["dim"] == "d2" && t["multisampled"] != true && t["sample"] == "float", "ASSAO SRVs are 2D float textures")?;
                (RegisterClass::ShaderResource, ResourceContractKind::Texture { dimension: "d2".into(), arrayed, multisampled: false, sample: "float".into() }, 0, arrayed)
            }
            "sampler" => {
                need(k["sampler"]["comparison"].as_bool() != Some(true), "ASSAO samplers are ordinary")?;
                (RegisterClass::Sampler, ResourceContractKind::Sampler { comparison: false }, 0, false)
            }
            c => return Err(bad(format!("unsupported ASSAO source resource class {c}{register}"))),
        };
        let b = binding(class, register);
        resources.push(ResourceContract { class, register, space: 0, count: 1, group, binding: b, resource });
        decls.push(Decl { class, register, binding: b, bytes, arrayed });
    }
    Ok((CallerContract { revision: RESOURCE_REVISION.into(), resources }, decls))
}
fn spirv(s: &PreparedShader) -> Result<&[u32]> {
    s.validate_artifact().map_err(bad)?;
    match s.payload() {
        ShaderPayload::ControlledSpirv { words, .. } => Ok(words),
        _ => Err(bad("controlled original SPIR-V payload required")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Pass {
    Linearize,
    PrepareDepths,
    DepthMip,
    Generate,
    BlurNonSmart,
    BlurSmart,
    BlurWide,
    Apply,
}
struct Program {
    pass: Pass,
    pair: PreparedGraphics,
    vs: Vec<Decl>,
    ps: Vec<Decl>,
}

/// Immutable prepared original ASSAO pairs for one quality and resolution mode (shared by every host instance).
pub struct AssaoPrograms {
    pub quality: AoQuality,
    pub plan: AoPassPlan,
    programs: Vec<Program>,
    pub receipt: serde_json::Value,
}
impl AssaoPrograms {
    /// CPU-only controlled lift of the original pairs used at `quality` (`Low..=VeryHigh`), honoring `D2R_AO_HALF_RES`.
    pub fn prepare(repo: &Path, limits: &wgpu::Limits, quality: AoQuality) -> Result<Self> {
        Self::prepare_with_half_res(repo, limits, quality, half_res_from_env())
    }
    /// CPU-only controlled lift of the original pairs used for `(quality, half_res_override)`.
    pub fn prepare_with_half_res(repo: &Path, limits: &wgpu::Limits, quality: AoQuality, half_res_override: bool) -> Result<Self> {
        let plan = pass_plan(quality, half_res_override).ok_or_else(|| bad("programs require active AO quality (1..=4)"))?;
        let started = std::time::Instant::now();
        let target = crate::map_display::target(limits, false);
        let mut list: Vec<(Pass, Prog, Prog)> = vec![
            (Pass::Linearize, LINEARIZE_VS, LINEARIZE_PS),
            (Pass::PrepareDepths, FULLSCREEN_VS, plan.prepare_depths_prog()),
        ];
        if plan.depth_mip_passes() > 0 {
            list.push((Pass::DepthMip, FULLSCREEN_VS, DEPTH_MIP_V0));
        }
        list.push((Pass::Generate, FULLSCREEN_VS, plan.generate_prog()));
        if plan.non_smart_blur {
            list.push((Pass::BlurNonSmart, FULLSCREEN_VS, BLUR_V0));
        } else {
            list.push((Pass::BlurSmart, FULLSCREEN_VS, BLUR_V1));
            if plan.wide_blur_passes() > 0 {
                list.push((Pass::BlurWide, FULLSCREEN_VS, BLUR_V2));
            }
        }
        list.push((Pass::Apply, FULLSCREEN_VS, plan.apply_prog()));
        let mut programs = vec![];
        let mut stages = serde_json::Map::new();
        for (pass, v, p) in list {
            let vs = source(repo, &v, Stage::Vertex)?;
            let px = source(repo, &p, Stage::Fragment)?;
            let (vc, vd) = contract(&vs, 0, |_, _| VS_CB3_BYTES as u64)?;
            let (pc, pd) = contract(&px, 1, |reg, size| match reg {
                3 => CB3_BYTES as u64,
                4 => CB4_BYTES as u64,
                10 => CB10_BYTES as u64,
                _ => size,
            })?;
            let profile = format!("assao:{pass:?}");
            let g = shader::prepare_controlled_graphics(&profile, &vs, &px, &vc, &pc, &crate::map_display::draw_contract(), &target, None)
                .map_err(|e| bad(format!("{pass:?} pair: {e}")))?;
            g.validate_for_profile(&profile, vs.identity(), px.identity()).map_err(bad)?;
            for s in [&g.vertex, &g.fragment] {
                need(!crate::map_atmosphere::declares_float_controls2(spirv(s)?), "FloatControls2 payload requires the precise owner")?;
            }
            stages.insert(format!("{pass:?}"), serde_json::json!({
                "vertex": v.0, "pixel": p.0, "pixel_dxbc_sha256": p.5,
                "vertex_spirv_sha256": g.vertex.identity().payload_bytes_sha256, "pixel_spirv_sha256": g.fragment.identity().payload_bytes_sha256, // stored digests
            }));
            programs.push(Program { pass, pair: g, vs: vd, ps: pd });
        }
        let receipt = serde_json::json!({
            "schema": "map-assao-programs-v1",
            "quality": quality, "ao_setting": quality.setting(),
            "plan": plan,
            "iridia_adapter_revision": shader::ADAPTER_REVISION,
            "pairs": stages,
            "preparation_ms": started.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Self { quality, plan, programs, receipt })
    }
    fn get(&self, p: Pass) -> &Program {
        self.programs.iter().find(|q| q.pass == p).expect("requested ASSAO pass prepared")
    }
}

// ------------------------------------------------------------ constants ----
fn put(b: &mut [u8], row: usize, v: [f32; 4]) {
    for (i, x) in v.iter().enumerate() {
        b[row * 16 + i * 4..row * 16 + i * 4 + 4].copy_from_slice(&x.to_le_bytes());
    }
}
fn put_i(b: &mut [u8], row: usize, col: usize, v: i32) {
    b[row * 16 + col * 4..row * 16 + col * 4 + 4].copy_from_slice(&v.to_le_bytes());
}
/// Writes CB4 packed for `pass` (`0..=3`) into `b` without heap allocation.
pub fn write_cb4_into(b: &mut [u8; CB4_BYTES], size: (u32, u32), p00: f32, p11: f32, quality: u32, pass: u32, zoom: f32, s: &Settings) {
    b.fill(0);
    let (w, h) = (size.0 as f32, size.1 as f32);
    let (hw, hh) = ((size.0 >> 1).max(1) as f32, (size.1 >> 1).max(1) as f32);
    let (qw, qh) = ((size.0 >> 2).max(1) as f32, (size.1 >> 2).max(1) as f32);
    let (tx, ty) = (1. / p00, 1. / p11);
    let mut radius = s.radius.clamp(0., 100_000.) * zoom.sqrt();
    let mut near = s.radius * 1.2;
    if quality <= 2 {
        near *= 1.5;
        if quality < 2 {
            radius *= 0.8;
        }
    }
    near /= ty;
    let (px, py) = ((pass % 2) as f32, (pass / 2) as f32);
    put(b, 0, [1. / w, 1. / h, 1. / hw, 1. / hh]);
    put(b, 1, [tx, ty, 2. * tx, -2. * ty]);
    put(b, 2, [-tx, ty, 0., 0.]);
    put_i(b, 2, 2, (pass % 2) as i32);
    put_i(b, 2, 3, (pass / 2) as i32);
    put(b, 3, [px / w, py / h, 2. / w, 2. / h]);
    put(b, 4, [0.5 / w, 0.5 / h, radius, (s.shadow_multiplier * 4.3).clamp(0., 10.)]);
    let d = s.fade_out_to - s.fade_out_from;
    put(b, 5, [s.shadow_power.clamp(0., 10.), s.shadow_clamp.clamp(0., 1.), -1. / d, s.fade_out_from / d + 1.]);
    put(b, 6, [s.horizon_angle_threshold.clamp(0., 1.), 1. / near, 0.9992, -1. / radius]);
    put(b, 7, [9. / (qw * qh * 255.), s.adaptive_quality_limit, (1. - s.sharpness).clamp(0., 1.), 0.]);
    put_i(b, 7, 3, pass as i32);
    put(b, 8, [1. / qw, 1. / qh, 0., 0.]);
    const SUB_PASS: [u32; 5] = [0, 1, 4, 3, 2];
    for (sp, &k) in SUB_PASS.iter().enumerate() {
        let a = (pass as f32 + k as f32 / 5.) * std::f32::consts::FRAC_PI_2 + s.temporal_angle_offset;
        let sc = (1. + (pass as f32 - 1.5 + (k as f32 - 2.) / 5.) * 0.07) * s.temporal_radius_offset;
        let (sa, ca) = a.sin_cos();
        put(b, 9 + sp, [sc * ca, -sc * sa, -sc * sa, -sc * ca]);
    }
    put(b, 14, [2., -1., s.detail_shadow_strength, 0.]);
}
/// CB4 as packed for `pass` (0..3). `p00`/`p11` = projection diagonal, `zoom` = the global zoom.
pub fn cb4(size: (u32, u32), p00: f32, p11: f32, quality: u32, pass: u32, zoom: f32, s: &Settings) -> Vec<u8> {
    let mut b = [0u8; CB4_BYTES];
    write_cb4_into(&mut b, size, p00, p11, quality, pass, zoom, s);
    b.to_vec()
}
/// Extracts the CB3[37] linear-depth row from `projection` without heap allocation.
pub fn cb3_depth_row(projection: &M4) -> Result<[f32; 4]> {
    if crate::camera::is_reversed_orthographic(projection) {
        return Ok(crate::camera::depth_row(projection));
    }
    need(projection[10].abs() < 1e-6 && projection[11] == 1. && projection[15] == 0. && projection[14] > 0., "host reversed infinite perspective projection")?;
    Ok([projection[14], 0., 0., 0.])
}
/// Writes CB3 linear-depth rows into `b` without heap allocation.
pub fn write_cb3_into(b: &mut [u8; CB3_BYTES], depth_row: [f32; 4]) {
    b.fill(0);
    put(b, 3, [1., 1., 0., 0.]);
    put(b, 37, depth_row);
}
/// Linear-depth rows of the host reversed infinite projection (row vectors,
/// w = z_view, d = near / z): CB3[37] = (near, 0, 0, perspective 0) and the
/// VS rows CB3[2].zw = 0, CB3[3].xy = 1 (full-target UV).
pub fn cb3(projection: &M4) -> Result<Vec<u8>> {
    let row = cb3_depth_row(projection)?;
    let mut b = [0u8; CB3_BYTES];
    write_cb3_into(&mut b, row);
    Ok(b.to_vec())
}
/// Writes CB10[53] for a linear-depth range `(min, max)` into `b` without heap allocation.
pub fn write_cb10_range_into(b: &mut [u8; CB10_BYTES], range: (f32, f32)) {
    b.fill(0);
    put(b, 53, crate::map_terrain::cb10_53(range));
}
pub fn cb10() -> Vec<u8> {
    cb10_range(crate::map_terrain::GAMEPLAY_LINEAR_DEPTH_RANGE)
}
/// CB10 with CB10[53] of a linear-depth range (min, max).
pub fn cb10_range(range: (f32, f32)) -> Vec<u8> {
    let mut b = [0u8; CB10_BYTES];
    write_cb10_range_into(&mut b, range);
    b.to_vec()
}

/// Linear depth texture and the projection and normalization rows used to populate it.
pub struct LinearDepthTarget<'a> {
    pub view: &'a wgpu::TextureView,
    pub camera_row: &'a [u8],
    pub range_row: [f32; 4],
}

/// AO: which camera the frame uses, for the CB10[53] linear-depth range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum AoCamera {
    /// The game's camera iff the projection is the original gameplay projection
    /// (P11 = `map_terrain::GAMEPLAY_P11`, near = `GAMEPLAY_NEAR`), else authored.
    Auto,
    /// The game's camera: the game's range (550, 1060).
    Original,
    /// A non-original camera (chase, free fly): AUTHORED (near, 1060).
    Authored,
}
/// Where a [`depth_range`] came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum RangeSource {
    Game,
    /// AUTHORED for a non-original camera (precision only).
    Authored,
    /// `D2R_AO_RANGE` (diagnostic).
    Override,
}
/// Parses `D2R_AO_RANGE`: `game`, or `min,max` (finite, 0 < min < max).
pub fn parse_range(v: &str) -> Result<Option<(f32, f32)>> {
    let v = v.trim();
    if v.eq_ignore_ascii_case("game") {
        return Ok(Some(crate::map_terrain::GAMEPLAY_LINEAR_DEPTH_RANGE));
    }
    let r: Vec<f32> = v.split(',').map(|x| x.trim().parse::<f32>()).collect::<std::result::Result<_, _>>().map_err(|_| bad(format!("D2R_AO_RANGE={v}: `game` or `min,max`")))?;
    need(r.len() == 2 && r.iter().all(|x| x.is_finite()) && r[0] > 0. && r[1] > r[0], "D2R_AO_RANGE: `game` or finite `min,max` with 0 < min < max")?;
    Ok(Some((r[0], r[1])))
}
fn range_override() -> Result<Option<(f32, f32)>> {
    static O: std::sync::OnceLock<std::result::Result<Option<(f32, f32)>, String>> = std::sync::OnceLock::new();
    O.get_or_init(|| match std::env::var("D2R_AO_RANGE") {
        Ok(v) => parse_range(&v).map_err(|e| e.to_string()),
        Err(_) => Ok(None),
    })
    .clone()
    .map_err(bad)
}
/// True when `projection` (host reversed infinite, row vectors) is the original
/// gameplay projection: P11 = 1/0.03 (vertical FOV 2 atan 0.03) and near 10.
pub fn is_original_projection(projection: &M4) -> bool {
    use crate::map_terrain::{GAMEPLAY_NEAR, GAMEPLAY_P11};
    crate::camera::is_reversed_orthographic(projection) || (projection[5] / GAMEPLAY_P11 - 1.).abs() < 1e-4 && (projection[14] - GAMEPLAY_NEAR).abs() < 1e-4
}
/// AO: the CB10[53] range for a camera and its projection, without the override:
/// the game's (550, 1060) for the game's camera, else AUTHORED (near, max(1060, 2 near)).
pub fn depth_range(camera: AoCamera, projection: &M4) -> ((f32, f32), RangeSource) {
    let original = match camera {
        AoCamera::Auto => is_original_projection(projection),
        AoCamera::Original => true,
        AoCamera::Authored => false,
    };
    let game = crate::zoom_depth::range(); // = GAMEPLAY_LINEAR_DEPTH_RANGE at the original distance
    if original {
        (game, RangeSource::Game)
    } else {
        let near = projection[14];
        ((near, game.1.max(near * 2.)), RangeSource::Authored)
    }
}
/// Smallest R16_FLOAT step of the normalised depth at view depth `z`, in view units.
pub fn fp16_view_step(range: (f32, f32), z: f32) -> f32 {
    let v = ((z - range.0) / (range.1 - range.0)).abs();
    let ulp = if v < 2f32.powi(-14) { 2f32.powi(-24) } else { 2f32.powi(v.log2().floor() as i32 - 10) };
    ulp * (range.1 - range.0)
}

// ------------------------------------------------------------------ GPU -----
pub struct MapAssao {
    pub quality: AoQuality,
    /// AO camera kind for the CB10[53] range (default [`AoCamera::Auto`]).
    pub camera: AoCamera,
    gpu: Option<Box<Gpu>>,
    executions: u64,
    pub receipt: serde_json::Value,
    /// dlsskeys UI11: the FA40 target handed over by a live switch to AO off (foliage windows keep it as t42;
    /// filled with 1.0 = no occlusion, HYPOTHESIS: equals the packet t42 resource an AO-off start binds).
    parked: Option<wgpu::Texture>,
    /// dlsskeys UI11: the FA40 target came from the previous instance (identity kept for foliage t42).
    fa40_kept: bool,
    /// dlsskeys UI11: the programs this instance runs (a live DLSS SR switch makes the next one with them).
    programs: Option<std::sync::Arc<AssaoPrograms>>,
    /// dlsskeys UI11: a handed-over FA40 of another size (live DLSS SR switch): foliage windows keep it as t42;
    /// this instance renders its own FA40 and blits it in after each execution.
    slot: Option<Fa40Slot>,
}
struct Gpu {
    plan: AoPassPlan,
    size: (u32, u32),
    half: (u32, u32),
    mips: u32,
    cb3: wgpu::Buffer,
    cb10: wgpu::Buffer,
    cb10_range: (f32, f32),
    cb4: Vec<wgpu::Buffer>,
    cb3_buf: [u8; CB3_BYTES],
    cb3_key: Option<[u32; 4]>,
    cb10_buf: [u8; CB10_BYTES],
    cb4_buf: [u8; CB4_BYTES],
    cb4_key: Option<[u32; 2]>,
    quad: wgpu::Buffer,
    vertex_groups: Vec<(Pass, wgpu::BindGroup)>,
    pipelines: Vec<(Pass, wgpu::RenderPipeline)>,
    linear_view: wgpu::TextureView,
    hdr_view: wgpu::TextureView,
    ao_view: wgpu::TextureView,
    depth_rt: Vec<Vec<wgpu::TextureView>>, // [mip][depth_slot]
    ping: Vec<(wgpu::Texture, wgpu::TextureView)>,
    pong: Vec<(wgpu::Texture, wgpu::TextureView)>,
    stages: Vec<Vec<AoStep>>,
    slice_views: Vec<wgpu::TextureView>,
    linearize_group: wgpu::BindGroup,
    prepare_group: wgpu::BindGroup,
    mip_groups: Vec<wgpu::BindGroup>,
    generate_groups: Vec<wgpu::BindGroup>,
    blur_groups: Vec<[wgpu::BindGroup; 2]>, // [active_slot][source ping, pong] of the slot's lane
    apply_group: wgpu::BindGroup,
    cleared: bool,
    timing: Option<crate::map_smaa::Timing>,
    #[allow(dead_code)]
    textures: Vec<wgpu::Texture>,
}

impl MapAssao {
    /// Quality from `D2R_AO_QUALITY` / `D2R_AMBIENT_OCCLUSION` (default `Medium`). `hdr`: the scene HDR colour
    /// (F360, RENDER_ATTACHMENT); `normal`: the opaque o1 target (F4C0); `depth`:
    /// the scene's reversed-Z hardware D32 (F780).
    pub fn from_env(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, hdr: &wgpu::Texture, normal: &wgpu::TextureView, depth: &wgpu::TextureView) -> Result<Self> {
        Self::new(device, queue, repo, AoQuality::from_env()?, hdr, normal, depth)
    }
    /// [`Self::from_env`] with programs prepared ahead against the device limits; `None` or programs of another
    /// quality are prepared inline.
    pub fn from_env_with(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, programs: Option<AssaoPrograms>, hdr: &wgpu::Texture, normal: &wgpu::TextureView, depth: &wgpu::TextureView) -> Result<Self> {
        Self::new_with(device, queue, repo, AoQuality::from_env()?, programs, hdr, normal, depth)
    }
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, quality: AoQuality, hdr: &wgpu::Texture, normal: &wgpu::TextureView, depth: &wgpu::TextureView) -> Result<Self> {
        Self::new_with(device, queue, repo, quality, None, hdr, normal, depth)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn new_with(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, quality: AoQuality, programs: Option<AssaoPrograms>, hdr: &wgpu::Texture, normal: &wgpu::TextureView, depth: &wgpu::TextureView) -> Result<Self> {
        let programs = match programs {
            Some(p) if p.quality == quality => Some(std::sync::Arc::new(p)),
            _ => None,
        };
        Self::new_shared(device, queue, repo, quality, programs, hdr, normal, depth, None)
    }
    /// Shared-program constructor behind [`Self::new_with`]: `fa40` is the previous instance's FA40 target,
    /// reused when it matches this size and format (foliage windows keep it bound as t42). With AO off,
    /// a handed-over FA40 is kept and filled with 1.0.
    #[allow(clippy::too_many_arguments)]
    pub fn new_shared(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, quality: AoQuality, programs: Option<std::sync::Arc<AssaoPrograms>>, hdr: &wgpu::Texture, normal: &wgpu::TextureView, depth: &wgpu::TextureView, fa40: Option<wgpu::Texture>) -> Result<Self> {
        Self::build(device, queue, repo, quality, programs, hdr, normal, depth, fa40, true)
    }
    /// Produce the occlusion factor sampled by hair while preserving the scene colour attachment.
    #[allow(clippy::too_many_arguments)]
    pub fn new_factor_only(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, quality: AoQuality, programs: Option<std::sync::Arc<AssaoPrograms>>, hdr: &wgpu::Texture, normal: &wgpu::TextureView, depth: &wgpu::TextureView) -> Result<Self> {
        Self::build(device, queue, repo, quality, programs, hdr, normal, depth, None, false)
    }
    #[allow(clippy::too_many_arguments)]
    fn build(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, quality: AoQuality, programs: Option<std::sync::Arc<AssaoPrograms>>, hdr: &wgpu::Texture, normal: &wgpu::TextureView, depth: &wgpu::TextureView, fa40: Option<wgpu::Texture>, apply_hdr: bool) -> Result<Self> {
        let mut s = Self { quality, camera: AoCamera::Auto, gpu: None, executions: 0, receipt: serde_json::json!({"quality": quality, "ao_setting": quality.setting()}), parked: None, fa40_kept: false, programs: None, slot: None };
        if quality == AoQuality::Off {
            if let Some(t) = fa40 {
                let v = t.create_view(&Default::default());
                let mut e = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("parked FA40 = 1.0") });
                e.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("parked FA40 = 1.0 (AO off)"), color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::WHITE), store: wgpu::StoreOp::Store } })], ..Default::default() });
                queue.submit([e.finish()]);
                s.parked = Some(t);
                s.fa40_kept = true;
            }
            return Ok(s);
        }
        let started = std::time::Instant::now();
        let programs = match programs {
            Some(p) if p.quality == quality => p,
            _ => std::sync::Arc::new(AssaoPrograms::prepare(repo, &device.limits(), quality)?),
        };
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let size = (hdr.width(), hdr.height());
        // A handed-over FA40 of another size stays the foliage t42 slot: this instance renders its
        // own FA40 and blits it into the slot with linear resampling at screen UV.
        let (fa40, slot) = match fa40 {
            Some(t) if t.format() == wgpu::TextureFormat::R16Float && (t.width(), t.height()) == size => (Some(t), None),
            Some(t) if t.format() == wgpu::TextureFormat::R16Float => (None, Some(t)),
            _ => (None, None),
        };
        s.fa40_kept = fa40.is_some() || slot.is_some();
        let gpu = Gpu::new(device, queue, &programs, hdr, normal, depth, fa40, apply_hdr)?;
        s.slot = slot.map(|t| Fa40Slot::new(device, t, &gpu.ao_view));
        s.programs = Some(programs.clone());
        if let Some(e) = crate::map_display::block(scope.pop()) {
            return Err(bad(format!("GPU objects: {e}")));
        }
        s.receipt = serde_json::json!({
            "schema": "map-assao-v1",
            "quality": quality, "ao_setting": quality.setting(),
            "plan": gpu.plan,
            "size": [gpu.size.0, gpu.size.1], "half": [gpu.half.0, gpu.half.1], "depth_mips": gpu.mips,
            "settings": SHIPPED, "zoom": 1.0,
            "programs": programs.receipt,
            "apply_hdr": apply_hdr,
            "gpu_timestamps": gpu.timing.is_some(),
            "creation_ms": started.elapsed().as_secs_f64() * 1e3,
        });
        s.gpu = Some(Box::new(gpu));
        Ok(s)
    }
    /// Sets the camera kind for the CB10[53] linear-depth range.
    pub fn set_camera(&mut self, camera: AoCamera) {
        self.camera = camera;
    }
    /// The CB10[53] linear-depth range last written (`None` when AO is off).
    pub fn depth_range(&self) -> Option<(f32, f32)> {
        self.gpu.as_ref().map(|g| g.cb10_range)
    }
    /// The active ASSAO execution plan (`None` when AO is off).
    pub fn pass_plan(&self) -> Option<AoPassPlan> {
        self.gpu.as_ref().map(|g| g.plan)
    }
    /// The normalized linear depth texture view produced by the upstream linearize pass (`None` when AO is off).
    pub fn linear_depth_view(&self) -> Option<&wgpu::TextureView> {
        self.gpu.as_ref().map(|g| &g.linear_view)
    }
    /// FA40: the AO factor target (`t42` of alpha-blended foliage and hair).
    pub fn ao_view(&self) -> Option<&wgpu::TextureView> {
        self.gpu.as_ref().map(|g| &g.ao_view)
    }
    /// dlsskeys UI11: the FA40 target (live or parked) for the next instance of a live switch.
    pub fn take_fa40(&mut self) -> Option<wgpu::Texture> {
        self.slot.take().map(|s| s.texture).or_else(|| self.parked.take()).or_else(|| self.gpu.as_ref().map(|g| g.textures[4].clone()))
    }

    /// Share the texture already bound as foliage t42 while the current scene keeps drawing.
    pub fn clone_fa40(&self) -> Option<wgpu::Texture> {
        self.slot.as_ref().map(|slot| &slot.texture)
            .or(self.parked.as_ref())
            .or_else(|| self.gpu.as_ref().map(|gpu| &gpu.textures[4]))
            .cloned()
    }

    /// Retain an already-neutral FA40 from the current AO-off scene without clearing it.
    pub fn keep_parked_fa40(&mut self, fa40: Option<wgpu::Texture>) {
        debug_assert_eq!(self.quality, AoQuality::Off);
        self.fa40_kept = fa40.is_some();
        self.parked = fa40;
    }

    /// dlsskeys UI11: the programs of this instance (None with AO off).
    pub fn programs(&self) -> Option<std::sync::Arc<AssaoPrograms>> {
        self.programs.clone()
    }
    pub fn fa40_kept(&self) -> bool {
        self.fa40_kept
    }
    /// Records the original linearize + ASSAO chain after the opaque passes;
    /// multiplies the HDR colour in place. `projection` = this frame's camera
    /// projection (row vectors, jittered or not: only the diagonal and near are read).
    pub fn encode(&mut self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, projection: &M4) -> Result<()> {
        self.encode_with_linear_depth(queue, encoder, projection, |_, _| {})
    }

    /// Records extra linear-depth producers between hardware depth conversion and ASSAO.
    pub fn encode_with_linear_depth(&mut self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder,
        projection: &M4, extra: impl FnOnce(&mut wgpu::CommandEncoder, LinearDepthTarget<'_>)) -> Result<()> {
        let quality = self.quality.setting();
        let Some(g) = self.gpu.as_mut() else { return Ok(()) };
        let depth_row = cb3_depth_row(projection)?;
        let row_key = depth_row.map(f32::to_bits);
        if g.cb3_key != Some(row_key) {
            write_cb3_into(&mut g.cb3_buf, depth_row);
            crate::frame_upload::write(queue, &g.cb3, 0, &g.cb3_buf);
            g.cb3_key = Some(row_key);
        }
        let (range, source) = match range_override()? {
            Some(r) => (r, RangeSource::Override),
            None => depth_range(self.camera, projection),
        };
        if range != g.cb10_range {
            write_cb10_range_into(&mut g.cb10_buf, range);
            crate::frame_upload::write(queue, &g.cb10, 0, &g.cb10_buf);
            g.cb10_range = range;
            println!(
                "AO depth range {},{} ({})",
                range.0,
                range.1,
                match source {
                    RangeSource::Game => "game camera",
                    RangeSource::Authored => "AUTHORED for non-original camera",
                    RangeSource::Override => "D2R_AO_RANGE diagnostic override",
                }
            );
        }
        let key = [projection[0].to_bits(), projection[5].to_bits()];
        if g.cb4_key != Some(key) {
            for &p in g.plan.slices() {
                // CB4 from the frame projection in both modes: the generate pass takes its
                // orthographic branch on CB3[37].w and reads CB4[1].zw / CB4[2].xy as absolute view units.
                write_cb4_into(&mut g.cb4_buf, g.size, projection[0], projection[5], quality, p as u32, 1.0, &SHIPPED);
                crate::frame_upload::write(queue, &g.cb4[p], 0, &g.cb4_buf);
            }
            g.cb4_key = Some(key);
        }
        if let Some(t) = g.timing.as_mut() {
            t.begin();
        }
        let g = &**g;
        let ts_first = g.timing.as_ref().and_then(|t| t.writes_begin(0));
        let ts_last = g.timing.as_ref().and_then(|t| t.writes_end(0));
        fn rt(v: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> Option<wgpu::RenderPassColorAttachment<'_>> {
            Some(wgpu::RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })
        }
        let draw = |encoder: &mut wgpu::CommandEncoder, label: &str, colors: &[Option<wgpu::RenderPassColorAttachment>], pass: Pass, group: &wgpu::BindGroup, vp: (u32, u32), ts: Option<wgpu::RenderPassTimestampWrites>| {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some(label), color_attachments: colors, timestamp_writes: ts, ..Default::default() });
            rp.set_pipeline(g.pipeline(pass));
            rp.set_bind_group(0, g.vertex_group(pass), &[]);
            rp.set_bind_group(1, group, &[]);
            rp.set_vertex_buffer(0, g.quad.slice(..));
            rp.set_viewport(0., 0., vp.0 as f32, vp.1 as f32, 0., 1.);
            rp.set_scissor_rect(0, 0, vp.0, vp.1);
            rp.draw(0..6, 0..1);
        };
        if !g.cleared {
            // First-creation clears: ping 1, pong 0, AO array slices 1.
            let white = wgpu::LoadOp::Clear(wgpu::Color::WHITE);
            for (_, v) in &g.ping {
                encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("ASSAO creation clear ping"), color_attachments: &[rt(v, white)], ..Default::default() });
            }
            for (_, v) in &g.pong {
                encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("ASSAO creation clear pong"), color_attachments: &[rt(v, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT))], ..Default::default() });
            }
            for v in &g.slice_views {
                encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("ASSAO creation clear AO slice"), color_attachments: &[rt(v, white)], ..Default::default() });
            }
        }
        let clear0 = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        draw(encoder, "ORIGINAL linearize_depth (F780 -> F990)", &[rt(&g.linear_view, clear0)], Pass::Linearize, &g.linearize_group, g.size, ts_first);
        extra(encoder, LinearDepthTarget { view: &g.linear_view, camera_row: &g.cb3_buf[37 * 16..38 * 16],
            range_row: crate::map_terrain::cb10_53(range) });
        if g.depth_rt[0].len() == 2 {
            let rts = [
                rt(&g.depth_rt[0][0], clear0),
                rt(&g.depth_rt[0][1], clear0),
            ];
            draw(encoder, "ORIGINAL assao_prepare_depths half", &rts, Pass::PrepareDepths, &g.prepare_group, g.half, None);
        } else {
            let rts = [
                rt(&g.depth_rt[0][0], clear0),
                rt(&g.depth_rt[0][1], clear0),
                rt(&g.depth_rt[0][2], clear0),
                rt(&g.depth_rt[0][3], clear0),
            ];
            draw(encoder, "ORIGINAL assao_prepare_depths", &rts, Pass::PrepareDepths, &g.prepare_group, g.half, None);
        }
        if g.plan.depth_mip_passes() > 0 {
            for m in 1..g.mips as usize {
                let rts = [
                    rt(&g.depth_rt[m][0], clear0),
                    rt(&g.depth_rt[m][1], clear0),
                    rt(&g.depth_rt[m][2], clear0),
                    rt(&g.depth_rt[m][3], clear0),
                ];
                let vp = ((g.half.0 >> m).max(1), (g.half.1 >> m).max(1));
                draw(encoder, "ORIGINAL assao_prepare_depth_mip", &rts, Pass::DepthMip, &g.mip_groups[m - 1], vp, None);
            }
        }
        let step_load = if g.ping.len() > 1 { clear0 } else { wgpu::LoadOp::Load };
        for stage in &g.stages {
            // Batch resource transitions across independent lanes so quarter-res passes overlap.
            let to = |texture, state| wgpu::TextureTransition { texture, selector: None, state };
            let mut changes = Vec::with_capacity(8);
            for step in stage {
                changes.push(match step.source {
                    AoSource::Depths => to(&g.textures[5 + step.slot], wgpu::TextureUses::RESOURCE),
                    AoSource::Ping(l) => to(&g.ping[l].0, wgpu::TextureUses::RESOURCE),
                    AoSource::Pong(l) => to(&g.pong[l].0, wgpu::TextureUses::RESOURCE),
                });
                match step.target {
                    AoTarget::Ping(l) => changes.push(to(&g.ping[l].0, wgpu::TextureUses::COLOR_TARGET)),
                    AoTarget::Pong(l) => changes.push(to(&g.pong[l].0, wgpu::TextureUses::COLOR_TARGET)),
                    AoTarget::Slice(_) if step.slot == stage[0].slot => {
                        changes.push(to(&g.textures[3], wgpu::TextureUses::COLOR_TARGET));
                    }
                    AoTarget::Slice(_) => {}
                }
            }
            encoder.transition_resources(std::iter::empty(), changes.into_iter());
            for step in stage {
                let (label, group) = match step.source {
                    AoSource::Depths => ("ORIGINAL assao_generate", &g.generate_groups[step.slot]),
                    AoSource::Ping(_) => ("ORIGINAL assao_blur", &g.blur_groups[step.slot][0]),
                    AoSource::Pong(_) => ("ORIGINAL assao_blur", &g.blur_groups[step.slot][1]),
                };
                let target = match step.target {
                    AoTarget::Ping(l) => &g.ping[l].1,
                    AoTarget::Pong(l) => &g.pong[l].1,
                    AoTarget::Slice(p) => &g.slice_views[p],
                };
                draw(encoder, label, &[rt(target, step_load)], step.program, group, g.half, None);
            }
        }
        draw(encoder, "ORIGINAL assao_apply (F360 *= f, FA40 = f)", &[rt(&g.hdr_view, wgpu::LoadOp::Load), rt(&g.ao_view, wgpu::LoadOp::Clear(wgpu::Color::WHITE))], Pass::Apply, &g.apply_group, g.size, ts_last);
        let g = self.gpu.as_mut().unwrap();
        g.cleared = true;
        if let Some(t) = g.timing.as_mut() {
            t.end(encoder);
        }
        self.executions += 1;
        if let Some(s) = &self.slot {
            s.encode(encoder);
        }
        Ok(())
    }
    /// light1124 diagnostic (off unless `D2R_AMBIENT_OCCLUSION_PROBE=<execution>:<dir>`): after the
    /// frame whose ASSAO execution count equals `<execution>` was submitted, copies F990
    /// (R32F), FA40 (R16F), AO slice 0 (RG8, half), half depth 0 mip 0 (R16F) and the
    /// host textures `extra` (e.g. the o1 target, Rgba16F) to `<dir>` as raw rows plus
    /// `probe.json`. Blocks the calling thread; changes nothing that is drawn.
    /// Hosts call it right after the frame's submit (light1124 evidence in wiki
    /// "Viewer mirrored view basis"); no host calls it by default.
    pub fn probe_from_env(&self, device: &wgpu::Device, queue: &wgpu::Queue, extra: &[(&str, &wgpu::Texture)]) -> Result<bool> {
        let Ok(spec) = std::env::var("D2R_AMBIENT_OCCLUSION_PROBE") else { return Ok(false) };
        let (at, dir) = spec.split_once(':').ok_or_else(|| bad("D2R_AMBIENT_OCCLUSION_PROBE=<execution>:<dir>"))?;
        let at: u64 = at.parse().map_err(|_| bad("D2R_AMBIENT_OCCLUSION_PROBE execution"))?;
        let Some(g) = self.gpu.as_ref() else { return Ok(false) };
        if self.executions != at {
            return Ok(false);
        }
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).map_err(|e| bad(e.to_string()))?;
        let mut list: Vec<(String, &wgpu::Texture, u32)> = vec![("f990_r32f".into(), &g.textures[0], 0), ("ao_slice0_rg8".into(), &g.textures[3], 0), ("fa40_r16f".into(), &g.textures[4], 0), ("halfdepth0_r16f".into(), &g.textures[5], 0)];
        for (n, t) in extra {
            list.push((n.to_string(), t, 0));
        }
        let mut e = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("light1124 ASSAO probe") });
        let mut bufs = vec![];
        for (name, t, layer) in &list {
            let bpp = t.format().block_copy_size(None).ok_or_else(|| bad("probe format"))?;
            let (w, h) = (t.width(), t.height());
            let bpr = (w * bpp).div_ceil(256) * 256;
            let buf = device.create_buffer(&wgpu::BufferDescriptor { label: Some("light1124 probe"), size: (bpr * h) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
            e.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo { texture: t, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: 0, z: *layer }, aspect: wgpu::TextureAspect::All },
                wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bpr), rows_per_image: Some(h) } },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            bufs.push((name.clone(), buf, w, h, bpp, bpr, format!("{:?}", t.format())));
        }
        queue.submit([e.finish()]);
        let mut meta = vec![];
        for (name, buf, w, h, bpp, bpr, fmt) in &bufs {
            buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| bad(format!("{e:?}")))?;
            let d = buf.slice(..).get_mapped_range().map_err(|e| bad(format!("{e:?}")))?.to_vec();
            std::fs::write(dir.join(format!("{name}.raw")), &d).map_err(|e| bad(e.to_string()))?;
            meta.push(serde_json::json!({"name": name, "width": w, "height": h, "bytes_per_pixel": bpp, "bytes_per_row": bpr, "format": fmt}));
        }
        std::fs::write(dir.join("probe.json"), serde_json::to_vec_pretty(&serde_json::json!({"execution": at, "quality": self.quality, "textures": meta})).unwrap()).map_err(|e| bad(e.to_string()))?;
        Ok(true)
    }
    /// Receipt with the whole-chain GPU time percentiles (ms) when timestamps run.
    pub fn report(&self) -> serde_json::Value {
        let mut r = self.receipt.clone();
        r["executions"] = self.executions.into();
        if let Some(t) = self.gpu.as_ref().and_then(|g| g.timing.as_ref()) {
            r["gpu_ms"] = t.percentiles(&["assao_total"]);
        }
        r
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AoSource {
    Depths,
    Ping(usize),
    Pong(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AoTarget {
    Ping(usize),
    Pong(usize),
    Slice(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AoStep {
    slot: usize,
    program: Pass,
    source: AoSource,
    target: AoTarget,
}

fn build_ao_stages(plan: AoPassPlan, together: bool) -> Vec<Vec<AoStep>> {
    let blurs = plan.blur_passes;
    let wide = plan.wide_blur_passes();
    let steps = |(slot, &slice): (usize, &usize)| -> Vec<AoStep> {
        let lane = if together { slot } else { 0 };
        let mut out = vec![AoStep {
            slot,
            program: Pass::Generate,
            source: AoSource::Depths,
            target: AoTarget::Ping(lane),
        }];
        for i in 0..blurs {
            let (source, next) = if i % 2 == 0 {
                (AoSource::Ping(lane), AoTarget::Pong(lane))
            } else {
                (AoSource::Pong(lane), AoTarget::Ping(lane))
            };
            let program = if plan.non_smart_blur {
                Pass::BlurNonSmart
            } else if i < wide {
                Pass::BlurWide
            } else {
                Pass::BlurSmart
            };
            out.push(AoStep {
                slot,
                program,
                source,
                target: if i + 1 == blurs {
                    AoTarget::Slice(slice)
                } else {
                    next
                },
            });
        }
        out
    };
    let passes: Vec<_> = plan.slices().iter().enumerate().map(steps).collect();
    if together && !passes.is_empty() {
        (0..passes[0].len())
            .map(|i| passes.iter().map(|p| p[i]).collect())
            .collect()
    } else {
        passes.concat().into_iter().map(|s| vec![s]).collect()
    }
}

fn leaves_pixels_out(words: &[u32]) -> bool {
    let mut at = 5;
    while at < words.len() {
        let (length, op) = ((words[at] >> 16) as usize, words[at] & 0xffff);
        if length == 0 || matches!(op, 252 | 4416 | 5380) {
            return true;
        }
        at += length;
    }
    at != words.len()
}

impl Gpu {
    fn pipeline(&self, p: Pass) -> &wgpu::RenderPipeline {
        &self.pipelines.iter().find(|(q, _)| *q == p).expect("pipeline").1
    }
    fn vertex_group(&self, p: Pass) -> &wgpu::BindGroup {
        &self.vertex_groups.iter().find(|(q, _)| *q == p).expect("vertex group").1
    }
    #[allow(clippy::too_many_arguments)]
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, programs: &AssaoPrograms, hdr: &wgpu::Texture, normal: &wgpu::TextureView, depth: &wgpu::TextureView, fa40: Option<wgpu::Texture>, apply_hdr: bool) -> Result<Self> {
        use wgpu::TextureUsages as U;
        use wgpu::util::DeviceExt;
        let plan = programs.plan;
        let sz = hdr.size();
        let size = (sz.width, sz.height);
        need(hdr.usage().contains(U::RENDER_ATTACHMENT), "HDR colour: RENDER_ATTACHMENT")?;
        let half = ((size.0 >> 1).max(1), (size.1 >> 1).max(1));
        let mips = plan.depth_mips;
        let tex = |label: &str, (w, h): (u32, u32), layers: u32, mips: u32, format: wgpu::TextureFormat, usage: U| {
            device.create_texture(&wgpu::TextureDescriptor { label: Some(label), size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: layers }, mip_level_count: mips, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, texture_binding_view_dimension: None, view_formats: &[] })
        };
        let rt = U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC; // COPY_SRC: diagnostics
        let linear = crate::rt_pool::texture_unless(device, &wgpu::TextureDescriptor { label: Some("F990 normalized linear depth (R32Float host)"), size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::R32Float, usage: rt, texture_binding_view_dimension: None, view_formats: &[] }, crate::rt_pool::Class::LinearDepth, "D2R_AMBIENT_OCCLUSION_PROBE");
        let depths: Vec<_> = plan
            .slices()
            .iter()
            .map(|&slice| tex(&format!("ASSAO Half Depths[{slice}] R16_FLOAT"), half, 1, mips, wgpu::TextureFormat::R16Float, rt))
            .collect();
        let mut together = true;
        for prog in &programs.programs {
            if matches!(
                prog.pass,
                Pass::Generate | Pass::BlurNonSmart | Pass::BlurSmart | Pass::BlurWide
            ) && leaves_pixels_out(spirv(&prog.pair.fragment)?)
            {
                together = false;
                break;
            }
        }
        let stages = build_ao_stages(plan, together);
        let lanes = if together { plan.slices().len().max(1) } else { 1 };
        let final_ao = tex("ASSAO final AO array[4] R8G8", half, 4, 1, wgpu::TextureFormat::Rg8Unorm, rt);
        // textures[4] = FA40 (take_fa40); a live switch hands the previous one over.
        let ao = fa40.unwrap_or_else(|| tex("FA40 AO factor (R16Float host)", size, 1, 1, wgpu::TextureFormat::R16Float, rt | U::COPY_SRC));
        let v = |t: &wgpu::Texture| t.create_view(&Default::default());
        let lane = |label: &str| -> Vec<_> {
            (0..lanes)
                .map(|_| tex(label, half, 1, 1, wgpu::TextureFormat::Rg8Unorm, rt))
                .map(|t| {
                    let view = v(&t);
                    (t, view)
                })
                .collect()
        };
        let (ping, pong) = (lane("ASSAO ping R8G8"), lane("ASSAO pong R8G8"));
        let mip_view = |t: &wgpu::Texture, m: u32| t.create_view(&wgpu::TextureViewDescriptor { base_mip_level: m, mip_level_count: Some(1), ..Default::default() });
        let depth_rt: Vec<Vec<_>> = (0..mips).map(|m| depths.iter().map(|t| mip_view(t, m)).collect()).collect();
        let depth_all: Vec<_> = depths.iter().map(v).collect();
        let slice_views: Vec<_> = (0..4).map(|i| final_ao.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2), base_array_layer: i, array_layer_count: Some(1), ..Default::default() })).collect();
        let array_view = final_ao.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        let (linear_v, ao_v) = (v(&linear), v(&ao));
        let hdr_view = v(hdr);
        // Samplers: s0 point clamp, s1 linear clamp, s2 point mirror, s3 point clamp.
        let clamp = wgpu::AddressMode::ClampToEdge;
        let sampler = |label: &str, filter: wgpu::FilterMode, mode: wgpu::AddressMode| {
            device.create_sampler(&wgpu::SamplerDescriptor { label: Some(label), address_mode_u: mode, address_mode_v: mode, address_mode_w: mode, mag_filter: filter, min_filter: filter, mipmap_filter: if filter == wgpu::FilterMode::Linear { wgpu::MipmapFilterMode::Linear } else { wgpu::MipmapFilterMode::Nearest }, ..Default::default() })
        };
        let s0 = sampler("ASSAO s0 PointClamp", wgpu::FilterMode::Nearest, clamp);
        let s1 = sampler("ASSAO s1 LinearClamp", wgpu::FilterMode::Linear, clamp);
        let s2 = sampler("ASSAO s2 PointMirror", wgpu::FilterMode::Nearest, wgpu::AddressMode::MirrorRepeat);
        let s3 = sampler("ASSAO s3 ViewportClamp (point clamp)", wgpu::FilterMode::Nearest, clamp);
        let ubo = |label: &str, contents: &[u8]| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        let cb3_buf = [0u8; CB3_BYTES];
        let mut cb10_buf = [0u8; CB10_BYTES];
        write_cb10_range_into(&mut cb10_buf, crate::map_terrain::GAMEPLAY_LINEAR_DEPTH_RANGE);
        let cb4_buf = [0u8; CB4_BYTES];
        let vs_cb3 = ubo("fullscreen VS CB3", &crate::actor_resolve::constants());
        let cb3b = ubo("ASSAO CB3", &cb3_buf);
        let cb10b = ubo("ASSAO CB10", &cb10_buf);
        let cb4b: Vec<_> = (0..4).map(|p| ubo(&format!("ASSAO CB4 pass {p}"), &cb4_buf)).collect();
        let quad = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("ASSAO quad"), contents: &crate::map_display::quad_bytes(), usage: wgpu::BufferUsages::VERTEX });

        enum R {
            Buf(wgpu::Buffer),
            Tex(wgpu::TextureView, bool), // filterable
            Smp(wgpu::Sampler, bool),     // filtering
        }
        let layout_of = |decls: &[Decl], vis: wgpu::ShaderStages, res: &dyn Fn(&Decl) -> Result<R>| -> Result<wgpu::BindGroupLayout> {
            let mut entries = vec![];
            for d in decls {
                let ty = match (d.class, res(d)?) {
                    (RegisterClass::ConstantBuffer, R::Buf(_)) => wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(d.bytes) },
                    (RegisterClass::ShaderResource, R::Tex(_, f)) => wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: f }, view_dimension: if d.arrayed { wgpu::TextureViewDimension::D2Array } else { wgpu::TextureViewDimension::D2 }, multisampled: false },
                    (RegisterClass::Sampler, R::Smp(_, f)) => wgpu::BindingType::Sampler(if f { wgpu::SamplerBindingType::Filtering } else { wgpu::SamplerBindingType::NonFiltering }),
                    _ => return Err(bad(format!("resource kind for {:?}{}", d.class, d.register))),
                };
                entries.push(wgpu::BindGroupLayoutEntry { binding: d.binding, visibility: vis, ty, count: None });
            }
            Ok(device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("ASSAO layout"), entries: &entries }))
        };
        let group_of = |layout: &wgpu::BindGroupLayout, decls: &[Decl], res: &dyn Fn(&Decl) -> Result<R>| -> Result<wgpu::BindGroup> {
            let held = decls.iter().map(res).collect::<Result<Vec<R>>>()?;
            let mut entries = vec![];
            for (d, r) in decls.iter().zip(&held) {
                let resource = match r {
                    R::Buf(b) => b.as_entire_binding(),
                    R::Tex(t, _) => wgpu::BindingResource::TextureView(t),
                    R::Smp(s, _) => wgpu::BindingResource::Sampler(s),
                };
                entries.push(wgpu::BindGroupEntry { binding: d.binding, resource });
            }
            Ok(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("ASSAO group"), layout, entries: &entries }))
        };
        let attributes = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 12, shader_location: 3 },
        ];
        let fs = wgpu::ShaderStages::FRAGMENT;
        let vs = wgpu::ShaderStages::VERTEX | fs;
        let vs_res = |d: &Decl| -> Result<R> {
            need(d.class == RegisterClass::ConstantBuffer && d.register == 3, "fullscreen VS declares only CB3")?;
            Ok(R::Buf(vs_cb3.clone()))
        };
        // Per-pass PS resources.
        let common = |d: &Decl, cb4: &wgpu::Buffer| -> Option<R> {
            match (d.class, d.register) {
                (RegisterClass::ConstantBuffer, 3) => Some(R::Buf(cb3b.clone())),
                (RegisterClass::ConstantBuffer, 10) => Some(R::Buf(cb10b.clone())),
                (RegisterClass::ConstantBuffer, 4) => Some(R::Buf(cb4.clone())),
                (RegisterClass::Sampler, 1) => Some(R::Smp(s1.clone(), true)),
                (RegisterClass::Sampler, 2) => Some(R::Smp(s2.clone(), true)),
                (RegisterClass::Sampler, 3) => Some(R::Smp(s3.clone(), true)),
                _ => None,
            }
        };
        let missing = |d: &Decl, p: Pass| bad(format!("{p:?}: unexpected declaration {:?}{}", d.class, d.register));
        let mut pipelines = vec![];
        let mut vertex_groups = vec![];
        let mut layouts: Vec<(Pass, wgpu::BindGroupLayout)> = vec![];
        let targets_of = |p: Pass| -> Vec<Option<wgpu::ColorTargetState>> {
            let opaque = |f: wgpu::TextureFormat| Some(wgpu::ColorTargetState { format: f, blend: None, write_mask: wgpu::ColorWrites::ALL });
            match p {
                Pass::Linearize => vec![opaque(wgpu::TextureFormat::R32Float)],
                Pass::PrepareDepths => vec![opaque(wgpu::TextureFormat::R16Float); plan.depth_targets as usize],
                Pass::DepthMip => vec![opaque(wgpu::TextureFormat::R16Float); 4],
                Pass::Generate | Pass::BlurNonSmart | Pass::BlurSmart | Pass::BlurWide => vec![opaque(wgpu::TextureFormat::Rg8Unorm)],
                Pass::Apply => {
                    // Blend: RT0 colour ZERO/SRC_COLOR add, alpha ZERO/SRC_ALPHA, mask RGB;
                    // RT1 ONE/ZERO (overwrite), mask R.
                    let multiply = wgpu::BlendState {
                        color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add },
                        alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::SrcAlpha, operation: wgpu::BlendOperation::Add },
                    };
                    vec![
                        // Factor-only instances keep RT0 bound but never write it.
                        Some(wgpu::ColorTargetState { format: hdr.format(), blend: Some(multiply), write_mask: if apply_hdr { wgpu::ColorWrites::COLOR } else { wgpu::ColorWrites::empty() } }),
                        Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::R16Float, blend: Some(wgpu::BlendState::REPLACE), write_mask: wgpu::ColorWrites::RED }),
                    ]
                }
            }
        };
        // Layout-defining resources (first instance of each pass).
        let lin_res = |d: &Decl| -> Result<R> {
            match (d.class, d.register) {
                (RegisterClass::ShaderResource, 10) => Ok(R::Tex(crate::scene_marks::depth_read_view(depth), false)),
                (RegisterClass::Sampler, 0) => Ok(R::Smp(s0.clone(), false)),
                _ => common(d, &cb4b[0]).ok_or_else(|| missing(d, Pass::Linearize)),
            }
        };
        let prep_res = |d: &Decl| -> Result<R> {
            match (d.class, d.register) {
                (RegisterClass::ShaderResource, 10) => Ok(R::Tex((linear_v).clone(), false)),
                _ => common(d, &cb4b[0]).ok_or_else(|| missing(d, Pass::PrepareDepths)),
            }
        };
        let mip_res = |m: usize| {
            let depth_rt = &depth_rt;
            let common = &common;
            let cb4b = &cb4b;
            move |d: &Decl| -> Result<R> {
                match (d.class, d.register) {
                    (RegisterClass::ShaderResource, r @ 10..=13) => Ok(R::Tex((depth_rt[m - 1][(r - 10) as usize]).clone(), true)),
                    _ => common(d, &cb4b[0]).ok_or_else(|| missing(d, Pass::DepthMip)),
                }
            }
        };
        let gen_res = |depth_slot: usize, cb4_slice: usize| {
            let depth_all = &depth_all;
            let common = &common;
            let cb4b = &cb4b;
            move |d: &Decl| -> Result<R> {
                match (d.class, d.register) {
                    (RegisterClass::ShaderResource, 10) => Ok(R::Tex((depth_all[depth_slot]).clone(), true)),
                    (RegisterClass::ShaderResource, 11) => Ok(R::Tex(normal.clone(), true)),
                    _ => common(d, &cb4b[cb4_slice]).ok_or_else(|| missing(d, Pass::Generate)),
                }
            }
        };
        let blur_res = |slot: usize, cb4_slice: usize, from_ping: bool| {
            let (ping_v, pong_v) = (&ping[slot % lanes].1, &pong[slot % lanes].1);
            let common = &common;
            let cb4b = &cb4b;
            move |d: &Decl| -> Result<R> {
                match (d.class, d.register) {
                    (RegisterClass::ShaderResource, 12) => Ok(R::Tex(if from_ping { ping_v.clone() } else { pong_v.clone() }, true)),
                    _ => common(d, &cb4b[cb4_slice]).ok_or_else(|| missing(d, Pass::BlurSmart)),
                }
            }
        };
        let apply_res = |d: &Decl| -> Result<R> {
            match (d.class, d.register) {
                (RegisterClass::ShaderResource, 11) => Ok(R::Tex(normal.clone(), true)),
                (RegisterClass::ShaderResource, 14) => Ok(R::Tex((array_view).clone(), true)),
                _ => common(d, &cb4b[3]).ok_or_else(|| missing(d, Pass::Apply)),
            }
        };
        for prog in &programs.programs {
            let vl = layout_of(&prog.vs, vs, &vs_res)?;
            let first: &dyn Fn(&Decl) -> Result<R> = match prog.pass {
                Pass::Linearize => &lin_res,
                Pass::PrepareDepths => &prep_res,
                Pass::DepthMip => &mip_res(1),
                Pass::Generate => &gen_res(0, 0),
                Pass::BlurNonSmart | Pass::BlurSmart | Pass::BlurWide => &blur_res(0, 0, true),
                Pass::Apply => &apply_res,
            };
            // Blur v1/v2 declare the same set: the wide pipeline shares the smart layout (and groups).
            // Blur v0 uses linear sampler s1 and keeps its own bind group layout.
            let pl = match (prog.pass, layouts.iter().find(|(q, _)| *q == Pass::BlurSmart)) {
                (Pass::BlurWide, Some((_, l))) => l.clone(),
                _ => layout_of(&prog.ps, fs, first)?,
            };
            let module = |s: &PreparedShader| -> Result<(wgpu::ShaderModule, String)> {
                Ok((crate::shader_checks::game_module(&device, wgpu::ShaderModuleDescriptor { label: Some("original ASSAO program"), source: wgpu::ShaderSource::SpirV(Cow::Borrowed(spirv(s)?)) }), s.entry_point().map_err(bad)?.to_owned()))
            };
            let (vm, ve) = module(&prog.pair.vertex)?;
            let (fm, fe) = module(&prog.pair.fragment)?;
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("ASSAO pipeline layout"), bind_group_layouts: &[Some(&vl), Some(&pl)], immediate_size: 0 });
            let targets = targets_of(prog.pass);
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(&format!("original ASSAO {:?}", prog.pass)),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &vm, entry_point: Some(&ve), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attributes })] },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Ccw, cull_mode: None, ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState { module: &fm, entry_point: Some(&fe), compilation_options: Default::default(), targets: &targets }),
                multiview_mask: None,
                cache: None,
            });
            vertex_groups.push((prog.pass, group_of(&vl, &prog.vs, &vs_res)?));
            pipelines.push((prog.pass, pipeline));
            layouts.push((prog.pass, pl));
        }
        let pl = |p: Pass| &layouts.iter().find(|(q, _)| *q == p).expect("layout").1;
        let ps = |p: Pass| &programs.get(p).ps;
        let linearize_group = group_of(pl(Pass::Linearize), ps(Pass::Linearize), &lin_res)?;
        let prepare_group = group_of(pl(Pass::PrepareDepths), ps(Pass::PrepareDepths), &prep_res)?;
        let mip_groups = if plan.depth_mip_passes() > 0 {
            (1..mips as usize).map(|m| group_of(pl(Pass::DepthMip), ps(Pass::DepthMip), &mip_res(m))).collect::<Result<Vec<_>>>()?
        } else {
            vec![]
        };
        let generate_groups = plan
            .slices()
            .iter()
            .enumerate()
            .map(|(slot, &p)| group_of(pl(Pass::Generate), ps(Pass::Generate), &gen_res(slot, p)))
            .collect::<Result<Vec<_>>>()?;
        let blur_base = if plan.non_smart_blur { Pass::BlurNonSmart } else { Pass::BlurSmart };
        if !plan.non_smart_blur && plan.wide_blur_passes() > 0 {
            need(ps(Pass::BlurSmart).iter().map(|d| (d.class, d.register)).eq(ps(Pass::BlurWide).iter().map(|d| (d.class, d.register))), "blur v1/v2 share one declaration set")?;
        }
        let blur_groups = plan
            .slices()
            .iter()
            .enumerate()
            .map(|(slot, &p)| Ok([group_of(pl(blur_base), ps(blur_base), &blur_res(slot, p, true))?, group_of(pl(blur_base), ps(blur_base), &blur_res(slot, p, false))?]))
            .collect::<Result<Vec<_>>>()?;
        let apply_group = group_of(pl(Pass::Apply), ps(Pass::Apply), &apply_res)?;
        let timing = crate::map_smaa::Timing::new(device, queue, 1, "D2R_AMBIENT_OCCLUSION_GPU", "ASSAO");
        Ok(Self {
            plan,
            size,
            half,
            mips,
            cb3: cb3b,
            cb10: cb10b,
            cb10_range: crate::map_terrain::GAMEPLAY_LINEAR_DEPTH_RANGE,
            cb4: cb4b,
            cb3_buf,
            cb3_key: None,
            cb10_buf,
            cb4_buf,
            cb4_key: None,
            quad,
            vertex_groups,
            pipelines,
            linear_view: linear_v,
            hdr_view,
            ao_view: ao_v,
            depth_rt,
            slice_views,
            linearize_group,
            prepare_group,
            mip_groups,
            generate_groups,
            blur_groups,
            apply_group,
            cleared: false,
            timing,
            textures: [vec![linear, ping[0].0.clone(), pong[0].0.clone(), final_ao, ao], depths].concat(),
            ping,
            pong,
            stages,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(b: &[u8], row: usize, col: usize) -> f32 {
        f32::from_le_bytes(b[row * 16 + col * 4..row * 16 + col * 4 + 4].try_into().unwrap())
    }
    fn i(b: &[u8], row: usize, col: usize) -> i32 {
        i32::from_le_bytes(b[row * 16 + col * 4..row * 16 + col * 4 + 4].try_into().unwrap())
    }
    #[test]
    fn parallel_ao_stages_match_serial_slices() {
        use std::collections::HashMap;
        let slices = |stages: &[Vec<AoStep>]| {
            let mut held: HashMap<(u8, usize), String> = HashMap::new();
            let mut out = HashMap::new();
            for s in stages.iter().flatten() {
                let read = match s.source {
                    AoSource::Depths => "depths".to_string(),
                    AoSource::Ping(l) => held[&(0, l)].clone(),
                    AoSource::Pong(l) => held[&(1, l)].clone(),
                };
                let made = format!("{:?}{}({read})", s.program, s.slot);
                match s.target {
                    AoTarget::Ping(l) => drop(held.insert((0, l), made)),
                    AoTarget::Pong(l) => drop(held.insert((1, l), made)),
                    AoTarget::Slice(p) => assert!(out.insert(p, made).is_none()),
                }
            }
            out
        };
        for quality in [AoQuality::Low, AoQuality::Medium, AoQuality::High, AoQuality::VeryHigh] {
            let plan = pass_plan(quality, false).unwrap();
            let (side, serial) = (build_ao_stages(plan, true), build_ao_stages(plan, false));
            assert_eq!(slices(&side), slices(&serial), "{quality:?}");
            let count = plan.slices().len();
            assert_eq!((side.len(), serial.len()), (plan.blur_passes as usize + 1, count * (plan.blur_passes as usize + 1)));
            for stage in &side {
                let targets: Vec<_> = stage.iter().map(|s| s.target).collect();
                for (i, s) in stage.iter().enumerate() {
                    assert!(!targets[..i].contains(&s.target), "{stage:?}");
                    let read = match s.source {
                        AoSource::Depths => continue,
                        AoSource::Ping(l) => AoTarget::Ping(l),
                        AoSource::Pong(l) => AoTarget::Pong(l),
                    };
                    assert!(!targets.contains(&read), "{stage:?}");
                }
            }
        }
    }

    #[test]
    fn spirv_discard_scanner_detects_kill_ops() {
        let head = [0x0723_0203, 0x1_0300, 0, 9, 0];
        let words = |tail: &[u32]| [&head[..], tail].concat();
        assert!(!leaves_pixels_out(&words(&[2 << 16 | 17, 252, 1 << 16 | 253])));
        assert!(leaves_pixels_out(&words(&[2 << 16 | 17, 1, 1 << 16 | 252])));
        assert!(leaves_pixels_out(&words(&[1 << 16 | 5380])));
        assert!(leaves_pixels_out(&words(&[0])) && leaves_pixels_out(&words(&[3 << 16 | 17, 1])));
    }

    #[test]
    fn cb4_matches_the_reference_formulas() {
        // Values of raw/cb4_q3_q4_1920x1080_m00m11eq1.json (P00 = P11 = 1, zoom 1).
        let b = cb4((1920, 1080), 1., 1., 4, 3, 1., &SHIPPED);
        assert_eq!([f(&b, 0, 0), f(&b, 0, 2)], [1. / 1920., 1. / 960.]);
        assert_eq!([f(&b, 1, 2), f(&b, 1, 3), f(&b, 2, 0)], [2., -2., -1.]);
        assert_eq!((i(&b, 2, 2), i(&b, 2, 3), i(&b, 7, 3)), (1, 1, 3));
        assert_eq!([f(&b, 4, 2), f(&b, 4, 3)], [3., 4.3]);
        assert_eq!([f(&b, 5, 0), f(&b, 5, 1)], [3., 1.]);
        assert!((f(&b, 5, 2) + 1e-5).abs() < 1e-9 && (f(&b, 5, 3) - 11.).abs() < 1e-5);
        assert!((f(&b, 6, 1) - 1. / 3.6).abs() < 1e-6 && f(&b, 6, 2) == 0.9992 && (f(&b, 6, 3) + 1. / 3.).abs() < 1e-7);
        assert!((f(&b, 7, 0) - 9. / (480. * 270. * 255.)).abs() < 1e-12 && f(&b, 7, 2) == 0.);
        assert_eq!([f(&b, 14, 0), f(&b, 14, 1), f(&b, 14, 2)], [2., -1., 1.]);
        // c9 of pass 0 (sub-pass b = 0): angle 0, scale 1 - 1.5*0.07 - 0.4*0.07.
        let b0 = cb4((1920, 1080), 1., 1., 4, 0, 1., &SHIPPED);
        let s = 1. + (-1.5 - 0.4) * 0.07;
        assert!((f(&b0, 9, 0) - s).abs() < 1e-6 && f(&b0, 9, 1).abs() < 1e-6 && (f(&b0, 9, 3) + s).abs() < 1e-6);
        // Quality 3 and 4 pack identical rows.
        assert_eq!(cb4((3840, 2160), 18.75, 33.3, 3, 2, 1., &SHIPPED), cb4((3840, 2160), 18.75, 33.3, 4, 2, 1., &SHIPPED));
    }
    #[test]
    fn linear_depth_rows() {
        let mut p = [0f32; 16];
        p[0] = 18.75;
        p[5] = 33.333;
        p[11] = 1.;
        p[14] = 10.;
        let b = cb3(&p).unwrap();
        assert_eq!([f(&b, 37, 0), f(&b, 37, 1), f(&b, 37, 3)], [10., 0., 0.]);
        assert_eq!([f(&b, 3, 0), f(&b, 3, 1)], [1., 1.]);
        let c = cb10();
        assert_eq!([f(&c, 53, 0), f(&c, 53, 2)], [510., 550.]);
        assert_eq!(cb10_range((550., 1060.)), c);
        assert!(AoQuality::from_setting(5).is_err());
        assert_eq!(AoQuality::from_setting(4).unwrap(), AoQuality::VeryHigh);
    }
    /// AO: game range for the original projection only; authored (near, 1060)
    /// elsewhere; the fp16 view-depth step at the user's fly pose drops from 0.498 HD.
    #[test]
    fn depth_range_rule_and_precision() {
        let proj = |p11: f32, near: f32| {
            let mut p = [0f32; 16];
            p[0] = p11 * 9. / 16.;
            p[5] = p11;
            p[11] = 1.;
            p[14] = near;
            p
        };
        let game = crate::map_terrain::GAMEPLAY_LINEAR_DEPTH_RANGE;
        let original = proj(1. / 0.03f32, 10.);
        let chase = proj(1. / 30f32.to_radians().tan(), 10.);
        let fly1 = proj(1. / 30f32.to_radians().tan(), 1.);
        assert!(is_original_projection(&original) && !is_original_projection(&chase));
        assert_eq!(depth_range(AoCamera::Auto, &original), (game, RangeSource::Game));
        assert_eq!(depth_range(AoCamera::Auto, &chase), ((10., 1060.), RangeSource::Authored));
        assert_eq!(depth_range(AoCamera::Auto, &fly1), ((1., 1060.), RangeSource::Authored));
        assert_eq!(depth_range(AoCamera::Original, &fly1).0, game);
        assert_eq!(depth_range(AoCamera::Authored, &original).0, (10., 1060.));
        // Measured band spacing 0.485-0.512 HD at 30-45 HD: the game range's fp16 step.
        let s = fp16_view_step(game, 35.);
        assert!((s - 0.498).abs() < 1e-3, "{s}");
        assert!(fp16_view_step(game, 890.) <= 0.25 + 1e-6); // game camera ~890 HD: invisible
        assert!(fp16_view_step((10., 1060.), 35.) < 0.02); // 0.016 HD
        assert!(fp16_view_step((1., 1060.), 35.) < 0.04); // 0.032 HD
        // Beyond max: no saturate in the chain; relative precision stays ~2^-11.
        assert!(fp16_view_step((10., 1060.), 3000.) / 3000. < 1e-3);
        assert_eq!(parse_range("game").unwrap(), Some(game));
        assert_eq!(parse_range(" 10, 1060 ").unwrap(), Some((10., 1060.)));
        for bad in ["", "10", "1060,10", "0,5", "a,b", "1,inf"] {
            assert!(parse_range(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn quality_parsing_and_default() {
        assert_eq!(AoQuality::DEFAULT, AoQuality::Medium);
        assert_eq!(AoQuality::default(), AoQuality::Medium);
        for (n, q) in [
            (0, AoQuality::Off),
            (1, AoQuality::Low),
            (2, AoQuality::Medium),
            (3, AoQuality::High),
            (4, AoQuality::VeryHigh),
        ] {
            assert_eq!(AoQuality::from_setting(n).unwrap(), q);
            assert_eq!(q.setting(), n);
            assert_eq!(AoQuality::parse(&n.to_string()).unwrap(), q);
        }
        assert!(AoQuality::from_setting(5).is_err());
        for (raw, expected) in [
            ("off", AoQuality::Off),
            (" OFF ", AoQuality::Off),
            ("low", AoQuality::Low),
            ("Low", AoQuality::Low),
            ("medium", AoQuality::Medium),
            ("med", AoQuality::Medium),
            ("high", AoQuality::High),
            ("very_high", AoQuality::VeryHigh),
            ("very-high", AoQuality::VeryHigh),
            ("VeryHigh", AoQuality::VeryHigh),
        ] {
            assert_eq!(AoQuality::parse(raw).unwrap(), expected, "parse({raw})");
        }
        for invalid in ["", "5", "-1", "ultra", "half"] {
            assert!(AoQuality::parse(invalid).is_err(), "expected err for `{invalid}`");
        }
        // Precedence: live > D2R_AO_QUALITY > D2R_AMBIENT_OCCLUSION > default Medium.
        assert_eq!(resolve_quality(None, None, None).unwrap(), AoQuality::Medium);
        assert_eq!(resolve_quality(None, None, Some("4")).unwrap(), AoQuality::VeryHigh);
        assert_eq!(resolve_quality(None, Some("low"), Some("4")).unwrap(), AoQuality::Low);
        assert_eq!(resolve_quality(Some(3), Some("low"), Some("4")).unwrap(), AoQuality::High);
        assert_eq!(resolve_quality(None, Some(" "), Some("high")).unwrap(), AoQuality::High);

        for (raw, expected) in [("1", true), ("true", true), ("YES", true), ("on", true), ("0", false), ("false", false), ("no", false), ("off", false)] {
            assert_eq!(parse_half_res_flag(raw).unwrap(), expected, "half_res({raw})");
        }
        assert!(parse_half_res_flag("maybe").is_err());
    }
    #[test]
    fn pass_plans_and_slice_selection() {
        assert_eq!(pass_plan(AoQuality::Off, false), None);
        assert_eq!(pass_plan(AoQuality::Off, true), None);

        // Low (q1): retail half-res path (2 slices {0,3}, 0 depth mips, 1 NonSmartBlur, APPLY_V0).
        for half_override in [false, true] {
            let low = pass_plan(AoQuality::Low, half_override).unwrap();
            assert!(low.half_res);
            assert_eq!(low.slices(), &[0, 3]);
            assert_eq!(low.depth_targets, 2);
            assert_eq!(low.depth_mips, 1);
            assert_eq!(low.depth_mip_passes(), 0);
            assert_eq!(low.blur_passes, 1);
            assert!(low.non_smart_blur);
            assert_eq!(low.wide_blur_passes(), 0);
            assert_eq!(low.assao_pass_count(), 6);
            assert_eq!(low.total_pass_count(), 7);
            assert_eq!(low.prepare_depths_prog().5, PREPARE_DEPTHS_V1.5);
            assert_eq!(low.generate_prog().5, GENERATE_V0.5);
            assert_eq!(low.apply_prog().5, APPLY_V0.5);
        }

        // Default Medium (q2, half_res_override = false): 4 slices, 0 mips, 1 SmartBlur, GENERATE_V1, APPLY_V1.
        let med = pass_plan(AoQuality::DEFAULT, false).unwrap();
        assert!(!med.half_res);
        assert_eq!(med.slices(), &[0, 1, 2, 3]);
        assert_eq!(med.depth_targets, 4);
        assert_eq!(med.depth_mips, 1);
        assert_eq!(med.depth_mip_passes(), 0);
        assert_eq!(med.blur_passes, 1);
        assert!(!med.non_smart_blur);
        assert_eq!(med.wide_blur_passes(), 0);
        assert_eq!(med.assao_pass_count(), 10);
        assert_eq!(med.total_pass_count(), 11);
        assert_eq!(med.prepare_depths_prog().5, PREPARE_DEPTHS_V3.5);
        assert_eq!(med.generate_prog().5, GENERATE_V1.5);
        assert_eq!(med.apply_prog().5, APPLY_V1.5);

        // Medium with D2R_AO_HALF_RES=1: 2 slices {0,3}, 1 SmartBlur, GENERATE_V1, APPLY_V0.
        let med_half = pass_plan(AoQuality::Medium, true).unwrap();
        assert!(med_half.half_res);
        assert_eq!(med_half.slices(), &[0, 3]);
        assert_eq!(med_half.depth_targets, 2);
        assert_eq!(med_half.blur_passes, 1);
        assert!(!med_half.non_smart_blur);
        assert_eq!(med_half.assao_pass_count(), 6);
        assert_eq!(med_half.total_pass_count(), 7);
        assert_eq!(med_half.prepare_depths_prog().5, PREPARE_DEPTHS_V1.5);
        assert_eq!(med_half.generate_prog().5, GENERATE_V1.5);
        assert_eq!(med_half.apply_prog().5, APPLY_V0.5);

        // High (q3): 4 slices, 0 mips, 3 blurs (1 wide + 2 smart), GENERATE_V2, APPLY_V1.
        let high = pass_plan(AoQuality::High, false).unwrap();
        assert_eq!(high.slices(), &[0, 1, 2, 3]);
        assert_eq!(high.depth_mip_passes(), 0);
        assert_eq!(high.blur_passes, 3);
        assert_eq!(high.wide_blur_passes(), 1);
        assert_eq!(high.assao_pass_count(), 18);
        assert_eq!(high.total_pass_count(), 19);
        assert_eq!(high.generate_prog().5, GENERATE_V2.5);
        assert_eq!(high.apply_prog().5, APPLY_V1.5);

        let high_half = pass_plan(AoQuality::High, true).unwrap();
        assert!(high_half.half_res);
        assert_eq!(high_half.slices(), &[0, 3]);
        assert_eq!(high_half.assao_pass_count(), 10);
        assert_eq!(high_half.total_pass_count(), 11);
        assert_eq!(high_half.apply_prog().5, APPLY_V0.5);

        // VeryHigh (q4): 4 slices, 3 depth mips, 3 blurs (1 wide + 2 smart), GENERATE_V3, APPLY_V2.
        let vhigh = pass_plan(AoQuality::VeryHigh, false).unwrap();
        assert!(!vhigh.half_res);
        assert_eq!(vhigh.slices(), &[0, 1, 2, 3]);
        assert_eq!(vhigh.depth_mips, 4);
        assert_eq!(vhigh.depth_mip_passes(), 3);
        assert_eq!(vhigh.blur_passes, 3);
        assert_eq!(vhigh.wide_blur_passes(), 1);
        assert_eq!(vhigh.assao_pass_count(), 21);
        assert_eq!(vhigh.total_pass_count(), 22);
        assert_eq!(vhigh.prepare_depths_prog().5, PREPARE_DEPTHS_V3.5);
        assert_eq!(vhigh.generate_prog().5, GENERATE_V3.5);
        assert_eq!(vhigh.apply_prog().5, APPLY_V2.5);

        // VeryHigh with D2R_AO_HALF_RES=1 drops depth mips and uses 2 slices + APPLY_V0.
        let vhigh_half = pass_plan(AoQuality::VeryHigh, true).unwrap();
        assert!(vhigh_half.half_res);
        assert_eq!(vhigh_half.slices(), &[0, 3]);
        assert_eq!(vhigh_half.depth_mips, 1);
        assert_eq!(vhigh_half.depth_mip_passes(), 0);
        assert_eq!(vhigh_half.assao_pass_count(), 10);
        assert_eq!(vhigh_half.total_pass_count(), 11);
        assert_eq!(vhigh_half.generate_prog().5, GENERATE_V2.5);
        assert_eq!(vhigh_half.apply_prog().5, APPLY_V0.5);
    }
    #[test]
    fn stack_constant_writers_match_allocating_helpers() {
        let mut proj = [0f32; 16];
        proj[0] = 18.75;
        proj[5] = 33.333;
        proj[11] = 1.;
        proj[14] = 10.;

        let mut c3_buf = [0u8; CB3_BYTES];
        write_cb3_into(&mut c3_buf, cb3_depth_row(&proj).unwrap());
        assert_eq!(c3_buf.as_slice(), cb3(&proj).unwrap().as_slice());

        let mut c10_buf = [0u8; CB10_BYTES];
        write_cb10_range_into(&mut c10_buf, (10., 1060.));
        assert_eq!(c10_buf.as_slice(), cb10_range((10., 1060.)).as_slice());

        let mut c4_buf = [0u8; CB4_BYTES];
        for q in 1..=4u32 {
            write_cb4_into(&mut c4_buf, (1920, 1080), 1., 1., q, 3, 1., &SHIPPED);
            assert_eq!(c4_buf.as_slice(), cb4((1920, 1080), 1., 1., q, 3, 1., &SHIPPED).as_slice());
        }
        // Retail quality scaling: q=1 scales radius by 0.8 and near by 1.5; q=2 scales near by 1.5 only.
        let q1 = cb4((1920, 1080), 1., 1., 1, 0, 1., &SHIPPED);
        let q2 = cb4((1920, 1080), 1., 1., 2, 0, 1., &SHIPPED);
        let q3 = cb4((1920, 1080), 1., 1., 3, 0, 1., &SHIPPED);
        assert!((f(&q1, 4, 2) - 2.4).abs() < 1e-6);
        assert!((f(&q2, 4, 2) - 3.0).abs() < 1e-6);
        assert!((f(&q1, 6, 1) - 1. / 5.4).abs() < 1e-6);
        assert!((f(&q2, 6, 1) - 1. / 5.4).abs() < 1e-6);
        assert!((f(&q3, 6, 1) - 1. / 3.6).abs() < 1e-6);
    }
    #[test]
    #[ignore = "requires the corpus42 shaders (D2R_MAP_FIXTURE_ROOT)"]
    fn original_programs_lift() {
        let root = std::path::PathBuf::from(std::env::var("D2R_MAP_FIXTURE_ROOT").unwrap());
        for q in [AoQuality::Low, AoQuality::Medium, AoQuality::High, AoQuality::VeryHigh] {
            let p = AssaoPrograms::prepare(&root, &wgpu::Limits::default(), q).unwrap();
            eprintln!("{}", serde_json::to_string(&p.receipt).unwrap());
        }
    }

    /// WARP check of the whole chain on a synthetic scene: a wall facing the camera
    /// (stored normal +z, because generate uses it as (x, y, -z): `mov r6.w, -r6.z`)
    /// whose left half steps 3 units closer. AO must darken the far side next to the
    /// step, leave open wall near 1 and keep zero-weight pixels exactly unchanged.
    #[test]
    #[ignore = "requires D2R_MAP_FIXTURE_ROOT (original data) and the DX12 WARP adapter"]
    fn warp_assao_crease() {
        let root = std::path::PathBuf::from(std::env::var("D2R_MAP_FIXTURE_ROOT").unwrap());
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::DX12, ..wgpu::InstanceDescriptor::new_without_display_handle() });
        let adapter = crate::map_display::block(instance.enumerate_adapters(wgpu::Backends::DX12)).into_iter().find(|a| a.get_info().device_type == wgpu::DeviceType::Cpu).expect("WARP");
        let (device, queue) = crate::map_display::block(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let (w, h) = (256u32, 128u32);
        let ext = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        use wgpu::TextureUsages as U;
        let mk = |f: wgpu::TextureFormat, u: U| device.create_texture(&wgpu::TextureDescriptor { label: None, size: ext, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: f, usage: u, texture_binding_view_dimension: None, view_formats: &[] });
        let hdr = mk(crate::formats::hdr_format(), U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC | U::COPY_DST);
        let normal = mk(crate::formats::scene_normal_format(), U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_DST);
        let depth = mk(wgpu::TextureFormat::Depth32Float, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING);
        // Gameplay-like camera: P00 18.75, P11 33.333, near 10, reversed infinite: d = 10 / z.
        let mut p = [0f32; 16];
        p[0] = 18.75;
        p[5] = 33.333;
        p[11] = 1.;
        p[14] = 10.;
        let f16 = |x: f32| -> [u8; 2] { half_bits(x).to_le_bytes() };
        let mut dz = vec![0u8; (w * h * 4) as usize];
        let mut nb = vec![0u8; (w * h * 8) as usize];
        let mut cb = vec![0u8; (w * h * 8) as usize];
        let (wall, step) = (900f32, 897f32);
        let oct = |n: [f32; 3]| -> [f32; 2] {
            let s = n[0].abs() + n[1].abs() + n[2].abs();
            let (x, y) = (n[0] / s, n[1] / s);
            if n[2] < 0. { [(1. - y.abs()) * x.signum(), (1. - x.abs()) * y.signum()] } else { [x, y] }
        };
        for y in 0..h {
            for x in 0..w {
                // Wall facing the camera at z = 900; the left half steps 3 units closer (z = 897).


                let (z, n, weight) = (if x < w / 2 { step } else { wall }, [0f32, 0., 1.], 1f32);
                let weight = if x < 16 { 0. } else { weight };
                let k = (y * w + x) as usize;
                dz[k * 4..k * 4 + 4].copy_from_slice(&(10. / z).to_le_bytes());
                let o = oct(n);
                for (c, v) in [o[0] * 0.5 + 0.5, o[1] * 0.5 + 0.5, weight, 0.].iter().enumerate() {
                    nb[k * 8 + c * 2..k * 8 + c * 2 + 2].copy_from_slice(&f16(*v));
                }
                for c in 0..4 {
                    cb[k * 8 + c * 2..k * 8 + c * 2 + 2].copy_from_slice(&f16(0.5));
                }
            }
        }
        // Depth: upload through a R32Float copy pass is not allowed for depth; draw it with a tiny WGSL pass.
        let dtex = mk(wgpu::TextureFormat::R32Float, U::TEXTURE_BINDING | U::COPY_DST);
        queue.write_texture(dtex.as_image_copy(), &dz, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) }, ext);
        queue.write_texture(normal.as_image_copy(), &nb, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(h) }, ext);
        queue.write_texture(hdr.as_image_copy(), &cb, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(h) }, ext);
        let sm = crate::shader_checks::module(&device, wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(
            "@group(0) @binding(0) var t: texture_2d<f32>;\n@vertex fn v(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { var x = -1.0; var y = -1.0; if i == 2u { x = 3.0; } if i == 1u { y = 3.0; } return vec4<f32>(x, y, 0.0, 1.0); }\nstruct O { @builtin(frag_depth) d: f32 }\n@fragment fn f(@builtin(position) q: vec4<f32>) -> O { var o: O; o.d = textureLoad(t, vec2<i32>(q.xy), 0).x; return o; }".into()) });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None }] });
        let dv = dtex.create_view(&Default::default());
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &bgl, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&dv) }] });
        let pll = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&bgl)], immediate_size: 0 });
        let dp = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor { label: None, layout: Some(&pll), vertex: wgpu::VertexState { module: &sm, entry_point: Some("v"), compilation_options: Default::default(), buffers: &[] }, primitive: Default::default(), depth_stencil: Some(wgpu::DepthStencilState { format: wgpu::TextureFormat::Depth32Float, depth_write_enabled: Some(true), depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(), bias: Default::default() }), multisample: Default::default(), fragment: Some(wgpu::FragmentState { module: &sm, entry_point: Some("f"), compilation_options: Default::default(), targets: &[] }), multiview_mask: None, cache: None });
        let depth_v = depth.create_view(&Default::default());
        let normal_v = normal.create_view(&Default::default());
        let mut s = MapAssao::new(&device, &queue, &root, AoQuality::VeryHigh, &hdr, &normal_v, &depth_v).unwrap();
        let mut e = device.create_command_encoder(&Default::default());
        {
            let mut rp = e.begin_render_pass(&wgpu::RenderPassDescriptor { label: None, color_attachments: &[], depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &depth_v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.), store: wgpu::StoreOp::Store }), stencil_ops: None }), ..Default::default() });
            rp.set_pipeline(&dp);
            rp.set_bind_group(0, &bg, &[]);
            rp.draw(0..3, 0..1);
        }
        s.encode(&queue, &mut e, &p).unwrap();
        let b = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (w * h * 8) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        e.copy_texture_to_buffer(hdr.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &b, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(h) } }, ext);
        // Diagnostic readbacks: F990 (R32F), Half Depths[0] mip 0 (R16F), AO slice 0 (RG8).
        let g = s.gpu.as_ref().unwrap();
        let dbg: Vec<(wgpu::Buffer, u32, u32, u32)> = [(&g.textures[0], 4u32, w, h, 0u32), (&g.textures[5], 2, w / 2, h / 2, 0), (&g.textures[3], 2, w / 2, h / 2, 0), (&g.textures[1], 2, w / 2, h / 2, 0)]
            .iter()
            .map(|(t, bpp, tw, th, layer)| {
                let bpr = (tw * bpp).div_ceil(256) * 256;
                let buf = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (bpr * th) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
                e.copy_texture_to_buffer(wgpu::TexelCopyTextureInfo { texture: t, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: 0, z: *layer }, aspect: wgpu::TextureAspect::All }, wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bpr), rows_per_image: Some(*th) } }, wgpu::Extent3d { width: *tw, height: *th, depth_or_array_layers: 1 });
                (buf, bpr, *bpp, *th)
            })
            .collect();
        queue.submit([e.finish()]);
        for (k, (buf, bpr, bpp, th)) in dbg.iter().enumerate() {
            buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let d = buf.slice(..).get_mapped_range().unwrap().to_vec();
            let x = if k == 0 { 128 } else { 64 };
            let vals: Vec<String> = (0..*th).step_by(if k == 0 { 8 } else { 4 }).map(|y| {
                let o = (y * bpr + x * bpp) as usize;
                match (k, bpp) {
                    (0, _) => format!("{:.3}", f32::from_le_bytes(d[o..o + 4].try_into().unwrap())),
                    (1, _) => format!("{:.3}", half_value(u16::from_le_bytes([d[o], d[o + 1]]))),
                    _ => format!("{}/{}", d[o], d[o + 1]),
                }
            }).collect();
            eprintln!("diag {k}: {}", vals.join(" "));
        }
        b.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let o = b.slice(..).get_mapped_range().unwrap().to_vec();
        let at = |x: u32, y: u32| half_value(u16::from_le_bytes([o[((y * w + x) * 8) as usize], o[((y * w + x) * 8 + 1) as usize]])) / 0.5;
        // Crease row: floor meets the wall where -16*P11/ndc_y = 800.
        let row = h / 2;
        let cols: Vec<String> = (96..w).step_by(4).map(|x| format!("{x}:{:.3}", at(x, row))).collect();
        eprintln!("step at x {}; factor row {row}: {}", w / 2, cols.join(" "));
        eprintln!("zero-weight column: {:.4}", at(4, row));
        assert_eq!(at(4, row), 1.0, "weight 0 leaves the colour unchanged");
        let dark = (w / 2..w / 2 + 6).map(|x| at(x, row)).fold(1f32, f32::min);
        assert!(dark < 0.99, "far side of the step darkened ({dark}; measured 0.971 at x 128-131)");
        assert!(at(w - 24, row) > 0.95 && at(w / 2 - 24, row) > 0.95, "open wall stays near 1 ({} {})", at(w - 24, row), at(w / 2 - 24, row));
        eprintln!("{}", serde_json::to_string(&s.report()).unwrap());
    }
    fn half_bits(x: f32) -> u16 {
        let b = x.to_bits();
        let sign = ((b >> 16) & 0x8000) as u16;
        let e = ((b >> 23) & 0xff) as i32 - 127 + 15;
        let m = (b >> 13) & 0x3ff;
        if e <= 0 { sign } else if e >= 31 { sign | 0x7c00 } else { sign | ((e as u16) << 10) | m as u16 }
    }
    fn half_value(h: u16) -> f32 {
        let (s, e, m) = (if h >> 15 == 1 { -1f32 } else { 1. }, (h >> 10) & 31, h & 1023);
        s * if e == 0 { m as f32 * 2f32.powi(-24) } else { (1. + m as f32 / 1024.) * 2f32.powi(e as i32 - 15) }
    }
}

/// dlsskeys UI11 (HOST): FA40 blitted into the foliage t42 target of another size after a live DLSS SR switch
/// (foliage bind groups and bundles keep the texture they were bound with; a fresh start binds FA40 itself).
struct Fa40Slot {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
}
const FA40_SLOT_WGSL: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;
struct V { @builtin(position) p: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) i: u32) -> V {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: V;
    o.p = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    o.uv = uv;
    return o;
}
@fragment fn fs(v: V) -> @location(0) vec4<f32> {
    return vec4<f32>(textureSampleLevel(src, smp, v.uv, 0.0).x, 0.0, 0.0, 1.0);
}
"#;
impl Fa40Slot {
    fn new(device: &wgpu::Device, texture: wgpu::Texture, src: &wgpu::TextureView) -> Self {
        let module = crate::shader_checks::module(&device, wgpu::ShaderModuleDescriptor { label: Some("1245 FA40 slot blit (HOST)"), source: wgpu::ShaderSource::Wgsl(FA40_SLOT_WGSL.into()) });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("1245 FA40 slot blit (HOST)"),
            layout: None,
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &[Some(wgpu::TextureFormat::R16Float.into())] }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("1245 FA40 slot linear clamp"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("1245 FA40 slot blit"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(src) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) }],
        });
        let view = texture.create_view(&Default::default());
        Self { texture, view, pipeline, group }
    }
    fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("1245 FA40 -> foliage t42 slot"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &self.view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::WHITE), store: wgpu::StoreOp::Store } })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}
