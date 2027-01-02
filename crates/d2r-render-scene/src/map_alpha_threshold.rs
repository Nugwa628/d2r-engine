//! parts 2b: the AlphaThresholdMaterial draws of the streamed windows, each pass drawn by
//! its original program pair (prepared by grass, [`crate::alpha_threshold`]).
//!
//! Source (STATIC, constructor of the technique; public wiki `Model part admission`, 2b):
//! - prepass (original key 4): `vs_models_shadows_v` + `ps_alpha_threshold_velocity_p` key 1,
//!   `discard` when `albedo(t10).a - cb4.x < 0`; depth written;
//! - colour (original key 1): `vs_models_v` + `ps_alpha_threshold_p` key 0 (no discard), depth
//!   EQUAL, no depth write: the shape comes from the prepass depth only;
//! - shadow casters: `vs_models_shadows_v` + `ps_alpha_threshold_shadows_p` key 1 (the same test);
//! - raster (every registration): cull NONE when `IsDoubleSided`, else BACK; mirrored placements
//!   use the FRONT variant (910) — the caster gate's per-draw cull ([`crate::map_shadows`]).
//!
//! Data: the producer appends the AlphaThreshold draws after every Standard draw of a bank packet
//! (`D2R_AT_IN_BANK=1`, provenance `alphaThresholdFirst` = n). Packet draws with index >= n are
//! skipped by the Standard program and drawn here over the same uploaded resources and the same
//! Standard window buffers (per-draw root 0 / root 16 rows, the window's own current banks).
//! PS `b4` = bank root 18 (the producer's AlphaThreshold bits; key 0x15 = PS b4).
//!
//! parts 2f: the producer appends the GrungeMaterial draws after the AT draws (provenance
//! `grungeFirst` = g, facts `grunge_first`). They are past `alphaThresholdFirst`, so every other
//! consumer leaves them here as well; this file binds draws `[g..]` with the grunge pass
//! ([`crate::map_grunge`]: one weighted pass, no prepass, no casters) instead of the AT passes.
//!
//! Decal receiver: SOURCE (installed `ps_alpha_threshold_p` key 0, the
//! colour PS) declares the model decal consumer of `ps_models_p` key 0 (t4 count grid, t5 index list,
//! t8 records, t30..t32 float 2D arrays) and runs the same `t4 & 63` decal loop under
//! `cb2[20].x & 16`; its point-light loop (`t4 >> 6`) is not gated. The clip is not in that pass:
//! key 0 has no discard; the shape comes from the prepass (`discard`, depth written) and the
//! colour pass tests depth EQUAL, so decals land only on the kept pixels.
//! Here: the colour pair is the decal receiver variant ([`at::prepare_colour_decals`]) when the
//! model decals are on. In a window bound with the model decal receiver
//! ([`StandardWindow::receives_decals`]) its t4 / t5 / t8 are that receiver's decal-carrying grid and its
//! t30..t32 the shared decal arrays; CB2 is the window's per-draw root 16 copy, which carries bit 16
//! by the placement mask in decal frames. Every other window and pass keeps the shared grid and
//! zero arrays (bit 16 off there). Off: `D2R_AT_DECALS=0` (the typed-NULL colour pair).
//!
//! Shadow receiver (SOURCE). The installed `ps_alpha_threshold_p` and `ps_grunge_p` programs at key 0
//! both use the directional shadow logic of `ps_models_p`. They compare t39 layer 0
//! through s6 with b10[14..17] at quality b10[31].w (PCSS blocker reads through s3) and layer 1 with b10[18..21] at
//! b10[33].w, the factor `1 + b10[49].x * (s - 1)` scaling the key light; t40 is compared only for a published b6
//! spot row. The original has no separate non-receiving AT or grunge program.
//! Before: both pairs bound t39 / t40 as typed NULLs (every read folds to 0) over the same window banks into which
//! pf writes the live receiver rows (`crate::prop_receiver::patch_bank`). The shadow factor was 0 at
//! every pixel of a prop receiver window: the AT draws and the grunge decals lost all key light (the near-black camp
//! wheel tracks, day and night).
//! Here: the colour and grunge pairs are the shadow receiver variants ([`at::ColourVariant::shadows`]) when the
//! prop receiver is on. A window bound with the prop receiver ([`StandardShadows`]) binds t39 / t40 / s3 / s6 / PS
//! b6 exactly as the Standard receiver window: the directional array, the world spot maps, the shadow samplers and
//! the receiver's spot rows. Every other window binds a zero depth array, a `Never` comparison sampler and its source
//! bank root 20, which give the typed-NULL results (every comparison 0) bit for bit.
//! Off: `D2R_AT_RECEIVER=0` (AT colour) / `D2R_GRUNGE_RECEIVER=0` (grunge): the typed-NULL pairs.
//!
//! UNRESOLVED (labelled, never presented as native):
//! - velocity: the viewer has no rasterized motion-vector attachment (DLSS NR reprojects the
//!   camera from depth). The prepass `SV_Target0.xy` is discarded: it runs in the Standard props
//!   pass with both colour targets present and write mask empty (the 1121 hair prepass precedent);
//! - velocity aside, the prepass runs in its own pass before the terrain (atorder, below);
//! - skinned (stride 28) and stride-24 AlphaThreshold meshes are withheld by the producer.
//!
//! PORT of
//! the original prepass state and order (STATIC):
//! - the AT key-4 registration takes the default depth-stencil record `01 01 04 ..` = depth on,
//!   write, func 4 = GREATER (strict; zero-based enum reading HYPOTHESIS-strong as recorded there);
//! - the original prepass caller draws the model key-4 lists before the terrain dispatch;
//! - the terrain key-4 registration does not overwrite the row's default depth record (GREATER,
//!   write; the row default is 0x40101), so an earlier model depth wins an exact tie.
//! Host form ([`original_order`], `D2R_AT_ORDER=0` = former host state): AT prepass GREATER in
//! its own pass before the terrain pass (the viewer's depth clear moves there), terrain pipelines
//! GREATER ([`terrain_compare`] in [`crate::map_atorder`], hooks in map_terrain / map_shadows), AT colour EQUAL unchanged.
//! NOT ported: the Standard key-4 prepass (the Standard bank draws stay after the terrain with the
//! host GreaterEqual), stencil records, terrain HS/DS tessellation. Bit-exact depth between the
//! terrain and a coplanar model is UNRESOLVED: rounding can still split such a tie.
#[path = "alpha_ghost.rs"]
mod alpha_ghost;

use crate::alpha_threshold as at;
use crate::map_shadows::{self as sh, CasterCull, CasterPipeline, DepthPolicy};
use crate::map_standard::{ModelFacts, StandardPipeline, StandardShadows, StandardWindow, standard_program_draw};
use crate::map_bind_input::AlphaThresholdBindInput;
use crate::map_streaming_gpu as gpu;
use crate::map_terrain::BANK_BYTES;
use crate::precise_stage as ps;
use crate::{Error, Result, need};
use d2r_map::renderer_prep::RendererPrepared;
use d2r_map::streaming::Window;
use d2r_shader_iridia::{PreparedGraphics, Stage, TargetContract};
use std::collections::BTreeMap;
use std::sync::Arc;

pub use crate::map_atorder::{original_greater, original_order, prepass_compare, terrain_compare};
pub fn prepass_depth_state(format: wgpu::TextureFormat, original: bool) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format,
        depth_write_enabled: Some(true),
        depth_compare: Some(prepass_compare(original)),
        stencil: Default::default(),
        bias: Default::default(),
    }
}
pub fn colour_depth_state(format: wgpu::TextureFormat) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::Equal),
        stencil: crate::scene_marks::keeps_off_units(format),
        bias: Default::default(),
    }
}

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map AlphaThreshold: {}", s.to_string()))
}
fn root(buffer: &wgpu::Buffer, offset: u64) -> wgpu::BindingResource<'_> {
    wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer, offset, size: wgpu::BufferSize::new(1536) })
}
/// VS b3 of a pass: the window's current bank root 3 (camera) or a shadow view ring slot.
#[derive(Clone, Copy)]
enum View3 {
    Camera,
    Shadow(u64),
}

/// Installed program identities of 3.3.93847 (cache identities; another build warns only).
pub const PREPASS_VS: (&str, u32, &str) = (at::SHADOWS_VS_BIN, 0, "96445be965831da8ff4e6970bfb36d5568ac93d3060a9aa70055a9abdfdcef69");
pub const PREPASS_PS: (&str, u32, &str) = (at::VELOCITY_PS_BIN, 1, "bc3bc5bc");
pub const COLOUR_VS: (&str, u32, &str) = (at::MODELS_VS_BIN, 0, "86f4e86f");
pub const COLOUR_PS: (&str, u32, &str) = (at::COLOUR_PS_BIN, 0, "9a923731");
pub const CASTERS_PS: (&str, u32, &str) = (at::CASTERS_PS_BIN, 1, "5478df4a");

/// Where one declared binding of an AlphaThreshold stage comes from (map namespace of
/// [`crate::alpha_threshold`]: group 0 VS, group 1 PS; CB = register, images 32 + register,
/// samplers 96 + register; the draw word at 127).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The Standard window's per-draw root 0 row (VS b0).
    Root0,
    /// VS b3: the window's current bank root 3 (camera passes) or the shadow view CB (casters).
    ViewRoot3,
    /// The draw word buffer (`d2r_shader::draw`, base 0).
    DrawWord,
    /// PS b0/b1/b3/b10: the window's current bank root 14 + register (frame roots).
    FrameRoot(u32),
    /// PS b2: the Standard window's per-draw root 16 row (unit-light flag, steady AO weight).
    Root16,
    /// PS b4/b6: the draw's uploaded source bank root 14 + register (b4 = AlphaThreshold).
    BankRoot(u32),
    /// t4/t5/t8: the host light grid buffers (index 0/1/2).
    Lights(usize),
    /// s0/s1: the Standard props samplers; s2..s15: the original global sampler table entry.
    Sampler(usize),
    /// t<slot>: the draw's original image (Standard image set).
    Image(u32),
    /// t<slot> of the map typed-NULL set the colour authority proved unread
    /// (`ColourPair::null_images`): a typed zero view of the declared kind.
    NullImage(u32),
    /// t30 / t31 / t32 of the colour decal receiver (index 0..2): the model decal arrays.
    DecalArray(usize),
    /// T39 (0, the directional array) / t40 (1, the spot maps) of a shadow receiver pair.
    ShadowArray(usize),
    /// S3 (the point clamp of the PCSS reads) / s6 (the comparison sampler) of a shadow receiver pair.
    ShadowSampler(usize),
    /// PS b6 of a shadow receiver pair: the receiver's spot rows (else the source bank root 20).
    SpotRows,
}
/// A pair whose t39 is outside its (non-empty) typed-NULL set is a shadow receiver (the
/// prepass and caster pairs have no NULL set and read no shadow images).
pub fn shadow_receiver_pair(null_images: &[u32]) -> bool {
    !null_images.is_empty() && !null_images.contains(&39)
}
/// The source of `(group, binding)`; anything outside the Standard map rule is refused.
/// `null_images`: the pair's proven-unread typed-NULL image registers (empty for the
/// prepass and caster pairs).
pub fn binding_source(group: u32, binding: u32, kind: &ps::BindingKind, null_images: &[u32]) -> Result<Source> {
    use ps::BindingKind as B;
    let shadows = shadow_receiver_pair(null_images);
    Ok(match (group, binding, kind) {
        // The shadow receiver inputs (the Standard receiver's t71 / t72, s3 / s6 and b6).
        (1, 6, B::Uniform { .. }) if shadows => Source::SpotRows,
        (1, b @ (71 | 72), B::Texture { dim: ps::TexDim::D2Array, sample: ps::SampleKind::Depth, multisampled: false }) if shadows => Source::ShadowArray((b - 71) as usize),
        (1, 99, B::Sampler { comparison: false }) if shadows => Source::ShadowSampler(3),
        (1, 102, B::Sampler { comparison: true }) if shadows => Source::ShadowSampler(6),
        (0, 0, B::Uniform { .. }) => Source::Root0,
        (0, 3, B::Uniform { .. }) => Source::ViewRoot3,
        (0, 127, B::Uniform { .. }) => Source::DrawWord,
        (1, 0 | 1 | 3 | 10, B::Uniform { .. }) => Source::FrameRoot(14 + binding),
        (1, 2, B::Uniform { .. }) => Source::Root16,
        (1, 4 | 6, B::Uniform { .. }) => Source::BankRoot(14 + binding),
        (1, 36, B::Storage { .. }) => Source::Lights(0),
        (1, 37, B::Storage { .. }) => Source::Lights(1),
        (1, 40, B::Storage { .. }) => Source::Lights(2),
        (1, b, B::Sampler { comparison: false }) if (96..112).contains(&b) => Source::Sampler((b - 96) as usize),
        (1, b, B::Texture { .. }) if (32..96).contains(&b) && null_images.contains(&(b - 32)) => Source::NullImage(b - 32),
        (1, b @ 62..=64, B::Texture { dim: ps::TexDim::D2Array, sample: ps::SampleKind::Float { .. }, multisampled: false }) => Source::DecalArray((b - 62) as usize),
        (1, b, B::Texture { .. }) if (32..96).contains(&b) => Source::Image(b - 32),
        _ => return Err(bad(format!("UNRESOLVED: AlphaThreshold binding ({group}, {binding}) {kind:?} outside the Standard map rule"))),
    })
}

/// Default on with the model decals (`crate::model_decals::on`); `D2R_AT_DECALS=0` prepares the typed-NULL
/// colour pair (no decal receiver on AlphaThreshold draws).
pub fn at_decals_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| at_decals_switch(std::env::var("D2R_AT_DECALS").ok().as_deref()) && crate::model_decals::on())
}
fn at_decals_switch(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}
/// Default on with the prop receiver (`crate::prop_receiver::prop_receiver_on`);
/// `D2R_AT_RECEIVER=0` prepares the AT colour pair with t39 / t40 typed NULL (no shadow term, as before).
pub fn at_receiver_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| receiver_switch(std::env::var("D2R_AT_RECEIVER").ok().as_deref()) && crate::prop_receiver::prop_receiver_on())
}
/// Default on with the prop receiver; `D2R_GRUNGE_RECEIVER=0` prepares the grunge pair with
/// t39 / t40 typed NULL (as before: no key light in prop receiver windows).
pub fn grunge_receiver_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| receiver_switch(std::env::var("D2R_GRUNGE_RECEIVER").ok().as_deref()) && crate::prop_receiver::prop_receiver_on())
}
fn receiver_switch(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}
/// Prepares `want`; a refusal of a receiver variant falls back to the next smaller variant (shadows dropped first,
/// then the decals) with a note, so a refused receiver never withholds the pass.
pub(crate) fn prepare_colour_variant(
    vs: &d2r_shader_iridia::SourceShader,
    ps: &d2r_shader_iridia::SourceShader,
    target: &TargetContract,
    want: at::ColourVariant,
    what: &str,
) -> std::result::Result<(at::ColourPair, Vec<String>), String> {
    let mut notes = vec![];
    let mut tries = vec![want];
    if want.shadows {
        tries.push(at::ColourVariant { shadows: false, ..want });
    }
    if want.decals {
        tries.push(at::ColourVariant::TYPED_NULL);
    }
    let mut last = String::new();
    for (k, v) in tries.iter().enumerate() {
        match at::prepare_colour_variant(vs, ps, target, *v) {
            Ok(p) => return Ok((p, notes)),
            Err(e) if k + 1 < tries.len() => {
                notes.push(format!("{what} {} WITHHELD ({e}): prepared {} instead", v.profile(), tries[k + 1].profile()));
                last = e;
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}
/// The colour pair: the decal receiver when [`at_decals_on`], the shadow receiver when [`at_receiver_on`]; a
/// refusal falls back to the smaller variant with a note (the AlphaThreshold draws then receive no decals / no
/// shadows, as before).
fn prepare_colour(vs: &d2r_shader_iridia::SourceShader, ps: &d2r_shader_iridia::SourceShader, target: &TargetContract) -> std::result::Result<(at::ColourPair, Option<String>), String> {
    let want = at::ColourVariant { decals: at_decals_on(), shadows: at_receiver_on() };
    prepare_colour_variant(vs, ps, target, want, "AlphaThreshold colour").map(|(p, n)| (p, (!n.is_empty()).then(|| n.join("; "))))
}

/// The three prepared pairs (CPU, backend specific).
pub struct AlphaThresholdPrograms {
    ghost: Option<alpha_ghost::Programs>,
    pub prepass: PreparedGraphics,
    pub colour: at::ColourPair,
    pub casters: PreparedGraphics,
    /// parts 2f: the GrungeMaterial weighted pair (`vs_models_v` 0 + `ps_grunge_p` 0), when
    /// the producer appends grunge draws (`packet::grunge_in_bank`).
    pub grunge: Option<at::ColourPair>,
    pub ghost: Option<crate::alpha_ghost::GhostPrograms>,
    pub receipt: serde_json::Value,
}
pub(crate) fn installed(rel: &str, key: u32, pinned: &str, stage: Stage, warnings: &mut Vec<String>) -> Result<d2r_shader_iridia::SourceShader> {
    let g = d2r_assets::gamefiles::active().ok_or_else(|| bad("AlphaThreshold programs read the installed containers (GameFiles inactive)"))?;
    let raw = g.read(rel).map_err(|e| bad(e.0))?;
    let src = at::source(rel, &raw, key, stage).map_err(bad)?;
    if !src.identity().dxbc_sha256.starts_with(pinned) {
        warnings.push(format!("{rel}#{key}: installed DXBC differs from the 3.3.93847 identity {pinned} (cache identity only)"));
    }
    Ok(src)
}
impl AlphaThresholdPrograms {
    /// The prepared prepass, colour and caster pairs for `backend` ("vulkan" / "dx12").
    pub fn prepare(backend: &str) -> Result<Self> {
        let t0 = std::time::Instant::now();
        let target = TargetContract { backend: backend.into(), ..at::default_target() };
        let mut warnings = vec![];
        // The five sources, then the three pairs (each with its validation) and the
        // grunge pair are asked of the translator at the same time. On a cold translation cache they were one chain
        // of requests (3.1 to 5.2 s on a quiet host, the item the scene waited for longest after the particle pairs). Same
        // requests and results; the first error and the warnings keep the former order.
        // D2R_PRETRANS_PREFETCH=0: one after another, as before.
        let sources = [(PREPASS_VS, Stage::Vertex), (PREPASS_PS, Stage::Fragment), (COLOUR_VS, Stage::Vertex), (COLOUR_PS, Stage::Fragment), (CASTERS_PS, Stage::Fragment)];
        let mut read: Vec<Option<(Result<d2r_shader_iridia::SourceShader>, Vec<String>)>> = sources.iter().map(|_| None).collect();
        crate::pretrans::at_once(
            read.iter_mut()
                .zip(sources)
                .map(|(slot, (p, stage))| {
                    Box::new(move || {
                        let mut w = vec![];
                        let r = installed(p.0, p.1, p.2, stage, &mut w);
                        *slot = Some((r, w));
                    }) as Box<dyn FnOnce() + Send + '_>
                })
                .collect(),
        );
        let mut read = read.into_iter();
        let mut next = || -> Result<d2r_shader_iridia::SourceShader> {
            let (r, w) = read.next().flatten().expect("at_once: every source job ran");
            let r = r?;
            warnings.extend(w);
            Ok(r)
        };
        let (shadows_vs, velocity, models_vs, colour_ps, casters_ps) = (next()?, next()?, next()?, next()?, next()?);
        let grunge_on = d2r_map::generation::window_packets::packet::grunge_in_bank();
        let (mut prepass, mut colour, mut casters, mut grunge) = (None, None, None, None);
        {
            let (shadows_vs, velocity, models_vs, colour_ps, casters_ps, target) = (&shadows_vs, &velocity, &models_vs, &colour_ps, &casters_ps, &target);
            let (prepass, colour, casters, grunge) = (&mut prepass, &mut colour, &mut casters, &mut grunge);
            let mut jobs: Vec<Box<dyn FnOnce() + Send + '_>> = vec![
                Box::new(move || {
                    let p = at::prepare_prepass(shadows_vs, velocity, target);
                    let v = p.as_ref().ok().map(|p| p.validate_artifact());
                    *prepass = Some((p, v));
                }),
                Box::new(move || {
                    let p = prepare_colour(models_vs, colour_ps, target);
                    let v = p.as_ref().ok().map(|(p, _)| p.pair.validate_artifact());
                    *colour = Some((p, v));
                }),
                Box::new(move || {
                    let p = at::prepare_casters(shadows_vs, casters_ps, target);
                    let v = p.as_ref().ok().map(|p| p.validate_artifact());
                    *casters = Some((p, v));
                }),
            ];
            if grunge_on {
                jobs.push(Box::new(move || {
                    let mut w = vec![];
                    let r = crate::map_grunge::prepare(models_vs, target, &mut w);
                    *grunge = Some((r, w));
                }));
            }
            crate::pretrans::at_once(jobs);
        }
        let ((prepass, prepass_ok), (colour, colour_ok), (casters, casters_ok)) =
            (prepass.expect("at_once: the prepass job ran"), colour.expect("at_once: the colour job ran"), casters.expect("at_once: the casters job ran"));
        let prepass = prepass.map_err(bad)?;
        let (colour, colour_note) = colour.map_err(bad)?;
        warnings.extend(colour_note);
        let casters = casters.map_err(bad)?;
        for v in [prepass_ok, colour_ok, casters_ok] {
            v.expect("a prepared pair was validated").map_err(bad)?;
        }
        // A grunge failure withholds the grunge draws only (never the AT passes).
        let grunge = grunge.and_then(|(r, w)| {
            warnings.extend(w);
            match r {
                Ok(p) => Some(p),
                Err(e) => {
                    warnings.push(format!("grunge WITHHELD (program: {e})"));
                    None
                }
            }
        });
        let ghost = alpha_ghost::Programs::prepare(&shadows_vs, &models_vs, &target, &colour)
            .map_err(|e| warnings.push(format!("AlphaThreshold roof rows withheld: {e}"))).ok();
        let id = |p: &PreparedGraphics| serde_json::json!({"vertex": p.vertex.identity().payload_sha256, "fragment": p.fragment.identity().payload_sha256});
        let receipt = serde_json::json!({
            "profiles": {"prepass": at::PREPASS_PROFILE, "colour": colour.receipt["profile"], "casters": at::CASTERS_PROFILE},
            "programs": {"prepass": [PREPASS_VS, PREPASS_PS], "colour": [COLOUR_VS, COLOUR_PS], "casters": [PREPASS_VS, CASTERS_PS]},
            "payloads": {"prepass": id(&prepass), "colour": id(&colour.pair), "casters": id(&casters)},
            "roofGhost": ghost.as_ref().map(|g| serde_json::json!({
                "weighted": id(&g.weighted.pair), "dither": g.dither.as_ref().map(id)
            })),
            "colourNullImages": colour.null_images,
            "colourAuthority": colour.receipt,
            "grunge": grunge.as_ref().map(crate::map_grunge::program_receipt),
            "velocity": "UNRESOLVED: no motion-vector attachment in the viewer; prepass SV_Target0 discarded (write mask empty)",
            "warnings": warnings,
            "backend": backend,
            "prepare_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Self { prepass, colour, casters, grunge, ghost, receipt })
    }
}

/// Use dynamic uniform offsets for `AlphaThreshold` group 0 (`Root0` +
/// `ViewRoot3`) — collapsing per-draw (and 3-slot caster) group-0 BindGroups to 1 per window per
/// pass — plus deduplicate group-1 `Arc<wgpu::BindGroup>` by `(frame_group, root16_alias, bank,
/// texture_views)` and state-sort depth-only caster bundles. Off: `D2R_AT_DYN_BG=0`.
pub const AT_DYN_BG_ENV: &str = "D2R_AT_DYN_BG";

pub fn at_dyn_bg_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(AT_DYN_BG_ENV).map_or(true, |v| v.trim() != "0"))
}

/// Frustum-cull AlphaThreshold camera passes (prepass, List-0 D0 prepass, and colour) against
/// the window/draw world AABBs. Off: `D2R_AT_CULL=0`.
pub const AT_CULL_ENV: &str = "D2R_AT_CULL";

pub fn at_cull_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| at_cull_switch(std::env::var(AT_CULL_ENV).ok().as_deref()))
}

fn at_cull_switch(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

fn window_culled_by_clip(window_bounds: Option<&[[f32; 3]; 2]>, clip: Option<&sh::M4>) -> bool {
    matches!((window_bounds, clip), (Some(wb), Some(c)) if !sh::box_in_clip(wb, c))
}

fn prepass_draw_kept(
    mesh: usize,
    bounds: Option<[[f32; 3]; 2]>,
    hidden: &std::collections::BTreeSet<usize>,
    floor_filter: Option<(&std::collections::BTreeSet<usize>, bool)>,
    clip: Option<&sh::M4>,
) -> bool {
    if hidden.contains(&mesh) {
        return false;
    }
    if let Some((floor, want_floor)) = floor_filter
        && floor.contains(&mesh) != want_floor
    {
        return false;
    }
    clip.is_none_or(|c| bounds.is_none_or(|b| sh::box_in_clip(&b, c)))
}

fn at_buf_key(b: &wgpu::Buffer) -> usize {
    b as *const wgpu::Buffer as usize
}

fn at_dyn_g0_offsets(dyn_g0: &[Source], root0_off: u32, view3_off: u32) -> ([u32; 2], usize) {
    let mut out = [0u32; 2];
    let mut n = 0usize;
    for &src in dyn_g0 {
        if n >= 2 {
            break;
        }
        out[n] = match src {
            Source::Root0 => root0_off,
            Source::ViewRoot3 => view3_off,
            _ => 0,
        };
        n += 1;
    }
    (out, n)
}

/// One prepared pair on the device: three raster variants ([`sh::caster_pipeline_index`]:
/// cull BACK, cull NONE, mirrored FRONT), its bind group layouts and the declared bindings.
pub(crate) struct PassGpu {
    pub(crate) pipelines: [wgpu::RenderPipeline; 3],
    pub(crate) layouts: Vec<wgpu::BindGroupLayout>,
    pub(crate) bindings: Vec<(u32, u32, ps::BindingKind)>,
    pub(crate) null_images: Vec<u32>,
    pub(crate) dyn_g0: Vec<Source>,
    pub(crate) decals: bool,
    pub(crate) shadows: bool,
}
#[derive(Clone, Copy)]
pub(crate) enum PassKind {
    Prepass,
    Colour,
    Casters(DepthPolicy),
    Grunge,
    RoofLayer,
    RoofWeighted,
    RoofDither,
}
/// Original raw20 vertex stream at the registers the VS reads (as the Standard and caster pairs).
fn raw20_attributes(vs: &ps::StagePayload) -> Result<Vec<wgpu::VertexAttribute>> {
    let words = match vs {
        ps::StagePayload::Precise(p) => p.words().clone(),
        ps::StagePayload::Ordinary { words, .. } => words.clone(),
    };
    let formats = [wgpu::VertexFormat::Snorm16x4, wgpu::VertexFormat::Snorm8x4, wgpu::VertexFormat::Snorm8x4, wgpu::VertexFormat::Float16x2];
    let offsets = [0u64, 8, 12, 16];
    let inputs: Vec<u32> = ps::SpirvInterface::scan(&words).map_err(bad)?.inputs.iter().map(|v| v.location).collect();
    need(inputs.iter().all(|l| *l < 4), "AlphaThreshold VS inputs are raw20 registers")?;
    Ok(inputs.iter().map(|l| wgpu::VertexAttribute { format: formats[*l as usize], offset: offsets[*l as usize], shader_location: *l }).collect())
}
pub(crate) fn pass_gpu(owner: &ps::PreciseOwner, p: &PreparedGraphics, null_images: &[u32], kind: PassKind, label: &str) -> Result<PassGpu> {
    let device = owner.device();
    let vs = ps::StagePayload::from_shader_payload(p.vertex.payload()).map_err(bad)?;
    let fs = ps::StagePayload::from_shader_payload(p.fragment.payload()).map_err(bad)?;
    let attrs = raw20_attributes(&vs)?;
    let mut bindings = vec![];
    for b in vs.bindings().iter().chain(fs.bindings()) {
        binding_source(b.group, b.binding, &b.kind, null_images)?;
        if !bindings.iter().any(|(g, n, _)| *g == b.group && *n == b.binding) {
            bindings.push((b.group, b.binding, b.kind));
        }
    }
    let vs = vs.for_depth_pair(owner, matches!(kind, PassKind::Prepass | PassKind::Colour | PassKind::RoofLayer | PassKind::RoofWeighted)).map_err(bad)?;
    let mut dyn_g0 = Vec::new();
    let mods = if at_dyn_bg_on() {
        let mut dyn_set = std::collections::BTreeSet::new();
        let mut dyn_pairs: Vec<(u32, Source)> = Vec::new();
        for &(g, b, ref bk) in &bindings {
            if g == 0 && matches!(bk, ps::BindingKind::Uniform { .. }) {
                let src = binding_source(g, b, bk, null_images)?;
                if matches!(src, Source::Root0 | Source::ViewRoot3) {
                    dyn_set.insert((0, b));
                    dyn_pairs.push((b, src));
                }
            }
        }
        dyn_pairs.sort_by_key(|(b, _)| *b);
        dyn_g0 = dyn_pairs.into_iter().map(|(_, s)| s).collect();
        if dyn_set.is_empty() {
            ps::create_pair(owner, &vs, &fs).map_err(bad)?
        } else {
            ps::create_pair_dynamic(owner, &vs, &fs, dyn_set).map_err(bad)?
        }
    } else {
        ps::create_pair(owner, &vs, &fs).map_err(bad)?
    };
    let objects = mods.layout.create(device, label);
    let scene_depth = crate::scene_marks::scene_depth_format(device);
    let [o0, o1] = crate::formats::opaque_formats();
    let target = |format, write_mask| Some(wgpu::ColorTargetState { format, blend: None, write_mask });
    let silent = [target(o0, wgpu::ColorWrites::empty()), target(o1, wgpu::ColorWrites::empty())];
    let written = [target(o0, wgpu::ColorWrites::ALL), target(o1, wgpu::ColorWrites::ALL)];
    let weighted = crate::map_hair_weighted::weighted_targets();
    let layer = weighted.clone().map(|t| t.map(|t| wgpu::ColorTargetState { blend: None, write_mask: wgpu::ColorWrites::empty(), ..t }));
    let min = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Min };
    let nearest = [Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::R32Float, blend: Some(wgpu::BlendState { color: min, alpha: min }), write_mask: wgpu::ColorWrites::ALL })];
    let host = Some(crate::map_terrain::HOST_DEPTH.compare());
    let (targets, depth): (&[Option<wgpu::ColorTargetState>], wgpu::DepthStencilState) = match kind {
        PassKind::Prepass => (&silent, prepass_depth_state(scene_depth, original_order())),
        PassKind::Colour => (&written, colour_depth_state(scene_depth)),
        PassKind::RoofLayer => (&layer, wgpu::DepthStencilState { depth_compare: host, ..prepass_depth_state(wgpu::TextureFormat::Depth32Float, true) }),
        PassKind::RoofWeighted => (&weighted, colour_depth_state(wgpu::TextureFormat::Depth32Float)),
        PassKind::RoofDither => (&nearest, wgpu::DepthStencilState { depth_compare: host, ..colour_depth_state(scene_depth) }),
        PassKind::Casters(d) => (&[], wgpu::DepthStencilState { format: sh::SHADOW_FORMAT, depth_write_enabled: Some(true), depth_compare: Some(d.compare), stencil: Default::default(), bias: d.bias }),
        PassKind::Grunge => (&weighted, crate::map_grunge::depth_state(scene_depth)),
    };
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let create = |cull: CasterCull, mirrored: bool| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&objects.pipeline_layout),
            vertex: wgpu::VertexState {
                module: &mods.vertex.module,
                entry_point: Some(&mods.vertex.entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
            },
            primitive: sh::caster_variant(cull, mirrored),
            depth_stencil: Some(depth.clone()),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &mods.fragment.module, entry_point: Some(&mods.fragment.entry), compilation_options: Default::default(), targets }),
            multiview_mask: None,
            cache: None,
        })
    };
    let pipelines = [create(CasterCull::Back, false), create(CasterCull::None, false), create(CasterCull::Back, true)];
    if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
        return Err(bad(format!("{label}: pipeline validation: {e}")));
    }
    let decals = bindings.iter().any(|(g, b, k)| matches!(binding_source(*g, *b, k, null_images), Ok(Source::DecalArray(_))));
    let shadows = bindings.iter().any(|(g, b, k)| matches!(binding_source(*g, *b, k, null_images), Ok(Source::ShadowArray(_))));
    Ok(PassGpu { pipelines, layouts: objects.bind_group_layouts, bindings, null_images: null_images.to_vec(), dyn_g0, decals, shadows })
}

/// The device pipelines of the three passes.
pub struct AlphaThresholdPipelines {
    ghost: Option<alpha_ghost::Pipes>,
    prepass: PassGpu,
    colour: PassGpu,
    casters: PassGpu,
    /// parts 2f: the grunge pass and its frame state (weighted targets + original resolve).
    grunge: Option<(PassGpu, Arc<crate::map_grunge::GrungeFrame>)>,
    ghost: Option<crate::alpha_ghost::GhostPipes>,
    draw_word: wgpu::Buffer,
    /// Original table samplers s2..s15 the pairs declare (s0/s1 come from the Standard pipeline).
    table: BTreeMap<usize, wgpu::Sampler>,
    /// Typed zero views of the colour pair's unread NULL images, per declared kind.
    nulls: BTreeMap<(ps::TexDim, bool), (wgpu::Texture, wgpu::TextureView)>,
    /// The s3 / s6 of a shadow receiver pass in a window without the prop receiver (a point clamp
    /// and a `Never` comparison: with the zero depth array every shadow read gives the typed-NULL 0).
    shadow_fallback: Option<(wgpu::Sampler, wgpu::Sampler)>,
    pub receipt: serde_json::Value,
}
/// The samplers of [`AlphaThresholdPipelines::shadow_fallback`].
fn shadow_fallback_samplers(device: &wgpu::Device) -> (wgpu::Sampler, wgpu::Sampler) {
    let clamp = wgpu::AddressMode::ClampToEdge;
    let point = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("1212 AT/grunge shadow fallback s3 (no receiver)"),
        address_mode_u: clamp,
        address_mode_v: clamp,
        address_mode_w: clamp,
        ..Default::default()
    });
    let never = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("1212 AT/grunge shadow fallback s6 (no receiver: Never = the typed-NULL 0)"),
        address_mode_u: clamp,
        address_mode_v: clamp,
        address_mode_w: clamp,
        compare: Some(wgpu::CompareFunction::Never),
        ..Default::default()
    });
    (point, never)
}
/// One 1x1 zero texture of a declared image kind (never read: the colour authority proved every
/// NULL slot unread; wgpu zero-initialises it).
fn null_view(device: &wgpu::Device, dim: ps::TexDim, depth: bool) -> Result<(wgpu::Texture, wgpu::TextureView)> {
    let (dimension, layers) = match dim {
        ps::TexDim::D2 | ps::TexDim::D2Array => (wgpu::TextureDimension::D2, 1),
        ps::TexDim::Cube => (wgpu::TextureDimension::D2, 6),
        ps::TexDim::D3 => (wgpu::TextureDimension::D3, 1),
        d => return Err(bad(format!("UNRESOLVED: typed NULL of dimension {d:?}"))),
    };
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("1127 AlphaThreshold typed NULL (unread, map authority)"),
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: layers },
        mip_level_count: 1,
        sample_count: 1,
        dimension,
        format: if depth { wgpu::TextureFormat::Depth32Float } else { wgpu::TextureFormat::Rgba8Unorm },
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        texture_binding_view_dimension: None,
        view_formats: &[],
    });
    let v = t.create_view(&wgpu::TextureViewDescriptor { label: Some("1127 typed NULL view"), dimension: Some(dim.view_dimension()), ..Default::default() });
    Ok((t, v))
}
impl AlphaThresholdPipelines {
    /// `caster_depth`: the host shadow depth policy (the one [`CasterPipeline`] was built with).
    /// `root`: the repository root (original sampler table).
    pub fn new(owner: &ps::PreciseOwner, root: &std::path::Path, programs: &AlphaThresholdPrograms, caster_depth: DepthPolicy) -> Result<Self> {
        use wgpu::util::DeviceExt;
        need(owner.device().limits().max_bind_groups >= 2, "two bind groups")?;
        let prepass = pass_gpu(owner, &programs.prepass, &[], PassKind::Prepass, "1127 AlphaThreshold prepass key 4 (vs_models_shadows_v-0 + ps_alpha_threshold_velocity_p-1, velocity UNRESOLVED/discarded)")?;
        let colour = pass_gpu(owner, &programs.colour.pair, &programs.colour.null_images, PassKind::Colour, "1127 AlphaThreshold colour key 1 (vs_models_v-0 + ps_alpha_threshold_p-0, depth EQUAL, no write)")?;
        let casters = pass_gpu(owner, &programs.casters, &[], PassKind::Casters(caster_depth), "1127 AlphaThreshold shadow casters (vs_models_shadows_v-0 + ps_alpha_threshold_shadows_p-1)")?;
        let grunge = match &programs.grunge {
            Some(g) => match pass_gpu(owner, &g.pair, &g.null_images, PassKind::Grunge, crate::map_grunge::PIPELINE_LABEL) {
                Ok(p) => Some(p),
                Err(e) => {
                    println!("906 grunge WITHHELD (pipeline: {e})");
                    None
                }
            },
            None => None,
        };
        let ghost = programs.ghost.as_ref().and_then(|g| {
            crate::alpha_ghost::GhostPipes::new(owner, &programs.prepass, g)
                .map_err(|e| println!("AlphaThreshold ghost WITHHELD (pipeline: {e})"))
                .ok()
        });
        let draw_word = owner.device().create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("1127 AlphaThreshold draw base 0"),
            contents: &d2r_shader::draw::uniform_bytes(0),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let device = owner.device();
        let table_entries = crate::map_environment::original_sampler_table(root)?;
        let mut table = BTreeMap::new();
        let mut nulls = BTreeMap::new();
        let mut sampler_facts = vec![];
        for p in [&prepass, &colour, &casters]
            .into_iter()
            .chain(grunge.as_ref())
            .chain(ghost.iter().flat_map(|g| g.passes()))
        {
            for (g, b, kind) in &p.bindings {
                match binding_source(*g, *b, kind, &p.null_images)? {
                    Source::Sampler(s) if s >= 2 && !table.contains_key(&s) => {
                        let e = table_entries.get(s).ok_or_else(|| bad(format!("s{s} outside the original sampler table")))?;
                        let (sampler, fact) = crate::map_hair::table_sampler(device, e, false)?;
                        table.insert(s, sampler);
                        sampler_facts.push(fact);
                    }
                    Source::NullImage(_) | Source::DecalArray(_) | Source::ShadowArray(_) => {
                        if let ps::BindingKind::Texture { dim, sample, .. } = kind {
                            let depth = matches!(sample, ps::SampleKind::Depth);
                            if !nulls.contains_key(&(*dim, depth)) {
                                nulls.insert((*dim, depth), null_view(device, *dim, depth)?);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // Optional passes must use the existing surface table. A new sampler or
        // typed null must never cause ordinary alpha preparation to fail.
        let ghost = programs.ghost.as_ref().and_then(|program| {
            let build = || -> Result<alpha_ghost::Pipes> {
                let mut rows = alpha_ghost::checked(device, || alpha_ghost::Pipes::new(owner, &programs.prepass, program, &colour))?;
                let validate = |pass: &PassGpu| -> Result<()> {
                    for (g, b, kind) in &pass.bindings {
                        match binding_source(*g, *b, kind, &pass.null_images)? {
                            Source::Sampler(s) if s >= 2 => need(table.contains_key(&s), "roof sampler unavailable")?,
                            Source::NullImage(_) | Source::DecalArray(_) | Source::ShadowArray(_) => {
                                if let ps::BindingKind::Texture { dim, sample, .. } = kind {
                                    need(nulls.contains_key(&(*dim, matches!(sample, ps::SampleKind::Depth))), "roof fallback view unavailable")?;
                                }
                            }
                            _ => {}
                        }
                    }
                    Ok(())
                };
                validate(&rows.weighted)?;
                if let Some(pass) = &rows.dither && let Err(e) = validate(pass) {
                    eprintln!("AlphaThreshold roof dither resources withheld: {e}");
                    rows.dither = None;
                }
                Ok(rows)
            };
            build().map_err(|e| eprintln!("AlphaThreshold roof pipelines withheld: {e}")).ok()
        });
        let list = |p: &PassGpu| p.bindings.iter().map(|(g, b, _)| format!("({g},{b})")).collect::<Vec<_>>();
        let receipt = serde_json::json!({
            "programs": programs.receipt,
            "bindings": {"prepass": list(&prepass), "colour": list(&colour), "casters": list(&casters), "grunge": grunge.as_ref().map(list)},
            "depth": {"prepass": format!("{:?} write{}", prepass_compare(original_order()), if original_order() { " (atorder: own pass before the terrain)" } else { "" }), "colour": "Equal no-write", "casters": format!("{caster_depth:?}"), "grunge": grunge.as_ref().map(|_| "Greater no-write (0x40001)")},
            "raster": "cull NONE if IsDoubleSided else BACK; mirrored FRONT (caster gate rule per draw)",
            "tableSamplers": sampler_facts,
            "typedNulls": nulls.keys().map(|(d, z)| format!("{d:?}{}", if *z { " depth" } else { "" })).collect::<Vec<_>>(),
        });
        let shadow_fallback = (colour.shadows
            || grunge.as_ref().is_some_and(|g| g.shadows)
            || ghost.as_ref().is_some_and(|g| g.weighted.shadows))
            .then(|| shadow_fallback_samplers(device));
        let mut receipt = receipt;
        receipt["shadowReceiver"] = serde_json::json!({"colour": colour.shadows, "grunge": grunge.as_ref().map(|g| g.shadows)});
        let grunge = grunge.map(|g| (g, Arc::new(crate::map_grunge::GrungeFrame::default())));
        Ok(Self { prepass, colour, casters, grunge, ghost, draw_word, table, nulls, shadow_fallback, receipt })
    }
}

/// Where an AlphaThreshold pass takes its t4 / t5 / t8 and t30..t32 from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receiver {
    /// The shared light grid (point lights, no decal records) and zero decal arrays.
    Shared,
    /// The model decal receiver's decal-carrying grid and the decal arrays.
    Decal,
}
/// The receiver of one pass: [`Receiver::Decal`] only for the colour decal receiver pass (`pass_decals`), in a
/// window bound with the model decal receiver (`decal_window`: its banks carry bit 16 in decal frames), when that
/// receiver carries the decal arrays (`receiver_arrays`). The prepass, the casters and the grunge pass, and every
/// other window, keep the shared grid.
pub fn receiver(pass_decals: bool, decal_window: bool, receiver_arrays: bool) -> Receiver {
    if pass_decals && decal_window && receiver_arrays { Receiver::Decal } else { Receiver::Shared }
}
/// The decal receiver pipeline of a window ([`receiver`] without the pass).
fn decal_receiver(decals: Option<&StandardPipeline>, decal_window: bool) -> Option<&StandardPipeline> {
    decals.filter(|d| receiver(true, decal_window, d.decal_arrays.is_some()) == Receiver::Decal)
}
/// t4 / t5 / t8 of a pass ([`receiver`]).
fn lights<'a>(p: &PassGpu, standard_pipe: &'a StandardPipeline, decals: Option<&'a StandardPipeline>) -> &'a [wgpu::Buffer; 3] {
    match decals {
        Some(d) if receiver(p.decals, true, d.decal_arrays.is_some()) == Receiver::Decal => &d.lights,
        _ => &standard_pipe.lights,
    }
}
/// t30 + k of the colour decal receiver: the decal arrays in a decal receiver window, else a zero array (bit 16 is off
/// there, so the decal loop does not run).
fn decal_view<'a>(pipes: &'a AlphaThresholdPipelines, decals: Option<&'a StandardPipeline>, kind: &ps::BindingKind, k: usize) -> Result<&'a wgpu::TextureView> {
    if let Some(v) = decals.and_then(|d| d.decal_arrays.as_ref()) {
        return Ok(&v[k]);
    }
    let ps::BindingKind::Texture { dim, sample, .. } = kind else { return Err(bad(format!("decal array t{} kind", 30 + k))) };
    pipes.nulls.get(&(*dim, matches!(sample, ps::SampleKind::Depth))).map(|n| &n.1).ok_or_else(|| bad(format!("decal array t{}: no zero view", 30 + k)))
}
/// The resource of a shadow receiver input of a pass. With the window's prop receiver (`shadows`)
/// it is the Standard receiver's own (t71 / t72, s3 / s6, b6); without it a zero depth array, the fallback samplers
/// (s6 `Never`) and the draw's source bank root 20 (`bank20`): every shadow read gives the typed-NULL 0.
fn shadow_resource<'a>(
    pipes: &'a AlphaThresholdPipelines,
    shadows: Option<StandardShadows<'a>>,
    src: Source,
    kind: &ps::BindingKind,
    bank20: wgpu::BindingResource<'a>,
) -> Result<wgpu::BindingResource<'a>> {
    let fallback = || pipes.shadow_fallback.as_ref().ok_or_else(|| bad("shadow receiver pass without fallback samplers"));
    Ok(match (src, shadows) {
        (Source::ShadowArray(k), Some(s)) => wgpu::BindingResource::TextureView(if k == 0 { s.directional } else { s.spots }),
        (Source::ShadowArray(k), None) => {
            let ps::BindingKind::Texture { dim, .. } = kind else { return Err(bad(format!("shadow array t{} kind", 39 + k))) };
            wgpu::BindingResource::TextureView(&pipes.nulls.get(&(*dim, true)).ok_or_else(|| bad(format!("shadow array t{}: no zero depth view", 39 + k)))?.1)
        }
        (Source::ShadowSampler(3), Some(s)) => wgpu::BindingResource::Sampler(s.point_clamp),
        (Source::ShadowSampler(_), Some(s)) => wgpu::BindingResource::Sampler(s.comparison),
        (Source::ShadowSampler(3), None) => wgpu::BindingResource::Sampler(&fallback()?.0),
        (Source::ShadowSampler(_), None) => wgpu::BindingResource::Sampler(&fallback()?.1),
        (Source::SpotRows, Some(s)) => s.spot_matrices.as_entire_binding(),
        (Source::SpotRows, None) => bank20,
        (other, _) => return Err(bad(format!("{other:?} is no shadow receiver input"))),
    })
}
/// The root 16 sharing key of a draw: its bound row and its placement mask (packet draw `mesh - 1`).
fn root16_key<'a>(m: &'a ModelFacts, rules: &[crate::map_shadows::CasterRule]) -> (&'a [u8], Option<u32>) {
    (m.root16.as_slice(), rules.get(m.mesh - 1).and_then(|r| r.light_mask))
}

pub(crate) struct DrawGpu {
    pub(crate) prepass: Vec<Arc<wgpu::BindGroup>>,
    pub(crate) colour: Vec<Arc<wgpu::BindGroup>>,
    /// Caster groups per shadow view ring slot (3), when the draw casts into slice 0.
    casters: Option<[Vec<Arc<wgpu::BindGroup>>; 3]>,
    pub(crate) prepass_g1_id: u32,
    pub(crate) colour_g1_id: u32,
    casters_g1_id: u32,
    root0_off: u32,
    banks_off: u32,
    vertices: gpu::BufferRange,
    indices: gpu::BufferRange,
    count: u32,
    variant: usize,
    bounds: Option<[[f32; 3]; 2]>,
    pub(crate) mesh: usize,
}
/// The AlphaThreshold draws of one own-bank Standard window.
pub struct AlphaThresholdWindow {
    ghost: Option<alpha_ghost::WindowRows>,
    window: Window,
    /// parts B1.0: the bound buffers, views and their lease.
    input: Arc<AlphaThresholdBindInput>,
    draws: Vec<DrawGpu>,
    prepass: [wgpu::RenderPipeline; 3],
    colour: [wgpu::RenderPipeline; 3],
    casters: [wgpu::RenderPipeline; 3],
    prepass_dyn_g0: Vec<Source>,
    colour_dyn_g0: Vec<Source>,
    casters_dyn_g0: Vec<Source>,
    grunge_dyn_g0: Vec<Source>,
    gated: usize,
    /// parts 2f: the window's GrungeMaterial draws (weighted pass only).
    grunge: Vec<DrawGpu>,
    /// `grunge[..grunge_floor]` are the decals of floor models (root modelType 2),
    /// the ones the original stencil-tests against unit pixels ([`crate::map_grunge_mask`]).
    grunge_floor: usize,
    grunge_pass: Option<([wgpu::RenderPipeline; 3], Arc<crate::map_grunge::GrungeFrame>)>,
    /// The key-4 prepass and key-1 colour draws pre-recorded as render bundles.
    bundles: [Option<wgpu::RenderBundle>; 2],
    /// Draws (`ModelFacts::mesh`) left out of the prepass and colour passes while
    /// their FadeTarget entity fades ([`crate::world_host::roof_fade`]), and those also left out of the
    /// casters (no keep-shadow). Non-empty: the bundles are bypassed.
    hidden: std::collections::BTreeSet<usize>,
    /// Weighted decals have no casters and use separate bundles.
    hidden_grunge: std::collections::BTreeSet<usize>,
    shadowless: std::collections::BTreeSet<usize>,
    pub(crate) ghost: Option<crate::alpha_ghost::GhostWindow>,
    /// Precomputed union AABB of all AT draws (Some iff every draw has known bounds)
    /// for whole-window clip culling in `record_prepass_culled` / `record_colour_culled`.
    window_bounds: Option<[[f32; 3]; 2]>,
    /// Precomputed caster count and union AABB (Some iff all casters have known bounds)
    /// for O(1) whole-window clip culling in `record_casters`.
    caster_count: usize,
    caster_bounds: Option<[[f32; 3]; 2]>,
    /// Pre-recorded whole-window slice-0 shadow caster bundles per view ring slot.
    caster_bundles: Option<[wgpu::RenderBundle; 3]>,
    /// Pre-recorded grunge weighted bundles (`[0]` = floor `[..grunge_floor]`, `[1]` = other `[grunge_floor..]`; `D2R_GRUNGE_BUNDLE=0` off).
    grunge_bundles: [Option<wgpu::RenderBundle>; 2],
    /// The colour pass binds the model decal receiver's grid and arrays (decal receiver window, decal colour pair).
    decals: bool,
    /// A shadow receiver pass (colour or grunge) binds the window's prop receiver shadow inputs.
    shadows: bool,
}
/// Pre-record each AlphaThreshold window's slice-0 shadow casters into 3 view-slot
/// render bundles at bind time (`D2R_AT_CASTER_BUNDLE=0`: record per draw in `record_with`).
fn at_caster_bundle_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_AT_CASTER_BUNDLE").map_or(true, |v| v.trim() != "0"))
}
/// Pre-record each AlphaThreshold window's GrungeMaterial weighted draws (floor and
/// non-floor parts) into 2 render bundles at bind time (`D2R_GRUNGE_BUNDLE=0`: record per draw).
/// Eliminates ~7 ms encoder finish + ~1.4 ms recording overhead in Act IV (294 grunge draws) and
/// ~1.5-2 ms in Acts I/III.
pub fn grunge_bundle_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_GRUNGE_BUNDLE").map_or(true, |v| v.trim() != "0"))
}
/// A window's AlphaThreshold key-4 prepass and key-1 colour draws are recorded once at bind
/// time into a render bundle each (the Standard windows' bundle context: the opaque colour formats and the scene depth
/// format, as both passes that draw them attach), and the passes execute the bundle instead of recording the draws
/// one by one. Same pipelines, bind groups, buffers and draws in the same order; host recording cost only. Off with
/// `D2R_AT_BUNDLE=0` (no bundles are built); the in-run A/B name `atb` records the draws directly.
pub fn at_bundle() -> bool {
    at_bundle_built() && !AB_BUNDLE.load(std::sync::atomic::Ordering::Relaxed)
}
fn at_bundle_built() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_AT_BUNDLE").map_or(true, |v| v.trim() != "0"))
}
static AB_BUNDLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The in-run A/B off block of `atb` (timing only).
pub fn set_ab(off: bool) {
    AB_BUNDLE.store(off, std::sync::atomic::Ordering::Relaxed);
}
/// parts 2f: whether packet mesh `mesh` (draw index + 1) is a GrungeMaterial draw.
pub fn grunge_draw(mesh: usize, grunge_first: Option<usize>) -> bool {
    grunge_first.is_some_and(|g| mesh.saturating_sub(1) >= g)
}
/// The draws of facts past the Standard ones (packet draw index >= `alphaThresholdFirst`).
fn appended_draws(facts: &crate::map_standard::StandardSourceFacts) -> impl Iterator<Item = (usize, &ModelFacts)> {
    facts.models.iter().enumerate().filter(|(_, m)| facts.alpha_threshold_first.is_some() && !standard_program_draw(m.mesh, facts.alpha_threshold_first))
}
/// The AlphaThreshold draws of facts (packet draw index in `[alphaThresholdFirst..grungeFirst)`).
pub fn alpha_threshold_draws(facts: &crate::map_standard::StandardSourceFacts) -> impl Iterator<Item = (usize, &ModelFacts)> {
    appended_draws(facts).filter(|(_, m)| !grunge_draw(m.mesh, facts.grunge_first))
}
/// parts 2f: the GrungeMaterial draws of facts (packet draw index >= `grungeFirst`).
pub fn grunge_draws(facts: &crate::map_standard::StandardSourceFacts) -> impl Iterator<Item = (usize, &ModelFacts)> {
    appended_draws(facts).filter(|(_, m)| grunge_draw(m.mesh, facts.grunge_first))
}
/// The window's draw list is immutable. Rebuild its intersection only when membership changes.
fn update_hidden_grunge(
    current: &mut std::collections::BTreeSet<usize>,
    meshes: impl Iterator<Item = usize> + Clone,
    hidden: &std::collections::BTreeSet<usize>,
) -> bool {
    if hidden.is_empty() {
        let changed = !current.is_empty();
        current.clear();
        return changed;
    }
    if meshes.clone().all(|m| current.contains(&m) == hidden.contains(&m)) {
        return false;
    }
    *current = meshes.filter(|m| hidden.contains(m)).collect();
    true
}

/// Each bundle contains every draw in exactly one partition.
fn grunge_bundle_complete(mut meshes: impl Iterator<Item = usize>, hidden: &std::collections::BTreeSet<usize>) -> bool {
    hidden.is_empty() || !meshes.any(|m| hidden.contains(&m))
}

fn visible_grunge_indices<'a>(
    meshes: impl Iterator<Item = usize> + 'a,
    hidden: &'a std::collections::BTreeSet<usize>,
) -> impl Iterator<Item = usize> + 'a {
    meshes.enumerate().filter(move |(_, mesh)| !hidden.contains(mesh)).map(|(i, _)| i)
}

impl AlphaThresholdWindow {
    /// Binds the window's AlphaThreshold draws (`None` when the facts carry none). `standard` is
    /// the bound own-bank Standard window of the same facts; `bounds` the caster AABBs of
    /// `facts.models` (no caster culling without them).
    #[allow(clippy::too_many_arguments)]
    pub fn bind(
        device: &wgpu::Device,
        pipes: &AlphaThresholdPipelines,
        standard_pipe: &StandardPipeline,
        casters: &CasterPipeline,
        uploaded: &gpu::UploadedWindow,
        window: &Window,
        source: &RendererPrepared,
        standard: &StandardWindow,
        bounds: Option<&[[[f32; 3]; 2]]>,
    ) -> Result<Option<Self>> {
        Self::bind_with_mask(device, pipes, standard_pipe, casters, uploaded, window, source, standard, bounds, 1)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn bind_with_mask(
        device: &wgpu::Device,
        pipes: &AlphaThresholdPipelines,
        standard_pipe: &StandardPipeline,
        casters: &CasterPipeline,
        uploaded: &gpu::UploadedWindow,
        window: &Window,
        source: &RendererPrepared,
        standard: &StandardWindow,
        bounds: Option<&[[[f32; 3]; 2]]>,
        caster_mask: u32,
    ) -> Result<Option<Self>> {
        let facts = standard.facts();
        if appended_draws(facts).next().is_none() {
            return Ok(None);
        }
        standard.shared_roots().ok_or_else(|| bad("AlphaThreshold draws need an own-bank Standard window"))?;
        source.check().map_err(bad)?;
        let rules = casters.gate.rules(&window.key)?;
        need(rules.len() == source.packet(0).map_err(bad)?.models().len(), "caster rules cover the packet models")?;
        let input = Arc::new(AlphaThresholdBindInput::from_packet(uploaded, window, source, facts)?);
        Self::bind_input_with_mask(device, pipes, standard_pipe, casters, input, standard, bounds, caster_mask)
    }
    /// parts B1.0: as [`Self::bind`] from a prepared [`AlphaThresholdBindInput`] (packet
    /// route: [`AlphaThresholdBindInput::from_packet`]; B1.2: instance lists and the GPU asset
    /// cache). The packet-model coverage of the caster rules is checked by the route.
    #[allow(clippy::too_many_arguments)]
    pub fn bind_input(
        device: &wgpu::Device,
        pipes: &AlphaThresholdPipelines,
        standard_pipe: &StandardPipeline,
        casters: &CasterPipeline,
        input: Arc<AlphaThresholdBindInput>,
        standard: &StandardWindow,
        bounds: Option<&[[[f32; 3]; 2]]>,
    ) -> Result<Option<Self>> {
        Self::bind_input_with_mask(device, pipes, standard_pipe, casters, input, standard, bounds, 1)
    }
    /// [`Self::bind`] in a window whose Standard draws are bound with the model decal receiver: `decals` is that
    /// receiver pipeline (its decal-carrying t4 / t5 / t8 and decal arrays), used by the colour decal receiver pass
    /// only when `standard` is a decal receiver window. `None` binds exactly what [`Self::bind`] binds.
    /// `shadows` are the shadow inputs of the window's prop receiver (the same
    /// [`StandardShadows`] its Standard draws bind); the shadow receiver passes bind them (module docs).
    #[allow(clippy::too_many_arguments)]
    pub fn bind_decals(
        device: &wgpu::Device,
        pipes: &AlphaThresholdPipelines,
        standard_pipe: &StandardPipeline,
        decals: Option<&StandardPipeline>,
        shadows: Option<StandardShadows<'_>>,
        casters: &CasterPipeline,
        uploaded: &gpu::UploadedWindow,
        window: &Window,
        source: &RendererPrepared,
        standard: &StandardWindow,
        bounds: Option<&[[[f32; 3]; 2]]>,
    ) -> Result<Option<Self>> {
        let facts = standard.facts();
        if appended_draws(facts).next().is_none() {
            return Ok(None);
        }
        standard.shared_roots().ok_or_else(|| bad("AlphaThreshold draws need an own-bank Standard window"))?;
        source.check().map_err(bad)?;
        let rules = casters.gate.rules(&window.key)?;
        need(rules.len() == source.packet(0).map_err(bad)?.models().len(), "caster rules cover the packet models")?;
        let input = Arc::new(AlphaThresholdBindInput::from_packet(uploaded, window, source, facts)?);
        Self::bind_input_impl(device, pipes, standard_pipe, decals, shadows, casters, input, standard, bounds, 1)
    }
    /// [`Self::bind_input`] with the model decal receiver pipeline (see [`Self::bind_decals`]).
    #[allow(clippy::too_many_arguments)]
    pub fn bind_input_decals(
        device: &wgpu::Device,
        pipes: &AlphaThresholdPipelines,
        standard_pipe: &StandardPipeline,
        decals: Option<&StandardPipeline>,
        shadows: Option<StandardShadows<'_>>,
        casters: &CasterPipeline,
        input: Arc<AlphaThresholdBindInput>,
        standard: &StandardWindow,
        bounds: Option<&[[[f32; 3]; 2]]>,
    ) -> Result<Option<Self>> {
        Self::bind_input_impl(device, pipes, standard_pipe, decals, shadows, casters, input, standard, bounds, 1)
    }
    #[allow(clippy::too_many_arguments)]
    fn bind_input_with_mask(
        device: &wgpu::Device,
        pipes: &AlphaThresholdPipelines,
        standard_pipe: &StandardPipeline,
        casters: &CasterPipeline,
        input: Arc<AlphaThresholdBindInput>,
        standard: &StandardWindow,
        bounds: Option<&[[[f32; 3]; 2]]>,
        caster_mask: u32,
    ) -> Result<Option<Self>> {
        Self::bind_input_impl(device, pipes, standard_pipe, None, None, casters, input, standard, bounds, caster_mask)
    }
    #[allow(clippy::too_many_arguments)]
    fn bind_input_impl(
        device: &wgpu::Device,
        pipes: &AlphaThresholdPipelines,
        standard_pipe: &StandardPipeline,
        decals: Option<&StandardPipeline>,
        shadows: Option<StandardShadows<'_>>,
        casters: &CasterPipeline,
        input: Arc<AlphaThresholdBindInput>,
        standard: &StandardWindow,
        bounds: Option<&[[[f32; 3]; 2]]>,
        caster_mask: u32,
    ) -> Result<Option<Self>> {
        let decals = decal_receiver(decals, standard.receives_decals());
        let facts = standard.facts();
        if appended_draws(facts).next().is_none() {
            return Ok(None);
        }
        let (roots0, roots16, banks) = standard.shared_roots().ok_or_else(|| bad("AlphaThreshold draws need an own-bank Standard window"))?;
        input.check()?;
        need(input.draws.len() == facts.models.len(), "AlphaThreshold bind input belongs to these facts")?;
        let window = &input.window;
        let rules = casters.gate.rules(&window.key)?;
        need(bounds.is_none_or(|b| b.len() == facts.models.len()), "caster bounds belong to these facts")?;
        let mut draws = vec![];
        let mut grunge = vec![];
        // Decals of non-floor models, appended after the floor ones below.
        let mut grunge_rest = vec![];
        let mut gated = 0;
        let dyn_on = at_dyn_bg_on();
        let make_shared_g0 = |p: &PassGpu, shadow: bool| -> Result<Option<Arc<wgpu::BindGroup>>> {
            if !dyn_on || p.layouts.is_empty() {
                return Ok(None);
            }
            let mut entries = vec![];
            for (_, b, kind) in p.bindings.iter().filter(|(gg, ..)| *gg == 0) {
                let resource = match binding_source(0, *b, kind, &p.null_images)? {
                    Source::Root0 => root(roots0, 0),
                    Source::ViewRoot3 => {
                        if shadow {
                            root(&casters.view_cb, 0)
                        } else {
                            root(banks, 3 * 1536)
                        }
                    }
                    Source::DrawWord => pipes.draw_word.as_entire_binding(),
                    other => return Err(bad(format!("AlphaThreshold group 0 unexpected source {other:?}"))),
                };
                entries.push(wgpu::BindGroupEntry { binding: *b, resource });
            }
            Ok(Some(Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("1127 AlphaThreshold window g0 (dyn)"),
                layout: &p.layouts[0],
                entries: &entries,
            }))))
        };
        let prepass_g0 = make_shared_g0(&pipes.prepass, false)?;
        let colour_g0 = make_shared_g0(&pipes.colour, false)?;
        let casters_g0 = make_shared_g0(&pipes.casters, true)?;
        let grunge_g0 = match &pipes.grunge {
            Some((gp, _)) => make_shared_g0(gp, false)?,
            None => None,
        };
        // The per-draw root 16 copy of a draw is its bound row with the flag word composed from the placement mask
        // (`map_standard::draw_flags`), so draws share a copy only when both agree.
        let mut root16_first: std::collections::HashMap<(&[u8], Option<u32>), usize> = std::collections::HashMap::new();
        if dyn_on {
            for (idx, mf) in facts.models.iter().enumerate() {
                root16_first.entry(root16_key(mf, &rules)).or_insert(idx);
            }
        }
        type AtG1Key = (Option<usize>, Option<usize>, Option<(usize, u64, u64)>, Vec<usize>);
        type AtG1Cache = std::collections::HashMap<AtG1Key, (u32, Arc<wgpu::BindGroup>)>;
        let mut prepass_g1_cache: AtG1Cache = std::collections::HashMap::new();
        let mut colour_g1_cache: AtG1Cache = std::collections::HashMap::new();
        let mut casters_g1_cache: AtG1Cache = std::collections::HashMap::new();
        let mut grunge_g1_cache: AtG1Cache = std::collections::HashMap::new();
        let mut next_g1_id = 0u32;
        let mut ghost = pipes.ghost.as_ref().and_then(|gp| {
            let count = alpha_threshold_draws(facts).filter(|(_, m)| rules.get(m.mesh - 1).is_some_and(|r| r.ghost_roof)).count();
            if count == 0 {
                return None;
            }
            let (rows, weighted_g0) = alpha_ghost::checked(device, || {
                let rows = alpha_ghost::WindowRows::new(device, gp, count, facts.group_sources.len());
                Ok((rows, make_shared_g0(&gp.weighted, false)?))
            }).map_err(|e| eprintln!("AlphaThreshold roof window withheld: {e}")).ok()?;
            // Some(None) means a valid static pass, with G0 built per model.
            let dither_g0 = gp.dither.as_ref().filter(|_| rows.banks.is_some()).and_then(|pass| {
                alpha_ghost::checked(device, || make_shared_g0(pass, false))
                    .map_err(|e| eprintln!("AlphaThreshold roof dither layout withheld: {e}")).ok()
            });
            Some((gp, rows, weighted_g0, dither_g0))
        });
        for (i, m) in appended_draws(facts) {
            let is_grunge = grunge_draw(m.mesh, facts.grunge_first);
            let rule = rules.get(m.mesh - 1).ok_or_else(|| bad("caster rule index"))?;
            need(m.mirrored == crate::map_standard::mirror_selector(&rule.world), &format!("mirror selector of packet model {} = placement {} / {}", m.mesh, rule.source, rule.entity))?;
            let d = input.draws[i].as_ref().ok_or_else(|| bad("AlphaThreshold bind input row"))?;
            let bank = &d.bank;
            let banks_at = (m.group * BANK_BYTES) as u64;
            let r16_alias = if dyn_on {
                *root16_first.get(&root16_key(m, &rules)).unwrap_or(&i)
            } else {
                i
            };
            let mut groups = |p: &PassGpu,
                              view3: View3,
                              shared_g0: Option<&Arc<wgpu::BindGroup>>,
                              g1_cache: &mut AtG1Cache,
                              private: Option<(&wgpu::Buffer, u64, &wgpu::Buffer)>|
             -> Result<(Vec<Arc<wgpu::BindGroup>>, u32)> {
                let mut out = Vec::with_capacity(p.layouts.len());
                let mut g1_id = 0u32;
                for (g, layout) in p.layouts.iter().enumerate() {
                    if g == 0
                        && let Some(g0) = shared_g0
                    {
                        out.push(Arc::clone(g0));
                        continue;
                    }
                    // A private material must have its own G1 identity even if
                    // the underlying ordinary model and textures were aliased.
                    if alpha_ghost::cache_group(g, dyn_on, private.is_some()) {
                        let mut has_frame = false;
                        let mut has_r16 = false;
                        let mut has_bank = false;
                        let mut img_ptrs = Vec::new();
                        for (_, b, kind) in p.bindings.iter().filter(|(gg, ..)| *gg == 1) {
                            match binding_source(1, *b, kind, &p.null_images)? {
                                Source::FrameRoot(_) => has_frame = true,
                                Source::Root16 => has_r16 = true,
                                Source::BankRoot(_) => has_bank = true,
                                // Without the receiver, b6 is the draw's source bank root 20.
                                Source::SpotRows if shadows.is_none() => has_bank = true,
                                Source::Image(slot) => {
                                    let id = &m.images.iter().find(|(s, _)| *s == slot).ok_or_else(|| bad(format!("UNRESOLVED: AlphaThreshold image t{slot} not in the Standard image set")))?.1;
                                    let v = input.view(id, slot == 34).ok_or_else(|| bad("AlphaThreshold bind input view"))?;
                                    img_ptrs.push(v as *const wgpu::TextureView as usize);
                                }
                                _ => {}
                            }
                        }
                        let key: AtG1Key = (
                            has_frame.then_some(m.group),
                            has_r16.then_some(r16_alias),
                            has_bank.then(|| (at_buf_key(bank.buffer()), bank.offset(), bank.size())),
                            img_ptrs,
                        );
                        if let Some((id, bg)) = g1_cache.get(&key) {
                            g1_id = *id;
                            out.push(Arc::clone(bg));
                            continue;
                        }
                        let mut entries = vec![];
                        for (_, b, kind) in p.bindings.iter().filter(|(gg, ..)| *gg == 1) {
                            let resource = match binding_source(1, *b, kind, &p.null_images)? {
                                Source::FrameRoot(r) => root(banks, banks_at + r as u64 * 1536),
                                Source::Root16 => root(roots16, (r16_alias * 1536) as u64),
                                Source::BankRoot(r) => wgpu::BindingResource::Buffer(bank.binding(r as u64 * 1536, wgpu::BufferSize::new(1536))),
                                Source::Lights(k) => lights(p, standard_pipe, decals)[k].as_entire_binding(),
                                Source::DecalArray(k) => wgpu::BindingResource::TextureView(decal_view(pipes, decals, kind, k)?),
                                src @ (Source::ShadowArray(_) | Source::ShadowSampler(_) | Source::SpotRows) => shadow_resource(
                                    pipes, shadows, src, kind, wgpu::BindingResource::Buffer(bank.binding(20 * 1536, wgpu::BufferSize::new(1536))))?,
                                Source::Sampler(s) if s < 2 => wgpu::BindingResource::Sampler(standard_pipe.sampler(s)),
                                Source::Sampler(s) => wgpu::BindingResource::Sampler(&pipes.table[&s]),
                                Source::NullImage(slot) => {
                                    let ps::BindingKind::Texture { dim, sample, .. } = kind else { return Err(bad(format!("typed NULL t{slot} kind"))) };
                                    wgpu::BindingResource::TextureView(&pipes.nulls[&(*dim, matches!(sample, ps::SampleKind::Depth))].1)
                                }
                                Source::Image(slot) => {
                                    let id = &m.images.iter().find(|(s, _)| *s == slot).ok_or_else(|| bad(format!("UNRESOLVED: AlphaThreshold image t{slot} not in the Standard image set")))?.1;
                                    wgpu::BindingResource::TextureView(input.view(id, slot == 34).ok_or_else(|| bad("AlphaThreshold bind input view"))?)
                                }
                                other => return Err(bad(format!("AlphaThreshold group 1 unexpected source {other:?}"))),
                            };
                            entries.push(wgpu::BindGroupEntry { binding: *b, resource });
                        }
                        let id = next_g1_id;
                        next_g1_id += 1;
                        let bg = Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1127 AlphaThreshold draw"), layout, entries: &entries }));
                        g1_cache.insert(key, (id, Arc::clone(&bg)));
                        g1_id = id;
                        out.push(bg);
                        continue;
                    }
                    let mut entries = vec![];
                    for (_, b, kind) in p.bindings.iter().filter(|(gg, ..)| *gg as usize == g) {
                        let resource = match binding_source(g as u32, *b, kind, &p.null_images)? {
                            Source::Root0 => root(roots0, (i * 1536) as u64),
                            Source::ViewRoot3 => match view3 {
                                View3::Camera => root(banks, banks_at + 3 * 1536),
                                View3::Shadow(slot) => root(&casters.view_cb, slot * 1536),
                            },
                            Source::DrawWord => pipes.draw_word.as_entire_binding(),
                            Source::FrameRoot(r) => root(private.map_or(banks, |(_, _, frames)| frames), banks_at + r as u64 * 1536),
                            Source::Root16 => match private {
                                Some((rows, offset, _)) => root(rows, offset),
                                None => root(roots16, (i * 1536) as u64),
                            },
                            Source::BankRoot(r) => wgpu::BindingResource::Buffer(bank.binding(r as u64 * 1536, wgpu::BufferSize::new(1536))),
                            Source::Lights(k) => lights(p, standard_pipe, decals)[k].as_entire_binding(),
                            Source::DecalArray(k) => wgpu::BindingResource::TextureView(decal_view(pipes, decals, kind, k)?),
                            src @ (Source::ShadowArray(_) | Source::ShadowSampler(_) | Source::SpotRows) => shadow_resource(
                                pipes, shadows, src, kind, wgpu::BindingResource::Buffer(bank.binding(20 * 1536, wgpu::BufferSize::new(1536))))?,
                            Source::Sampler(s) if s < 2 => wgpu::BindingResource::Sampler(standard_pipe.sampler(s)),
                            Source::Sampler(s) => wgpu::BindingResource::Sampler(&pipes.table[&s]),
                            Source::NullImage(slot) => {
                                let ps::BindingKind::Texture { dim, sample, .. } = kind else { return Err(bad(format!("typed NULL t{slot} kind"))) };
                                wgpu::BindingResource::TextureView(&pipes.nulls[&(*dim, matches!(sample, ps::SampleKind::Depth))].1)
                            }
                            Source::Image(slot) => {
                                let id = &m.images.iter().find(|(s, _)| *s == slot).ok_or_else(|| bad(format!("UNRESOLVED: AlphaThreshold image t{slot} not in the Standard image set")))?.1;
                                wgpu::BindingResource::TextureView(input.view(id, slot == 34).ok_or_else(|| bad("AlphaThreshold bind input view"))?)
                            }
                        };
                        entries.push(wgpu::BindGroupEntry { binding: *b, resource });
                    }
                    if g == 1 {
                        g1_id = next_g1_id;
                        next_g1_id += 1;
                    }
                    out.push(Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1127 AlphaThreshold draw"), layout, entries: &entries })));
                }
                Ok((out, g1_id))
            };
            if is_grunge {
                // parts 2f: one weighted pass; the original registers no prepass and no caster
                // pass for the grunge material. Cull from IsDoubleSided by the caster gate's rule
                // (0 = BACK: HYPOTHESIS for the original API value), mirrored FRONT.
                let Some((gp, _)) = &pipes.grunge else { continue };
                // The root model type decides the original stencil test (type 2 only).
                // The caster gate noted the type when it read the model for this draw's cull.
                let floor = crate::map_grunge_mask::on() && crate::map_grunge_mask::floor_model(&rule.source).unwrap_or_else(|| {
                    println!("906 grunge unit mask: model type of {} not recorded; its decals stay unmasked", rule.source);
                    false
                });
                let (colour, colour_g1_id) = groups(gp, View3::Camera, grunge_g0.as_ref(), &mut grunge_g1_cache, None)?;
                if floor { &mut grunge } else { &mut grunge_rest }.push(DrawGpu {
                    prepass: vec![],
                    colour,
                    casters: None,
                    prepass_g1_id: 0,
                    colour_g1_id,
                    casters_g1_id: 0,
                    root0_off: (i * 1536) as u32,
                    banks_off: banks_at as u32,
                    vertices: d.vertices.clone(),
                    indices: d.indices.clone(),
                    count: m.index_count,
                    variant: sh::caster_pipeline_index(rule.cull, m.mirrored),
                    bounds: bounds.map(|b| b[i]),
                    mesh: m.mesh,
                });
                continue;
            }
            let (prepass, prepass_g1_id) = groups(&pipes.prepass, View3::Camera, prepass_g0.as_ref(), &mut prepass_g1_cache, None)?;
            let (colour, colour_g1_id) = groups(&pipes.colour, View3::Camera, colour_g0.as_ref(), &mut colour_g1_cache, None)?;
            // A model with a shadow proxy casts with the proxy only (`CasterWindow`).
            let (caster_groups, casters_g1_id) = if rule.shadow_mask & caster_mask != 0 && rule.proxy.is_none() {
                let (c0, cid) = groups(&pipes.casters, View3::Shadow(0), casters_g0.as_ref(), &mut casters_g1_cache, None)?;
                if dyn_on {
                    (Some([c0.clone(), c0.clone(), c0]), cid)
                } else {
                    let (c1, _) = groups(&pipes.casters, View3::Shadow(1), None, &mut casters_g1_cache, None)?;
                    let (c2, _) = groups(&pipes.casters, View3::Shadow(2), None, &mut casters_g1_cache, None)?;
                    (Some([c0, c1, c2]), cid)
                }
            } else {
                gated += 1;
                (None, 0)
            };
            if let Some((gp, rows, weighted_g0, dither_g0)) = ghost.as_mut().filter(|_| rule.ghost_roof) {
                let result = alpha_ghost::bind_slot(&mut rows.slots, m.mesh, |offset| {
                    let mut bind = |pass: &PassGpu, frames: &wgpu::Buffer, shared: &Option<Arc<wgpu::BindGroup>>| {
                        groups(pass, View3::Camera, shared.as_ref(), &mut colour_g1_cache, Some((&rows.roots, offset, frames)))
                    };
                    let (settling, weighted) = alpha_ghost::checked(device, || {
                        Ok((bind(&pipes.colour, banks, &colour_g0)?, bind(&gp.weighted, banks, weighted_g0)?))
                    })?;
                    let dither = gp.dither.as_ref().zip(rows.banks.as_ref()).zip(dither_g0.as_ref())
                        .and_then(|((pass, frames), shared)| {
                            alpha_ghost::checked(device, || bind(pass, frames, shared))
                                .map_err(|e| eprintln!("AlphaThreshold roof mesh {} dither withheld: {e}", m.mesh)).ok()
                        });
                    Ok(alpha_ghost::Slot { model: i, offset, settling, weighted, dither })
                });
                if let Err(e) = result {
                    eprintln!("AlphaThreshold roof mesh {} withheld: {e}", m.mesh);
                }
            }
            draws.push(DrawGpu {
                prepass,
                colour,
                casters: caster_groups,
                prepass_g1_id,
                colour_g1_id,
                casters_g1_id,
                root0_off: (i * 1536) as u32,
                banks_off: banks_at as u32,
                vertices: d.vertices.clone(),
                indices: d.indices.clone(),
                count: m.index_count,
                variant: sh::caster_pipeline_index(rule.cull, m.mirrored),
                bounds: bounds.map(|b| b[i]),
                mesh: m.mesh,
            });
        }
        let grunge_floor = grunge.len();
        grunge.append(&mut grunge_rest);
        let (mut caster_count, mut lo, mut hi, mut all_bounded) = (0usize, [f32::INFINITY; 3], [f32::NEG_INFINITY; 3], true);
        let (mut w_lo, mut w_hi, mut all_draws_bounded) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3], !draws.is_empty());
        for d in &draws {
            if let Some(b) = d.bounds {
                for k in 0..3 {
                    w_lo[k] = w_lo[k].min(b[0][k]);
                    w_hi[k] = w_hi[k].max(b[1][k]);
                }
            } else {
                all_draws_bounded = false;
            }
            if d.casters.is_some() {
                caster_count += 1;
                if let Some(b) = d.bounds {
                    for k in 0..3 {
                        lo[k] = lo[k].min(b[0][k]);
                        hi[k] = hi[k].max(b[1][k]);
                    }
                } else {
                    all_bounded = false;
                }
            }
        }
        let window_bounds = all_draws_bounded.then_some([w_lo, w_hi]);
        let caster_bounds = (caster_count > 0 && all_bounded).then_some([lo, hi]);
        let mut w = Self {
            ghost: ghost.map(|(_, rows, _, _)| rows),
            window: window.clone(),
            input,
            draws,
            prepass: pipes.prepass.pipelines.clone(),
            colour: pipes.colour.pipelines.clone(),
            casters: pipes.casters.pipelines.clone(),
            prepass_dyn_g0: pipes.prepass.dyn_g0.clone(),
            colour_dyn_g0: pipes.colour.dyn_g0.clone(),
            casters_dyn_g0: pipes.casters.dyn_g0.clone(),
            grunge_dyn_g0: pipes.grunge.as_ref().map(|(g, _)| g.dyn_g0.clone()).unwrap_or_default(),
            gated,
            grunge,
            grunge_floor,
            grunge_pass: pipes.grunge.as_ref().map(|(g, f)| (g.pipelines.clone(), f.clone())),
            bundles: [None, None],
            hidden: Default::default(),
            hidden_grunge: Default::default(),
            shadowless: Default::default(),
            ghost: None,
            window_bounds,
            caster_count,
            caster_bounds,
            caster_bundles: None,
            grunge_bundles: [None, None],
            decals: decals.is_some() && pipes.colour.decals,
            shadows: shadows.is_some() && (pipes.colour.shadows || pipes.grunge.as_ref().is_some_and(|(g, _)| g.shadows)),
        };
        // The same draws record_prepass / record_colour record, as bundles.
        if at_bundle_built() && !w.draws.is_empty() {
            w.bundles = [
                Some(w.bundle(device, "clientload AlphaThreshold key 4 prepass (bundle)", &w.prepass, &w.prepass_dyn_g0, |d| (&d.prepass, d.prepass_g1_id))),
                Some(w.bundle(device, "clientload AlphaThreshold key 1 colour (bundle)", &w.colour, &w.colour_dyn_g0, |d| (&d.colour, d.colour_g1_id))),
            ];
        }
        // Keep one whole-window caster bundle per slot so Vulkan native_vk caches it as a secondary command buffer.
        if at_caster_bundle_on() && w.caster_count > 0 {
            w.caster_bundles = Some(std::array::from_fn(|slot| w.caster_bundle(device, slot)));
        }
        // Pre-record floor and non-floor GrungeMaterial weighted draws as render bundles.
        if grunge_bundle_on() && w.grunge_pass.is_some() && !w.grunge.is_empty() {
            w.grunge_bundles = [
                (w.grunge_floor > 0).then(|| w.grunge_bundle(device, true)),
                (w.grunge_floor < w.grunge.len()).then(|| w.grunge_bundle(device, false)),
            ];
        }
        Ok(Some(w))
    }
    /// Pre-record one half (floor or non-floor) of this window's GrungeMaterial weighted draws.
    fn grunge_bundle(&self, device: &wgpu::Device, floor: bool) -> wgpu::RenderBundle {
        let (pipelines, _) = self.grunge_pass.as_ref().expect("grunge pass");
        let part = if floor { &self.grunge[..self.grunge_floor] } else { &self.grunge[self.grunge_floor..] };
        let label = if floor { "loadperf grunge weighted floor (bundle)" } else { "loadperf grunge weighted other (bundle)" };
        let color_formats = [Some(wgpu::TextureFormat::Rgba16Float), Some(wgpu::TextureFormat::Rgba16Float)];
        let mut e = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
            label: Some(label),
            color_formats: &color_formats,
            depth_stencil: Some(wgpu::RenderBundleDepthStencil {
                format: crate::scene_marks::scene_depth_format(device),
                depth_read_only: true,
                stencil_read_only: true,
            }),
            sample_count: 1,
            multiview: None,
        });
        let dyn_on = at_dyn_bg_on();
        let mut bound = usize::MAX;
        let mut last_g1: Option<u32> = None;
        let mut last_vb: Option<(&wgpu::Buffer, u64, u64)> = None;
        let mut last_ib: Option<(&wgpu::Buffer, u64, u64)> = None;
        for d in part {
            if bound != d.variant {
                bound = d.variant;
                e.set_pipeline(&pipelines[d.variant]);
            }
            let (offs, n) = at_dyn_g0_offsets(&self.grunge_dyn_g0, d.root0_off, d.banks_off);
            for (g, b) in d.colour.iter().enumerate() {
                if g == 0 {
                    e.set_bind_group(0, b.as_ref(), &offs[..n]);
                } else if g == 1 && dyn_on {
                    if last_g1 != Some(d.colour_g1_id) {
                        e.set_bind_group(1, b.as_ref(), &[]);
                        last_g1 = Some(d.colour_g1_id);
                    }
                } else {
                    e.set_bind_group(g as u32, b.as_ref(), &[]);
                }
            }
            if dyn_on {
                let vb = (d.vertices.buffer(), d.vertices.offset(), d.vertices.size());
                if last_vb != Some(vb) {
                    e.set_vertex_buffer(0, d.vertices.slice(..));
                    last_vb = Some(vb);
                }
                let ib = (d.indices.buffer(), d.indices.offset(), d.indices.size());
                if last_ib != Some(ib) {
                    e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                    last_ib = Some(ib);
                }
            } else {
                e.set_vertex_buffer(0, d.vertices.slice(..));
                e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            }
            e.draw_indexed(0..d.count, 0, 0..1);
        }
        e.finish(&wgpu::RenderBundleDescriptor { label: Some(label) })
    }
    fn caster_bundle(&self, device: &wgpu::Device, slot: usize) -> wgpu::RenderBundle {
        let label = "loadperf AlphaThreshold shadow casters (bundle)";
        let mut e = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
            label: Some(label),
            color_formats: &[],
            depth_stencil: Some(wgpu::RenderBundleDepthStencil { format: sh::SHADOW_FORMAT, depth_read_only: false, stencil_read_only: true }),
            sample_count: 1,
            multiview: None,
        });
        let dyn_on = at_dyn_bg_on();
        let mut order: Vec<usize> = (0..self.draws.len()).filter(|&i| self.draws[i].casters.is_some()).collect();
        if dyn_on {
            order.sort_by_key(|&i| {
                let d = &self.draws[i];
                (
                    d.variant,
                    d.casters_g1_id,
                    at_buf_key(d.vertices.buffer()),
                    d.vertices.offset(),
                    d.vertices.size(),
                    at_buf_key(d.indices.buffer()),
                    d.indices.offset(),
                    d.indices.size(),
                    i,
                )
            });
        }
        let slot_off = (slot * 1536) as u32;
        let mut bound = usize::MAX;
        let mut last_g1: Option<u32> = None;
        let mut last_vb: Option<(&wgpu::Buffer, u64, u64)> = None;
        let mut last_ib: Option<(&wgpu::Buffer, u64, u64)> = None;
        for idx in order {
            let d = &self.draws[idx];
            let Some(cs) = &d.casters else { continue };
            if bound != d.variant {
                bound = d.variant;
                e.set_pipeline(&self.casters[d.variant]);
            }
            let (offs, n) = at_dyn_g0_offsets(&self.casters_dyn_g0, d.root0_off, slot_off);
            for (g, b) in cs[slot].iter().enumerate() {
                if g == 0 {
                    e.set_bind_group(0, b.as_ref(), &offs[..n]);
                } else if g == 1 && dyn_on {
                    if last_g1 != Some(d.casters_g1_id) {
                        e.set_bind_group(1, b.as_ref(), &[]);
                        last_g1 = Some(d.casters_g1_id);
                    }
                } else {
                    e.set_bind_group(g as u32, b.as_ref(), &[]);
                }
            }
            if dyn_on {
                let vb = (d.vertices.buffer(), d.vertices.offset(), d.vertices.size());
                if last_vb != Some(vb) {
                    e.set_vertex_buffer(0, d.vertices.slice(..));
                    last_vb = Some(vb);
                }
                let ib = (d.indices.buffer(), d.indices.offset(), d.indices.size());
                if last_ib != Some(ib) {
                    e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                    last_ib = Some(ib);
                }
            } else {
                e.set_vertex_buffer(0, d.vertices.slice(..));
                e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            }
            e.draw_indexed(0..d.count, 0, 0..1);
        }
        e.finish(&wgpu::RenderBundleDescriptor { label: Some(label) })
    }
    /// [`Self::record_with`] of every draw (keep = all) into a render bundle.
    fn bundle(
        &self,
        device: &wgpu::Device,
        label: &str,
        pipelines: &[wgpu::RenderPipeline; 3],
        dyn_g0: &[Source],
        groups: impl Fn(&DrawGpu) -> (&[Arc<wgpu::BindGroup>], u32),
    ) -> wgpu::RenderBundle {
        let mut e = crate::map_standard::standard_bundle_encoder(device, label);
        let dyn_on = at_dyn_bg_on();
        let mut bound = usize::MAX;
        let mut last_g1: Option<u32> = None;
        let mut last_vb: Option<(&wgpu::Buffer, u64, u64)> = None;
        let mut last_ib: Option<(&wgpu::Buffer, u64, u64)> = None;
        for d in &self.draws {
            if bound != d.variant {
                bound = d.variant;
                e.set_pipeline(&pipelines[d.variant]);
            }
            let (offs, n) = at_dyn_g0_offsets(dyn_g0, d.root0_off, d.banks_off);
            let (gs, g1_id) = groups(d);
            for (g, b) in gs.iter().enumerate() {
                if g == 0 {
                    e.set_bind_group(0, b.as_ref(), &offs[..n]);
                } else if g == 1 && dyn_on {
                    if last_g1 != Some(g1_id) {
                        e.set_bind_group(1, b.as_ref(), &[]);
                        last_g1 = Some(g1_id);
                    }
                } else {
                    e.set_bind_group(g as u32, b.as_ref(), &[]);
                }
            }
            if dyn_on {
                let vb = (d.vertices.buffer(), d.vertices.offset(), d.vertices.size());
                if last_vb != Some(vb) {
                    e.set_vertex_buffer(0, d.vertices.slice(..));
                    last_vb = Some(vb);
                }
                let ib = (d.indices.buffer(), d.indices.offset(), d.indices.size());
                if last_ib != Some(ib) {
                    e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                    last_ib = Some(ib);
                }
            } else {
                e.set_vertex_buffer(0, d.vertices.slice(..));
                e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            }
            e.draw_indexed(0..d.count, 0, 0..1);
        }
        e.finish(&wgpu::RenderBundleDescriptor { label: Some(label) })
    }
    /// The colour pass binds the model decal receiver's grid and decal arrays: its draws receive the decals by their
    /// CB2 bit 16 (placement mask, decal frames).
    pub fn decals(&self) -> bool {
        self.decals
    }
    /// A shadow receiver pass of this window binds its prop receiver's shadow inputs.
    pub fn shadows(&self) -> bool {
        self.shadows
    }
    pub fn window(&self) -> &Window {
        &self.window
    }
    pub fn check(&self) -> Result<()> {
        self.input.check()
    }
    /// Bound AT and grunge draws (the window's admitted draws past the Standard ones).
    pub fn draw_count(&self) -> usize {
        self.draws.len() + self.grunge.len()
    }
    /// parts 2f: bound GrungeMaterial draws.
    pub fn grunge_count(&self) -> usize {
        self.grunge.len()
    }
    /// parts 2f: the shared grunge frame state, when this window has grunge draws.
    pub fn grunge_frame(&self) -> Option<&Arc<crate::map_grunge::GrungeFrame>> {
        self.grunge_pass.as_ref().filter(|_| !self.grunge.is_empty()).map(|(_, f)| f)
    }
    /// parts 2f: the grunge weighted draws (key 2) into the weighted targets. Returns draws
    /// recorded.
    pub fn record_grunge(&self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        self.record_grunge_part(pass, true) + self.record_grunge_part(pass, false)
    }
    /// Bound decals of floor models (root modelType 2).
    pub fn grunge_floor_count(&self) -> usize {
        self.grunge_floor
    }
    /// [`Self::record_grunge`] of the floor-model decals (`floor`) or of the others.
    pub fn record_grunge_part(&self, pass: &mut wgpu::RenderPass<'_>, floor: bool) -> usize {
        let Some((pipelines, _)) = &self.grunge_pass else { return 0 };
        let part = if floor { &self.grunge[..self.grunge_floor] } else { &self.grunge[self.grunge_floor..] };
        if part.is_empty() {
            return 0;
        }
        let bidx = if floor { 0 } else { 1 };
        if grunge_bundle_on()
            && let Some(bundle) = self.grunge_bundles[bidx].as_ref()
            && grunge_bundle_complete(part.iter().map(|d| d.mesh), &self.hidden_grunge)
        {
            pass.execute_bundles(std::iter::once(bundle));
            return part.len();
        }
        let mut bound = usize::MAX;
        let mut drawn = 0;
        for i in visible_grunge_indices(part.iter().map(|d| d.mesh), &self.hidden_grunge) {
            let d = &part[i];
            if bound != d.variant {
                bound = d.variant;
                pass.set_pipeline(&pipelines[d.variant]);
            }
            let (offs, n) = at_dyn_g0_offsets(&self.grunge_dyn_g0, d.root0_off, d.banks_off);
            for (g, b) in d.colour.iter().enumerate() {
                pass.set_bind_group(g as u32, b.as_ref(), if g == 0 { &offs[..n] } else { &[] });
            }
            pass.set_vertex_buffer(0, d.vertices.slice(..));
            pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..d.count, 0, 0..1);
            drawn += 1;
        }
        drawn
    }
    /// Packet meshes (draw index + 1) of the bound draws.
    pub fn meshes(&self) -> impl Iterator<Item = usize> + '_ {
        self.draws.iter().chain(&self.grunge).map(|d| d.mesh)
    }
    pub fn cull_none_count(&self) -> usize {
        self.draws.iter().filter(|d| d.variant == 1).count()
    }
    pub fn mirrored_count(&self) -> usize {
        self.draws.iter().filter(|d| d.variant == 2).count()
    }
    /// Draws left out of slice 0 by the shadowMask gate.
    pub fn gated_count(&self) -> usize {
        self.gated
    }
    pub(crate) fn record_with<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'_>,
        pipelines: &[wgpu::RenderPipeline; 3],
        dyn_g0: &[Source],
        view3_override: Option<u32>,
        groups: impl Fn(&'a DrawGpu) -> Option<(&'a [Arc<wgpu::BindGroup>], u32)>,
        keep: impl Fn(&DrawGpu) -> bool,
    ) -> usize {
        let dyn_on = at_dyn_bg_on();
        let mut bound = usize::MAX;
        let mut last_g1: Option<u32> = None;
        let mut last_vb: Option<(&wgpu::Buffer, u64, u64)> = None;
        let mut last_ib: Option<(&wgpu::Buffer, u64, u64)> = None;
        let mut n = 0;
        for d in &self.draws {
            let Some((gs, g1_id)) = groups(d) else { continue };
            if !keep(d) {
                continue;
            }
            if bound != d.variant {
                bound = d.variant;
                pass.set_pipeline(&pipelines[d.variant]);
            }
            let (offs, on) = at_dyn_g0_offsets(dyn_g0, d.root0_off, view3_override.unwrap_or(d.banks_off));
            for (g, b) in gs.iter().enumerate() {
                if g == 0 {
                    pass.set_bind_group(0, b.as_ref(), &offs[..on]);
                } else if g == 1 && dyn_on {
                    if last_g1 != Some(g1_id) {
                        pass.set_bind_group(1, b.as_ref(), &[]);
                        last_g1 = Some(g1_id);
                    }
                } else {
                    pass.set_bind_group(g as u32, b.as_ref(), &[]);
                }
            }
            if dyn_on {
                let vb = (d.vertices.buffer(), d.vertices.offset(), d.vertices.size());
                if last_vb != Some(vb) {
                    pass.set_vertex_buffer(0, d.vertices.slice(..));
                    last_vb = Some(vb);
                }
                let ib = (d.indices.buffer(), d.indices.offset(), d.indices.size());
                if last_ib != Some(ib) {
                    pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                    last_ib = Some(ib);
                }
            } else {
                pass.set_vertex_buffer(0, d.vertices.slice(..));
                pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            }
            pass.draw_indexed(0..d.count, 0, 0..1);
            n += 1;
        }
        n
    }
    /// Union world AABB of all AlphaThreshold draws in this window (when bounds are known).
    pub fn window_bounds(&self) -> Option<[[f32; 3]; 2]> {
        self.window_bounds
    }
    /// Original key 4: depth written where `albedo.a >= AlphaThreshold`, colour targets untouched.
    /// Recorded in its own pass before the terrain ([`original_order`]); with
    /// `D2R_AT_ORDER=0` in the Standard props pass after every Standard draw. Returns draws recorded.
    pub fn record_prepass(&self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        // The pre-recorded bundle (it resets the pass state, as the Standard bundles do).
        if let Some(b) = self.bundles[0].as_ref().filter(|_| at_bundle() && self.hidden.is_empty()) {
            pass.execute_bundles(std::iter::once(b));
            return self.draws.len();
        }
        self.record_with(pass, &self.prepass, &self.prepass_dyn_g0, None, |d| Some((&d.prepass, d.prepass_g1_id)), |d| !self.hidden.contains(&d.mesh))
    }
    /// [`Self::record_prepass`] with whole-window (and per-draw fallback) view-frustum culling against `clip`.
    pub fn record_prepass_culled(&self, pass: &mut wgpu::RenderPass<'_>, clip: &sh::M4) -> usize {
        if let Some(wb) = &self.window_bounds
            && !sh::box_in_clip(wb, clip)
        {
            return 0;
        }
        if let Some(b) = self.bundles[0].as_ref().filter(|_| at_bundle() && self.hidden.is_empty()) {
            pass.execute_bundles(std::iter::once(b));
            return self.draws.len();
        }
        self.record_with(
            pass,
            &self.prepass,
            &self.prepass_dyn_g0,
            None,
            |d| Some((&d.prepass, d.prepass_g1_id)),
            |d| !self.hidden.contains(&d.mesh) && d.bounds.is_none_or(|b| sh::box_in_clip(&b, clip)),
        )
    }
    /// Key 4 of the List-0 draws only (not hidden, not in `floor`, the packet's List-2 floor-model meshes),
    /// recorded before D0 capture so alpha-tested List-0 depth occludes units like Standard List-0 depth.
    /// Keeps executing the pre-recorded bundle whenever none of this window's AT draws are in `floor`.
    pub fn record_prepass_list0(&self, pass: &mut wgpu::RenderPass<'_>, floor: &std::collections::BTreeSet<usize>) -> usize {
        if floor.is_empty() || !self.draws.iter().any(|d| floor.contains(&d.mesh)) {
            return self.record_prepass(pass);
        }
        self.record_with(pass, &self.prepass, &self.prepass_dyn_g0, None, |d| Some((&d.prepass, d.prepass_g1_id)), |d| !self.hidden.contains(&d.mesh) && !floor.contains(&d.mesh))
    }
    /// [`Self::record_prepass_list0`] with whole-window (and per-draw fallback) view-frustum culling against `clip`.
    pub fn record_prepass_list0_culled(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        floor: &std::collections::BTreeSet<usize>,
        clip: &sh::M4,
    ) -> usize {
        if floor.is_empty() || !self.draws.iter().any(|d| floor.contains(&d.mesh)) {
            return self.record_prepass_culled(pass, clip);
        }
        if window_culled_by_clip(self.window_bounds.as_ref(), Some(clip)) {
            return 0;
        }
        self.record_with(
            pass,
            &self.prepass,
            &self.prepass_dyn_g0,
            None,
            |d| Some((&d.prepass, d.prepass_g1_id)),
            |d| prepass_draw_kept(d.mesh, d.bounds, &self.hidden, Some((floor, false)), Some(clip)),
        )
    }
    /// Key 4 of the List-2 floor-model AT draws only (not hidden, in `floor`), optionally frustum-culled
    /// against `clip`. Used in the Standard pass when List-0 AT prepass already ran before D0 capture so
    /// List-0 draws do not run their alpha-tested prepass twice.
    pub fn record_prepass_floor_culled(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        floor: &std::collections::BTreeSet<usize>,
        clip: Option<&sh::M4>,
    ) -> usize {
        if floor.is_empty() || !self.draws.iter().any(|d| floor.contains(&d.mesh)) {
            return 0;
        }
        if window_culled_by_clip(self.window_bounds.as_ref(), clip) {
            return 0;
        }
        self.record_with(
            pass,
            &self.prepass,
            &self.prepass_dyn_g0,
            None,
            |d| Some((&d.prepass, d.prepass_g1_id)),
            |d| prepass_draw_kept(d.mesh, d.bounds, &self.hidden, Some((floor, true)), clip),
        )
    }
    /// Hidden alpha-tested meshes only. Weighted decals do not affect the shadow cache.
    pub fn hidden_count(&self) -> usize {
        self.hidden.len()
    }
    /// Returns whether alpha-tested or weighted colour visibility changed.
    pub fn set_hidden(&mut self, hidden: &std::collections::BTreeSet<usize>, shadowless: &std::collections::BTreeSet<usize>) -> bool {
        if !(shadowless.is_empty() && self.shadowless.is_empty()) {
            let sh_same = self.shadowless.iter().all(|m| shadowless.contains(m))
                && !self.draws.iter().any(|d| shadowless.contains(&d.mesh) && !self.shadowless.contains(&d.mesh));
            if !sh_same {
                self.shadowless = if shadowless.is_empty() {
                    Default::default()
                } else {
                    self.draws.iter().map(|d| d.mesh).filter(|m| shadowless.contains(m)).collect()
                };
            }
        }
        let grunge_changed = update_hidden_grunge(&mut self.hidden_grunge, self.grunge.iter().map(|d| d.mesh), hidden);
        if hidden.is_empty() && self.hidden.is_empty() {
            return grunge_changed;
        }
        let h_same = self.hidden.iter().all(|m| hidden.contains(m))
            && !self.draws.iter().any(|d| hidden.contains(&d.mesh) && !self.hidden.contains(&d.mesh));
        if h_same {
            return grunge_changed;
        }
        self.hidden = if hidden.is_empty() {
            Default::default()
        } else {
            self.draws.iter().map(|d| d.mesh).filter(|m| hidden.contains(m)).collect()
        };
        true
    }
    pub fn record_colour(&self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        if crate::grass_probe::on("noatcolour") {
            return 0;
        }
        if let Some(b) = self.bundles[1].as_ref().filter(|_| at_bundle() && self.hidden.is_empty() && !self.settling()) {
            pass.execute_bundles(std::iter::once(b));
            return self.draws.len();
        }
        self.record_with(pass, &self.colour, &self.colour_dyn_g0, None, |d| Some(self.colour_groups(d)), |d| !self.hidden.contains(&d.mesh))
    }
    /// [`Self::record_colour`] with whole-window (and per-draw fallback) view-frustum culling against `clip`.
    pub fn record_colour_culled(&self, pass: &mut wgpu::RenderPass<'_>, clip: &sh::M4) -> usize {
        if crate::grass_probe::on("noatcolour") {
            return 0;
        }
        if let Some(wb) = &self.window_bounds
            && !sh::box_in_clip(wb, clip)
        {
            return 0;
        }
        if let Some(b) = self.bundles[1].as_ref().filter(|_| at_bundle() && self.hidden.is_empty() && !self.settling()) {
            pass.execute_bundles(std::iter::once(b));
            return self.draws.len();
        }
        self.record_with(
            pass,
            &self.colour,
            &self.colour_dyn_g0,
            None,
            |d| Some(self.colour_groups(d)),
            |d| !self.hidden.contains(&d.mesh) && d.bounds.is_none_or(|b| sh::box_in_clip(&b, clip)),
        )
    }
    /// Alpha-tested shadow casters of slice 0 (shadow view ring `slot`), culled by `clip` when
    /// the bounds are known. Returns (recorded, culled). The caller rebinds its own pipeline after.
    pub fn record_casters(&self, pass: &mut wgpu::RenderPass<'_>, slot: u32, clip: &sh::M4) -> (usize, usize) {
        if sh::caster_bounds_cull_on() {
            if self.caster_count == 0 {
                return (0, 0);
            }
            if let Some(wb) = &self.caster_bounds {
                if !sh::box_in_clip(wb, clip) {
                    return (0, self.caster_count);
                }
            }
        }
        let s = slot as usize % 3;
        if at_caster_bundle_on() && self.shadowless.is_empty() {
            if let Some(bundles) = &self.caster_bundles {
                pass.execute_bundles(std::iter::once(&bundles[s]));
                return (self.caster_count, 0);
            }
        }
        let inside = |d: &DrawGpu| d.bounds.is_none_or(|b| sh::box_in_clip(&b, clip)) && !self.shadowless.contains(&d.mesh);
        let total = if sh::caster_bounds_cull_on() {
            self.caster_count
        } else {
            self.draws.iter().filter(|d| d.casters.is_some()).count()
        };
        let n = self.record_with(pass, &self.casters, &self.casters_dyn_g0, Some((s * 1536) as u32), |d| d.casters.as_ref().map(|c| (c[s].as_slice(), d.casters_g1_id)), inside);
        (n, total - n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ps::BindingKind as B;

    #[test]
    fn roof_grunge_visibility_preserves_part_order_and_restores_draws() {
        let meshes = [2, 4, 4, 7, 9, 11];
        let visible = |hidden: &std::collections::BTreeSet<usize>| {
            visible_grunge_indices(meshes.into_iter(), hidden).collect::<Vec<_>>()
        };
        assert_eq!(visible(&[4, 9].into()), [0, 3, 5]);
        assert!(visible(&meshes.into()).is_empty());
        assert_eq!(visible(&[12].into()), [0, 1, 2, 3, 4, 5]);
        assert_eq!(visible(&Default::default()), [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn adjacent_hidden_decals_only_disable_the_affected_bundle() {
        let floor = [1, 2];
        let other = [3, 4, 4, 5, 6];
        let hidden = [4, 5].into();
        assert!(grunge_bundle_complete(floor.into_iter(), &hidden));
        assert!(!grunge_bundle_complete(other.into_iter(), &hidden));
        assert_eq!(visible_grunge_indices(other.into_iter(), &hidden).collect::<Vec<_>>(), [0, 4]);
        let all = other.into();
        assert!(!grunge_bundle_complete(other.into_iter(), &all));
        assert_eq!(visible_grunge_indices(other.into_iter(), &all).count(), 0);
    }

    #[test]
    fn grunge_mask_swaps_move_bundle_replay_and_clear_on_restore() {
        let floor = [1, 2];
        let other = [3, 4, 4, 5];
        let meshes = || floor.into_iter().chain(other);
        let mut mask = Default::default();
        assert!(update_hidden_grunge(&mut mask, meshes(), &[3, 4].into()));
        assert!(grunge_bundle_complete(floor.into_iter(), &mask));
        assert!(!grunge_bundle_complete(other.into_iter(), &mask));
        assert!(!update_hidden_grunge(&mut mask, meshes(), &[3, 4, 99].into()));
        assert!(update_hidden_grunge(&mut mask, meshes(), &[1, 2].into()));
        assert!(!grunge_bundle_complete(floor.into_iter(), &mask));
        assert!(grunge_bundle_complete(other.into_iter(), &mask));
        assert_eq!(visible_grunge_indices(other.into_iter(), &mask).collect::<Vec<_>>(), [0, 1, 2, 3]);
        assert!(update_hidden_grunge(&mut mask, meshes(), &Default::default()));
        assert!(mask.is_empty());
        assert!(grunge_bundle_complete(floor.into_iter(), &mask));
        assert!(!update_hidden_grunge(&mut mask, meshes(), &Default::default()));
    }

    /// The pipeline depth states of the AT passes (original key 4 GREATER + write,
    /// key 1 EQUAL no write; the off state keeps the former host GreaterEqual).
    #[test]
    fn atorder_depth_states() {
        let format = wgpu::TextureFormat::Depth32FloatStencil8;
        let on = prepass_depth_state(format, true);
        assert_eq!(on.depth_compare, Some(wgpu::CompareFunction::Greater));
        assert_eq!(on.depth_write_enabled, Some(true));
        assert_eq!(on.format, format);
        assert!(!on.stencil.is_enabled());
        assert_eq!(on.bias, wgpu::DepthBiasState::default());
        let off = prepass_depth_state(format, false);
        assert_eq!(off.depth_compare, Some(crate::map_terrain::HOST_DEPTH.compare()));
        assert_eq!(off.depth_compare, Some(wgpu::CompareFunction::GreaterEqual));
        assert_eq!(off.depth_write_enabled, Some(true));
        let colour = colour_depth_state(format);
        assert_eq!(colour.depth_compare, Some(wgpu::CompareFunction::Equal));
        assert_eq!(colour.depth_write_enabled, Some(false));
        assert_eq!(colour.stencil, crate::scene_marks::keeps_off_units(format));
        assert_eq!(original_greater(), wgpu::CompareFunction::Greater);
    }

    #[test]
    fn map_rule_sources() {
        let u = B::Uniform { min_bytes: 16 };
        let none: &[u32] = &[];
        assert_eq!(binding_source(0, 0, &u, none).unwrap(), Source::Root0);
        assert_eq!(binding_source(0, 3, &u, none).unwrap(), Source::ViewRoot3);
        assert_eq!(binding_source(1, 3, &u, none).unwrap(), Source::FrameRoot(17));
        assert_eq!(binding_source(1, 4, &u, none).unwrap(), Source::BankRoot(18), "PS b4 = bank root 18 (AlphaThreshold)");
        assert_eq!(binding_source(1, 2, &u, none).unwrap(), Source::Root16);
        assert_eq!(binding_source(1, 96, &B::Sampler { comparison: false }, none).unwrap(), Source::Sampler(0));
        assert_eq!(binding_source(1, 102, &B::Sampler { comparison: false }, none).unwrap(), Source::Sampler(6));
        let t = B::Texture { dim: ps::TexDim::D2, sample: ps::SampleKind::Float { filterable: true }, multisampled: false };
        assert_eq!(binding_source(1, 42, &t, none).unwrap(), Source::Image(10));
        assert_eq!(binding_source(1, 62, &t, &[30]).unwrap(), Source::NullImage(30));
        assert_eq!(binding_source(1, 62, &t, none).unwrap(), Source::Image(30), "only the proven-unread set is NULL");
        // outside the rule: VS b10 (COLORS key), PS b5, comparison samplers
        assert!(binding_source(0, 10, &u, none).is_err());
        assert!(binding_source(1, 5, &u, none).is_err());
        assert!(binding_source(1, 96, &B::Sampler { comparison: true }, none).is_err());
    }

    #[test]
    fn installed_roof_programs_preserve_alpha_cutout_inputs() {
        d2r_assets::gamefiles::require();
        let p = AlphaThresholdPrograms::prepare("vulkan").unwrap();
        let roof = &p.receipt["roofGhost"];
        assert!(roof["weighted"]["fragment"].is_string(), "missing weighted cutout pair: {}", p.receipt["warnings"]);
        assert!(roof["dither"]["fragment"].is_string(), "missing cutout dither pair: {}", p.receipt["warnings"]);
        assert_ne!(roof["weighted"]["fragment"], p.receipt["payloads"]["colour"]["fragment"]);
    }

    /// Every binding the three prepared pairs declare resolves under the map rule, and the image
    /// slots they read are inside the Standard image set (installed containers; CPU).
    #[test]
    fn prepared_pairs_bind_from_the_standard_window() {
        d2r_assets::gamefiles::require();
        let p = AlphaThresholdPrograms::prepare("vulkan").unwrap();
        let mut seen = BTreeMap::new();
        let colour_nulls = p.colour.null_images.clone();
        for (name, pair, nulls) in [("prepass", &p.prepass, &[][..]), ("colour", &p.colour.pair, &colour_nulls[..]), ("casters", &p.casters, &[][..])] {
            let vs = ps::StagePayload::from_shader_payload(pair.vertex.payload()).unwrap();
            let fs = ps::StagePayload::from_shader_payload(pair.fragment.payload()).unwrap();
            let mut list = vec![];
            for b in vs.bindings().iter().chain(fs.bindings()) {
                let s = binding_source(b.group, b.binding, &b.kind, nulls).unwrap_or_else(|e| panic!("{name}: {e}"));
                if let Source::Image(slot) = s {
                    assert!(crate::map_standard::PS_IMAGES.contains(&slot), "{name}: t{slot}");
                }
                list.push(s);
            }
            assert!(raw20_attributes(&vs).is_ok(), "{name}: raw20 inputs");
            seen.insert(name, list);
        }
        assert!(seen["prepass"].contains(&Source::BankRoot(18)) && seen["prepass"].contains(&Source::Image(10)));
        assert!(seen["casters"].contains(&Source::BankRoot(18)) && !seen["casters"].contains(&Source::FrameRoot(17)));
        assert!(!seen["colour"].contains(&Source::BankRoot(18)), "the colour PS reads no b4");
        let variant = at::ColourVariant { decals: at_decals_on(), shadows: at_receiver_on() };
        assert_eq!(p.colour.receipt["profile"], variant.profile());
        let mut want_nulls = vec![33, 44, 45, 46, 47, 48];
        if !variant.decals {
            want_nulls.extend([30, 31, 32]);
        }
        if !variant.shadows {
            want_nulls.extend([39, 40]);
        }
        want_nulls.sort_unstable();
        assert_eq!(p.colour.null_images, want_nulls);
        for k in 0..3 {
            // the colour decal receiver: t30..t32 bound to the decal arrays
            assert_eq!(seen["colour"].contains(&Source::DecalArray(k)), variant.decals, "colour t{}", 30 + k);
        }
        // The colour shadow receiver binds t39 / t40, s3 / s6 and b6 from the prop receiver
        for src in [Source::ShadowArray(0), Source::ShadowArray(1), Source::ShadowSampler(3), Source::ShadowSampler(6), Source::SpotRows] {
            assert_eq!(seen["colour"].contains(&src), variant.shadows, "colour {src:?}");
        }
        assert_eq!(seen["colour"].contains(&Source::BankRoot(20)), !variant.shadows, "colour b6");
        assert!(!seen["prepass"].iter().chain(&seen["casters"]).any(|s| matches!(s, Source::DecalArray(_) | Source::ShadowArray(_) | Source::ShadowSampler(_) | Source::SpotRows)));
        // the colour pair reads the Standard images t10/t11/t12/t34/t37 (no t35, no t41)
        let images: Vec<u32> = seen["colour"].iter().filter_map(|s| if let Source::Image(t) = s { Some(*t) } else { None }).collect();
        assert_eq!(images, [10, 11, 12, 34, 37]);
    }

    /// The receiver selection of the AlphaThreshold passes: only the colour decal receiver pass of a decal receiver
    /// window binds the model decal grid and arrays; the decal arrays map to their own source; the switch.
    #[test]
    fn receiver_selection_alpha_cutout_decals() {
        for pass in [false, true] {
            for window in [false, true] {
                for arrays in [false, true] {
                    let want = if pass && window && arrays { Receiver::Decal } else { Receiver::Shared };
                    assert_eq!(receiver(pass, window, arrays), want, "pass {pass} window {window} arrays {arrays}");
                }
            }
        }
        // t30..t32 as float 2D arrays outside the NULL set are the decal arrays (the colour decal receiver)
        let arr = B::Texture { dim: ps::TexDim::D2Array, sample: ps::SampleKind::Float { filterable: true }, multisampled: false };
        assert_eq!(binding_source(1, 62, &arr, &[]).unwrap(), Source::DecalArray(0));
        assert_eq!(binding_source(1, 63, &arr, &[]).unwrap(), Source::DecalArray(1));
        assert_eq!(binding_source(1, 64, &arr, &[]).unwrap(), Source::DecalArray(2));
        // the typed-NULL pair keeps them NULL; another register or a 2D view is no decal array
        assert_eq!(binding_source(1, 62, &arr, &[30, 31, 32]).unwrap(), Source::NullImage(30));
        assert_eq!(binding_source(1, 71, &arr, &[]).unwrap(), Source::Image(39));
        let t = B::Texture { dim: ps::TexDim::D2, sample: ps::SampleKind::Float { filterable: true }, multisampled: false };
        assert_eq!(binding_source(1, 64, &t, &[]).unwrap(), Source::Image(32));
        assert!(binding_source(0, 62, &arr, &[]).is_err(), "VS group");
        assert!(at_decals_switch(None));
        assert!(at_decals_switch(Some("1")));
        assert!(!at_decals_switch(Some(" 0 ")));
    }

    /// The shadow receiver inputs map only in a shadow receiver pair (a non-empty NULL set without
    /// t39), as the Standard receiver's t71 / t72 depth arrays, s3 / s102 samplers and b6.
    #[test]
    fn shadow_receiver_sources() {
        let depth = B::Texture { dim: ps::TexDim::D2Array, sample: ps::SampleKind::Depth, multisampled: false };
        let u = B::Uniform { min_bytes: 16 };
        let receiver: &[u32] = &[30, 31, 32, 33, 41, 44, 45, 46, 47, 48];
        let typed_null: &[u32] = &[30, 31, 32, 33, 39, 40, 41, 44, 45, 46, 47, 48];
        assert!(shadow_receiver_pair(receiver) && shadow_receiver_pair(&[33, 44]));
        assert!(!shadow_receiver_pair(typed_null) && !shadow_receiver_pair(&[]), "typed-NULL, prepass and caster pairs");
        assert_eq!(binding_source(1, 71, &depth, receiver).unwrap(), Source::ShadowArray(0));
        assert_eq!(binding_source(1, 72, &depth, receiver).unwrap(), Source::ShadowArray(1));
        assert_eq!(binding_source(1, 99, &B::Sampler { comparison: false }, receiver).unwrap(), Source::ShadowSampler(3));
        assert_eq!(binding_source(1, 102, &B::Sampler { comparison: true }, receiver).unwrap(), Source::ShadowSampler(6));
        assert_eq!(binding_source(1, 6, &u, receiver).unwrap(), Source::SpotRows);
        assert_eq!(binding_source(1, 4, &u, receiver).unwrap(), Source::BankRoot(18), "b4 stays the bank");
        // the typed-NULL pair keeps its former sources
        assert_eq!(binding_source(1, 71, &depth, typed_null).unwrap(), Source::NullImage(39));
        assert_eq!(binding_source(1, 6, &u, typed_null).unwrap(), Source::BankRoot(20));
        assert_eq!(binding_source(1, 99, &B::Sampler { comparison: false }, typed_null).unwrap(), Source::Sampler(3));
        assert!(binding_source(1, 102, &B::Sampler { comparison: true }, typed_null).is_err(), "no comparison sampler outside the receiver");
        // a float view at t39 is no shadow array
        let arr = B::Texture { dim: ps::TexDim::D2Array, sample: ps::SampleKind::Float { filterable: true }, multisampled: false };
        assert_eq!(binding_source(1, 71, &arr, receiver).unwrap(), Source::Image(39));
        assert!(receiver_switch(None) && receiver_switch(Some("1")) && !receiver_switch(Some(" 0")));
        // the variant profiles
        assert_eq!(at::ColourVariant::TYPED_NULL.profile(), at::COLOUR_PROFILE);
        assert_eq!(at::ColourVariant { decals: false, shadows: true }.profile(), at::COLOUR_SHADOW_PROFILE);
        assert_eq!(at::ColourVariant { decals: true, shadows: true }.profile(), at::COLOUR_DECAL_SHADOW_PROFILE);
    }

    #[test]
    fn at_dyn_bg_offsets_and_gate() {
        assert_eq!(AT_DYN_BG_ENV, "D2R_AT_DYN_BG");
        assert!(at_dyn_bg_on());
        assert_eq!(1536 % 256, 0);
        assert_eq!(BANK_BYTES % 256, 0);
        let (offs, n) = at_dyn_g0_offsets(&[Source::Root0, Source::ViewRoot3], 3072, 1536);
        assert_eq!((n, &offs[..n]), (2, &[3072u32, 1536][..]));
        let (offs, n) = at_dyn_g0_offsets(&[Source::Root0], 4608, 1536);
        assert_eq!((n, &offs[..n]), (1, &[4608u32][..]));
        let (offs, n) = at_dyn_g0_offsets(&[], 4608, 1536);
        assert_eq!((n, &offs[..n]), (0, &[][..]));
    }

    #[test]
    fn at_window_bounds_clip_culling() {
        let id: sh::M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        assert!(sh::box_in_clip(&[[-0.5, -0.5, 0.2], [0.5, 0.5, 0.8]], &id));
        assert!(!sh::box_in_clip(&[[2.5, -0.5, 0.2], [3.5, 0.5, 0.8]], &id));
    }

    #[test]
    fn at_cull_switch_and_list_partition() {
        assert_eq!(AT_CULL_ENV, "D2R_AT_CULL");
        assert!(at_cull_switch(None));
        assert!(at_cull_switch(Some("1")));
        assert!(!at_cull_switch(Some("0")));
        assert!(!at_cull_switch(Some(" 0 ")));

        let id: sh::M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let visible = [[-0.5, -0.5, 0.2], [0.5, 0.5, 0.8]];
        let outside = [[2.5, -0.5, 0.2], [3.5, 0.5, 0.8]];
        let non_finite = [[f32::NAN, -0.5, 0.2], [0.5, 0.5, 0.8]];

        assert!(!window_culled_by_clip(Some(&visible), Some(&id)));
        assert!(window_culled_by_clip(Some(&outside), Some(&id)));
        assert!(!window_culled_by_clip(Some(&outside), None));
        assert!(!window_culled_by_clip(None, Some(&id)));
        assert!(!window_culled_by_clip(Some(&non_finite), Some(&id)));

        let hidden: std::collections::BTreeSet<usize> = [3].into_iter().collect();
        let floor: std::collections::BTreeSet<usize> = [2, 4].into_iter().collect();

        // Visible List-0 vs List-2 floor partition is disjoint and covers every visible non-hidden draw.
        for mesh in 1..=5 {
            let list0 = prepass_draw_kept(mesh, Some(visible), &hidden, Some((&floor, false)), Some(&id));
            let list2 = prepass_draw_kept(mesh, Some(visible), &hidden, Some((&floor, true)), Some(&id));
            assert!(!(list0 && list2), "mesh {mesh} must not be drawn in both List-0 and List-2");
            assert_eq!(list0 || list2, !hidden.contains(&mesh), "mesh {mesh} coverage");
        }
        // Off-screen draws are culled when clip is present and kept when culling is off.
        assert!(!prepass_draw_kept(1, Some(outside), &hidden, Some((&floor, false)), Some(&id)));
        assert!(!prepass_draw_kept(2, Some(outside), &hidden, Some((&floor, true)), Some(&id)));
        assert!(prepass_draw_kept(1, Some(outside), &hidden, Some((&floor, false)), None));
        assert!(prepass_draw_kept(2, Some(outside), &hidden, Some((&floor, true)), None));
        // Missing bounds conservatively stay visible.
        assert!(prepass_draw_kept(1, None, &hidden, Some((&floor, false)), Some(&id)));
        assert!(prepass_draw_kept(2, None, &hidden, Some((&floor, true)), Some(&id)));
    }
}
