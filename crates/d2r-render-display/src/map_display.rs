//! Original display/post chain for the streamed-map traversal (885).
//!
//! Raw-wgpu host of the SAME original display frame graph the qualified
//! authored-scene path runs after its scene HDR (scene host ->
//! `display_scene::encode_scene` -> `display_graph::encode_raw376`):
//!
//! 1. copy of the input scene HDR into the RGBA16F bloom-scene target (the
//!    additive destination; the first cutoff still samples the input);
//! 2. original `cs_lut_combine_c` (LUT_COMBINE1) over the installed
//!    `default.dds` 65^3 grading volume into a 65^3 RGBA16F storage LUT,
//!    dispatch 9x9x9, 1280 B combine constants (`display::lut_constants`);
//! 3. the original 13-draw bloom schedule (`display::SourceDisplayPlan::original`
//!    from `bloom-render12/source-constants.bin`): cutoff, six downsamples,
//!    six weighted applies (blend constant*src + dst; final weight 0.2 into the
//!    RGBA16F scene copy), R11G11B10 pyramid 1920x1080 .. 30x16;
//! 4. original `ps_tonemap_p` (bloomed scene + generated LUT) into the
//!    original F360 R11G11B10_FLOAT target;
//! 5. original final output: the R8 vignette mask (`create_vignette_p`
//!    over the installed `vignette.texture`, target cleared to white, by the mask
//!    callback) and the final `upsample_p` from the
//!    tonemap target into the RGBA8Unorm output: `rgb = mask.r * sharpened(c)`,
//!    alpha 1. Its sharpen amount CB4[1].z is the "Sharpening" setting / 100
//!    (final, STATIC; see [`SHARPENING_DEFAULT`]). The original frame task runs tonemap ->
//!    SMAA (AA >= 2) / FXAA -> upsample.
//!    - AA off (`D2R_ANTIALIASING=0`): tonemap -> F360 -> upsample -> output, all in
//!      [`MapDisplay::encode`].
//!    - AA on: the tonemap writes [`MapDisplay::aa_target`], the
//!      host's SMAA works on that target in place, then the host calls
//!      [`MapDisplay::encode_final`] (upsample with the mask -> output). Host
//!      difference: the AA target is RGBA8Unorm (the SMAA host's colour format,
//!      `map_smaa`), not F360.
//!    - `D2R_FINAL_STAGE=0` turns the final stage off in every mode (the tonemap
//!      writes the RGBA8 output directly, no vignette): an off switch, not a setting.
//!
//! Every pass uses the original `vs_fullscreen_v` with its 256 B b3 view
//! (`actor_resolve::constants`) and the original 6x20 B quad
//! (`actor_resolve::quad`), and the original display linear/clamp sampler
//! (`display::source_sampler`). Programs are the Iridia controlled lift of the
//! original DXBC; the caller contracts of the former consumed-build
//! `display_iridia365` qualification (removed with Bevy) live here.
//!
//! Build route: like every `d2r-shader-iridia` consumer this needs the
//! generated-root patches of `tools/iridia-source-bootstrap` (patched Iridia,
//! naga, primase-naga, wgpu). Labelled differences against the qualified scene
//! host (accepted minor residual class):
//! - standalone (reference-only) Iridia build identity, not a consumed product
//!   build (same status as the 878 Terrain53 programs);
//! - the D3D12 instance options are the CALLER's: the scene host uses SDK DXC
//!   with FTZ and arithmetic-control results; the traversal device uses its own
//!   defaults. The standalone test measures both.
//!
//! No value is tuned: exposure is whatever the scene producer wrote into the
//! HDR (the SourceBank setter rows), the grading LUT, bloom constants,
//! weights and tonemap are the original inputs listed above.
use crate::{Error, Result, display, need};
use d2r_shader::display::{self as catalogue, DisplayGraphics as G, FinalDisplayGraphics as F};
use d2r_shader_iridia::{
    ComputeLimits, PreparedGraphics, PreparedShader, SourceIdentity, SourceShader, Stage,
    TargetContract, extract_original, shader_payload::ShaderPayload, resource_contract::*,
    stage_link::*,
};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

fn bad(e: impl ToString) -> Error {
    Error::Invalid(format!("map display885: {}", e.to_string()))
}

pub const WIDTH: u32 = display::WIDTH;
pub const HEIGHT: u32 = display::HEIGHT;
/// Usage the producer must give its scene HDR target (sampled by the first
/// bloom cutoff and copied into the bloom-scene target).
pub const INPUT_USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::TEXTURE_BINDING.union(wgpu::TextureUsages::COPY_SRC);
pub const INPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Input formats the chain takes: the viewer's Rgba16Float (and the DLSS SR output) or the
/// original's R11G11B10 scene colour (formats step 3). The bloom scene copy is made in the input's format.
pub fn input_format_ok(format: wgpu::TextureFormat) -> bool {
    format == INPUT_FORMAT || format == crate::formats::HDR_ORIGINAL
}
/// Original bloom base constants, retained `bloom-render12` source capture.
pub const BLOOM_CONSTANTS: &str = "artifacts/synchronous-chain/bloom-render12/source-constants.bin";
/// The four original display pixel programs (all paired with `Fullscreen0`).
pub const PIXELS: [G; 4] = [G::Tonemap0, G::BloomCutoff0, G::BloomDownsample1, G::BloomApply2];
/// Legacy extraction root of the final-output programs and the vignette
/// texture (local, untracked; GameFiles reads the installed storage instead).
pub const FINAL_SOURCE: &str = "artifacts/light1124/final-display/source";
pub const VIGNETTE_TEXTURE: &str = "data/hd/global/textures/vignette/vignette.texture";
/// `create_vignette_p` CB4 (16 B allocated, 12 written by the callback):
/// (W, H, 0x40071c72 = 2.1111112) with W, H the output extent; the 4th word is
/// never written and never read by the program.
pub const VIGNETTE_CB_Z: u32 = 0x40071c72;
/// Final `upsample_p` CB4[1].z: the sharpen amount k (centre weight 1 + 4k, four
/// neighbours -k). final (STATIC):
/// the change callback of the "Sharpening" setting
/// descriptor stores k = float(value) / 100.0; the descriptor's default value is 6 and its range
/// 0..100. The installed Settings.json on the root host also stores "Sharpening": 6.
/// So k = 0.06 by default. Not GPU-verified against a game frame; human approval: none.
pub const SHARPENING_DEFAULT: u32 = 6;
/// The descriptor's range (values outside are clamped like the setting validator).
pub const SHARPENING_MAX: u32 = 100;
/// The "Sharpening" setting value: `D2R_SHARPENING` = 0..100 (the game slider;
/// 0 makes the upsample an identity times the mask), else [`SHARPENING_DEFAULT`]. dlsskeys OP2: the
/// Options row changes it live ([`set_sharpening`]); the env var is the start value.
pub fn sharpening_setting() -> u32 {
    use std::sync::atomic::Ordering;
    let v = SHARPENING_LIVE.load(Ordering::Relaxed);
    if v != u32::MAX {
        return v;
    }
    let start = std::env::var("D2R_SHARPENING").ok().and_then(|v| v.trim().parse::<u32>().ok()).map(|v| v.min(SHARPENING_MAX)).unwrap_or(SHARPENING_DEFAULT);
    let _ = SHARPENING_LIVE.compare_exchange(u32::MAX, start, Ordering::Relaxed, Ordering::Relaxed);
    SHARPENING_LIVE.load(Ordering::Relaxed)
}
/// The live "Sharpening" value (u32::MAX = not read yet).
static SHARPENING_LIVE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
/// dlsskeys OP2: the Options "Sharpening" row (0..100, clamped like the setting validator). The display
/// rewrites its upsample constants on its next frame ([`MapDisplay::sync_sharpening`]); DLSS SR reads the
/// same value per evaluation.
pub fn set_sharpening(v: u32) {
    SHARPENING_LIVE.store(v.min(SHARPENING_MAX), std::sync::atomic::Ordering::Relaxed);
}
/// AUTHORED verification aid (dlsskeys OP2, GPU holds only; off unless a live test script sets it): while held,
/// displays keep the upsample constants they hold, so a Sharpening change reaches DLSS SR alone.
static FINAL_HOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn set_final_hold(held: bool) {
    FINAL_HOLD.store(held, std::sync::atomic::Ordering::Relaxed);
}
/// CB4[1].z = clamped setting / 100 (f32 convert then f32 divide, as the original callback).
pub fn upsample_sharpen(setting: u32) -> f32 {
    setting.min(SHARPENING_MAX) as f32 / 100.0f32
}
/// The original F360 target the tonemap writes and the final upsample reads.
pub const TONEMAP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg11b10Ufloat;

// ------------------------------------------------------- CPU preparation ----
/// Catalogue identity of the display programs.
pub fn graphics_identity(p: &d2r_shader::compiler::OriginalProfile) -> Result<SourceIdentity> {
    catalogue::validate_profile(p)?;
    Ok(SourceIdentity {
        path: p.path.clone(),
        resource_sha256: p.resource_sha256.clone(),
        resource_bytes: p.resource_bytes as u64,
        offset: p.offset as u64,
        byte_count: p.byte_count as u64,
        dxbc_sha256: p.dxbc_sha256.clone(),
        stage: if p.stage == d2r_shader::compiler::Stage::Vertex { Stage::Vertex } else { Stage::Fragment },
    })
}
pub fn compute_identity(p: &d2r_shader::compiler::OriginalComputeProfile) -> Result<SourceIdentity> {
    catalogue::validate_compute_profile(p)?;
    Ok(SourceIdentity {
        path: p.path.clone(),
        resource_sha256: p.resource_sha256.clone(),
        resource_bytes: p.resource_bytes as u64,
        offset: p.offset as u64,
        byte_count: p.byte_count as u64,
        dxbc_sha256: p.dxbc_sha256.clone(),
        stage: Stage::Compute,
    })
}
/// Identity of a final-output program (exact installed profile only).
pub fn final_identity(p: &d2r_shader::compiler::OriginalProfile) -> Result<SourceIdentity> {
    catalogue::validate_final_profile(p)?;
    Ok(SourceIdentity {
        path: p.path.clone(),
        resource_sha256: p.resource_sha256.clone(),
        resource_bytes: p.resource_bytes as u64,
        offset: p.offset as u64,
        byte_count: p.byte_count as u64,
        dxbc_sha256: p.dxbc_sha256.clone(),
        stage: Stage::Fragment,
    })
}
fn final_source(repo: &Path, id: &SourceIdentity) -> Result<SourceShader> {
    extract_original(id, |name| Ok(d2r_assets::gamefiles::read_under(&repo.join(FINAL_SOURCE), name)?)).map_err(bad)
}
/// Retained original shader resources.
fn source(repo: &Path, id: &SourceIdentity) -> Result<SourceShader> {
    let parent = match id.stage {
        Stage::Vertex => "artifacts/research/shaders/postprocess-extra/source",
        Stage::Fragment => "artifacts/nova-worker/reinvestigation/postprocess/source",
        Stage::Compute => "artifacts/developer-update43/ice-bolt-material89/lut-trace/source",
        _ => return Err(bad("unsupported display source stage")),
    };
    extract_original(id, |name| Ok(d2r_assets::gamefiles::read_under(&repo.join(parent), name)?)).map_err(bad)
}
fn row(class: RegisterClass, register: u32, group: u32, binding: u32, resource: ResourceContractKind) -> ResourceContract {
    ResourceContract { class, register, space: 0, count: 1, group, binding, resource }
}
fn texture_kind(dimension: &str) -> ResourceContractKind {
    ResourceContractKind::Texture { dimension: dimension.into(), arrayed: false, multisampled: false, sample: "float".into() }
}
/// Source caller views: VS b3=256B; bloom PS b4=256B, t10, s1; tonemap t10/t11, s0/s1.
pub fn graphics_contract(s: G) -> CallerContract {
    use RegisterClass::*;
    let sampler = ResourceContractKind::Sampler { comparison: false };
    let resources = match s {
        G::Fullscreen0 => vec![row(ConstantBuffer, 3, 0, 3, ResourceContractKind::ConstantBuffer { bound_bytes: 256 })],
        G::Tonemap0 => vec![
            row(ShaderResource, 10, 1, 42, texture_kind("d2")),
            row(ShaderResource, 11, 1, 43, texture_kind("d3")),
            row(Sampler, 0, 1, 64, sampler.clone()),
            row(Sampler, 1, 1, 65, sampler),
        ],
        _ => vec![
            row(ConstantBuffer, 4, 1, 4, ResourceContractKind::ConstantBuffer { bound_bytes: 256 }),
            row(ShaderResource, 10, 1, 42, texture_kind("d2")),
            row(Sampler, 1, 1, 65, sampler),
        ],
    };
    CallerContract { revision: RESOURCE_REVISION.into(), resources }
}
/// Final-output caller views. Vignette: b4, t10 (vignette.texture), s1.
/// Upsample: b4, t10 (F360), t11 (R8 mask), s1, s2.
pub fn final_contract(s: F) -> CallerContract {
    use RegisterClass::*;
    let sampler = ResourceContractKind::Sampler { comparison: false };
    let cb = row(ConstantBuffer, 4, 1, 4, ResourceContractKind::ConstantBuffer { bound_bytes: 256 });
    let resources = match s {
        F::CreateVignette0 => vec![cb, row(ShaderResource, 10, 1, 42, texture_kind("d2")), row(Sampler, 1, 1, 65, sampler)],
        F::Upsample0 => vec![
            cb,
            row(ShaderResource, 10, 1, 42, texture_kind("d2")),
            row(ShaderResource, 11, 1, 43, texture_kind("d2")),
            row(Sampler, 1, 1, 65, sampler.clone()),
            row(Sampler, 2, 1, 66, sampler),
        ],
    };
    CallerContract { revision: RESOURCE_REVISION.into(), resources }
}
/// Source caller: full 1280 B b10, input t10 3D, s1, write-only u4 RGBA16F 3D.
pub fn compute_contract() -> CallerContract {
    use RegisterClass::*;
    CallerContract {
        revision: RESOURCE_REVISION.into(),
        resources: vec![
            row(ConstantBuffer, 10, 2, 10, ResourceContractKind::ConstantBuffer { bound_bytes: 1280 }),
            row(ShaderResource, 10, 2, 42, texture_kind("d3")),
            row(Sampler, 1, 2, 65, ResourceContractKind::Sampler { comparison: false }),
            row(
                UnorderedAccess,
                4,
                2,
                100,
                ResourceContractKind::StorageImage { dimension: "d3".into(), arrayed: false, access: "write".into(), format: "Rgba16Float".into() },
            ),
        ],
    }
}
pub fn draw_contract() -> DrawContract {
    DrawContract { revision: DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 }
}
/// Actual device target, exactly as `display_runtime376::target376`.
pub fn target(l: &wgpu::Limits, compute: bool) -> TargetContract {
    TargetContract {
        revision: "d2r-iridia50-target-v1".into(),
        backend: "dx12".into(),
        max_bind_groups: l.max_bind_groups,
        max_bindings_per_bind_group: l.max_bindings_per_bind_group,
        max_uniform_buffer_binding_size: l.max_uniform_buffer_binding_size as u64,
        max_storage_buffer_binding_size: l.max_storage_buffer_binding_size as u64,
        compute: compute.then_some(ComputeLimits {
            max_invocations_per_workgroup: l.max_compute_invocations_per_workgroup,
            max_workgroup_size: [l.max_compute_workgroup_size_x, l.max_compute_workgroup_size_y, l.max_compute_workgroup_size_z],
            max_workgroup_storage_size: l.max_compute_workgroup_storage_size as u64,
        }),
    }
}
/// Original LUT requires 512 invocations, 8x8x8 groups and a 65 cube; same
/// requirement as `display_runtime376::validate_limits376`.
pub fn validate_limits(l: &wgpu::Limits) -> Result<()> {
    need(
        l.max_compute_invocations_per_workgroup >= 512
            && l.max_compute_workgroup_size_x >= 8
            && l.max_compute_workgroup_size_y >= 8
            && l.max_compute_workgroup_size_z >= 8
            && l.max_texture_dimension_3d >= 65,
        "original LUT requires actual 512 invocations, 8x8x8 groups and 65-cube",
    )
}
/// Device limits a host must request (as `requested_limits376`): defaults plus
/// the original 512-invocation 8x8x8 LUT workgroup. Never inferred from defaults.
pub fn required_limits(available: &wgpu::Limits) -> Result<wgpu::Limits> {
    validate_limits(available)?;
    let mut requested = wgpu::Limits::default();
    requested.max_compute_invocations_per_workgroup = 512;
    requested.max_compute_workgroup_size_z = requested.max_compute_workgroup_size_z.max(8);
    need(requested.check_limits(available), "display885 requested device limits unavailable")?;
    Ok(requested)
}
/// Device features a host must request: the native R11G11B10 bloom targets.
pub fn required_features() -> wgpu::Features {
    wgpu::Features::RG11B10UFLOAT_RENDERABLE
}
/// Adapter capability admission, the scene host's `display::validate_capabilities`.
pub fn validate_adapter(adapter: &wgpu::Adapter, features: wgpu::Features, limits: &wgpu::Limits) -> Result<()> {
    display::validate_capabilities(
        features,
        limits,
        adapter.get_texture_format_features(wgpu::TextureFormat::Rg11b10Ufloat),
        adapter.get_texture_format_features(wgpu::TextureFormat::Rgba16Float),
        adapter.get_texture_format_features(wgpu::TextureFormat::Rgba8Unorm),
    )
}

/// Immutable prepared original display programs, shared by every host instance.
pub struct DisplayPrograms {
    pairs: Vec<(G, PreparedGraphics)>,
    finals: Vec<(F, PreparedGraphics)>,
    compute: PreparedShader,
    pub receipt: serde_json::Value,
}
fn spirv(s: &PreparedShader) -> Result<&[u32]> {
    s.validate_artifact().map_err(bad)?;
    match s.payload() {
        ShaderPayload::ControlledSpirv { words, .. } => Ok(words),
        _ => Err(bad("controlled original SPIR-V payload required")),
    }
}
/// Graphics stages must be controlled SPIR-V (`validate_pair376`); the LUT
/// compute payload is the adapter's WGSL, as the scene host admits it
/// (`DisplayPrograms376::prepare`, "d2r://display376/lut").
fn shader_source(s: &PreparedShader) -> Result<wgpu::ShaderSource<'_>> {
    s.validate_artifact().map_err(bad)?;
    match s.payload() {
        ShaderPayload::ControlledSpirv { words, .. } => Ok(wgpu::ShaderSource::SpirV(Cow::Borrowed(words))),
        ShaderPayload::Wgsl { .. } if s.stage() == Stage::Compute => Ok(wgpu::ShaderSource::Wgsl(Cow::Borrowed(s.wgsl().map_err(bad)?))),
        _ => Err(bad("controlled SPIR-V graphics / adapter WGSL compute payload required")),
    }
}
impl DisplayPrograms {
    /// CPU-only preparation for the actual device limits; no device or World.
    pub fn prepare(repo: &Path, limits: &wgpu::Limits) -> Result<Arc<Self>> {
        let started = std::time::Instant::now();
        validate_limits(limits)?;
        let vertex = source(repo, &graphics_identity(&catalogue::profile(G::Fullscreen0))?)?;
        let graphics_target = target(limits, false);
        let mut pairs = vec![];
        for s in PIXELS {
            let pixel = source(repo, &graphics_identity(&catalogue::profile(s))?)?;
            let profile = catalogue::profile(s).identity;
            let p = d2r_shader_iridia::prepare_controlled_graphics(
                &profile,
                &vertex,
                &pixel,
                &graphics_contract(G::Fullscreen0),
                &graphics_contract(s),
                &draw_contract(),
                &graphics_target,
                None,
            )
            .map_err(|e| bad(format!("{s:?} pair: {e}")))?;
            p.validate_for_profile(&profile, vertex.identity(), pixel.identity()).map_err(bad)?;
            for stage in [&p.vertex, &p.fragment] {
                spirv(stage)?;
                need(stage.target_capabilities() == &serde_json::to_value(&graphics_target)?, "display885 foreign target capabilities")?;
            }
            pairs.push((s, p));
        }
        let mut finals = vec![];
        for s in F::ALL {
            let profile = catalogue::final_profile(s);
            let pixel = final_source(repo, &final_identity(&profile)?)?;
            let p = d2r_shader_iridia::prepare_controlled_graphics(
                &profile.identity,
                &vertex,
                &pixel,
                &graphics_contract(G::Fullscreen0),
                &final_contract(s),
                &draw_contract(),
                &graphics_target,
                None,
            )
            .map_err(|e| bad(format!("{s:?} pair: {e}")))?;
            p.validate_for_profile(&profile.identity, vertex.identity(), pixel.identity()).map_err(bad)?;
            for stage in [&p.vertex, &p.fragment] {
                spirv(stage)?;
                need(stage.target_capabilities() == &serde_json::to_value(&graphics_target)?, "display885 foreign target capabilities")?;
            }
            finals.push((s, p));
        }
        let cs = source(repo, &compute_identity(&catalogue::compute_profile())?)?;
        let compute_target = target(limits, true);
        let compute = d2r_shader_iridia::prepare_controlled_compute(&catalogue::compute_profile().identity, &cs, &compute_contract(), &compute_target).map_err(bad)?;
        need(compute.identity().source == compute_identity(&catalogue::compute_profile())?, "display885 compute source family")?;
        let m = compute.payload().module().map_err(bad)?;
        need(m.entry_points.len() == 1 && m.entry_points[0].workgroup_size == [8, 8, 8], "original LUT 8x8x8 workgroup; no retile")?;
        shader_source(&compute)?;
        let mut stages = BTreeMap::new();
        for (g, p) in pairs.iter().map(|(g, p)| (format!("{g:?}"), p)).chain(finals.iter().map(|(g, p)| (format!("{g:?}"), p))) {
            stages.insert(g, serde_json::json!({
                "vertex_source": p.vertex.identity().source, "pixel_source": p.fragment.identity().source,
                "vertex_spirv_sha256": p.vertex.identity().payload_bytes_sha256, "pixel_spirv_sha256": p.fragment.identity().payload_bytes_sha256,
                "vertex_payload_digest": p.vertex.identity().payload_sha256, "pixel_payload_digest": p.fragment.identity().payload_sha256, // the stored identity digests (validate_artifact proves them equal to the payload), no hash per prepare
            }));
        }
        let receipt = serde_json::json!({
            "schema": "map-display885-programs-v1",
            "iridia_adapter_revision": d2r_shader_iridia::ADAPTER_REVISION,
            "consumed_build_identity": d2r_shader_iridia::consumed_build_identity_sha256(),
            "build_identity_note": "standalone reference-only Iridia build unless consumed identity is present",
            "pairs": stages,
            "compute": {"source": compute.identity().source, "spirv_sha256": compute.identity().payload_bytes_sha256, "payload_digest": compute.identity().payload_sha256, "dispatch":[9,9,9], "extent":[65,65,65]},
            "graphics_target": graphics_target, "compute_target": compute_target,
            "preparation_ms": started.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Arc::new(Self { pairs, finals, compute, receipt }))
    }
    fn pair(&self, g: G) -> &PreparedGraphics {
        &self.pairs.iter().find(|(s, _)| *s == g).expect("all four original pairs prepared").1
    }
    fn final_pair(&self, g: F) -> &PreparedGraphics {
        &self.finals.iter().find(|(s, _)| *s == g).expect("both final pairs prepared").1
    }
}

// ------------------------------------------------------- original inputs ----
/// Original CPU inputs: grading volume, bloom plan and every constant view.
pub struct DisplayInputs {
    pub grading: Vec<u8>,
    /// Normalized path of the 65^3 grading volume loaded into `grading`.
    pub grading_path: String,
    pub plan: display::SourceDisplayPlan,
    /// fullscreen 256 B, LUT 1280 B, then thirteen 256 B bloom views
    /// (same cohort order as `CpuDisplayAssets::constants`).
    pub constants: Vec<Vec<u8>>,
    /// Original quad, 6 x 20 B packed (ATTR0 xyz, ATTR3 uv).
    pub quad: Vec<u8>,
    /// Installed `vignette.texture` (tag 31 RGBA8_UNORM, one level).
    pub vignette: d2r_assets::texture::Texture,
}
impl DisplayInputs {
    pub fn load(repo: &Path) -> Result<Self> {
        Self::load_at(repo, (WIDTH, HEIGHT))
    }
    /// 923: the original display inputs with the bloom schedule of an output extent
    /// (bloom base from the retained capture `BLOOM_CONSTANTS`).
    pub fn load_at(repo: &Path, extent: (u32, u32)) -> Result<Self> {
        Self::load_with_base(repo, extent, &std::fs::read(repo.join(BLOOM_CONSTANTS))?)
    }
    /// consts P6: as [`Self::load_at`], with the bloom base constants PRODUCED from the
    /// visual profile's bloom fields (`d2r_map::captured_inputs::bloom_base`; word 6 is the
    /// program literal, words 4/5 the 1920x1080 reciprocals the schedule rewrites per draw)
    /// instead of the captured `BLOOM_CONSTANTS`. Byte-equal to the capture for the Act I
    /// outdoor profiles (test `bloom_base_from_the_act1_profiles_equals_the_render_capture`);
    /// other bloom fields load with a `VERSION WARN:` line (`display::bloom_base_warning`).
    pub fn load_at_with_bloom(repo: &Path, extent: (u32, u32), bloom: [f32; 4]) -> Result<Self> {
        Self::load_at_with_profile(repo, extent, bloom, "data/hd/env/lut/default.dds")
    }
    pub fn load_at_with_profile(repo: &Path, extent: (u32, u32), bloom: [f32; 4], grading_lut: &str) -> Result<Self> {
        let base = d2r_map::captured_inputs::bloom_base(bloom, (WIDTH, HEIGHT)).map_err(|e| bad(e.to_string()))?;
        Self::load_with_base_and_grading(repo, extent, &base, grading_lut)
    }
    fn load_with_base(repo: &Path, extent: (u32, u32), base: &[u8]) -> Result<Self> {
        Self::load_with_base_and_grading(repo, extent, base, "data/hd/env/lut/default.dds")
    }
    fn load_with_base_and_grading(repo: &Path, extent: (u32, u32), base: &[u8], grading_lut: &str) -> Result<Self> {
        let norm = norm_lut_path(grading_lut);
        let requested = if grading_lut.trim().is_empty() { DEFAULT_GRADING_LUT } else { grading_lut };
        let bytes = d2r_assets::gamefiles::read_under(&repo.join(".local/extracted"), requested)
            .or_else(|_| d2r_assets::gamefiles::read_under(&repo.join("artifacts/synchronous-chain/display03/source"), requested))?;
        let grading = if norm == DEFAULT_GRADING_LUT {
            display::grading_image(&bytes)?
        } else {
            display::grading_volume_image(&bytes)?
        };
        need(grading.len() == display::LUT_BYTES, "original 65-cube grading payload size")?;
        let plan = display::SourceDisplayPlan::original_at(base, extent)?;
        let vignette = d2r_assets::texture::read_texture(&d2r_assets::gamefiles::read_under(&repo.join(FINAL_SOURCE), VIGNETTE_TEXTURE)?)?;
        need(
            vignette.source_view_format()? == d2r_assets::texture::SourceViewFormat::Rgba8Unorm && vignette.mips.len() == 1,
            "original vignette.texture: RGBA8_UNORM, one level",
        )?;
        Ok(Self { grading, grading_path: norm, constants: constants(&plan)?, plan, quad: quad_bytes(), vignette })
    }
}
/// Exact constant cohort the scene host binds (`CpuDisplayAssets::allocate`).
pub fn constants(plan: &display::SourceDisplayPlan) -> Result<Vec<Vec<u8>>> {
    plan.validate()?;
    let mut cb = vec![crate::actor_resolve::constants().to_vec(), display::lut_constants()?];
    cb.extend(plan.bloom.iter().map(|p| {
        let mut b = vec![0; 256];
        b[..32].copy_from_slice(&p.source_cb32);
        b
    }));
    Ok(cb)
}
/// Final-output constant views at the output extent (256 B bound; words the
/// callbacks leave unwritten are never read by the programs and are 0 here).
/// Vignette CB4 = (W, H, 2.1111112); upsample CB4 rows (1, 1, W, H),
/// (1/W, 1/H, k, -), (0, 0, 1, 1) with k = [`upsample_sharpen`] of the setting
/// ([`sharpening_setting`]).
pub fn final_constants(w: u32, h: u32) -> [Vec<u8>; 2] {
    final_constants_with(w, h, upsample_sharpen(sharpening_setting()))
}
pub fn final_constants_with(w: u32, h: u32, k: f32) -> [Vec<u8>; 2] {
    let w = w.max(1);
    let h = h.max(1);
    let k = if k.is_finite() { k.clamp(0.0, 1.0) } else { 0.0 };
    let mut vignette = vec![0u8; 256];
    vignette[0..4].copy_from_slice(&(w as f32).to_le_bytes());
    vignette[4..8].copy_from_slice(&(h as f32).to_le_bytes());
    vignette[8..12].copy_from_slice(&VIGNETTE_CB_Z.to_le_bytes());
    let mut upsample = vec![0u8; 256];
    let rows: [f32; 12] = [1., 1., w as f32, h as f32, 1. / w as f32, 1. / h as f32, k, 0., 0., 0., 1., 1.];
    for (i, v) in rows.iter().enumerate() {
        upsample[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    [vignette, upsample]
}
pub fn quad_bytes() -> Vec<u8> {
    crate::actor_resolve::quad_bytes()
}

// ------------------------------------------------------------------ GPU -----
fn uniform(binding: u32, visibility: wgpu::ShaderStages, size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(size) },
        count: None,
    }
}
fn texture(binding: u32, visibility: wgpu::ShaderStages, view_dimension: wgpu::TextureViewDimension) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension, multisampled: false },
        count: None,
    }
}
fn sampler(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None }
}
/// `display_programs::apply_target`: color Constant*src + One*dst, alpha One/Zero.
fn apply_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Constant, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
        alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::Zero, operation: wgpu::BlendOperation::Add },
    }
}

fn overwrite_load_op() -> wgpu::LoadOp<wgpu::Color> {
    // SAFETY: full-screen quad draws cover every target pixel with blending disabled.
    wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() })
}

/// Dirty-state tracker for the 65^3 `LUT_COMBINE1` compute dispatch.
/// Starts dirty so the first frame generates the LUT; subsequent frames skip the
/// 9x9x9 compute dispatch unless the grading volume or calibration/HDR constants change.
#[derive(Debug)]
struct LutCombineCache {
    dirty: AtomicBool,
    grading_path: String,
    calibration: crate::display_calibration::Calibration,
    hdr: Option<crate::display_calibration::HdrOutput>,
}

impl LutCombineCache {
    fn new(
        grading_path: String,
        calibration: crate::display_calibration::Calibration,
        hdr: Option<crate::display_calibration::HdrOutput>,
    ) -> Self {
        Self {
            dirty: AtomicBool::new(true),
            grading_path,
            calibration,
            hdr,
        }
    }

    fn mark_grading_changed(&mut self, norm_path: String) -> bool {
        if self.grading_path == norm_path {
            return false;
        }
        self.grading_path = norm_path;
        self.dirty.store(true, Ordering::Release);
        true
    }

    fn mark_calibration_changed(
        &mut self,
        calibration: crate::display_calibration::Calibration,
        hdr: Option<crate::display_calibration::HdrOutput>,
    ) -> bool {
        if self.calibration == calibration && self.hdr == hdr {
            return false;
        }
        self.calibration = calibration;
        self.hdr = hdr;
        self.dirty.store(true, Ordering::Release);
        true
    }

    fn invalidate(&self) {
        self.dirty.store(true, Ordering::Release);
    }

    fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    #[cfg(test)]
    fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Acquire)
    }
}

/// One host instance of the original display chain bound to one scene HDR.
pub struct MapDisplay {
    compute: wgpu::ComputePipeline,
    compute_groups: [wgpu::BindGroup; 3],
    tonemap: wgpu::RenderPipeline,
    cutoff: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
    apply_r11: wgpu::RenderPipeline,
    apply_hdr: wgpu::RenderPipeline,
    vertex_group: wgpu::BindGroup,
    bloom_groups: Vec<wgpu::BindGroup>,
    bloom_sampler: wgpu::Sampler,
    tone_group: wgpu::BindGroup,
    upsample: wgpu::RenderPipeline,
    upsample_group: wgpu::BindGroup,
    /// The original final stage (vignette mask x upsample) is on (`D2R_FINAL_STAGE` not 0).
    final_stage: bool,
    /// AA on with the final stage: the upsample runs in [`Self::encode_final`]
    /// after the host's SMAA instead of inside [`Self::encode`].
    final_after_aa: bool,
    /// Tonemap target and final upsample input: original F360 with AA off; with AA on
    /// the RGBA8Unorm colour the host SMAA works on ([`Self::aa_target`]).
    pub tonemapped: wgpu::Texture,
    tonemapped_view: wgpu::TextureView,
    /// Original FE60 R8 vignette mask (white where the program is not drawn).
    pub mask: wgpu::Texture,
    quad: wgpu::Buffer,
    _constants: Vec<wgpu::Buffer>,
    _grading: wgpu::Texture,
    /// Normalized path of the 65^3 grading volume currently uploaded to `_grading`.
    grading_path: String,
    /// Cached validated 65^3 RGBA16F grading volume payloads by normalized path.
    grading_cache: std::collections::HashMap<String, Vec<u8>>,
    /// Visual-profile bloom fields currently written to the 13 bloom constant buffers.
    bloom_fields: [f32; 4],
    plan: display::SourceDisplayPlan,
    input: wgpu::Texture,
    pub lut: wgpu::Texture,
    pub bloom_scene: wgpu::Texture,
    pub bloom: Vec<wgpu::Texture>,
    pub output: wgpu::Texture,
    bloom_scene_view: wgpu::TextureView,
    bloom_views: Vec<wgpu::TextureView>,
    output_view: wgpu::TextureView,
    pub receipt: serde_json::Value,
    /// The upsample constants and the Sharpening value they hold.
    sharpen: Sharpen,
    /// The LUT_COMBINE1 constant buffer and the Brightness / Color Blind values it holds.
    calibration_sync: crate::display_calibration::CalibrationSync,
    /// Tracks whether `LUT_COMBINE1` must be re-dispatched before tonemapping.
    lut_cache: LutCombineCache,
    /// Optional direct-tonemap handoff registered by SMAA T2x to avoid a full-resolution copy.
    smaa_bridge: Mutex<Option<Weak<crate::map_smaa::TonemapBridge>>>,
    /// The frame format this chain produces (SDR RGBA8 unless ui requested linear scRGB and AA is Off).
    frame_presentation: crate::display_hdr::Presentation,
    device: wgpu::Device,
    other_hdr: Mutex<Option<Arc<OtherInput>>>,
}

struct OtherInput {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    cutoff: wgpu::BindGroup,
    tone: wgpu::BindGroup,
}

struct Sharpen {
    buffer: wgpu::Buffer,
    extent: (u32, u32),
    written: u32,
}

impl MapDisplay {
    /// dlsskeys OP2 (live frame hook): when the Sharpening value changed, the upsample constants
    /// (CB4[1].z = value / 100) are written again before this frame. Returns (old, new) when it wrote.
    /// This per-frame display sync also writes the Brightness / Color Blind rows of the
    /// LUT_COMBINE1 block when they changed ([`Self::sync_display_calibration`]; logs its own line).
    pub fn sync_sharpening(&mut self, queue: &wgpu::Queue) -> Option<(u32, u32)> {
        self.sync_display_calibration(queue);
        let now = sharpening_setting();
        let s = &mut self.sharpen;
        if now == s.written || FINAL_HOLD.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let [_, cb] = final_constants_with(s.extent.0, s.extent.1, upsample_sharpen(now));
        crate::frame_upload::write(queue, &s.buffer, 0, &cb);
        Some((std::mem::replace(&mut s.written, now), now))
    }
    /// When the live Brightness (GammaHD) or Color Blind values changed, the 1280 B LUT_COMBINE1
    /// block is written again and the LUT cache is invalidated so the next frame regenerates it.
    pub fn sync_display_calibration(&mut self, queue: &wgpu::Queue) -> Option<(crate::display_calibration::Calibration, crate::display_calibration::Calibration)> {
        use crate::display_calibration::describe;
        match self.calibration_sync.sync(queue) {
            Ok(Some((was, now))) => {
                self.lut_cache.mark_calibration_changed(now, self.calibration_sync.hdr_rows());
                self.lut_cache.invalidate();
                println!("perf OP4 display calibration: {} -> {} (LUT_COMBINE1 CB10 rows 35..46, 47, 49.w, 52.z)", describe(was), describe(now));
                Some((was, now))
            }
            Ok(None) => None,
            Err(e) => {
                eprintln!("perf OP4 WARNING display calibration not written: {e}");
                None
            }
        }
    }
    /// Uploads the active visual profile's 65^3 grading LUT into `_grading` when `path` changes,
    /// marking `LUT_COMBINE1` dirty so the combined display LUT updates on the same frame.
    /// Returns `Ok(true)` when a new volume was uploaded.
    pub fn sync_grading_lut(&mut self, queue: &wgpu::Queue, root: &Path, path: &str) -> Result<bool> {
        let norm = norm_lut_path(path);
        if self.grading_path == norm {
            return Ok(false);
        }
        let payload = if let Some(cached) = self.grading_cache.get(&norm) {
            cached
        } else {
            let requested = if path.trim().is_empty() { DEFAULT_GRADING_LUT } else { path };
            let bytes = d2r_assets::gamefiles::read_under(&root.join(".local/extracted"), requested)
                .or_else(|_| d2r_assets::gamefiles::read_under(&root.join("artifacts/synchronous-chain/display03/source"), requested))?;
            let parsed = display::grading_volume_image(&bytes)?;
            self.grading_cache.entry(norm.clone()).or_insert(parsed)
        };
        queue.write_texture(
            self._grading.as_image_copy(),
            payload,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(65 * 8), rows_per_image: Some(65) },
            self._grading.size(),
        );
        self.lut_cache.mark_grading_changed(norm.clone());
        self.grading_path = norm;
        Ok(true)
    }
    /// Updates the 13 bloom constant buffers when the active visual profile's bloom fields
    /// (`bloomCutoff`, `bloomIntensity`, `bloomSoftness`, `bloomSoftnessMultiplier`) change.
    /// Returns `Ok(true)` when the buffers were rewritten.
    pub fn sync_bloom(&mut self, queue: &wgpu::Queue, bloom: [f32; 4]) -> Result<bool> {
        if self.bloom_fields == bloom || !bloom.iter().all(|v| v.is_finite()) {
            return Ok(false);
        }
        let base = d2r_map::captured_inputs::bloom_base(bloom, (WIDTH, HEIGHT)).map_err(|e| bad(e.to_string()))?;
        let plan = display::SourceDisplayPlan::original_at(&base, self.plan.extent)?;
        for (index, draw) in plan.bloom.iter().enumerate() {
            queue.write_buffer(&self._constants[index + 2], 0, &draw.source_cb32);
        }
        self.bloom_fields = bloom;
        self.plan = plan;
        Ok(true)
    }
    /// Current display output extent.
    pub fn extent(&self) -> (u32, u32) {
        self.plan.extent
    }
    /// Normalized path of the 65^3 grading volume currently bound in this display chain.
    pub fn grading_path(&self) -> &str {
        &self.grading_path
    }
    /// Active visual-profile bloom parameters currently uploaded in the 13 bloom constant buffers.
    pub fn bloom_fields(&self) -> [f32; 4] {
        self.bloom_fields
    }
    /// Active sharpening slider value (`0..=100`) currently written into the upsample constant buffer.
    pub fn sharpening(&self) -> u32 {
        self.sharpen.written
    }
    /// Active SDR brightness and color-blind calibration currently written into `LUT_COMBINE1`.
    pub fn calibration(&self) -> crate::display_calibration::Calibration {
        self.calibration_sync.written()
    }
    /// Captures the active grading LUT, bloom fields, sharpening, and calibration so a resize
    /// or display-mode switch preserves them cleanly.
    pub fn state_snapshot(&self, resolution_scale: u32) -> crate::display_scale::DisplayStateSnapshot {
        crate::display_scale::DisplayStateSnapshot::sanitized(
            &self.grading_path,
            self.bloom_fields,
            self.sharpen.written,
            self.calibration_sync.written(),
            resolution_scale,
        )
    }
}

const DEFAULT_GRADING_LUT: &str = "data/hd/env/lut/default.dds";

fn norm_lut_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        DEFAULT_GRADING_LUT.to_owned()
    } else {
        trimmed.replace('\\', "/").to_ascii_lowercase()
    }
}
/// Size-dependent preview targets and bindings for the gameplay bloom pipelines.
pub struct PreviewBloom {
    plan: display::SourceDisplayPlan,
    levels: Vec<wgpu::TextureView>,
    groups: Vec<wgpu::BindGroup>,
}

impl MapDisplay {
    /// Creates every original display resource and pipeline once (outside any
    /// frame loop). `input` is the producer's scene HDR target (RGBA16F
    /// 1920x1080 with [`INPUT_USAGE`]).
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, programs: &DisplayPrograms, inputs: &DisplayInputs, input: &wgpu::Texture) -> Result<Self> {
        let aa = crate::map_smaa::AaMode::from_env()?;
        let (present, why) = crate::display_hdr::presentation_for(aa.setting()); // AA Off, or SMAA with the float SMAA host
        if present != crate::display_hdr::Presentation::Sdr || crate::display_hdr::requested().is_some() {
            println!("perf OP4 display presentation: {present:?} ({why})");
        }
        Self::new_with_aa(device, queue, programs, inputs, input, aa, wgpu::TextureUsages::empty(), present, true)
    }

    /// Run the original display chain on an independent preview target.
    pub fn new_preview(device: &wgpu::Device, queue: &wgpu::Queue, programs: &DisplayPrograms, inputs: &DisplayInputs, input: &wgpu::Texture) -> Result<Self> {
        Self::new_with_aa(device, queue, programs, inputs, input, crate::map_smaa::AaMode::Off, wgpu::TextureUsages::TEXTURE_BINDING, crate::display_hdr::Presentation::Sdr, false) // Previews stay SDR
    }

    fn new_with_aa(device: &wgpu::Device, queue: &wgpu::Queue, programs: &DisplayPrograms, inputs: &DisplayInputs,
        input: &wgpu::Texture, aa: crate::map_smaa::AaMode, output_usage: wgpu::TextureUsages,
        frame_presentation: crate::display_hdr::Presentation, in_place: bool) -> Result<Self> {
        // Linear scRGB only on a supported path (AA Off, or SMAA once the SMAA host runs on a float colour).
        let frame_presentation = if crate::display_hdr::linear_aa_ok(aa.setting()) { frame_presentation } else { crate::display_hdr::Presentation::Sdr };
        let output_format = frame_presentation.format(); // Rgba8Unorm (SDR) or Rgba16Float (linear scRGB)
        let started = std::time::Instant::now();
        // prep B12 (scene item 2): where creation_ms goes (receipt split_ms).
        let mut laps: Vec<(&str, f64)> = Vec::new();
        let mut lt = started;
        validate_limits(&device.limits())?;
        need(device.features().contains(required_features()), "display885 requires the R11G11B10 renderable feature")?;
        let (w, h) = inputs.plan.extent;
        need(
            input_format_ok(input.format())
                && input.width() == w
                && input.height() == h
                && input.depth_or_array_layers() == 1
                && input.mip_level_count() == 1
                && input.sample_count() == 1
                && input.usage().contains(INPUT_USAGE),
            "display885 input must be the plan-extent RGBA16F or R11G11B10 scene HDR with TEXTURE_BINDING|COPY_SRC",
        )?;
        inputs.plan.validate()?;
        need(inputs.constants == constants(&inputs.plan)? && inputs.quad == quad_bytes() && inputs.quad.len() == 120, "display885 original inputs changed")?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        use wgpu::util::DeviceExt;
        // Shader modules from the prepared original payloads, interned by bytes.
        let mut modules: BTreeMap<String, wgpu::ShaderModule> = BTreeMap::new();
        let mut module = |s: &PreparedShader| -> Result<(String, String)> {
            let source = shader_source(s)?;
            let digest = s.identity().payload_bytes_sha256.clone(); // the stored payload digest, not a hash per module
            modules.entry(digest.clone()).or_insert_with(|| {
                crate::shader_checks::game_module(&device, wgpu::ShaderModuleDescriptor { label: Some("885 original display program"), source })
            });
            Ok((digest, s.entry_point().map_err(bad)?.to_owned()))
        };
        let pair_modules = PIXELS
            .iter()
            .map(|g| {
                let p = programs.pair(*g);
                Ok((*g, module(&p.vertex)?, module(&p.fragment)?))
            })
            .collect::<Result<Vec<_>>>()?;
        let compute_module = module(&programs.compute)?;
        let vs = wgpu::ShaderStages::VERTEX;
        let fs = wgpu::ShaderStages::FRAGMENT;
        let cs = wgpu::ShaderStages::COMPUTE;
        let layout = |label: &str, entries: &[wgpu::BindGroupLayoutEntry]| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries });
        let vertex_layout = layout("885 original fullscreen full256B view", &[uniform(3, vs, 256)]);
        let bloom_layout = layout("885 original display PS views", &[uniform(4, fs, 256), texture(42, fs, wgpu::TextureViewDimension::D2), sampler(65, fs)]);
        let tone_layout = layout(
            "885 original display PS views",
            &[texture(42, fs, wgpu::TextureViewDimension::D2), texture(43, fs, wgpu::TextureViewDimension::D3), sampler(64, fs), sampler(65, fs)],
        );
        let compute_layouts = [
            layout("885 source unused group0", &[]),
            layout("885 source unused group1", &[]),
            layout(
                "885 original LUT Compute full host views",
                &[
                    uniform(10, cs, 1280),
                    texture(42, cs, wgpu::TextureViewDimension::D3),
                    sampler(65, cs),
                    wgpu::BindGroupLayoutEntry {
                        binding: 100,
                        visibility: cs,
                        ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: wgpu::TextureFormat::Rgba16Float, view_dimension: wgpu::TextureViewDimension::D3 },
                        count: None,
                    },
                ],
            ),
        ];
        let graphics_layout = |pixel: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("885 original display layout"), bind_group_layouts: &[Some(&vertex_layout), Some(pixel)], immediate_size: 0 })
        };
        let bloom_pipeline_layout = graphics_layout(&bloom_layout);
        let tone_pipeline_layout = graphics_layout(&tone_layout);
        let vignette_layout = layout("1124 original create_vignette PS views", &[uniform(4, fs, 256), texture(42, fs, wgpu::TextureViewDimension::D2), sampler(65, fs)]);
        let upsample_layout = layout(
            "1124 original upsample PS views",
            &[uniform(4, fs, 256), texture(42, fs, wgpu::TextureViewDimension::D2), texture(43, fs, wgpu::TextureViewDimension::D2), sampler(65, fs), sampler(66, fs)],
        );
        let vignette_pipeline_layout = graphics_layout(&vignette_layout);
        let upsample_pipeline_layout = graphics_layout(&upsample_layout);
        let final_modules = F::ALL
            .iter()
            .map(|g| {
                let p = programs.final_pair(*g);
                Ok((*g, module(&p.vertex)?, module(&p.fragment)?))
            })
            .collect::<Result<Vec<_>>>()?;
        laps.push(("checks, shader modules, bind group and pipeline layouts", lt.elapsed().as_secs_f64() * 1e3));
        lt = std::time::Instant::now();
        let attributes = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 12, shader_location: 3 },
        ];
        let pipeline = |label: String, (vd, ve): &(String, String), (fd, fe): &(String, String), layout: &wgpu::PipelineLayout, format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>| -> wgpu::RenderPipeline {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(&label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &modules[vd],
                    entry_point: Some(ve),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attributes })],
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Ccw, cull_mode: None, ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &modules[fd],
                    entry_point: Some(fe),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let graphics = |g: G, layout: &wgpu::PipelineLayout, format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>| -> wgpu::RenderPipeline {
            let (_, v, f) = pair_modules.iter().find(|(s, _, _)| *s == g).unwrap();
            pipeline(format!("885 display controlled {g:?}"), v, f, layout, format, blend)
        };
        let final_graphics = |g: F, layout: &wgpu::PipelineLayout, format: wgpu::TextureFormat| -> wgpu::RenderPipeline {
            let (_, v, f) = final_modules.iter().find(|(s, _, _)| *s == g).unwrap();
            pipeline(format!("1124 display controlled {g:?}"), v, f, layout, format, None)
        };
        let r11 = wgpu::TextureFormat::Rg11b10Ufloat;
        let final_stage = final_stage();
        let final_after_aa = final_stage && aa != crate::map_smaa::AaMode::Off;
        // Tonemap target: F360 (AA off), RGBA8 AA colour (AA on, final) or the RGBA8 output (stage off).
        let tonemapped_format = if final_after_aa { crate::display_hdr::smaa_colour_format(frame_presentation) /* RGBA8 SDR, original F360 R11G11B10 linear */ } else { TONEMAP_FORMAT };
        let tonemap = graphics(G::Tonemap0, &tone_pipeline_layout, if final_stage { tonemapped_format } else { output_format }, None);
        let vignette_pipeline = final_graphics(F::CreateVignette0, &vignette_pipeline_layout, wgpu::TextureFormat::R8Unorm);
        let upsample = final_graphics(F::Upsample0, &upsample_pipeline_layout, output_format);
        let cutoff = graphics(G::BloomCutoff0, &bloom_pipeline_layout, r11, None);
        let downsample = graphics(G::BloomDownsample1, &bloom_pipeline_layout, r11, None);
        let apply_r11 = graphics(G::BloomApply2, &bloom_pipeline_layout, r11, Some(apply_blend()));
        let apply_hdr = graphics(G::BloomApply2, &bloom_pipeline_layout, input.format(), Some(apply_blend())); // formats HOOK (HDR o0 in the original R11G11B10_FLOAT; off D2R_FORMAT_HDR=0) (writes the bloom scene)
        let compute_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("885 original LUT layout"),
            bind_group_layouts: &[Some(&compute_layouts[0]), Some(&compute_layouts[1]), Some(&compute_layouts[2])],
            immediate_size: 0,
        });
        let compute = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("885 original LUT_COMBINE1"),
            layout: Some(&compute_pipeline_layout),
            module: &modules[&compute_module.0],
            entry_point: Some(&compute_module.1),
            compilation_options: Default::default(),
            cache: None,
        });
        // Original display linear/clamp sampler (`display::source_sampler`).
        laps.push(("render and compute pipelines (tonemap, vignette, upsample, bloom x4, LUT_COMBINE1)", lt.elapsed().as_secs_f64() * 1e3));
        lt = std::time::Instant::now();
        let sampler_state = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("885 original display linear clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            lod_min_clamp: 0.,
            lod_max_clamp: f32::MAX,
            compare: None,
            anisotropy_clamp: 1,
            border_color: None,
        });
        let make = |label: &str, size: (u32, u32, u32), dimension: wgpu::TextureDimension, format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: size.2 },
                mip_level_count: 1,
                sample_count: 1,
                dimension,
                format,
                usage,
                texture_binding_view_dimension: None,
                view_formats: &[],
            })
        };
        let rt = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
        let d3 = wgpu::TextureDimension::D3;
        let d2 = wgpu::TextureDimension::D2;
        let grading = make("885 installed default.dds 65-cube", (65, 65, 65), d3, wgpu::TextureFormat::Rgba16Float, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        queue.write_texture(
            grading.as_image_copy(),
            &inputs.grading,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(65 * 8), rows_per_image: Some(65) },
            grading.size(),
        );
        let lut = make(
            "885 generated LUT 65-cube",
            (65, 65, 65),
            d3,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        );
        let in_place = in_place && input.usage().contains(rt);
        let bloom_scene = if in_place {
            input.clone()
        } else {
            crate::rt_pool::texture(device, &wgpu::TextureDescriptor { label: Some("885 bloom scene (additive destination)"), size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: d2, format: input.format() /* A copy of the input */, usage: rt | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] }, crate::rt_pool::Class::HdrCopy)
        };
        // Pyramid sizes come from the validated original schedule: bloom[i] is draw i's destination.
        let bloom: Vec<wgpu::Texture> = inputs.plan.bloom.iter().take(7).map(|d| make("885 original R11G11B10 bloom level", (d.viewport.0, d.viewport.1, 1), d2, r11, rt)).collect();
        let output = make(if frame_presentation.chain_ready() { "885 original display RGBA16F linear scRGB (perf OP4)" } else { "885 original display RGBA8" }, (w, h, 1), d2, output_format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING | output_usage);
        // With AA on the same slot is the RGBA8 colour the host SMAA reads and writes
        // in place (no extra target: it replaces the F360 that AA off uses).
        let tonemapped = if final_after_aa {
            make(if frame_presentation.chain_ready() { "final tonemap F360 R11G11B10 (SMAA colour on the linear chain, perf OP4)" } else { "final tonemap RGBA8 (SMAA colour, final upsample input)" }, (w, h, 1), d2, tonemapped_format, rt)
        } else {
            make("1124 original F360 tonemap R11G11B10", (w, h, 1), d2, TONEMAP_FORMAT, rt)
        };
        let mask = make("1124 original FE60 R8 vignette mask", (w, h, 1), d2, wgpu::TextureFormat::R8Unorm, rt);
        let vt = &inputs.vignette;
        let vignette_texture = make("1124 installed vignette.texture", (vt.width, vt.height, 1), d2, wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        queue.write_texture(
            vignette_texture.as_image_copy(),
            &vt.mips[0].bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(vt.width * 4), rows_per_image: Some(vt.height) },
            vignette_texture.size(),
        );
        let [vignette_cb, upsample_cb] = final_constants(w, h);
        let rows: Vec<f32> = upsample_cb[..48].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
        let final_constants: Vec<wgpu::Buffer> = [&vignette_cb, &upsample_cb]
            .iter()
            // dlsskeys OP2: COPY_DST, the live Sharpening row rewrites the upsample constants.
            .map(|b| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1124 original final constant view"), contents: b, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST }))
            .collect();
        let sharpen = Sharpen { buffer: final_constants[1].clone(), extent: (w, h), written: sharpening_setting() };
        let constants: Vec<wgpu::Buffer> = inputs
            .constants
            .iter()
            .map(|b| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("885 original display constant view"),
                    contents: b,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                })
            })
            .collect();
        // The live Brightness / Color Blind rows into the LUT block (written once at creation)
        let calibration_sync = crate::display_calibration::CalibrationSync::new_hdr(queue, &constants[1], frame_presentation.chain_ready(), aa.setting())?; // HDR rows while linear, [34].w = AA setting
        laps.push(("samplers, targets (LUT, bloom chain, output, mask), grading and vignette uploads, constants", lt.elapsed().as_secs_f64() * 1e3));
        lt = std::time::Instant::now();
        let quad = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("885 original fullscreen quad"), contents: &inputs.quad, usage: wgpu::BufferUsages::VERTEX });
        let view = |t: &wgpu::Texture| t.create_view(&Default::default());
        let input_view = view(input);
        let grading_view = view(&grading);
        let lut_view = view(&lut);
        let bloom_scene_view = view(&bloom_scene);
        let bloom_views: Vec<_> = bloom.iter().map(view).collect();
        let output_view = view(&output);
        let tonemapped_view = view(&tonemapped);
        let mask_view = view(&mask);
        let vignette_view = view(&vignette_texture);
        let group = |label: &str, layout: &wgpu::BindGroupLayout, entries: &[wgpu::BindGroupEntry]| device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout, entries });
        let compute_groups = [
            group("885 empty Compute namespace prefix", &compute_layouts[0], &[]),
            group("885 empty Compute namespace prefix", &compute_layouts[1], &[]),
            group(
                "885 original65cube Compute bindings",
                &compute_layouts[2],
                &[
                    wgpu::BindGroupEntry { binding: 10, resource: constants[1].as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 42, resource: wgpu::BindingResource::TextureView(&grading_view) },
                    wgpu::BindGroupEntry { binding: 65, resource: wgpu::BindingResource::Sampler(&sampler_state) },
                    wgpu::BindGroupEntry { binding: 100, resource: wgpu::BindingResource::TextureView(&lut_view) },
                ],
            ),
        ];
        let vertex_group = group("885 original fullscreen full256B CB", &vertex_layout, &[wgpu::BindGroupEntry { binding: 3, resource: constants[0].as_entire_binding() }]);
        let mut bloom_groups = vec![];
        for (index, pass) in inputs.plan.bloom.iter().enumerate() {
            let source = if pass.source == 0 { &input_view } else { &bloom_views[pass.source - 1] };
            bloom_groups.push(group(
                "885 original bloom per-source bindings",
                &bloom_layout,
                &[
                    wgpu::BindGroupEntry { binding: 4, resource: constants[index + 2].as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 42, resource: wgpu::BindingResource::TextureView(source) },
                    wgpu::BindGroupEntry { binding: 65, resource: wgpu::BindingResource::Sampler(&sampler_state) },
                ],
            ));
        }
        let tone_group = group(
            "885 original tonemap bloomedHDR/generatedLUT",
            &tone_layout,
            &[
                wgpu::BindGroupEntry { binding: 42, resource: wgpu::BindingResource::TextureView(&bloom_scene_view) },
                wgpu::BindGroupEntry { binding: 43, resource: wgpu::BindingResource::TextureView(&lut_view) },
                wgpu::BindGroupEntry { binding: 64, resource: wgpu::BindingResource::Sampler(&sampler_state) },
                wgpu::BindGroupEntry { binding: 65, resource: wgpu::BindingResource::Sampler(&sampler_state) },
            ],
        );
        let vignette_group = group(
            "1124 original create_vignette bindings",
            &vignette_layout,
            &[
                wgpu::BindGroupEntry { binding: 4, resource: final_constants[0].as_entire_binding() },
                wgpu::BindGroupEntry { binding: 42, resource: wgpu::BindingResource::TextureView(&vignette_view) },
                wgpu::BindGroupEntry { binding: 65, resource: wgpu::BindingResource::Sampler(&sampler_state) },
            ],
        );
        // s2 (mask) state is unknown; at the 1:1 extent every sample is a
        // texel centre, where linear and point filtering agree.
        let upsample_group = group(
            "1124 original upsample bindings",
            &upsample_layout,
            &[
                wgpu::BindGroupEntry { binding: 4, resource: final_constants[1].as_entire_binding() },
                wgpu::BindGroupEntry { binding: 42, resource: wgpu::BindingResource::TextureView(&tonemapped_view) },
                wgpu::BindGroupEntry { binding: 43, resource: wgpu::BindingResource::TextureView(&mask_view) },
                wgpu::BindGroupEntry { binding: 65, resource: wgpu::BindingResource::Sampler(&sampler_state) },
                wgpu::BindGroupEntry { binding: 66, resource: wgpu::BindingResource::Sampler(&sampler_state) },
            ],
        );
        // Vignette mask: depends only on the extent and the installed texture, so
        // the callback (clear FE60 to white, draw create_vignette) runs once.
        let no_vignette = no_vignette();
        let vignette_submission = {
            let mut e = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("1124 vignette mask") });
            let colors = [Some(wgpu::RenderPassColorAttachment {
                view: &mask_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::WHITE), store: wgpu::StoreOp::Store },
            })];
            let mut pass = e.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("1124 ORIGINAL create_vignette"), color_attachments: &colors, ..Default::default() });
            if !no_vignette {
                pass.set_pipeline(&vignette_pipeline);
                pass.set_bind_group(0, &vertex_group, &[]);
                pass.set_bind_group(1, &vignette_group, &[]);
                pass.set_vertex_buffer(0, quad.slice(..));
                pass.set_viewport(0., 0., w as f32, h as f32, 0., 1.);
                pass.set_scissor_rect(0, 0, w, h);
                pass.draw(0..6, 0..1);
            }
            drop(pass);
            queue.submit([e.finish()])
        };
        laps.push(("views, bind groups, LUT dispatch 9x9x9 and vignette pass recorded + submitted", lt.elapsed().as_secs_f64() * 1e3));
        lt = std::time::Instant::now();
        if let Some(e) = crate::map_display::block(scope.pop()) {
            return Err(bad(format!("original display shader/pipeline validation: {e}")));
        }
        vignette_submission.ok_or_else(|| bad("vignette submission failed"))?;
        laps.push(("validation scope pop (waits for the device)", lt.elapsed().as_secs_f64() * 1e3));

        let copy_step = if in_place { "none: bloom into the input HDR" } else { "copy input HDR -> bloom scene" };
        let receipt = serde_json::json!({
            "schema": "map-display885-host-v1",
            "programs": programs.receipt,
            "order": if final_after_aa {
                serde_json::json!([copy_step, "LUT_COMBINE1 9x9x9", "13 original bloom draws", "original tonemap -> RGBA8 AA colour", "host SMAA in place (map_smaa)", "original upsample (AA colour, R8 vignette mask) -> RGBA8 (encode_final)"])
            } else if final_stage {
                serde_json::json!([copy_step, "LUT_COMBINE1 9x9x9", "13 original bloom draws", "original tonemap -> F360 R11G11B10", "original upsample (F360, R8 vignette mask) -> RGBA8"])
            } else {
                serde_json::json!([copy_step, "LUT_COMBINE1 9x9x9", "13 original bloom draws", "original tonemap -> RGBA8 (final stage off: D2R_FINAL_STAGE=0)"])
            },
            "final_stage": if final_after_aa {
                format!("ON with AA {aa:?} (final): original order tonemap -> SMAA -> upsample (vignette mask) -> RGBA8; host difference: AA colour RGBA8Unorm, not F360; off: D2R_FINAL_STAGE=0")
            } else if final_stage {
                "ON, AA off: original tonemap -> F360 -> upsample (vignette mask) -> RGBA8; off: D2R_FINAL_STAGE=0".to_string()
            } else {
                format!("OFF (D2R_FINAL_STAGE=0, AA {aa:?}): tonemap writes the RGBA8 output directly, no vignette")
            },
            "vignette": if no_vignette { "diagnostic D2R_DISPLAY_STAGES=novignette: mask left white" } else { "original create_vignette over installed vignette.texture" },
            "vignette_texture_bytes": inputs.vignette.mips[0].bytes.len(), // no hash per display (was vignette_texture_sha256)
            "upsample_cb4": rows,
            "upsample_sharpen": format!("STATIC (final): CB4[1].z = Sharpening setting {} / 100 = {}; descriptor default 6, D2R_SHARPENING=0..100 (0 = identity)", sharpening_setting(), upsample_sharpen(sharpening_setting())),
            "constants_sha256": inputs.constants.iter().map(|b| d2r_shader_iridia::sha256(b)).collect::<Vec<_>>(),
            "grading_payload_bytes": inputs.grading.len(), // no hash per display (was grading_payload_sha256)
            "quad_sha256": d2r_shader_iridia::sha256(&inputs.quad),
            "bloom_schedule": inputs.plan,
            "unique_shader_modules": modules.len(),
            "creation_ms": started.elapsed().as_secs_f64() * 1e3,
            "split_ms": laps.iter().map(|(k, v)| (k.to_string(), serde_json::json!(v))).collect::<serde_json::Map<_, _>>(),
            "host_differences": ["standalone Iridia build identity", "D3D12 instance/compiler options belong to the calling host device"],
            "presentation_op4": format!("{frame_presentation:?} ({output_format:?})"),
        });
        let bloom_fields: [f32; 4] = std::array::from_fn(|i| {
            f32::from_le_bytes(inputs.plan.bloom[0].source_cb32[i * 4..i * 4 + 4].try_into().unwrap())
        });
        let lut_cache = LutCombineCache::new(inputs.grading_path.clone(), calibration_sync.written(), calibration_sync.hdr_rows());
        let mut grading_cache = std::collections::HashMap::new();
        grading_cache.insert(inputs.grading_path.clone(), inputs.grading.clone());
        Ok(Self {
            compute,
            compute_groups,
            tonemap,
            cutoff,
            downsample,
            apply_r11,
            apply_hdr,
            vertex_group,
            bloom_groups,
            bloom_sampler: sampler_state,
            tone_group,
            upsample,
            upsample_group,
            final_stage,
            final_after_aa,
            tonemapped,
            tonemapped_view,
            mask,
            quad,
            _constants: constants.into_iter().chain(final_constants).collect(),
            sharpen,
            calibration_sync,
            lut_cache,
            smaa_bridge: Mutex::new(None),
            frame_presentation,
            device: device.clone(),
            other_hdr: Mutex::new(None),
            _grading: grading,
            grading_path: inputs.grading_path.clone(),
            grading_cache,
            bloom_fields,
            plan: inputs.plan.clone(),
            input: input.clone(),
            lut,
            bloom_scene,
            bloom,
            output,
            bloom_scene_view,
            bloom_views,
            output_view,
            receipt,
        })
    }
    /// Records the whole original display chain after the producer's scene
    /// passes, in the same encoder (same order as `display_graph::encode_raw376`).
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        self.encode_chain(encoder, &mut |_, _| Ok(())).expect("no atmosphere hook");
    }
    /// The original frame order with the atmosphere apply (896): bloom, then the
    /// atmosphere apply into the bloomed scene, then the tonemap.
    #[cfg(feature = "map-atmosphere")]
    pub fn encode_with_atmosphere(&self, encoder: &mut wgpu::CommandEncoder, atmosphere: &crate::map_atmosphere::MapAtmosphere) -> Result<()> {
        self.encode_with_atmosphere_at(encoder, atmosphere, true)
    }
    /// Variant of [`Self::encode_with_atmosphere`] where `use_pair = false` forces the primary
    /// HDR target (target 0), matching workers that copy back into target 0 after encoding.
    #[cfg(feature = "map-atmosphere")]
    pub fn encode_with_atmosphere_at(&self, encoder: &mut wgpu::CommandEncoder, atmosphere: &crate::map_atmosphere::MapAtmosphere, use_pair: bool) -> Result<()> {
        self.encode_chain_ts_at(encoder, &mut |e, target| atmosphere.encode(e, target), None, use_pair)
    }
    /// 923: [`Self::encode_with_atmosphere`] with a timestamp pair (`ts` = query
    /// set, first index): an empty compute pass writes the start before the
    /// input copy, the tonemap pass writes the end. Diagnostic only.
    #[cfg(feature = "map-atmosphere")]
    pub fn encode_with_atmosphere_ts(&self, encoder: &mut wgpu::CommandEncoder, atmosphere: &crate::map_atmosphere::MapAtmosphere, ts: Option<(&wgpu::QuerySet, u32)>) -> Result<()> {
        if let Some((q, i)) = ts {
            drop(encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("923 display chain start timestamp"), timestamp_writes: Some(wgpu::ComputePassTimestampWrites { query_set: q, beginning_of_pass_write_index: Some(i), end_of_pass_write_index: None }) }));
        }
        self.encode_chain_ts(encoder, &mut |e, target| atmosphere.encode(e, target), ts.map(|(q, i)| (q, i + 1)))
    }
    /// Bloomed scene view (the tonemap input, the original apply target).
    pub fn bloomed_view(&self) -> &wgpu::TextureView {
        &self.bloom_scene_view
    }
    pub fn takes_pair(&self) -> bool {
        self.bloom_scene == self.input
    }
    pub fn bloomed(&self) -> wgpu::Texture {
        self.bloomed_at(true)
    }
    pub fn bloomed_at(&self, use_pair: bool) -> wgpu::Texture {
        use_pair
            .then(|| self.other_input())
            .flatten()
            .map_or_else(|| self.bloom_scene.clone(), |o| o.texture.clone())
    }
    fn other_input(&self) -> Option<Arc<OtherInput>> {
        let (texture, view) = crate::hdr_pair::current_for(&self.input)
            .filter(|(t, _)| self.takes_pair() && *t != self.input)?;
        let mut held = self.other_hdr.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(o) = held.as_ref().filter(|o| o.texture == texture) {
            return Some(o.clone());
        }
        let group = |label, pipeline: &wgpu::RenderPipeline, entries: &[wgpu::BindGroupEntry]| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &pipeline.get_bind_group_layout(1),
                entries,
            })
        };
        let lut_view = self.lut.create_view(&Default::default());
        let cutoff = group(
            "original bloom cutoff over HDR pair 1",
            &self.cutoff,
            &[
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self._constants[2].as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 42,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 65,
                    resource: wgpu::BindingResource::Sampler(&self.bloom_sampler),
                },
            ],
        );
        let tone = group(
            "original tonemap over HDR pair 1",
            &self.tonemap,
            &[
                wgpu::BindGroupEntry {
                    binding: 42,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 43,
                    resource: wgpu::BindingResource::TextureView(&lut_view),
                },
                wgpu::BindGroupEntry {
                    binding: 64,
                    resource: wgpu::BindingResource::Sampler(&self.bloom_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 65,
                    resource: wgpu::BindingResource::Sampler(&self.bloom_sampler),
                },
            ],
        );
        let made = Arc::new(OtherInput {
            texture,
            view,
            cutoff,
            tone,
        });
        *held = Some(made.clone());
        Some(made)
    }
    /// The colour the host's SMAA must work on (create `MapSmaa` with this
    /// texture). With AA on and the final stage on it is the tonemap target, and the host calls
    /// [`Self::encode_final`] after SMAA; otherwise it is [`Self::output`] (as before).
    /// RGBA8 on the SDR chain; on a linear chain `Rg11b10Ufloat`
    /// (original F360), or the `Rgba16Float` output with the final stage off.
    pub fn aa_target(&self) -> &wgpu::Texture {
        if self.final_after_aa { &self.tonemapped } else { &self.output }
    }
    /// The readiness signal for ui. `LinearScRgb` = [`Self::output`] is `Rgba16Float` linear scRGB
    /// with the HDR LUT rows; configure the surface from `display_hdr::choose_swap_chain(.., chain_ready())`.
    pub fn display_presentation(&self) -> crate::display_hdr::Presentation {
        self.frame_presentation
    }
    /// Whether [`Self::encode_final`] records anything (AA on, final stage on).
    pub fn final_after_aa(&self) -> bool {
        self.final_after_aa
    }
    /// The original final upsample (AA colour x R8 vignette mask) into the RGBA8
    /// output, recorded after the host's SMAA (original order tonemap -> SMAA -> upsample).
    /// No-op with AA off (the upsample ran in the chain) or with the stage off.
    pub fn encode_final(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.final_after_aa {
            self.upsample_pass(encoder, None);
        }
    }
    fn resolve_smaa_bridge(&self) -> Option<Arc<crate::map_smaa::TonemapBridge>> {
        if !crate::map_smaa::has_tonemap_bridges() {
            return None;
        }
        let mut cached = self.smaa_bridge.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(weak) = cached.as_ref() {
            if let Some(bridge) = weak.upgrade() {
                return Some(bridge);
            }
            *cached = None;
        }
        let found = crate::map_smaa::lookup_tonemap_bridge(self.aa_target())?;
        let bridge = found.upgrade()?;
        *cached = Some(found);
        Some(bridge)
    }

    pub fn final_pass(&self) -> Option<crate::final_direct::FinalPass> {
        self.final_after_aa.then(|| self.final_state())
    }
    fn final_state(&self) -> crate::final_direct::FinalPass {
        crate::final_direct::FinalPass {
            pipeline: self.upsample.clone(),
            groups: [self.vertex_group.clone(), self.upsample_group.clone()],
            quad: self.quad.clone(),
            extent: self.plan.extent,
            format: self.output.format(),
            output: self.output_view.clone(),
        }
    }
    fn upsample_pass(&self, encoder: &mut wgpu::CommandEncoder, end_ts: Option<(&wgpu::QuerySet, u32)>) {
        let timestamp_writes = end_ts.map(|(q, i)| wgpu::RenderPassTimestampWrites { query_set: q, beginning_of_pass_write_index: None, end_of_pass_write_index: Some(i) });
        self.final_state().encode(encoder, &self.output_view, timestamp_writes);
    }
    fn encode_chain(&self, encoder: &mut wgpu::CommandEncoder, before_tonemap: &mut dyn FnMut(&mut wgpu::CommandEncoder, &wgpu::TextureView) -> Result<()>) -> Result<()> {
        self.encode_chain_ts(encoder, before_tonemap, None)
    }
    pub fn preview_bloom(&self, device: &wgpu::Device, target: &wgpu::Texture, fields: [f32; 4]) -> Result<PreviewBloom> {
        use wgpu::util::DeviceExt;
        let base = d2r_map::captured_inputs::bloom_base(fields, (WIDTH, HEIGHT)).map_err(|err| bad(err.to_string()))?;
        let plan = display::SourceDisplayPlan::original_at(&base, (target.width(), target.height()))?;
        let levels: Vec<_> = plan.bloom.iter().take(7).map(|draw| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Bestiary original bloom level"),
                size: wgpu::Extent3d { width: draw.viewport.0, height: draw.viewport.1, depth_or_array_layers: 1 },
                mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rg11b10Ufloat,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT, texture_binding_view_dimension: None, view_formats: &[],
            }).create_view(&Default::default())
        }).collect();
        let source = target.create_view(&Default::default());
        let layout = self.cutoff.get_bind_group_layout(1);
        let groups = plan.bloom.iter().map(|draw| {
            let mut data = [0; 256];
            data[..32].copy_from_slice(&draw.source_cb32);
            let constants = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Bestiary original bloom constants"), contents: &data, usage: wgpu::BufferUsages::UNIFORM,
            });
            let view = if draw.source == 0 { &source } else { &levels[draw.source - 1] };
            device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("Bestiary original bloom inputs"), layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 4, resource: constants.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 42, resource: wgpu::BindingResource::TextureView(view) },
                    wgpu::BindGroupEntry { binding: 65, resource: wgpu::BindingResource::Sampler(&self.bloom_sampler) },
                ],
            })
        }).collect();
        Ok(PreviewBloom { plan, levels, groups })
    }

    pub fn encode_preview_bloom(&self, encoder: &mut wgpu::CommandEncoder, preview: &PreviewBloom, target: &wgpu::TextureView) {
        if !diagnostic_stages().0 {
            self.draw_bloom(encoder, &preview.plan, target, &preview.levels, &preview.groups[0], &preview.groups);
        }
    }

    fn draw_bloom(&self, encoder: &mut wgpu::CommandEncoder, plan: &display::SourceDisplayPlan, destination: &wgpu::TextureView,
        levels: &[wgpu::TextureView], cutoff_group: &wgpu::BindGroup, groups: &[wgpu::BindGroup]) {
        for (index, draw) in plan.bloom.iter().enumerate() {
            let target = if draw.destination == 0 { destination } else { &levels[draw.destination - 1] };
            // Cutoff (0) and downsamples (1..7) overwrite every pixel with blending disabled;
            // apply passes (7..13) blend additively over the destination and must load prior contents.
            let load = if index < 7 { overwrite_load_op() } else { wgpu::LoadOp::Load };
            let colors = [Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
            })];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("885 ORIGINAL mode3 bloom"), color_attachments: &colors, ..Default::default() });
            pass.set_pipeline(if index == 0 {
                &self.cutoff
            } else if index < 7 {
                &self.downsample
            } else if index == 12 {
                &self.apply_hdr
            } else {
                &self.apply_r11
            });
            pass.set_bind_group(0, &self.vertex_group, &[]);
            pass.set_bind_group(1, if index == 0 { cutoff_group } else { &groups[index] }, &[]);
            pass.set_vertex_buffer(0, self.quad.slice(..));
            let w = f32::from_bits(draw.weight_bits) as f64;
            pass.set_blend_constant(wgpu::Color { r: w, g: w, b: w, a: w });
            pass.set_viewport(0., 0., draw.viewport.0 as f32, draw.viewport.1 as f32, 0., 1.);
            pass.set_scissor_rect(0, 0, draw.viewport.0, draw.viewport.1);
            pass.draw(0..6, 0..1);
        }
    }

    fn encode_chain_ts(&self, encoder: &mut wgpu::CommandEncoder, before_tonemap: &mut dyn FnMut(&mut wgpu::CommandEncoder, &wgpu::TextureView) -> Result<()>, end_ts: Option<(&wgpu::QuerySet, u32)>) -> Result<()> {
        self.encode_chain_ts_at(encoder, before_tonemap, end_ts, true)
    }

    fn encode_chain_ts_at(&self, encoder: &mut wgpu::CommandEncoder, before_tonemap: &mut dyn FnMut(&mut wgpu::CommandEncoder, &wgpu::TextureView) -> Result<()>, end_ts: Option<(&wgpu::QuerySet, u32)>, use_pair: bool) -> Result<()> {
        let (w, h) = self.plan.extent;
        let other = use_pair.then(|| self.other_input()).flatten();
        let (scene, cutoff_group, tone_group) = match other.as_deref() {
            Some(o) => (&o.view, &o.cutoff, &o.tone),
            None => (&self.bloom_scene_view, &self.bloom_groups[0], &self.tone_group),
        };
        if self.bloom_scene != self.input {
            encoder.copy_texture_to_texture(self.input.as_image_copy(), self.bloom_scene.as_image_copy(), wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 });
        }
        if self.lut_cache.take_dirty() {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("885 ORIGINAL LUT_COMBINE1 65cube"), timestamp_writes: None });
            pass.set_pipeline(&self.compute);
            for (i, g) in self.compute_groups.iter().enumerate() {
                pass.set_bind_group(i as u32, g, &[]);
            }
            pass.dispatch_workgroups(9, 9, 9);
        }
        // Diagnostic stage toggles (stage decomposition only; unset = original chain):
        // D2R_DISPLAY_STAGES contains "nobloom" (skip the 13 bloom draws) / "noatmo" (skip the
        // atmosphere apply hook before the tonemap).
        let stages = diagnostic_stages();
        let o = STAGES.load(std::sync::atomic::Ordering::Relaxed); // Runtime form (frontend::isolate)
        let stages = (stages.0 || o & 1 != 0, stages.1 || o & 2 != 0);
        if !stages.0 {
            self.draw_bloom(encoder, &self.plan, scene, &self.bloom_views, cutoff_group, &self.bloom_groups);
        }
        if !stages.1 {
            before_tonemap(encoder, scene)?;
        }
        let bridge_arc = self.resolve_smaa_bridge();
        if !self.final_stage {
            // D2R_FINAL_STAGE=0: the tonemap writes the RGBA8 output (or SMAA T2x color[c] directly).
            let tonemap_view = bridge_arc.as_deref().map_or(&self.output_view, |b| b.acquire_tonemap_view());
            let colors = [Some(wgpu::RenderPassColorAttachment {
                view: tonemap_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: overwrite_load_op(), store: wgpu::StoreOp::Store },
            })];
            let timestamp_writes = end_ts.map(|(q, i)| wgpu::RenderPassTimestampWrites { query_set: q, beginning_of_pass_write_index: None, end_of_pass_write_index: Some(i) });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("885 ORIGINAL source tonemap"), color_attachments: &colors, timestamp_writes, ..Default::default() });
            pass.set_pipeline(&self.tonemap);
            pass.set_bind_group(0, &self.vertex_group, &[]);
            pass.set_bind_group(1, tone_group, &[]);
            pass.set_vertex_buffer(0, self.quad.slice(..));
            pass.set_viewport(0., 0., w as f32, h as f32, 0., 1.);
            pass.set_scissor_rect(0, 0, w, h);
            pass.draw(0..6, 0..1);
            return Ok(());
        }
        let tonemap_view = bridge_arc.as_deref().map_or(&self.tonemapped_view, |b| b.acquire_tonemap_view());
        let colors = [Some(wgpu::RenderPassColorAttachment {
            view: tonemap_view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: overwrite_load_op(), store: wgpu::StoreOp::Store },
        })];
        {
            // With AA on the tonemap pass ends the chain, so it carries the end timestamp.
            let timestamp_writes = end_ts.filter(|_| self.final_after_aa).map(|(q, i)| wgpu::RenderPassTimestampWrites { query_set: q, beginning_of_pass_write_index: None, end_of_pass_write_index: Some(i) });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("885 ORIGINAL source tonemap"), color_attachments: &colors, timestamp_writes, ..Default::default() });
            pass.set_pipeline(&self.tonemap);
            pass.set_bind_group(0, &self.vertex_group, &[]);
            pass.set_bind_group(1, tone_group, &[]);
            pass.set_vertex_buffer(0, self.quad.slice(..));
            pass.set_viewport(0., 0., w as f32, h as f32, 0., 1.);
            pass.set_scissor_rect(0, 0, w, h);
            pass.draw(0..6, 0..1);
        }
        if self.final_after_aa {
            // Host SMAA works on the tonemap target next; the host calls encode_final after it.
            return Ok(());
        }
        // Original final upsample (F360 x R8 vignette mask) into the RGBA8 output (AA off).
        self.upsample_pass(encoder, end_ts);
        Ok(())
    }
}

/// `D2R_FINAL_STAGE=0` turns the original final stage (vignette mask x upsample) off
/// in every AA mode; unset or any other value keeps it on (the original order).
pub fn final_stage() -> bool {
    static S: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *S.get_or_init(|| std::env::var("D2R_FINAL_STAGE").map(|v| v.trim() != "0").unwrap_or(true))
}

// ---------------------------------------------------------------- helpers ---
/// Readback plane: padded-row copy of a whole texture into a fresh MAP_READ buffer.
pub struct Plane {
    pub name: String,
    pub buffer: wgpu::Buffer,
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub bytes_per_texel: u32,
    pub padded_row: u32,
}
impl Plane {
    pub fn copy(device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, name: &str, texture: &wgpu::Texture, bytes_per_texel: u32) -> Self {
        let (width, height, layers) = (texture.width(), texture.height(), texture.depth_or_array_layers());
        let padded_row = (width * bytes_per_texel).div_ceil(256) * 256;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("885 plane readback"),
            size: padded_row as u64 * height as u64 * layers as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let aspect = if texture.format().is_combined_depth_stencil_format() {
            wgpu::TextureAspect::DepthOnly
        } else {
            wgpu::TextureAspect::All
        };
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { aspect, ..texture.as_image_copy() },
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded_row), rows_per_image: Some(height) } },
            texture.size(),
        );
        Self { name: name.into(), buffer, width, height, layers, bytes_per_texel, padded_row }
    }
    /// Maps after submission and returns the tightly packed bytes.
    pub fn read(&self, device: &wgpu::Device) -> Result<Vec<u8>> {
        let slice = self.buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(60)) }).map_err(bad)?;
        rx.recv().map_err(bad)?.map_err(bad)?;
        let data = slice.get_mapped_range().map_err(bad)?;
        let row = (self.width * self.bytes_per_texel) as usize;
        let mut out = Vec::with_capacity(row * self.height as usize * self.layers as usize);
        for r in 0..(self.height * self.layers) as usize {
            let at = r * self.padded_row as usize;
            out.extend_from_slice(&data[at..at + row]);
        }
        drop(data);
        self.buffer.unmap();
        Ok(out)
    }
}
/// Labelled diagnostic `D2R_DISPLAY_STAGES` contains "novignette": the R8 mask
/// stays white (callback skipped), so the final upsample passes F360 through.
pub fn no_vignette() -> bool {
    static S: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    NO_VIGNETTE_FLAG.load(std::sync::atomic::Ordering::Relaxed) || *S.get_or_init(|| std::env::var("D2R_DISPLAY_STAGES").unwrap_or_default().contains("novignette"))
}
static NO_VIGNETTE_FLAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Host CLI form of the `novignette` diagnostic (`--no-vignette`); call before `MapDisplay::new`.
pub fn set_no_vignette() {
    NO_VIGNETTE_FLAG.store(true, std::sync::atomic::Ordering::Relaxed);
}
/// The runtime form of the `D2R_DISPLAY_STAGES` toggles for the front-end isolation frames (bit 0 no
/// bloom, bit 1 no atmosphere; 0 = unset, the original chain). Only `frontend::isolate` writes it.
pub static STAGES: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Minimal executor for wgpu's native futures (error-scope pops).
/// 930: (no bloom, no atmosphere) diagnostic stage toggles from `D2R_DISPLAY_STAGES`, read once.
pub fn diagnostic_stages() -> (bool, bool) {
    static S: std::sync::OnceLock<(bool, bool)> = std::sync::OnceLock::new();
    *S.get_or_init(|| {
        let v = std::env::var("D2R_DISPLAY_STAGES").unwrap_or_default();
        (v.contains("nobloom"), v.contains("noatmo"))
    })
}

pub use crate::block;
/// RGB of the original RGBA8 display (`display::presentation_rgb`).
pub fn presentation_rgb(rgba: &[u8]) -> Result<Vec<u8>> {
    display::presentation_rgb(rgba)
}
pub fn write_png(path: &Path, rgb: &[u8], width: u32, height: u32) -> Result<()> {
    let mut e = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), width, height);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().map_err(bad)?.write_image_data(rgb).map_err(bad)
}
/// Byte comparison summary of two equally sized planes.
pub fn compare(name: &str, ours: &[u8], reference: &[u8], bytes_per_texel: usize) -> serde_json::Value {
    if ours.len() != reference.len() {
        return serde_json::json!({"plane":name,"comparable":false,"ours_bytes":ours.len(),"reference_bytes":reference.len()});
    }
    let mut bytes = 0usize;
    let mut texels = 0usize;
    let mut max = 0u8;
    let mut first = None;
    for (i, (a, b)) in ours.chunks(bytes_per_texel).zip(reference.chunks(bytes_per_texel)).enumerate() {
        let mut differs = false;
        for (x, y) in a.iter().zip(b) {
            if x != y {
                bytes += 1;
                differs = true;
                max = max.max(x.abs_diff(*y));
            }
        }
        if differs {
            texels += 1;
            first.get_or_insert(i);
        }
    }
    serde_json::json!({"plane":name,"comparable":true,"byte_equal":bytes==0,"differing_bytes":bytes,"differing_texels":texels,
        "max_byte_delta":max,"first_differing_texel":first,"ours_sha256":d2r_shader_iridia::sha256(ours),"reference_sha256":d2r_shader_iridia::sha256(reference)})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bloom_reads_scene_first_and_writes_last() {
        let base: Vec<u8> = [1f32, 1., 0., 1., 1. / 1920., 1. / 1080., f32::from_bits(0x3acccccd), 0.]
            .iter()
            .flat_map(|f| f.to_le_bytes())
            .collect();
        for extent in [(1920, 1080), (2560, 1440), (3440, 1440), (3840, 2160)] {
            let mut plan = display::SourceDisplayPlan::original_at(&base, extent).unwrap();
            let at = |end: fn(&display::BloomDraw) -> usize| -> Vec<usize> {
                plan.bloom
                    .iter()
                    .enumerate()
                    .filter(|(_, d)| end(d) == 0)
                    .map(|(i, _)| i)
                    .collect()
            };
            assert_eq!((at(|d| d.source), at(|d| d.destination)), (vec![0], vec![12]));
            plan.bloom[5].source = 0;
            assert!(plan.validate().is_err());
        }
    }
    #[test]
    fn original_constant_cohort_and_contracts_without_a_device() {
        // Retained bloom-render12 base CB (sha 4dcdf181...): full-size reciprocals.
        let base: Vec<u8> = [1f32, 1., 0., 1., 1. / 1920., 1. / 1080., f32::from_bits(0x3acccccd), 0.].iter().flat_map(|f| f.to_le_bytes()).collect();
        let plan = display::SourceDisplayPlan::original(&base).unwrap();
        let cb = constants(&plan).unwrap();
        assert_eq!(cb.len(), 15);
        assert_eq!(cb[0], crate::actor_resolve::constants().to_vec());
        assert_eq!(cb[1].len(), 1280);
        assert!(cb[2..].iter().all(|b| b.len() == 256 && b[32..].iter().all(|x| *x == 0)));
        assert_eq!(plan.bloom[12].weight_bits, 0.2f32.to_bits());
        assert_eq!(quad_bytes().len(), 120);
        assert_eq!(graphics_contract(G::Tonemap0).resources.len(), 4);
        assert_eq!(graphics_contract(G::BloomApply2).resources.len(), 3);
        assert_eq!(compute_contract().resources[0].resource, ResourceContractKind::ConstantBuffer { bound_bytes: 1280 });
        assert!(validate_limits(&wgpu::Limits::default()).is_err());
        // 1124 final output: contracts and constant views (4K 1:1).
        assert_eq!(final_contract(F::CreateVignette0).resources.len(), 3);
        assert_eq!(final_contract(F::Upsample0).resources.len(), 5);
        let [v, u] = final_constants_with(3840, 2160, 0.);
        let fl = |b: &[u8]| -> Vec<f32> { b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect() };
        assert_eq!(fl(&v[..12]), [3840., 2160., 2.1111112]);
        assert_eq!(fl(&u[..48]), [1., 1., 3840., 2160., 1. / 3840., 1. / 2160., 0., 0., 0., 0., 1., 1.]);
        // The setting -> CB4[1].z conversion (default 6 -> 0.06; 0 = identity; 100 = 1; clamped above 100).
        assert_eq!(upsample_sharpen(SHARPENING_DEFAULT), 0.06f32);
        assert_eq!(upsample_sharpen(0), 0.);
        assert_eq!(upsample_sharpen(SHARPENING_MAX), 1.);
        assert_eq!(upsample_sharpen(250), 1.);
        let [_, u6] = final_constants_with(1920, 1080, upsample_sharpen(SHARPENING_DEFAULT));
        assert_eq!(fl(&u6[24..28]), [0.06f32]);
        // Zero dimensions and non-finite or out-of-range sharpen values never produce Inf/NaN.
        let [v0, u0] = final_constants_with(0, 0, f32::NAN);
        assert!(fl(&v0[..12]).iter().all(|x| x.is_finite()));
        assert!(fl(&u0[..48]).iter().all(|x| x.is_finite()));
        assert_eq!(fl(&u0[24..28]), [0.0]);
        let [_, u_hi] = final_constants_with(1920, 1080, 5.0);
        assert_eq!(fl(&u_hi[24..28]), [1.0]);
        let [_, u_lo] = final_constants_with(1920, 1080, -0.5);
        assert_eq!(fl(&u_lo[24..28]), [0.0]);
        assert!(v[12..].iter().chain(&u[48..]).all(|b| *b == 0));
        for g in F::ALL {
            catalogue::validate_final_profile(&catalogue::final_profile(g)).unwrap();
        }
    }
    /// Identical-input CPU check of every constant view against the scene
    /// host's captured display constants (875 A' run, `display-constant-*`).
    #[test]
    #[ignore = "requires D2R_DISPLAY_ROOT and D2R_DISPLAY_SCENE_PLANES (scene host native-output)"]
    fn constants_equal_scene_host_capture() {
        let root = std::path::PathBuf::from(std::env::var("D2R_DISPLAY_ROOT").unwrap());
        let planes = std::path::PathBuf::from(std::env::var("D2R_DISPLAY_SCENE_PLANES").unwrap());
        let inputs = DisplayInputs::load(&root).unwrap();
        for (i, cb) in inputs.constants.iter().enumerate() {
            let captured = std::fs::read(planes.join(format!("display-constant-{i}"))).unwrap();
            assert_eq!(&captured, cb, "display-constant-{i}");
        }
    }
    #[test]
    #[ignore = "requires D2R_DISPLAY_ROOT (original display shader resources); CPU only"]
    fn original_programs_prepare_without_a_device() {
        let root = std::path::PathBuf::from(std::env::var("D2R_DISPLAY_ROOT").unwrap());
        let mut limits = wgpu::Limits::default();
        limits.max_compute_invocations_per_workgroup = 512;
        let p = DisplayPrograms::prepare(&root, &limits).unwrap();
        assert_eq!(p.pairs.len(), 4);
        assert_eq!(p.finals.len(), 2); // Create_vignette_p, upsample_p
        let inputs = DisplayInputs::load(&root).unwrap();
        assert_eq!((inputs.vignette.width, inputs.vignette.height), (1024, 576));
        println!("{}", serde_json::to_string_pretty(&p.receipt).unwrap());
    }

    #[test]
    fn lut_combine_cache_invalidates_only_on_input_changes() {
        use crate::display_calibration::{Calibration, HdrOutput};
        let base_cal = Calibration::default();
        let mut cache = LutCombineCache::new(DEFAULT_GRADING_LUT.to_owned(), base_cal, None);

        // Initial state is dirty so the first frame populates the 65^3 LUT.
        assert!(cache.is_dirty());
        assert!(cache.take_dirty());
        assert!(!cache.is_dirty());
        assert!(!cache.take_dirty());

        // No-op updates must keep the cache clean.
        assert!(!cache.mark_grading_changed(DEFAULT_GRADING_LUT.to_owned()));
        assert!(!cache.mark_calibration_changed(base_cal, None));
        assert!(!cache.take_dirty());

        // Switching grading LUT invalidates exactly once.
        assert!(cache.mark_grading_changed("data/hd/env/lut/act2_desert.dds".to_owned()));
        assert!(cache.take_dirty());
        assert!(!cache.take_dirty());

        // Changing GammaHD, color-blind mode, or color-blind strength invalidates.
        let gamma_cal = Calibration { gamma_hd: 2600, ..base_cal };
        assert!(cache.mark_calibration_changed(gamma_cal, None));
        assert!(cache.take_dirty());
        assert!(!cache.take_dirty());

        let cb_cal = Calibration { mode: 2, strength: 75, ..gamma_cal };
        assert!(cache.mark_calibration_changed(cb_cal, None));
        assert!(cache.take_dirty());
        assert!(!cache.take_dirty());

        // Changing HDR parameters invalidates even when SDR calibration is unchanged.
        let hdr_a = HdrOutput {
            paper_white: 200,
            max_luminance: 600,
            contrast: 200,
            display_min_luminance: 0.0,
            anti_aliasing: 3,
            upscaler: false,
        };
        let hdr_b = HdrOutput { paper_white: 300, ..hdr_a };
        assert!(cache.mark_calibration_changed(cb_cal, Some(hdr_a)));
        assert!(cache.take_dirty());
        assert!(!cache.mark_calibration_changed(cb_cal, Some(hdr_a)));
        assert!(!cache.take_dirty());
        assert!(cache.mark_calibration_changed(cb_cal, Some(hdr_b)));
        assert!(cache.take_dirty());

        // Explicit invalidation forces a rebuild on the next dispatch.
        cache.invalidate();
        assert!(cache.take_dirty());
        assert!(!cache.take_dirty());
    }

    #[test]
    #[ignore = "needs a graphics card"]
    fn a_new_overwritten_target_does_not_start_with_old_memory() {
        let instance = wgpu::Instance::default();
        let adapter = crate::block(instance.request_adapter(&Default::default())).expect("an adapter");
        let (device, queue) = crate::block(adapter.request_device(&Default::default())).expect("a device");
        let size = wgpu::Extent3d { width: 1024, height: 526, depth_or_array_layers: 1 };
        let target = || device.create_texture(&wgpu::TextureDescriptor {
            label: None, size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[], texture_binding_view_dimension: None,
        });
        let pass = |encoder: &mut wgpu::CommandEncoder, t: &wgpu::Texture, load| {
            let view = t.create_view(&Default::default());
            let ops = wgpu::Operations { load, store: wgpu::StoreOp::Store };
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, depth_slice: None, resolve_target: None, ops })],
                ..Default::default()
            });
        };
        let wait = || device.poll(wgpu::PollType::wait_indefinitely()).map(|_| ()).expect("the card finishes");
        for round in 0..8 {
            let old: Vec<_> = (0..8).map(|_| target()).collect();
            let mut encoder = device.create_command_encoder(&Default::default());
            old.iter().for_each(|t| pass(&mut encoder, t, wgpu::LoadOp::Clear(wgpu::Color::WHITE)));
            queue.submit([encoder.finish()]);
            wait();
            drop(old);
            wait();
            let new = target();
            let mut encoder = device.create_command_encoder(&Default::default());
            pass(&mut encoder, &new, overwrite_load_op());
            let read = device.create_buffer(&wgpu::BufferDescriptor {
                label: None, size: 4096 * 526, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                new.as_image_copy(),
                wgpu::TexelCopyBufferInfo { buffer: &read, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4096), rows_per_image: None } },
                size,
            );
            queue.submit([encoder.finish()]);
            read.map_async(wgpu::MapMode::Read, .., |r| r.expect("mapped"));
            wait();
            let left = read.get_mapped_range(..).expect("mapped")[..].iter().filter(|b: &&u8| **b != 0).count();
            assert_eq!(left, 0, "round {round}: bytes of the old picture");
        }
    }
}
