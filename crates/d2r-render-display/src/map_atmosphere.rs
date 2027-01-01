//! Original atmosphere apply pass for the streamed-map traversal (896).
//!
//! Evidence (shader bodies `S/env886/fog/asm`):
//! - Frame order (STATIC): transparent/additive composite ->
//!   DLSS -> bloom (cutoff, downsamples, upsamples, apply) -> atmosphere list
//!   (reduce/sample/blur only when fogDensity > 0, then apply) ->
//!   tonemap -> SMAA/FXAA. The apply target is the tonemap
//!   input, i.e. the bloomed scene of the 885 chain. Fog therefore lands on top
//!   of particles and bloom, before the tonemap.
//! - Permutation (STATIC): index = APPLY_VOLUMETRIC +
//!   5*HEIGHT_FOG_MODE + 15*APPLY_DEPTH (fits all 30 bodies and the package PRM
//!   table). APPLY_VOLUMETRIC = 0 unless fogDensity > 0; APPLY_DEPTH =
//!   depthFogDensity > 0; HEIGHT_FOG_MODE = 1 in game,
//!   because heightFogDensity is clamped to >= 0.001. The apply
//!   pass is never skipped. act1_outdoors day -> permutation 20.
//! - CB13 (STATIC+EMULATED update): [9] =
//!   (depthFogPlane, depthFogDensity), [10] = depthFogColor (linear as stored),
//!   [11] = (heightFogPlane, max(heightFogDensity, 0.001)), [12].rgb =
//!   heightFogColor, [28].z = density'*0.005/max(plane, 0.1), [29] per pass.
//! - Blend (STATIC, enum decode HYP): color src*ONE +
//!   dst*SRC_ALPHA, alpha src*ZERO + dst*SRC_ALPHA; depth off.
//! - CB3 = the output view's camera block: [0]/[1]
//!   sizes, [2] = 0, [3] = (W'/w, H'/h, w/W', h/H'), [9..12] inverse view,
//!   [13..16] projection, [17..20] inverse projection, [37].w ortho flag.
//! - CB10[53] = (far-near, 1/(far-near), near, 0) (STATIC): t11 is
//!   sampled as normalized linear depth; d >= 1 is sky.
//!
//! Character selection uses oFrontEnd mode 2. Its original nonvolumetric
//! permutations 10/25 reconstruct world Y from scene depth and camera rows.
//! They use the zero base height in CB13[12].w and have no t41 binding.
//! Camera3DWidget clears CB0[0].y, so the shader gives t44.r zero weight.
//!
//! Gameplay host inputs / unresolved (never tuned):
//! - t11: the original producer of t11 is unresolved; this module
//!   writes normalized linear depth from the hardware D32 with an authored HOST
//!   transport (same algebra as the SourceLinearDepth45 HOST transport).
//! - t41: the original 2048^2 D16 top-down height map (drawn set
//!   UNRESOLVED) is a cleared stand-in (all 1.0 = "no ground"), so the
//!   height-fog term is skipped. Its maximum original contribution here is
//!   bounded by extinction 5e-7/unit over < 100 units (receipt field).
//! - t44 (ps_global_attenuation_p output) zero and CB0[0].y level gate 0: both
//!   only reach the height-fog term (inert with the cleared height map).
//! - Vertex buffer of the apply draw UNRESOLVED: the 885 original resolve quad
//!   (clip-space positions, uv 0..1, v down) is used.
//! - Volumetric permutations (fogDensity > 0) are refused (no act1 profile has
//!   fogDensity > 0; generate/sample/reduce/blur are not hosted).
use crate::{Error, Result, need};
use d2r_shader_iridia::{
    PreparedGraphics, PreparedShader, SourceIdentity, SourceShader, Stage, extract_original,
    shader_payload::ShaderPayload, resource_contract::*,
};
use serde::Serialize;
use std::borrow::Cow;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, Weak};

fn bad(e: impl ToString) -> Error {
    Error::Invalid(format!("map atmosphere: {}", e.to_string()))
}

/// Retained original shader packages (CASC-extracted corpus).
pub const SHADER_ROOT: &str = "artifacts/rust-migration192/shader/corpus42/source";
pub const VS_PATH: &str = "data/hd/shaders/vs_atmosphere_apply.bin";
pub const VS_SHA256: &str = "f4806ca5321b2a95e2be07977e812849ce10dca46c7c1c33e3734001b8ddaecc";
pub const VS_BYTES: u64 = 16072;
/// All 30 VS permutations carry the same 428-byte container, stride 520.
pub const VS_DXBC_SHA256: &str = "a23789185ad92ecd1f4fda84538b3e114498e0d3d68da36dcff0c3a81ca9a177";
pub const PS_PATH: &str = "data/hd/shaders/ps_atmosphere_apply.bin";
pub const PS_SHA256: &str = "b02c34fa210e570539b126f70da97a7c5affa411281c241513898872afb51b64";
pub const PS_BYTES: u64 = 73456;
/// Pinned non-volumetric PS permutations: (index, offset, count, dxbc sha).
pub const PS_PERMUTATIONS: [(u32, u64, u64, &str); 6] = [
    (
        0,
        564,
        252,
        "f2d3905a0d88b9b3f1cea7e4f6ded1effe9e75479f095c02e0adef11aef78749",
    ),
    (
        5,
        6276,
        1840,
        "551d434f4cb666ed20487dab8553ce806ef77d6607c45d3b92bacdaf21e6cf32",
    ),
    (
        10,
        19720,
        1664,
        "e7d09c317cb2bb7ff3c0cb8f4e04c6ccc03ceb3e4ca6d01133b02160367be4f0",
    ),
    (
        15,
        32284,
        1244,
        "0e5262b78e7cc3b1ae41c8b9192714eccb0d097b5f12d701f21be80286c4f4b9",
    ),
    (
        20,
        42924,
        2276,
        "91eb936018c843a23b56fbcab2fba0bf35fbed1e6d50374e3af09e208dc83d5e",
    ),
    (
        25,
        58676,
        2100,
        "f49668d3c33ee24b2a16cbe814ad068fbea1b302e37e4ef67b73aa47bb8c2a4a",
    ),
];
/// In-game HEIGHT_FOG_MODE (1 on entering oGame).
pub const IN_GAME_HEIGHT_FOG_MODE: u32 = 1;
/// Permutations hosted for the in-game height-fog mode: depth fog off/on.
pub const HOSTED: [u32; 2] = [5, 20];
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum HeightFogMode {
    Gameplay = IN_GAME_HEIGHT_FOG_MODE,
    Frontend = 2,
}
impl HeightFogMode {
    fn permutation(self, depth: bool) -> u32 {
        permutation(0, self as u32, u32::from(depth))
    }
    fn permutations(self) -> [u32; 2] {
        [self.permutation(false), self.permutation(true)]
    }
}
/// Atmospherics Quality option default 4 -> CB13[0] ints (4, 1, 3, 0).
pub const QUALITY_ROW0: [u32; 4] = [4, 1, 3, 0];
pub const CB3_BYTES: usize = 0x260;
pub const CB13_BYTES: usize = 0x280;
pub const CB10_BYTES: usize = 1536;
pub const CB0_BYTES: usize = 256;
/// Original height-map extent (2048^2 D16, ortho 180 units).
pub const HEIGHTMAP_SIZE: u32 = 2048;

pub fn permutation(vol: u32, hfm: u32, depth: u32) -> u32 {
    vol + 5 * hfm + 15 * depth
}
pub fn vs_identity(perm: u32) -> SourceIdentity {
    SourceIdentity {
        path: VS_PATH.into(),
        resource_sha256: VS_SHA256.into(),
        resource_bytes: VS_BYTES,
        offset: 564 + 520 * perm as u64,
        byte_count: 428,
        dxbc_sha256: VS_DXBC_SHA256.into(),
        stage: Stage::Vertex,
    }
}
pub fn ps_identity(perm: u32) -> Result<SourceIdentity> {
    let (_, offset, count, sha) =
        PS_PERMUTATIONS
            .iter()
            .find(|p| p.0 == perm)
            .ok_or_else(|| {
                bad(format!(
                    "permutation {perm} not pinned (volumetric permutations unresolved)"
                ))
            })?;
    Ok(SourceIdentity {
        path: PS_PATH.into(),
        resource_sha256: PS_SHA256.into(),
        resource_bytes: PS_BYTES,
        offset: *offset,
        byte_count: *count,
        dxbc_sha256: (*sha).into(),
        stage: Stage::Fragment,
    })
}
fn source(repo: &Path, id: &SourceIdentity) -> Result<SourceShader> {
    extract_original(id, |name| {
        Ok(d2r_assets::gamefiles::read_under(&repo.join(SHADER_ROOT), name)?)
    })
    .map_err(bad)
}
fn row(
    class: RegisterClass,
    register: u32,
    group: u32,
    binding: u32,
    resource: ResourceContractKind,
) -> ResourceContract {
    ResourceContract {
        class,
        register,
        space: 0,
        count: 1,
        group,
        binding,
        resource,
    }
}
fn tex2d() -> ResourceContractKind {
    ResourceContractKind::Texture {
        dimension: "d2".into(),
        arrayed: false,
        multisampled: false,
        sample: "float".into(),
    }
}
fn cb(bytes: usize) -> ResourceContractKind {
    ResourceContractKind::ConstantBuffer {
        bound_bytes: bytes as u32,
    }
}
/// VS: b3 (camera block, shared with the PS at group 0 binding 3).
pub fn vertex_contract() -> CallerContract {
    CallerContract {
        revision: RESOURCE_REVISION.into(),
        resources: vec![row(RegisterClass::ConstantBuffer, 3, 0, 3, cb(CB3_BYTES))],
    }
}
/// Gameplay PS (5/20): b0, b3, b10, b13,
/// t11, t41, t44, s1, s3. Binding numbers follow the 885 display convention
/// (b n -> n, t n -> 32+n, s n -> 64+n).
pub fn pixel_contract() -> CallerContract {
    use RegisterClass::*;
    let sampler = || ResourceContractKind::Sampler { comparison: false };
    CallerContract {
        revision: RESOURCE_REVISION.into(),
        resources: vec![
            row(ConstantBuffer, 0, 1, 0, cb(CB0_BYTES)),
            row(ConstantBuffer, 3, 0, 3, cb(CB3_BYTES)),
            row(ConstantBuffer, 10, 1, 10, cb(CB10_BYTES)),
            row(ConstantBuffer, 13, 1, 13, cb(CB13_BYTES)),
            row(ShaderResource, 11, 1, 43, tex2d()),
            row(ShaderResource, 41, 1, 73, tex2d()),
            row(ShaderResource, 44, 1, 76, tex2d()),
            row(Sampler, 1, 1, 65, sampler()),
            row(Sampler, 3, 1, 67, sampler()),
        ],
    }
}

/// Immutable prepared original apply pairs (shared by every host instance).
pub struct AtmospherePrograms {
    mode: HeightFogMode,
    pairs: Vec<(u32, PreparedGraphics)>,
    pub receipt: serde_json::Value,
}
fn spirv_words(s: &PreparedShader) -> Result<&[u32]> {
    s.validate_artifact().map_err(bad)?;
    match s.payload() {
        ShaderPayload::ControlledSpirv { words, .. } => Ok(words),
        _ => Err(bad("controlled original SPIR-V payload required")),
    }
}
/// SPIR-V OpCapability FloatControls2 (6029) present: such words need the 882
/// precise owner (`precise_stage::create_pair`), not the ordinary device route.
pub fn declares_float_controls2(words: &[u32]) -> bool {
    let mut i = 5;
    while i < words.len() {
        let (op, n) = (words[i] & 0xffff, (words[i] >> 16) as usize);
        if n == 0 {
            return false;
        }
        if op == 17 && words.get(i + 1) == Some(&6029) {
            return true;
        }
        i += n;
    }
    false
}
impl AtmospherePrograms {
    /// CPU-only Iridia controlled lift of the original apply pairs.
    pub fn prepare(repo: &Path, limits: &wgpu::Limits) -> Result<Arc<Self>> {
        Self::prepare_for(repo, limits, HeightFogMode::Gameplay)
    }
    /// Character-select widgets use the original oFrontEnd mode (10/25).
    pub fn prepare_frontend(repo: &Path, limits: &wgpu::Limits) -> Result<Arc<Self>> {
        Self::prepare_for(repo, limits, HeightFogMode::Frontend)
    }
    fn prepare_for(repo: &Path, limits: &wgpu::Limits, mode: HeightFogMode) -> Result<Arc<Self>> {
        let mut pixel = pixel_contract();
        if mode == HeightFogMode::Frontend {
            pixel.resources.retain(|r| !(r.class == RegisterClass::ShaderResource && r.register == 41));
        }
        let started = std::time::Instant::now();
        let target = crate::map_display::target(limits, false);
        let mut pairs = vec![];
        let mut stages = serde_json::Map::new();
        for perm in mode.permutations() {
            let vs = source(repo, &vs_identity(perm))?;
            let ps = source(repo, &ps_identity(perm)?)?;
            let profile = format!("atmosphere-apply:{perm}");
            let p = d2r_shader_iridia::prepare_controlled_graphics(
                &profile,
                &vs,
                &ps,
                &vertex_contract(),
                &pixel,
                &crate::map_display::draw_contract(),
                &target,
                None,
            )
            .map_err(|e| bad(format!("permutation {perm} pair: {e}")))?;
            p.validate_for_profile(&profile, vs.identity(), ps.identity())
                .map_err(bad)?;
            let mut fc2 = vec![];
            for s in [&p.vertex, &p.fragment] {
                fc2.push(declares_float_controls2(spirv_words(s)?));
            }
            stages.insert(perm.to_string(), serde_json::json!({
                "vertex_source": p.vertex.identity().source, "pixel_source": p.fragment.identity().source,
                "vertex_spirv_sha256": p.vertex.identity().payload_bytes_sha256, "pixel_spirv_sha256": p.fragment.identity().payload_bytes_sha256, // stored digests
                "float_controls2": fc2,
            }));
            pairs.push((perm, p));
        }
        let receipt = serde_json::json!({
            "schema": "map-atmosphere896-programs-v1",
            "iridia_adapter_revision": d2r_shader_iridia::ADAPTER_REVISION,
            "build_identity_note": "standalone reference-only Iridia build (same status as the 885 display programs)",
            "height_fog_mode": mode as u32, "pairs": stages, "target": target,
            "preparation_ms": started.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Arc::new(Self { mode, pairs, receipt }))
    }
    fn pair(&self, perm: u32) -> Result<&PreparedGraphics> {
        self.pairs
            .iter()
            .find(|(p, _)| *p == perm)
            .map(|(_, g)| g)
            .ok_or_else(|| bad(format!("permutation {perm} not hosted")))
    }
}

// ------------------------------------------------------------ fog record ----
/// VisualData fog fields consumed by the atmosphere (record offsets from the
/// CB13 writer evidence). Values are the profile JSON values, blended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct FogRecord {
    pub fog_scale: [f32; 3],
    pub fog_extent: [f32; 3],
    pub fog_diffuse: [f32; 3],
    pub fog_emissive: [f32; 3],
    pub fog_density: f32,
    pub fog_density_grain: f32,
    pub fog_wispiness: f32,
    pub fog_height_fade: f32,
    pub fog_player_radius: f32,
    pub fog_player_fade: f32,
    pub fog_anisotropy: f32,
    pub fog_churn_strength: f32,
    pub fog_churn_rate: f32,
    pub fog_churn_grain: f32,
    pub depth_fog_color: [f32; 3],
    pub depth_fog_density: f32,
    pub depth_fog_plane: f32,
    pub height_fog_color: [f32; 3],
    pub height_fog_density: f32,
    pub height_fog_plane: f32,
}
fn finite_non_neg(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}

impl FogRecord {
    /// Returns a sanitized copy with all fields finite, densities/colors/extents non-negative,
    /// and anisotropy clamped to `[-1.0, 1.0]`.
    pub fn sanitize(self) -> Self {
        Self {
            fog_scale: self.fog_scale.map(finite_non_neg),
            fog_extent: self.fog_extent.map(finite_non_neg),
            fog_diffuse: self.fog_diffuse.map(finite_non_neg),
            fog_emissive: self.fog_emissive.map(finite_non_neg),
            fog_density: finite_non_neg(self.fog_density),
            fog_density_grain: finite_non_neg(self.fog_density_grain),
            fog_wispiness: finite_non_neg(self.fog_wispiness),
            fog_height_fade: finite_non_neg(self.fog_height_fade),
            fog_player_radius: finite_non_neg(self.fog_player_radius),
            fog_player_fade: finite_non_neg(self.fog_player_fade),
            fog_anisotropy: if self.fog_anisotropy.is_finite() { self.fog_anisotropy.clamp(-1.0, 1.0) } else { 0.0 },
            fog_churn_strength: finite_non_neg(self.fog_churn_strength),
            fog_churn_rate: finite_non_neg(self.fog_churn_rate),
            fog_churn_grain: finite_non_neg(self.fog_churn_grain),
            depth_fog_color: self.depth_fog_color.map(finite_non_neg),
            depth_fog_density: finite_non_neg(self.depth_fog_density),
            depth_fog_plane: finite_non_neg(self.depth_fog_plane),
            height_fog_color: self.height_fog_color.map(finite_non_neg),
            height_fog_density: finite_non_neg(self.height_fog_density),
            height_fog_plane: finite_non_neg(self.height_fog_plane),
        }
    }
    /// Parses the fog keys 886's `VisualProfile::fog` retains verbatim.
    pub fn from_profile_fog(fog: &serde_json::Value) -> Result<Self> {
        let f = |k: &str| {
            fog[k]
                .as_f64()
                .filter(|v| v.is_finite())
                .map(|v| v as f32)
                .ok_or_else(|| bad(format!("profile fog field {k}")))
        };
        let v = |k: &str| -> Result<[f32; 3]> {
            let o = &fog[k];
            Ok([o["x"].as_f64(), o["y"].as_f64(), o["z"].as_f64()]
                .map(|c| c.unwrap_or(f64::NAN) as f32))
            .and_then(|a: [f32; 3]| {
                if a.iter().all(|c| c.is_finite()) {
                    Ok(a)
                } else {
                    Err(bad(format!("profile fog vector {k}")))
                }
            })
        };
        Ok(Self {
            fog_scale: v("fogScale")?,
            fog_extent: v("fogExtent")?,
            fog_diffuse: v("fogDiffuse")?,
            fog_emissive: v("fogEmissive")?,
            fog_density: f("fogDensity")?,
            fog_density_grain: f("fogDensityGrain")?,
            fog_wispiness: f("fogWispiness")?,
            fog_height_fade: f("fogHeightFade")?,
            fog_player_radius: f("fogPlayerRadius")?,
            fog_player_fade: f("fogPlayerFade")?,
            fog_anisotropy: f("fogAnisotropy")?,
            fog_churn_strength: f("fogChurnStrength")?,
            fog_churn_rate: f("fogChurnRate")?,
            fog_churn_grain: f("fogChurnGrain")?,
            depth_fog_color: v("depthFogColor")?,
            depth_fog_density: f("depthFogDensity")?,
            depth_fog_plane: f("depthFogPlane")?,
            height_fog_color: v("heightFogColor")?,
            height_fog_density: f("heightFogDensity")?,
            height_fog_plane: f("heightFogPlane")?,
        }
        .sanitize())
    }
    fn fields(&self) -> Vec<f32> {
        let mut o = vec![];
        for a in [
            self.fog_scale,
            self.fog_extent,
            self.fog_diffuse,
            self.fog_emissive,
        ] {
            o.extend(a);
        }
        o.extend([
            self.fog_density,
            self.fog_density_grain,
            self.fog_wispiness,
            self.fog_height_fade,
            self.fog_player_radius,
            self.fog_player_fade,
            self.fog_anisotropy,
            self.fog_churn_strength,
            self.fog_churn_rate,
            self.fog_churn_grain,
        ]);
        o.extend(self.depth_fog_color);
        o.extend([self.depth_fog_density, self.depth_fog_plane]);
        o.extend(self.height_fog_color);
        o.extend([self.height_fog_density, self.height_fog_plane]);
        o
    }
    fn from_fields(v: &[f32]) -> Self {
        let a = |i: usize| [v[i], v[i + 1], v[i + 2]];
        Self {
            fog_scale: a(0),
            fog_extent: a(3),
            fog_diffuse: a(6),
            fog_emissive: a(9),
            fog_density: v[12],
            fog_density_grain: v[13],
            fog_wispiness: v[14],
            fog_height_fade: v[15],
            fog_player_radius: v[16],
            fog_player_fade: v[17],
            fog_anisotropy: v[18],
            fog_churn_strength: v[19],
            fog_churn_rate: v[20],
            fog_churn_grain: v[21],
            depth_fog_color: a(22),
            depth_fog_density: v[25],
            depth_fog_plane: v[26],
            height_fog_color: a(27),
            height_fog_density: v[30],
            height_fog_plane: v[31],
        }
    }
    /// Weighted sum of the contexts' records (fog follows visual boxes, i.e. the wA weights, f64 accumulation).
    /// Non-finite or non-positive weights are skipped. When blending active depth/height fog against a profile
    /// whose fog plane is zero or density is zero, plane and color stay weighted over active records so fading
    /// into an un-fogged interior box never collapses the fog plane toward zero or darkens fog mid-transition.
    pub fn blend(records: &[(f64, FogRecord)]) -> Self {
        let mut acc = [0f64; 32];
        let mut depth_plane_w = 0f64;
        let mut depth_plane_acc = 0f64;
        let mut depth_color_w = 0f64;
        let mut depth_color_acc = [0f64; 3];
        let mut height_plane_w = 0f64;
        let mut height_plane_acc = 0f64;
        let mut height_color_w = 0f64;
        let mut height_color_acc = [0f64; 3];
        for (w, raw) in records {
            if !w.is_finite() || *w <= 0.0 {
                continue;
            }
            let r = raw.sanitize();
            for (a, v) in acc.iter_mut().zip(r.fields()) {
                *a += *w * v as f64;
            }
            if r.depth_fog_plane > 0.0 {
                depth_plane_w += *w;
                depth_plane_acc += *w * r.depth_fog_plane as f64;
            }
            if r.depth_fog_density > 0.0 {
                depth_color_w += *w;
                for i in 0..3 {
                    depth_color_acc[i] += *w * r.depth_fog_color[i] as f64;
                }
            }
            if r.height_fog_plane > 0.0 {
                height_plane_w += *w;
                height_plane_acc += *w * r.height_fog_plane as f64;
            }
            if r.height_fog_density > 0.0 {
                height_color_w += *w;
                for i in 0..3 {
                    height_color_acc[i] += *w * r.height_fog_color[i] as f64;
                }
            }
        }
        if acc[25] > 0.0 {
            if depth_plane_w > 0.0 {
                acc[26] = depth_plane_acc / depth_plane_w;
            }
            if depth_color_w > 0.0 {
                for i in 0..3 {
                    acc[22 + i] = depth_color_acc[i] / depth_color_w;
                }
            }
        }
        if height_plane_w > 0.0 {
            acc[31] = height_plane_acc / height_plane_w;
        }
        if acc[30] > 0.0 && height_color_w > 0.0 {
            for i in 0..3 {
                acc[27 + i] = height_color_acc[i] / height_color_w;
            }
        }
        Self::from_fields(&acc.map(|v| v as f32)).sanitize()
    }
    /// B10b site 10: the permutation the host draws. A volumetric record (fogDensity > 0) is drawn
    /// WITHOUT the volumetric term (APPLY_VOLUMETRIC 0): the volumetric generate/sample/reduce/blur
    /// passes are not hosted, so this is AUTHORED host handling and the image is UNRESOLVED for such
    /// a record (reported at load by `volumetric_profiles` and counted per frame). No installed act1
    /// profile has fogDensity > 0 (3.3.93847: 369/369 vis profiles are 0.0); other game versions may.
    pub fn permutation_hosted(&self) -> u32 {
        permutation(0, IN_GAME_HEIGHT_FOG_MODE, (self.depth_fog_density > 0.) as u32)
    }
    /// fogDensity > 0: the original would select a volumetric permutation (not hosted).
    pub fn volumetric(&self) -> bool {
        self.fog_density > 0.
    }
    /// Permutation selection for the in-game height-fog mode.
    pub fn permutation(&self) -> Result<u32> {
        need(
            !(self.fog_density > 0.),
            "volumetric atmosphere (fogDensity > 0) is unresolved/not hosted",
        )?;
        Ok(permutation(
            0,
            IN_GAME_HEIGHT_FOG_MODE,
            (self.depth_fog_density > 0.) as u32,
        ))
    }
    /// Clamped height-fog density (finite lower bound 0.001).
    pub fn height_density_clamped(&self) -> f32 {
        if self.height_fog_density.is_finite() {
            self.height_fog_density.max(0.001)
        } else {
            0.001
        }
    }
    /// CB13[28].z: density'*0.005/max(plane, 0.1), guaranteed finite and non-negative.
    pub fn height_extinction(&self) -> f32 {
        let plane = if self.height_fog_plane.is_finite() {
            self.height_fog_plane.max(0.1)
        } else {
            0.1
        };
        let ext = self.height_density_clamped() * 0.005 / plane;
        if ext.is_finite() { ext.max(0.0) } else { 0.0 }
    }
}

// --------------------------------------------------------- constant views ----
fn put(b: &mut [u8], row: usize, v: [f32; 4]) {
    for (i, x) in v.iter().enumerate() {
        b[row * 16 + i * 4..row * 16 + i * 4 + 4].copy_from_slice(&x.to_le_bytes());
    }
}
fn put_u(b: &mut [u8], row: usize, v: [u32; 4]) {
    for (i, x) in v.iter().enumerate() {
        b[row * 16 + i * 4..row * 16 + i * 4 + 4].copy_from_slice(&x.to_le_bytes());
    }
}
/// CB13 for the apply pass. Rows written: 0-6 and 8-12 (writer field copies),
/// 25/28/29 (per-pass and derived). Volumetric-only rows 13-24, 26, 27 stay 0:
/// the noise context does not exist when fogDensity == 0 and no
/// non-volumetric apply permutation reads them. 5.w (unnamed)
/// and 12.w (mode-2 ground height, writer unresolved) stay 0.
pub fn cb13(f: &FogRecord, frame_counter: u64, size: (u32, u32)) -> Vec<u8> {
    cb13_for_array(f, frame_counter, size, HeightFogMode::Gameplay).to_vec()
}
#[cfg(test)]
fn cb13_for(f: &FogRecord, frame_counter: u64, size: (u32, u32), mode: HeightFogMode) -> Vec<u8> {
    cb13_for_array(f, frame_counter, size, mode).to_vec()
}
fn cb13_for_array(f: &FogRecord, frame_counter: u64, size: (u32, u32), mode: HeightFogMode) -> [u8; CB13_BYTES] {
    let f = f.sanitize();
    let mut b = [0u8; CB13_BYTES];
    put_u(&mut b, 0, QUALITY_ROW0);
    put(
        &mut b,
        1,
        [f.fog_scale[0], f.fog_scale[1], f.fog_scale[2], 0.],
    );
    put(
        &mut b,
        2,
        [f.fog_diffuse[0], f.fog_diffuse[1], f.fog_diffuse[2], 0.],
    );
    put(
        &mut b,
        3,
        [f.fog_emissive[0], f.fog_emissive[1], f.fog_emissive[2], 0.],
    );
    put(
        &mut b,
        4,
        [
            f.fog_density,
            f.fog_density_grain,
            f.fog_wispiness,
            f.fog_height_fade,
        ],
    );
    put(
        &mut b,
        5,
        [f.fog_player_radius, f.fog_player_fade, f.fog_anisotropy, 0.],
    );
    put(
        &mut b,
        6,
        [
            f.fog_churn_strength,
            f.fog_churn_rate,
            f.fog_churn_grain,
            0.005,
        ],
    );
    put(
        &mut b,
        8,
        [f.fog_extent[0], f.fog_extent[1], f.fog_extent[2], 0.],
    );
    let (raw_plane, raw_density) = match mode {
        HeightFogMode::Gameplay => crate::zoom_depth::depth_fog(f.depth_fog_plane, f.depth_fog_density),
        HeightFogMode::Frontend => (f.depth_fog_plane, f.depth_fog_density),
    };
    let density = finite_non_neg(raw_density);
    let plane = if density > 0.0 {
        if raw_plane.is_finite() { raw_plane.max(1.0) } else { 1.0 }
    } else {
        finite_non_neg(raw_plane)
    };
    put(&mut b, 9, [plane, density, 0., 0.]);
    put(
        &mut b,
        10,
        [
            f.depth_fog_color[0],
            f.depth_fog_color[1],
            f.depth_fog_color[2],
            0.,
        ],
    );
    put(
        &mut b,
        11,
        [f.height_fog_plane, f.height_density_clamped(), 0., 0.],
    );
    put(
        &mut b,
        12,
        [
            f.height_fog_color[0],
            f.height_fog_color[1],
            f.height_fog_color[2],
            0., // Original atmosphere constructor sets the mode-2 base height to zero.
        ],
    );
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    put(&mut b, 25, [w, h, 1. / w, 1. / h]);
    // 28.x = 0.6*passIndex (apply is the only recorded pass here: index 0);
    // 28.y = int frame counter (+1 & 15).
    put(&mut b, 28, [0., 0., f.height_extinction(), 0.]);
    b[28 * 16 + 4..28 * 16 + 8].copy_from_slice(&((frame_counter & 15) as u32).to_le_bytes());
    // 29 = (f180.W'/f240.W', f180.H'/f240.H', 0, 0): no dynamic resolution.
    put(&mut b, 29, [1., 1., 0., 0.]);
    b
}

pub type M4 = [f32; 16];
fn mul(a: &M4, b: &M4) -> M4 {
    let mut o = [0f32; 16];
    for r in 0..4 {
        for c in 0..4 {
            o[r * 4 + c] = (0..4)
                .map(|k| a[r * 4 + k] as f64 * b[k * 4 + c] as f64)
                .sum::<f64>() as f32;
        }
    }
    o
}
fn inverse(m: &M4) -> Result<M4> {
    let mut inv = [0f64; 16];
    let mut s = [[0f64; 8]; 4];
    for r in 0..4 {
        for c in 0..4 {
            s[r][c] = m[r * 4 + c] as f64;
        }
        s[r][4 + r] = 1.;
    }
    for c in 0..4 {
        let p = (c..4)
            .max_by(|x, y| s[*x][c].abs().total_cmp(&s[*y][c].abs()))
            .unwrap();
        need(s[p][c].abs() > 1e-12, "singular camera matrix")?;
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
    for r in 0..4 {
        for c in 0..4 {
            inv[r * 4 + c] = s[r][4 + c];
        }
    }
    Ok(inv.map(|v| v as f32))
}
fn reflect_z() -> M4 {
    [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., -1., 0., 0., 0., 0., 1.,
    ]
}
/// Near/far of the linear-depth normalisation (CB10[53]). Forward (left-handed, D3D)
/// projection z_ndc = P22 + P32/z: its own planes. Reversed infinite-far (878d host,
/// P22 = 0, P32 = near): the gameplay camera range (550, 1060) (research 910 item 2,
/// `map_terrain::GAMEPLAY_LINEAR_DEPTH_RANGE`); the sky mask t >= 1 means >= 1060.
pub fn near_far(projection: &M4) -> Result<(f32, f32)> {
    if projection[10].abs() < 1e-6 || crate::camera::is_reversed_orthographic(projection) { // Orthographic = the gameplay range
        return crate::map_terrain::transport_near_far(projection).map_err(|e| bad(e.to_string()));
    }
    let (a, b) = (projection[10], projection[14]);
    let (n, f) = (-b / a, b / (1. - a));
    need(
        a > 1.
            && b < 0.
            && n > 0.
            && f > n
            && n.is_finite()
            && f.is_finite()
            && projection[15] == 0.,
        "finite perspective forward projection",
    )?;
    Ok((n, f))
}
/// CB3 camera block for the traversal frame.
/// View rows are the original right-handed view (= frame view * reflectZ, the
/// SourceBank root3+80 convention); projection pairs with it.
pub fn cb3(view: &M4, projection: &M4, size: (u32, u32)) -> Result<Vec<u8>> {
    Ok(cb3_array(view, projection, size)?.to_vec())
}
fn cb3_array(view: &M4, projection: &M4, size: (u32, u32)) -> Result<[u8; CB3_BYTES]> {
    let mut b = [0u8; CB3_BYTES];
    let (w, h) = (size.0 as f32, size.1 as f32);
    put(&mut b, 0, [w, h, 1. / w, 1. / h]);
    put(&mut b, 1, [w, h, 1. / w, 1. / h]);
    put(&mut b, 3, [1., 1., 1., 1.]);
    let vr = mul(view, &reflect_z());
    let pr = mul(&reflect_z(), projection);
    let rows = |b: &mut [u8], at: usize, m: &M4| {
        for r in 0..4 {
            put(
                b,
                at + r,
                [m[r * 4], m[r * 4 + 1], m[r * 4 + 2], m[r * 4 + 3]],
            );
        }
    };
    rows(&mut b, 5, &vr);
    rows(&mut b, 9, &inverse(&vr)?);
    rows(&mut b, 13, &pr);
    rows(&mut b, 17, &inverse(&pr)?);
    // [37].w = (P33 != 0): perspective -> 0. [37].xy depth params not read.
    put(&mut b, 37, if crate::camera::is_orthographic(projection) { crate::camera::depth_row(projection) } else { [0., 0., 0., (pr[15] != 0.) as u32 as f32] }); // Original orthographic row (10000, 10, -, 1)
    Ok(b)
}
/// CB10 frame block rows read by the apply plus the exposure scalar row:
/// [0].x = 0.18/((2^EV*10)/65), [53] = (f-n, 1/(f-n), n, 0).
/// [47] (x/y renderer bytes, zw height-map origin) stays 0: UNRESOLVED and inert
/// with the cleared height-map stand-in.
pub fn cb10(exposure: f32, projection: &M4) -> Result<Vec<u8>> {
    Ok(cb10_depth_range_array(exposure, near_far(projection)?).to_vec())
}

fn cb10_depth_range_array(exposure: f32, (n, f): (f32, f32)) -> [u8; CB10_BYTES] {
    let mut b = [0u8; CB10_BYTES];
    put(&mut b, 0, [exposure, 0., 0., 0.]);
    put(&mut b, 53, [f - n, 1. / (f - n), n, 0.]);
    b
}
/// CB0 row0.y = level gate (HYP: the per-frame CB0 stays bound). Same value as the terrain stand-in (0); only reaches height fog.
pub fn cb0(level_gate: f32) -> Vec<u8> {
    cb0_array(level_gate).to_vec()
}
fn cb0_array(level_gate: f32) -> [u8; CB0_BYTES] {
    let mut b = [0u8; CB0_BYTES];
    put(&mut b, 0, [0., level_gate, 0., 0.]);
    b
}
fn transport_bytes(p22: f32, p32: f32, near: f32, far: f32) -> [u8; 16] {
    let mut b = [0u8; 16];
    put(&mut b, 0, [p22, p32, near, far]);
    b
}

/// HOST transport: hardware D32 -> normalized linear depth (z-n)/(f-n), sky 1.
pub const DEPTH_TRANSPORT_WGSL: &str = r#"
// Authored HOST transport (896), not an original shader: the producer of the
// original t11 is unresolved. Same algebra as the SourceLinearDepth45 HOST transport, then the
// original CB10[53] normalization (z - near) / (far - near).
struct P { a:f32, b:f32, near:f32, far:f32 }
@group(0) @binding(0) var hardware:texture_depth_2d;
@group(0) @binding(1) var<uniform> p:P;
@vertex fn vertex(@builtin(vertex_index) id:u32)->@builtin(position) vec4<f32> {
    var x:f32 = -1.0; var y:f32 = -1.0;
    if id == 2u { x = 3.0; }
    if id == 1u { y = 3.0; }
    return vec4<f32>(x,y,0.0,1.0);
}
@fragment fn fragment(@builtin(position) q:vec4<f32>)->@location(0) f32 {
    let z = textureLoad(hardware, vec2<i32>(q.xy), 0);
    // Background: forward depth 1; reversed-Z (878d host, P22 = a = 0) depth 0.
    // camera: orthographic reversed depth (a = P22 < 0): background 0, z = (d - b) / a.
    let ortho = p.a < 0.0;
    if (p.a > 0.0 && z >= 1.0) || (p.a <= 0.0 && z <= 0.0) { return 1.0; }
    return (select(p.b / (z - p.a), (z - p.b) / p.a, ortho) - p.near) / (p.far - p.near);
}
"#;

// ------------------------------------------------------------------ GPU -----
/// Per-frame CPU state of the apply pass (receipts for the report).
#[derive(Clone, Debug, Serialize)]
pub struct AtmosphereFrame {
    pub permutation: u32,
    pub fog: FogRecord,
    pub exposure: f32,
    pub near_far: (f32, f32),
    pub height_extinction: f32,
}

/// Tracks ping-pong depth layer ownership (`0` / `1`) across frames so downstream temporal AA
/// reads the current and previous linear depth layers directly without a full-resolution copy.
#[derive(Debug)]
pub(crate) struct DepthSlotTracker {
    next_write: AtomicU8,
    last_written: AtomicU8,
}

impl DepthSlotTracker {
    pub(crate) const fn new() -> Self {
        Self {
            next_write: AtomicU8::new(0),
            last_written: AtomicU8::new(0),
        }
    }

    pub(crate) fn advance_write(&self) -> usize {
        let slot = self.next_write.fetch_xor(1, Ordering::AcqRel) & 1;
        self.last_written.store(slot, Ordering::Release);
        slot as usize
    }

    pub(crate) fn current_slot(&self) -> usize {
        (self.last_written.load(Ordering::Acquire) & 1) as usize
    }

    #[cfg(test)]
    pub(crate) fn current_and_previous(&self) -> (usize, usize) {
        let cur = self.current_slot();
        (cur, cur ^ 1)
    }
}

pub(crate) struct DepthParity {
    texture: wgpu::Texture,
    slots: DepthSlotTracker,
}

impl DepthParity {
    fn new(texture: wgpu::Texture) -> Self {
        Self { texture, slots: DepthSlotTracker::new() }
    }

    fn advance_write(&self) -> usize {
        self.slots.advance_write()
    }

    pub(crate) fn current_slot(&self) -> usize {
        self.slots.current_slot()
    }
}

static DEPTH_PARITIES: Mutex<Vec<Weak<DepthParity>>> = Mutex::new(Vec::new());

fn register_depth_parity(parity: &Arc<DepthParity>) {
    let mut list = DEPTH_PARITIES.lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|w| w.strong_count() > 0);
    list.push(Arc::downgrade(parity));
}

pub(crate) fn lookup_depth_parity(texture: &wgpu::Texture) -> Option<Arc<DepthParity>> {
    let mut list = DEPTH_PARITIES.lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|w| w.strong_count() > 0);
    list.iter()
        .filter_map(|w| w.upgrade())
        .find(|entry| entry.texture == *texture)
}

fn overwrite_load_op() -> wgpu::LoadOp<wgpu::Color> {
    // SAFETY: full-screen triangle draws cover every target pixel with blending disabled.
    wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() })
}

pub struct MapAtmosphere {
    mode: HeightFogMode,
    pipelines: Vec<(u32, wgpu::RenderPipeline)>,
    transport: wgpu::RenderPipeline,
    transport_group: wgpu::BindGroup,
    transport_buffer: wgpu::Buffer,
    vertex_group: wgpu::BindGroup,
    pixel_layout: wgpu::BindGroupLayout,
    pixel_groups: [wgpu::BindGroup; 2],
    external_pixel_cache: Mutex<Option<(wgpu::TextureView, wgpu::BindGroup)>>,
    cb3: wgpu::Buffer,
    cb0: wgpu::Buffer,
    cb10: wgpu::Buffer,
    cb13: wgpu::Buffer,
    quad: wgpu::Buffer,
    pub linear_depth: wgpu::Texture,
    linear_depth_views: [wgpu::TextureView; 2],
    depth_parity: Option<Arc<DepthParity>>,
    _heightmap: Option<wgpu::Texture>,
    heightmap_view: Option<wgpu::TextureView>,
    _attenuation: wgpu::Texture,
    attenuation_view: wgpu::TextureView,
    s1: wgpu::Sampler,
    s3: wgpu::Sampler,
    last_transport: Option<[u8; 16]>,
    last_cb3_key: Option<([u32; 16], [u32; 16])>,
    last_cb10_key: Option<[u32; 3]>,
    last_cb13: Option<[u8; CB13_BYTES]>,
    current: Option<AtmosphereFrame>,
    pub size: (u32, u32),
    pub receipt: serde_json::Value,
    /// Frames whose blended fog record had fogDensity > 0, drawn without the
    /// volumetric term (UNRESOLVED; one console line at the first such frame).
    pub volumetric_unhosted_frames: u64,
}
fn entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    ty: wgpu::BindingType,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    }
}
fn ubo(size: usize) -> wgpu::BindingType {
    wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Uniform,
        has_dynamic_offset: false,
        min_binding_size: wgpu::BufferSize::new(size as u64),
    }
}
fn tex(filterable: bool) -> wgpu::BindingType {
    wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    }
}
/// Original apply blend: color ONE/SRC_ALPHA, alpha ZERO/SRC_ALPHA.
pub fn apply_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::SrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::SrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}
impl MapAtmosphere {
    /// `depth`: the scene's hardware D32 view (TEXTURE_BINDING), `target_format`
    /// the bloomed-scene format (RGBA16F).
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        programs: &AtmospherePrograms,
        depth: &wgpu::TextureView,
        size: (u32, u32),
        target_format: wgpu::TextureFormat,
    ) -> Result<Self> {
        let started = std::time::Instant::now();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        use wgpu::util::DeviceExt;
        let (vs, fs) = (wgpu::ShaderStages::VERTEX, wgpu::ShaderStages::FRAGMENT);
        let layout = |label: &str, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let vertex_layout = layout(
            "896 original camera block b3",
            &[entry(3, vs | fs, ubo(CB3_BYTES))],
        );
        let mode = programs.mode;
        let mut pixel_layout_entries = vec![
            entry(0, fs, ubo(CB0_BYTES)),
            entry(10, fs, ubo(CB10_BYTES)),
            entry(13, fs, ubo(CB13_BYTES)),
            entry(43, fs, tex(false)),
            entry(76, fs, tex(true)),
            entry(
                65,
                fs,
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            ),
            entry(
                67,
                fs,
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
            ),
        ];
        if mode == HeightFogMode::Gameplay {
            pixel_layout_entries.push(entry(73, fs, tex(false)));
        }
        let pixel_layout = layout("896 original atmosphere apply PS views", &pixel_layout_entries);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("896 atmosphere apply layout"),
            bind_group_layouts: &[Some(&vertex_layout), Some(&pixel_layout)],
            immediate_size: 0,
        });
        let attributes = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 12,
                shader_location: 3,
            },
        ];
        let mut pipelines = vec![];
        for perm in mode.permutations() {
            let p = programs.pair(perm)?;
            let mut module = |s: &PreparedShader| -> Result<(wgpu::ShaderModule, String)> {
                let words = spirv_words(s)?;
                need(
                    !declares_float_controls2(words),
                    "FloatControls2 payload needs the 882 precise owner (create_pair)",
                )?;
                Ok((
                    crate::shader_checks::game_module(&device, wgpu::ShaderModuleDescriptor {
                        label: Some("896 original atmosphere program"),
                        source: wgpu::ShaderSource::SpirV(Cow::Borrowed(words)),
                    }),
                    s.entry_point().map_err(bad)?.to_owned(),
                ))
            };
            let (vm, ve) = module(&p.vertex)?;
            let (fm, fe) = module(&p.fragment)?;
            pipelines.push((
                perm,
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(&format!("896 original atmosphere_apply permutation {perm}")),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &vm,
                        entry_point: Some(&ve),
                        compilation_options: Default::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: 20,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &attributes,
                        })],
                    },
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        front_face: wgpu::FrontFace::Ccw,
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &fm,
                        entry_point: Some(&fe),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: target_format,
                            blend: Some(apply_blend()),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                }),
            ));
        }
        // HOST depth transport.
        let tshader = crate::shader_checks::module(&device, wgpu::ShaderModuleDescriptor {
            label: Some("896 HOST normalized linear depth"),
            source: wgpu::ShaderSource::Wgsl(DEPTH_TRANSPORT_WGSL.into()),
        });
        let tlayout = layout(
            "896 D32 -> normalized linear depth",
            &[
                entry(
                    0,
                    fs,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(1, fs, ubo(16)),
            ],
        );
        let tpl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("896 HOST depth transport"),
            bind_group_layouts: &[Some(&tlayout)],
            immediate_size: 0,
        });
        let transport = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("896 HOST depth transport"),
            layout: Some(&tpl),
            vertex: wgpu::VertexState {
                module: &tshader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &tshader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R32Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::RED,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let transport_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("896 transport P22/P32/near/far"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let transport_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("896 D32 transport"),
            layout: &tlayout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&crate::scene_marks::depth_read_view(depth)),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: transport_buffer.as_entire_binding(),
                },
            ],
        });
        let make = |label: &str,
                    w: u32,
                    h: u32,
                    format: wgpu::TextureFormat,
                    usage: wgpu::TextureUsages| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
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
        let depth_pingpong = crate::map_smaa::pingpong_on();
        let linear_depth = if depth_pingpong {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("atmosphere t11 normalized linear depth ping-pong pair"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 2 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                texture_binding_view_dimension: None,
                view_formats: &[],
            })
        } else {
            crate::rt_pool::texture(
                device,
                &wgpu::TextureDescriptor {
                    label: Some("atmosphere t11 normalized linear depth"),
                    size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R32Float,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                },
                crate::rt_pool::Class::LinearDepth,
            )
        };
        let depth_parity = depth_pingpong.then(|| {
            let parity = Arc::new(DepthParity::new(linear_depth.clone()));
            register_depth_parity(&parity);
            parity
        });
        // t41 stand-in: original extent, every texel the clear value 1.0 ("no ground").
        let heightmap = (mode == HeightFogMode::Gameplay).then(|| {
            let heightmap = make(
                "896 t41 height map stand-in (cleared 1.0)",
                HEIGHTMAP_SIZE,
                HEIGHTMAP_SIZE,
                wgpu::TextureFormat::R32Float,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            );
            let ones: Vec<u8> = std::iter::repeat_n(
                1f32.to_le_bytes(),
                (HEIGHTMAP_SIZE * HEIGHTMAP_SIZE) as usize,
            )
            .flatten()
            .collect();
            queue.write_texture(
                heightmap.as_image_copy(),
                &ones,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(HEIGHTMAP_SIZE * 4),
                    rows_per_image: Some(HEIGHTMAP_SIZE),
                },
                heightmap.size(),
            );
            heightmap
        });
        // t44 stand-in: zero attenuation (no local lights; HYP).
        let attenuation = make(
            "896 t44 attenuation stand-in (0)",
            1,
            1,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            attenuation.as_image_copy(),
            &[0u8; 8],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(1),
            },
            attenuation.size(),
        );
        let buffer = |label: &str, n: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: n as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let cb0_zero = cb0_array(0.);
        let (cb3b, cb0b, cb10b, cb13b) = (
            buffer("896 CB3 camera block", CB3_BYTES),
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("896 CB0"),
                contents: &cb0_zero,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            }),
            buffer("896 CB10 frame rows", CB10_BYTES),
            buffer("896 CB13 atmosphere", CB13_BYTES),
        );
        let quad_bytes = crate::map_display::quad_bytes();
        let quad = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("896 apply quad (885 original resolve quad; apply VB unresolved)"),
            contents: &quad_bytes,
            usage: wgpu::BufferUsages::VERTEX,
        });
        // Quality-0 sampler table rows: s1 linear clamp, s3 point clamp (graphics-sampler-proof.json).
        let sampler = |label: &str, filter: wgpu::FilterMode, mip: wgpu::MipmapFilterMode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: filter,
                min_filter: filter,
                mipmap_filter: mip,
                lod_min_clamp: 0.,
                lod_max_clamp: 16.,
                compare: None,
                anisotropy_clamp: 1,
                border_color: None,
            })
        };
        let s1 = sampler(
            "896 quality0 s1 linear clamp",
            wgpu::FilterMode::Linear,
            wgpu::MipmapFilterMode::Linear,
        );
        let s3 = sampler(
            "896 quality0 s3 point clamp",
            wgpu::FilterMode::Nearest,
            wgpu::MipmapFilterMode::Nearest,
        );
        let view = |t: &wgpu::Texture| t.create_view(&Default::default());
        let linear_depth_views = if depth_pingpong {
            [0u32, 1].map(|layer| {
                linear_depth.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
        } else {
            let single = view(&linear_depth);
            [single.clone(), single]
        };
        let hv = heightmap.as_ref().map(view);
        let av = view(&attenuation);
        let vertex_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("896 b3"),
            layout: &vertex_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 3,
                resource: cb3b.as_entire_binding(),
            }],
        });
        let make_pixel_group = |depth_view: &wgpu::TextureView| {
            let mut pixel_entries = vec![
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: cb0b.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: cb10b.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 13,
                    resource: cb13b.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 43,
                    resource: wgpu::BindingResource::TextureView(depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 76,
                    resource: wgpu::BindingResource::TextureView(&av),
                },
                wgpu::BindGroupEntry {
                    binding: 65,
                    resource: wgpu::BindingResource::Sampler(&s1),
                },
                wgpu::BindGroupEntry {
                    binding: 67,
                    resource: wgpu::BindingResource::Sampler(&s3),
                },
            ];
            if let Some(hv) = &hv {
                pixel_entries.push(wgpu::BindGroupEntry {
                    binding: 73,
                    resource: wgpu::BindingResource::TextureView(hv),
                });
            }
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("896 apply PS bindings"),
                layout: &pixel_layout,
                entries: &pixel_entries,
            })
        };
        let pixel_groups = if depth_pingpong {
            [make_pixel_group(&linear_depth_views[0]), make_pixel_group(&linear_depth_views[1])]
        } else {
            let single = make_pixel_group(&linear_depth_views[0]);
            [single.clone(), single]
        };
        if let Some(e) = crate::map_display::block(scope.pop()) {
            return Err(bad(format!("atmosphere shader/pipeline validation: {e}")));
        }
        let mut receipt = serde_json::json!({
            "schema": "map-atmosphere896-host-v1",
            "programs": programs.receipt,
            "position": "after the 13-pass bloom (apply 2->0 into the bloomed scene), before ps_tonemap_p (original behaviour)",
            "blend": "color ONE/SRC_ALPHA add, alpha ZERO/SRC_ALPHA add (bytes as in the original; enum decode HYP)",
            "host_inputs": {
                "t11": "HOST transport D32 -> normalized linear depth (original producer renderer+0xf990 unresolved)",
                "t41": "cleared 2048^2 stand-in (1.0 = no ground): height-fog term skipped (original drawn set unresolved)",
                "t44": "zero attenuation stand-in (no local lights, HYP)",
                "cb0_level_gate": "0 (terrain stand-in value; CB0 binding at the apply HYP)",
                "cb10_47": "0 (height-map origin; unresolved, inert with the stand-in)",
                "vertex_buffer": "885 original resolve quad (apply VB unresolved)",
                "volumetric": "refused (fogDensity > 0 not hosted)",
            },
            "quad_sha256": d2r_shader_iridia::sha256(&quad_bytes),
            "creation_ms": started.elapsed().as_secs_f64() * 1e3,
        });
        if mode == HeightFogMode::Frontend {
            let inputs = &mut receipt["host_inputs"];
            inputs["t41"] = "absent from both original oFrontEnd shader bodies".into();
            inputs["t44"] = "finite red-channel sample, weight zero in the widget".into();
            inputs["cb0_level_gate"] = "0 (Camera3DWidget activation clears the renderer gate)".into();
            inputs["cb10_47"] = "unused by oFrontEnd permutations".into();
            inputs["cb13_12_w"] = "0 (original atmosphere base height)".into();
        }
        Ok(Self {
            mode,
            pipelines,
            transport,
            transport_group,
            transport_buffer,
            vertex_group,
            pixel_layout,
            pixel_groups,
            external_pixel_cache: Mutex::new(None),
            cb3: cb3b,
            cb0: cb0b,
            cb10: cb10b,
            cb13: cb13b,
            quad,
            linear_depth,
            linear_depth_views,
            depth_parity,
            _heightmap: heightmap,
            heightmap_view: hv,
            _attenuation: attenuation,
            attenuation_view: av,
            s1,
            s3,
            last_transport: None,
            last_cb3_key: None,
            last_cb10_key: None,
            last_cb13: None,
            current: None,
            size,
            receipt,
            volumetric_unhosted_frames: 0,
        })
    }
    /// Writes every constant view for this frame (queue writes, no allocation
    /// of GPU objects) and selects the original permutation.
    pub fn update(
        &mut self,
        queue: &wgpu::Queue,
        view: &M4,
        projection: &M4,
        fog: &FogRecord,
        exposure: f32,
        frame_counter: u64,
    ) -> Result<&AtmosphereFrame> {
        self.update_at_depth_range(queue, view, projection, fog, exposure, frame_counter, near_far(projection)?)
    }

    /// Use one transport range for both the depth target and the original atmosphere shader.
    #[allow(clippy::too_many_arguments)]
    pub fn update_at_depth_range(
        &mut self, queue: &wgpu::Queue, view: &M4, projection: &M4, fog: &FogRecord,
        exposure: f32, frame_counter: u64, (n, f): (f32, f32),
    ) -> Result<&AtmosphereFrame> {
        need(n.is_finite() && f.is_finite() && n >= 0. && f > n, "valid atmosphere depth range")?;
        // Never refuse a volumetric record mid-session; draw it without the volumetric term
        // (UNRESOLVED), counted, one line at the first frame.
        let permutation = self.mode.permutation(fog.depth_fog_density > 0.);
        if fog.volumetric() {
            self.volumetric_unhosted_frames += 1;
        }
        let transport = transport_bytes(projection[10], projection[14], n, f);
        if self.last_transport != Some(transport) {
            crate::frame_upload::write(queue, &self.transport_buffer, 0, &transport);
            self.last_transport = Some(transport);
        }
        let cb3_key = (view.map(f32::to_bits), projection.map(f32::to_bits));
        if self.last_cb3_key != Some(cb3_key) {
            let bytes = cb3_array(view, projection, self.size)?;
            crate::frame_upload::write(queue, &self.cb3, 0, &bytes);
            self.last_cb3_key = Some(cb3_key);
        }
        // CB0 is pre-initialized to zero and stays constant across frames.
        let cb10_key = [exposure.to_bits(), n.to_bits(), f.to_bits()];
        if self.last_cb10_key != Some(cb10_key) {
            let bytes = cb10_depth_range_array(exposure, (n, f));
            crate::frame_upload::write(queue, &self.cb10, 0, &bytes);
            self.last_cb10_key = Some(cb10_key);
        }
        let cb13_bytes = cb13_for_array(fog, frame_counter, self.size, self.mode);
        if self.last_cb13.as_ref() != Some(&cb13_bytes) {
            crate::frame_upload::write(queue, &self.cb13, 0, &cb13_bytes);
            self.last_cb13 = Some(cb13_bytes);
        }
        self.current = Some(AtmosphereFrame {
            permutation,
            fog: *fog,
            exposure,
            near_far: (n, f),
            height_extinction: fog.height_extinction(),
        });
        Ok(self.current.as_ref().unwrap())
    }
    pub fn current(&self) -> Option<&AtmosphereFrame> {
        self.current.as_ref()
    }
    /// View of the most recently written normalized linear depth layer.
    pub fn linear_depth_view(&self) -> &wgpu::TextureView {
        let slot = self.depth_parity.as_ref().map_or(0, |p| p.current_slot());
        &self.linear_depth_views[slot]
    }
    fn current_pipeline(&self) -> Result<&wgpu::RenderPipeline> {
        let perm = self
            .current
            .as_ref()
            .ok_or_else(|| bad("update() before encode"))?
            .permutation;
        Ok(&self
            .pipelines
            .iter()
            .find(|(p, _)| *p == perm)
            .ok_or_else(|| bad(format!("permutation {perm} not hosted")))?
            .1)
    }
    fn build_pixel_group(&self, device: &wgpu::Device, depth_view: &wgpu::TextureView) -> wgpu::BindGroup {
        let mut pixel_entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: self.cb0.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: self.cb10.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 13,
                resource: self.cb13.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 43,
                resource: wgpu::BindingResource::TextureView(depth_view),
            },
            wgpu::BindGroupEntry {
                binding: 76,
                resource: wgpu::BindingResource::TextureView(&self.attenuation_view),
            },
            wgpu::BindGroupEntry {
                binding: 65,
                resource: wgpu::BindingResource::Sampler(&self.s1),
            },
            wgpu::BindGroupEntry {
                binding: 67,
                resource: wgpu::BindingResource::Sampler(&self.s3),
            },
        ];
        if let Some(hv) = &self.heightmap_view {
            pixel_entries.push(wgpu::BindGroupEntry {
                binding: 73,
                resource: wgpu::BindingResource::TextureView(hv),
            });
        }
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("atmosphere apply external linear depth bindings"),
            layout: &self.pixel_layout,
            entries: &pixel_entries,
        })
    }
    fn encode_apply_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        pipeline: &wgpu::RenderPipeline,
        pixel_group: &wgpu::BindGroup,
    ) {
        let colors = [Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("896 ORIGINAL atmosphere_apply"),
            color_attachments: &colors,
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.vertex_group, &[]);
        pass.set_bind_group(1, pixel_group, &[]);
        pass.set_vertex_buffer(0, self.quad.slice(..));
        pass.set_viewport(0., 0., self.size.0 as f32, self.size.1 as f32, 0., 1.);
        pass.set_scissor_rect(0, 0, self.size.0, self.size.1);
        pass.draw(0..6, 0..1);
    }
    /// Records the HOST depth transport and the original apply draw into
    /// `target` (the bloomed scene the tonemap reads). Requires `update`.
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) -> Result<()> {
        let pipeline = self.current_pipeline()?;
        let slot = self.depth_parity.as_ref().map_or(0, |p| p.advance_write());
        {
            let colors = [Some(wgpu::RenderPassColorAttachment {
                view: &self.linear_depth_views[slot],
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: overwrite_load_op(),
                    store: wgpu::StoreOp::Store,
                },
            })];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("896 HOST linear depth"),
                color_attachments: &colors,
                ..Default::default()
            });
            pass.set_pipeline(&self.transport);
            pass.set_bind_group(0, &self.transport_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.encode_apply_pass(encoder, target, pipeline, &self.pixel_groups[slot]);
        Ok(())
    }
    /// Records the original apply draw into `target`, reusing `external_linear_depth` when
    /// provided so the redundant depth linearization pass is skipped.
    pub fn encode_with_linear_depth(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        external_linear_depth: Option<&wgpu::TextureView>,
    ) -> Result<()> {
        let Some(ext_view) = external_linear_depth else {
            return self.encode(encoder, target);
        };
        let pipeline = self.current_pipeline()?;
        let mut cache = self.external_pixel_cache.lock().unwrap_or_else(|e| e.into_inner());
        let hit = cache.as_ref().is_some_and(|(v, _)| v == ext_view);
        if !hit {
            let group = self.build_pixel_group(device, ext_view);
            *cache = Some((ext_view.clone(), group));
        }
        let pixel_group = &cache.as_ref().expect("external pixel group cached above").1;
        self.encode_apply_pass(encoder, target, pipeline, pixel_group);
        Ok(())
    }
}

// --------------------------------------------------- environment driving ----
/// Fog of the traversal from 886's environment: same contexts as
/// `MapEnvironment::update` (biome of the focus room, time-of-day weights,
/// visual boxes with 0.5 s fades); fog uses the wA weights.
/// B10b site 10: one console line at load (and per re-join) naming the loaded profiles with
/// fogDensity > 0 (drawn without the volumetric term, UNRESOLVED). Returns their names.
pub fn report_volumetric(records: &std::collections::BTreeMap<String, FogRecord>, when: &str) -> Vec<String> {
    let v: Vec<String> = records.iter().filter(|(_, r)| r.volumetric()).map(|(k, _)| k.clone()).collect();
    if !v.is_empty() {
        println!("906 atmosphere {when}: {} profile(s) with fogDensity > 0 will be drawn WITHOUT the volumetric term (volumetric passes not hosted; UNRESOLVED): {}", v.len(), v.join(", "));
    }
    v
}
/// Smooth fog crossfade duration (seconds) across hard biome transitions (e.g. River of Flame to
/// Chaos Sanctuary, Jungle to Travincal, Act V caves to Arreat Summit) to prevent 1-frame color pops.
pub const BIOME_FOG_FADE_SECONDS: f64 = 0.35;

/// Off switch (`D2R_FOG_BIOME_FADE=0`): snap fog immediately on hard biome changes.
pub fn fog_biome_fade_on() -> bool {
    std::env::var_os("D2R_FOG_BIOME_FADE").is_none_or(|v| v != "0")
}

#[cfg(feature = "map-traversal")]
pub struct AtmosphereEnvironment {
    fades: Vec<d2r_map::environment::BoxFade>,
    records: std::collections::BTreeMap<String, FogRecord>,
    last_biome: Option<String>,
    last_fog: Option<FogRecord>,
    biome_blend_from: Option<FogRecord>,
    biome_blend_elapsed: f64,
}
#[cfg(feature = "map-traversal")]
impl AtmosphereEnvironment {
    pub fn new(env: &crate::map_environment::MapEnvironment) -> Result<Self> {
        let mut records = std::collections::BTreeMap::new();
        for (k, p) in &env.data.profiles {
            records.insert(k.clone(), FogRecord::from_profile_fog(&p.fog)?);
        }
        report_volumetric(&records, "load");
        Ok(Self {
            fades: vec![
                d2r_map::environment::BoxFade {
                    weight: 0.,
                    inside: false
                };
                env.index.visual_boxes.len()
            ],
            records,
            last_biome: None,
            last_fog: None,
            biome_blend_from: None,
            biome_blend_elapsed: 0.0,
        })
    }
    /// Clears biome-transition fog smoothing state (e.g. on act reload).
    pub fn reset_biome_fade(&mut self) {
        self.last_biome = None;
        self.last_fog = None;
        self.biome_blend_from = None;
        self.biome_blend_elapsed = 0.0;
    }
    /// 908 generated windows: follow a re-join of the per-piece environment
    /// (`MapEnvironment::set_generated`): fades follow the stable box keys
    /// exactly as the environment's own fades do, and fog records are added for
    /// profiles the re-join loaded.
    pub fn rejoin(
        &mut self,
        env: &crate::map_environment::MapEnvironment,
        old_keys: &[d2r_map::generation::piece_environment::BoxKey],
        new_keys: &[d2r_map::generation::piece_environment::BoxKey],
    ) -> Result<()> {
        need(old_keys.len() == self.fades.len(), "896 rejoin: old box keys")?;
        need(new_keys.len() == env.index.visual_boxes.len(), "896 rejoin: new box keys")?;
        let mut added = std::collections::BTreeMap::new();
        for (k, p) in &env.data.profiles {
            if !self.records.contains_key(k) {
                added.insert(k.clone(), FogRecord::from_profile_fog(&p.fog)?);
            }
        }
        report_volumetric(&added, "rejoin");
        self.records.extend(added);
        self.fades = crate::map_environment::remap_fades(old_keys, &self.fades, new_keys);
        Ok(())
    }
    /// Call once per frame right after `env.update(focus, frame, dt)` with the
    /// same focus and dt; returns the blended fog record and the exposure scalar.
    pub fn update(
        &mut self,
        env: &crate::map_environment::MapEnvironment,
        focus_xz: [f32; 2],
        dt: f64,
    ) -> Result<(FogRecord, f32, Vec<(String, f64)>)> {
        use d2r_map::environment as e;
        let dt_safe = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let ctx = self.fog_contexts(env, focus_xz, dt_safe)?;
        let mut list = vec![];
        let mut weights_out = vec![];
        for c in &ctx {
            let r = self
                .records
                .get(&c.profile)
                .ok_or_else(|| bad(format!("profile {} not loaded", c.profile)))?;
            list.push((c.w_a, *r));
            weights_out.push((c.profile.clone(), c.w_a));
        }
        let exposure = e::exposure_scalar(
            env.blended()
                .ok_or_else(|| bad("environment update() first"))?
                .exposure_value,
        );
        let target = FogRecord::blend(&list);
        let area = env.index.resolve(focus_xz[0], focus_xz[1]);
        let mut fog = target;
        if fog_biome_fade_on() {
            if let Some(prev_biome) = &self.last_biome {
                if *prev_biome != area.biome {
                    if let Some(prev_fog) = self.last_fog {
                        self.biome_blend_from = Some(prev_fog);
                        self.biome_blend_elapsed = 0.0;
                    }
                }
            }
            self.last_biome = Some(area.biome);
            if let Some(from) = self.biome_blend_from {
                self.biome_blend_elapsed += dt_safe;
                let alpha = (self.biome_blend_elapsed / BIOME_FOG_FADE_SECONDS).clamp(0.0, 1.0);
                if alpha >= 1.0 {
                    self.biome_blend_from = None;
                    fog = target;
                } else {
                    fog = FogRecord::blend(&[(1.0 - alpha, from), (alpha, target)]);
                }
            }
            self.last_fog = Some(fog);
        }
        Ok((fog, exposure, weights_out))
    }
    /// Steps the box fades and returns the visual contexts of the fog blend, built by the environment's own box
    /// rules (`map_environment::box_order`, `map_environment::push_box_contexts`).
    pub fn fog_contexts(
        &mut self,
        env: &crate::map_environment::MapEnvironment,
        focus_xz: [f32; 2],
        dt: f64,
    ) -> Result<Vec<d2r_map::environment::Context>> {
        use d2r_map::environment as e;
        let dt_safe = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let area = env.index.resolve(focus_xz[0], focus_xz[1]);
        let biome = env
            .data
            .biomes
            .get(&area.biome)
            .ok_or_else(|| bad("active biome not loaded"))?;
        let (cycle, frac) = env.clock.cycle();
        let weights = e::time_of_day_weights(cycle, frac);
        let mut ctx =
            e::time_of_day_contexts(biome, &weights).map_err(|x| bad(format!("{x:?}")))?;
        let y = if fog_box_focus_on() { env.box_focus_y() } else { crate::map_environment::FOCUS_Y };
        let p = [focus_xz[0], y, focus_xz[1]];
        for (i, b) in env.index.visual_boxes.iter().enumerate() {
            self.fades[i].step(b.contains(p), dt_safe);
        }
        let order = crate::map_environment::box_order(&env.index.visual_boxes, &self.fades);
        crate::map_environment::push_box_contexts(&mut ctx, &env.index.visual_boxes, &self.fades, &order);
        // The active visual event after the boxes, as in the environment blend.
        env.vis_event.push(&mut ctx, &env.data, biome);
        Ok(ctx)
    }
}

/// Off switch (`D2R_FOG_BOX_FOCUS_Y=0`): the fog blend tests its boxes at the constant `FOCUS_Y` again.
pub fn fog_box_focus_on() -> bool {
    std::env::var_os("D2R_FOG_BOX_FOCUS_Y").is_none_or(|v| v != "0")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn day() -> FogRecord {
        FogRecord {
            fog_scale: [5., 20., 50.],
            fog_extent: [40., 8., 20.],
            fog_diffuse: [0.6431373, 0.7607843, 1.],
            fog_density_grain: 0.25,
            fog_wispiness: 0.006,
            fog_height_fade: 1.,
            fog_player_radius: 7.,
            fog_player_fade: 0.464,
            fog_anisotropy: 0.45,
            fog_churn_strength: 0.25,
            fog_churn_rate: 0.25,
            fog_churn_grain: 0.5,
            depth_fog_color: [1., 1., 1.],
            depth_fog_density: 0.5,
            depth_fog_plane: 880.,
            height_fog_color: [1., 1., 1.],
            height_fog_plane: 10.,
            ..Default::default()
        }
    }
    #[test]
    fn act1_day_selects_permutation_20_and_writes_the_original_rows() {
        let f = day();
        assert_eq!(f.permutation().unwrap(), 20);
        let mut dawn1 = f;
        dawn1.depth_fog_density = 0.;
        assert_eq!(dawn1.permutation().unwrap(), 5);
        let mut vol = f;
        vol.fog_density = 0.1;
        assert!(vol.permutation().is_err());
        // B10b site 10: the host draws it without the volumetric term (same permutation as fogDensity 0).
        assert!(vol.volumetric() && !f.volumetric());
        assert_eq!(vol.permutation_hosted(), f.permutation_hosted());
        assert_eq!(f.permutation_hosted(), f.permutation().unwrap());
        let recs: std::collections::BTreeMap<String, FogRecord> = [("a".to_string(), f), ("b".to_string(), vol)].into_iter().collect();
        assert_eq!(report_volumetric(&recs, "test"), vec!["b".to_string()]);
        let b = cb13(&f, 17, (1920, 1080));
        let r = |row: usize, c: usize| {
            f32::from_le_bytes(
                b[row * 16 + c * 4..row * 16 + c * 4 + 4]
                    .try_into()
                    .unwrap(),
            )
        };
        assert_eq!((r(9, 0), r(9, 1)), (880., 0.5));
        assert_eq!((r(10, 0), r(10, 1), r(10, 2)), (1., 1., 1.));
        assert_eq!((r(11, 0), r(11, 1)), (10., 0.001));
        assert_eq!(r(28, 2), 0.001f32 * 0.005 / 10.);
        assert_eq!(
            u32::from_le_bytes(b[28 * 16 + 4..28 * 16 + 8].try_into().unwrap()),
            1
        );
        assert_eq!((r(29, 0), r(29, 1), r(29, 2), r(29, 3)), (1., 1., 0., 0.));
        assert_eq!(u32::from_le_bytes(b[0..4].try_into().unwrap()), 4);
        // Crossfade: plain weighted sums.
        let blended = FogRecord::blend(&[(0.5, f), (0.5, dawn1)]);
        assert_eq!(blended.depth_fog_density, 0.25);
        assert_eq!(blended.permutation().unwrap(), 20);
    }

    #[test]
    fn fog_record_guards_nan_negatives_and_zero_plane_collapse() {
        // NaN, Inf, and negative inputs are sanitized to finite non-negative bounds in both FogRecord and CB13.
        let bad = FogRecord {
            fog_density: -0.5,
            fog_anisotropy: 5.0,
            depth_fog_color: [-1.0, f32::NAN, f32::INFINITY],
            depth_fog_density: -2.0,
            depth_fog_plane: f32::NAN,
            height_fog_color: [f32::NEG_INFINITY, -0.1, 0.4],
            height_fog_density: f32::NAN,
            height_fog_plane: -10.0,
            ..Default::default()
        };
        let clean = bad.sanitize();
        assert_eq!(clean.fog_density, 0.0);
        assert_eq!(clean.fog_anisotropy, 1.0);
        assert_eq!(clean.depth_fog_color, [0.0, 0.0, 0.0]);
        assert_eq!(clean.depth_fog_density, 0.0);
        assert_eq!(clean.depth_fog_plane, 0.0);
        assert_eq!(clean.height_fog_color, [0.0, 0.0, 0.4]);
        assert_eq!(clean.height_density_clamped(), 0.001);
        assert!(clean.height_extinction().is_finite() && clean.height_extinction() > 0.0);

        // CB13 enforces plane >= 1.0 when depth_fog_density > 0 and guards zero viewport size.
        let zero_plane_active = FogRecord { depth_fog_density: 0.4, depth_fog_plane: 0.0, ..day() };
        let b = cb13(&zero_plane_active, 3, (0, 0));
        let r = |row: usize, c: usize| {
            f32::from_le_bytes(b[row * 16 + c * 4..row * 16 + c * 4 + 4].try_into().unwrap())
        };
        assert!(r(9, 0) >= 1.0 && r(9, 0).is_finite());
        assert!(r(25, 2).is_finite() && r(25, 3).is_finite());

        // Blending outdoor depth fog with a disabled interior box (density 0, plane 0, color black)
        // must keep the active depth fog plane & color instead of collapsing plane -> 0 mid-fade!
        let outdoor = FogRecord {
            depth_fog_color: [0.2, 0.4, 0.6],
            depth_fog_density: 0.5,
            depth_fog_plane: 880.0,
            ..day()
        };
        let interior_zero = FogRecord {
            depth_fog_color: [0.0, 0.0, 0.0],
            depth_fog_density: 0.0,
            depth_fog_plane: 0.0,
            ..Default::default()
        };
        let mid = FogRecord::blend(&[(0.05, outdoor), (0.95, interior_zero), (f64::NAN, bad), (-1.0, outdoor)]);
        assert!((mid.depth_fog_density - 0.025).abs() < 1e-5, "density fades smoothly: {}", mid.depth_fog_density);
        assert!((mid.depth_fog_plane - 880.0).abs() < 1e-4, "plane must NOT collapse to 44: {}", mid.depth_fog_plane);
        assert!((mid.depth_fog_color[0] - 0.2).abs() < 1e-5 && (mid.depth_fog_color[2] - 0.6).abs() < 1e-5);
    }
    #[test]
    fn camera_block_and_depth_rows_match_the_original_formulas() {
        // Captured streamed-window camera (map_terrain tests).
        let vr: M4 = [
            0.788_010_8,
            0.471_624_05,
            -0.395_739_56,
            0.,
            -0.,
            0.642_787_6,
            0.766_044_4,
            0.,
            0.615_661_5,
            -0.603_651_3,
            0.506_523_55,
            0.,
            -568.362_85,
            9.799_87,
            -238.223_07,
            1.,
        ];
        let view = mul(&vr, &reflect_z());
        let mut proj = [0.; 16];
        proj[0] = 1.08055;
        proj[5] = 1.92098;
        proj[10] = 1.001;
        proj[11] = 1.;
        proj[14] = -1.001;
        let (n, f) = near_far(&proj).unwrap();
        assert!((n - 1.).abs() < 1e-5 && (f - 1001.).abs() < 0.05, "{n} {f}");
        let b = cb3(&view, &proj, (1920, 1080)).unwrap();
        let r = |row: usize, c: usize| {
            f32::from_le_bytes(
                b[row * 16 + c * 4..row * 16 + c * 4 + 4]
                    .try_into()
                    .unwrap(),
            )
        };
        // [9..12] = inverse view: eye of the captured bank (348.98, 176.19, 476.5).
        assert!(
            (r(12, 0) - 348.98).abs() < 0.02
                && (r(12, 1) - 176.19).abs() < 0.02
                && (r(12, 2) - 476.5).abs() < 0.02
        );
        assert!((r(17, 0) - 1. / 1.08055).abs() < 1e-6 && (r(18, 1) - 1. / 1.92098).abs() < 1e-6);
        assert_eq!(r(37, 3), 0.);
        // CPU model of permutation 15/20 depth fog at the top-left corner ray.
        let c = cb10(0.073125, &proj).unwrap();
        let x = |row: usize, k: usize| {
            f32::from_le_bytes(
                c[row * 16 + k * 4..row * 16 + k * 4 + 4]
                    .try_into()
                    .unwrap(),
            )
        };
        assert_eq!(x(0, 0), 0.073125);
        assert!((x(53, 0) - (f - n)).abs() < 1e-3 && x(53, 2) == n);
        // Ground (y=0) point through the top-left pixel: distance > 880 -> fog.
        let iv = inverse(&vr).unwrap();
        let dir_view = [-r(17, 0), r(18, 1), -1.]; // RH view, top-left NDC (-1, +1)
        let dir: Vec<f32> = (0..3)
            .map(|k| dir_view[0] * iv[k] + dir_view[1] * iv[4 + k] + dir_view[2] * iv[8 + k])
            .collect();
        let t = -iv[13] / dir[1];
        let dist =
            (t * t * (dir_view[0] * dir_view[0] + dir_view[1] * dir_view[1] + 1.) + 1.).sqrt();
        // Diagnostic only (the frame's terrain is not flat): print the corner distance.
        assert!(dist.is_finite() && dist > 0.);
        println!("896 top-left ground distance {dist} (depth fog plane 880)");
    }
    #[test]
    fn frontend_uses_widget_fog_and_constructor_base_height() {
        let mut fog = day();
        fog.height_fog_plane = 21.;
        fog.height_fog_density = 2.7;
        let bytes = cb13_for(&fog, 0, (1920, 1080), HeightFogMode::Frontend);
        let value = |r: usize, c: usize| {
            let offset = 16 * r + 4 * c;
            f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
        };
        assert_eq!(HeightFogMode::Frontend.permutations(), [10, 25]);
        assert_eq!(HeightFogMode::Gameplay.permutations(), HOSTED);
        assert_eq!((value(9, 0), value(9, 1)), (fog.depth_fog_plane, fog.depth_fog_density));
        assert_eq!((value(11, 0), value(11, 1)), (21., 2.7));
        assert_eq!(value(12, 3), 0.);
        assert_eq!(value(28, 2), fog.height_extinction());
    }
    #[test]
    fn pinned_permutation_identities_are_consistent() {
        for p in HOSTED.into_iter().chain(HeightFogMode::Frontend.permutations()) {
            assert_eq!(vs_identity(p).offset, 564 + 520 * p as u64);
            assert!(ps_identity(p).is_ok());
        }
        assert!(ps_identity(21).is_err());
        assert_eq!(permutation(0, 1, 1), 20);
    }
    #[test]
    #[ignore = "requires D2R_ATMOSPHERE_ROOT (original atmosphere shader packages); CPU only"]
    fn original_apply_programs_prepare_without_a_device() {
        let root = std::path::PathBuf::from(std::env::var("D2R_ATMOSPHERE_ROOT").unwrap());
        let mut limits = wgpu::Limits::default();
        limits.max_compute_invocations_per_workgroup = 512;
        let p = AtmospherePrograms::prepare(&root, &limits).unwrap();
        println!("{}", serde_json::to_string_pretty(&p.receipt).unwrap());
        let menu = AtmospherePrograms::prepare_frontend(&root, &limits).unwrap();
        for perm in [10, 25] {
            let pair = menu.pair(perm).unwrap();
            assert!(!declares_float_controls2(spirv_words(&pair.fragment).unwrap()));
        }
        println!("{}", serde_json::to_string_pretty(&menu.receipt).unwrap());
    }

    #[test]
    fn depth_slot_tracker_alternates_and_preserves_previous_layer() {
        let tracker = DepthSlotTracker::new();
        assert_eq!(tracker.current_and_previous(), (0, 1));
        assert_eq!(tracker.advance_write(), 0);
        assert_eq!(tracker.current_and_previous(), (0, 1));
        assert_eq!(tracker.advance_write(), 1);
        assert_eq!(tracker.current_and_previous(), (1, 0));
        assert_eq!(tracker.advance_write(), 0);
        assert_eq!(tracker.current_and_previous(), (0, 1));
        // Without another write, readers keep observing the same (current, previous) pair.
        assert_eq!(tracker.current_and_previous(), (0, 1));
    }

    #[test]
    fn stack_constant_builders_match_public_buffers() {
        let view: M4 = [
            1., 0., 0., 0.,
            0., 1., 0., 0.,
            0., 0., 1., 0.,
            0., 0., 900., 1.,
        ];
        let mut proj = [0f32; 16];
        proj[0] = 1.08055;
        proj[5] = 1.92098;
        proj[10] = 1.001;
        proj[11] = 1.0;
        proj[14] = -1.001;
        let fog = day();

        assert_eq!(cb0_array(0.).as_slice(), cb0(0.).as_slice());
        assert!(cb0_array(0.).iter().all(|&b| b == 0));
        assert_eq!(cb3_array(&view, &proj, (1920, 1080)).unwrap().as_slice(), cb3(&view, &proj, (1920, 1080)).unwrap().as_slice());
        let nf = near_far(&proj).unwrap();
        assert_eq!(cb10_depth_range_array(0.073125, nf).as_slice(), cb10(0.073125, &proj).unwrap().as_slice());
        assert_eq!(cb13_for_array(&fog, 17, (1920, 1080), HeightFogMode::Gameplay).as_slice(), cb13(&fog, 17, (1920, 1080)).as_slice());
        let tb = transport_bytes(proj[10], proj[14], nf.0, nf.1);
        assert_eq!(f32::from_le_bytes(tb[0..4].try_into().unwrap()), proj[10]);
        assert_eq!(f32::from_le_bytes(tb[4..8].try_into().unwrap()), proj[14]);
        assert_eq!(f32::from_le_bytes(tb[8..12].try_into().unwrap()), nf.0);
        assert_eq!(f32::from_le_bytes(tb[12..16].try_into().unwrap()), nf.1);
    }
}
