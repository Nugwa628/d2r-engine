//! Original `Diablo_Stencil_Mesh.pkma` receiver and dedicated `PopcornStencil` terrain-cutout pass.
//!
//! Static evidence from the original renderer and shader bundles:
//! - The stencil material builds `vs_popcorn_stencil_v` / `ps_popcorn_stencil_p` and registers
//!   pass `"PopcornStencil"` before the terrain depth prepass.
//! - Pipeline state (`0x7040001`): stencil enabled, read mask 0, write mask 4, compare ALWAYS,
//!   pass op REPLACE, reference 4, depth test disabled, back-face culling, zero colour outputs.
//! - The terrain depth prepass tests `(stencil & 0x24) == 0` so inside bit 4 terrain writes no
//!   depth, and the terrain colour pass tests depth EQUAL without depth write, leaving a cutout in
//!   the ground through which subterranean crack or burrow geometry shows.
//! - To preserve the existing scene depth target format without altering unrelated viewers, the
//!   receiver renders the original `vs_popcorn_stencil_v` / `ps_popcorn_stencil_p` shaders into a
//!   dedicated `Depth24PlusStencil8` target (zero cost on frames with no live stencil particles),
//!   captures pre-terrain scene depth before the terrain depth prepass, and restores pre-terrain
//!   depth where `(stencil & 4) != 0` immediately after the terrain depth prepass.
//!
//! Switch: `D2R_STENCIL_MESH=0` disables the receiver (returns to omission). Active by default
//! while the particle pack omits `Diablo_Stencil_Mesh.pkma` renderers.

use super::{M4, bad, mat, rotation, scale, translate};
use crate::{Result, need};
use d2r_assets::{
    actor,
    gr2::Reader,
    model,
    shader_container::ShaderResource,
    skeleton,
    source::{AssetSource, ExtractedFolder},
    texture::Texture,
};
use d2r_map::generation::object_pose::bundle_path;
use d2r_particles::pvm::{EffectInstance, EffectProgram, capture};
use d2r_shader_iridia::{
    PreparedGraphics, SourceIdentity, SourceShader, Stage,
    resource_contract::{BindingManifestEntry, BufferView, RegisterClass as R, ResourceContractKind as K},
    stage_link::{DRAW_REVISION, DrawContract},
};
use glam::{Mat4, Vec3};
use std::{
    collections::BTreeMap,
    num::NonZeroU64,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
};
use wgpu::util::DeviceExt;

pub const ENV: &str = "D2R_STENCIL_MESH";
pub const FAMILY: &str = "vfx/materials/Diablo_Stencil_Mesh.pkma";
pub const VS_PATH: &str = "data/hd/shaders/vs_popcorn_stencil_v.bin";
pub const PS_PATH: &str = "data/hd/shaders/ps_popcorn_stencil_p.bin";

/// Original `PopcornStencil` stencil reference and write mask bit.
pub const STENCIL_REF: u32 = 4;
pub const STENCIL_WRITE_MASK: u32 = 0x04;
/// Core wgpu depth-stencil format for the dedicated mask pass (requires no extra device features).
pub const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
/// Pose sampling rate for animated stencil mask meshes (matches `standard_body::ANIM_HZ`).
pub const ANIM_HZ: f32 = 30.0;
/// Maximum instanced `AlphaThreshold` stencil meshes per draw packet.
pub const MAX_ALPHA_INSTANCES: usize = 64;

/// Verified original DXBC digests for the two shader pairs used by the receiver:
/// - Plain (`MESH=0, ALPHA_REMAP=0`) for static rigid and CPU-skinned animated stencil meshes;
/// - AlphaThreshold (`MESH=1, ALPHA_REMAP=1, SKINNING_MODE=0`) for textured alpha-remapped masks.
pub const PLAIN_VS_SHA: &str = "1bcdbdc0256fca3e5369a3fba2ef9b2a62f84ffdc726bf520590e936b7473b1e";
pub const PLAIN_PS_SHA: &str = "bb1e231e80b4442fec0afdb0f65f6a2b51f5c1c8b2945a9989303944e413f9fa";
pub const ALPHA_VS_SHA: &str = "43c6b11e72a75c5c3d8a6b830f57d808a3fa7e762fb34ee709e39ce932e9fd5a";
pub const ALPHA_PS_SHA: &str = "ee2e98b9783e24381204c7cb734b6eaa68a3d87292b4968f9dabf9c69ebdc0ba";

/// Raw buffer `t4` layout for `VS#3` (`MESH=1, ALPHA_REMAP=1, SKINNING_MODE=0`):
/// - `[0 .. 64 * N)` local 4x4 row-major matrices (`cb4[17].z = 0`)
/// - `[4096 .. 4096 + 16 * N)` `MaskUVScaleAndOffset` float4s (`cb4[15].y = 256`)
/// - `[5120 .. 5120 + 8 * N)` `AlphaCursor` float2s (`cb4[15].z = 5120`)
const ALPHA_MATRIX_BYTES: usize = MAX_ALPHA_INSTANCES * 64;
const ALPHA_UV_OFFSET_FLOAT4: u32 = (ALPHA_MATRIX_BYTES / 16) as u32;
const ALPHA_CURSOR_OFFSET_BYTES: usize = ALPHA_MATRIX_BYTES + MAX_ALPHA_INSTANCES * 16;
const ALPHA_STREAM_BYTES: usize = ALPHA_CURSOR_OFFSET_BYTES + MAX_ALPHA_INSTANCES * 8;

/// Receiver switch (read once). Active by default when the pack omits stencil mask meshes.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        crate::prepared::packaging::omit_stencil_mesh_on()
            && on_from(std::env::var(ENV).ok().as_deref())
    })
}

/// Pure switch decision for unit tests (`None` = unset -> true).
pub fn on_from(value: Option<&str>) -> bool {
    value.map_or(true, |v| !matches!(v.trim(), "0" | "off" | "OFF"))
}

fn log_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_STENCIL_MESH_LOG").is_ok_and(|v| v.trim() == "1"))
}

/// Original `PopcornStencil` depth-stencil state (`0x7040001`):
/// depth test disabled, stencil ALWAYS/REPLACE, read mask 0, write mask 4.
pub fn stencil_depth_state() -> wgpu::DepthStencilState {
    let face = wgpu::StencilFaceState {
        compare: wgpu::CompareFunction::Always,
        fail_op: wgpu::StencilOperation::Keep,
        depth_fail_op: wgpu::StencilOperation::Keep,
        pass_op: wgpu::StencilOperation::Replace,
    };
    wgpu::DepthStencilState {
        format: MASK_FORMAT,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::Always),
        stencil: wgpu::StencilState {
            front: face,
            back: face,
            read_mask: 0x00,
            write_mask: STENCIL_WRITE_MASK,
        },
        bias: Default::default(),
    }
}

/// Original `PopcornStencil` primitive state: triangle list, CCW front face (GR2 model winding),
/// back-face culling (front-face culling when the world transform has negative determinant).
pub fn stencil_primitive(mirrored: bool) -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        topology: wgpu::PrimitiveTopology::TriangleList,
        front_face: wgpu::FrontFace::Ccw,
        cull_mode: Some(if mirrored {
            wgpu::Face::Front
        } else {
            wgpu::Face::Back
        }),
        ..Default::default()
    }
}

/// Sampler table index for `AlphaThreshold.{MaskSample,RemapSample}`:
/// low byte `== 1` selects linear WRAP (`table[0]`), any other value selects linear CLAMP (`table[1]`).
pub fn sample_policy_index(word: u32) -> usize {
    if word & 0xff == 1 { 0 } else { 1 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Slot(usize),
    Constant([u32; 4]),
}

impl Input {
    fn read(self, ext: &[d2r_particles::pvm::vm::Rv]) -> Option<[u32; 4]> {
        match self {
            Self::Slot(s) => ext.get(s).map(|v| v.l),
            Self::Constant(words) => Some(words),
        }
    }
}

/// Skeletal animation properties of a `Diablo_Stencil_Mesh` renderer.
#[derive(Clone, Debug, PartialEq)]
pub struct StencilAnim {
    pub skeleton: String,
    pub file: String,
    pub speed: f32,
    pub loops: u32,
    pub duration: Option<f32>,
}

impl StencilAnim {
    /// Clip time at particle `age` (s): finite `LoopCount` holds the end pose; `0` wraps.
    pub fn clip_time(&self, age: f32, duration: f32) -> f32 {
        let played = (age * self.speed).max(0.0);
        if self.loops > 0 && played >= duration * self.loops as f32 {
            duration
        } else {
            played % duration
        }
    }

    pub fn variant_count(duration: f32) -> usize {
        (duration * ANIM_HZ - 1e-3).ceil().max(0.0) as usize + 1
    }

    pub fn variant_at(&self, t: f32, duration: f32) -> usize {
        let count = Self::variant_count(duration);
        ((t.clamp(0.0, duration) * ANIM_HZ).round() as usize).min(count.saturating_sub(1))
    }
}

/// `AlphaThreshold` material properties of a `Diablo_Stencil_Mesh` renderer.
#[derive(Clone, Debug, PartialEq)]
pub struct AlphaThresholdProps {
    pub mask_path: String,
    pub remap_path: String,
    pub mask_wrap: bool,
    pub remap_wrap: bool,
    pub invert: bool,
    pub mip_bias: f32,
}

/// Bound CPU description of one `Diablo_Stencil_Mesh.pkma` renderer.
#[derive(Clone, Debug)]
pub struct StencilRenderer {
    pub layer: usize,
    pub renderer: usize,
    pub mesh_path: String,
    pub anim: Option<StencilAnim>,
    pub alpha_threshold: Option<AlphaThresholdProps>,
    enable: Option<Input>,
    pos: Input,
    scale: Option<(Input, u32)>,
    rot: Option<Input>,
    mask_uv: Option<Input>,
    remap_cursor: Option<Input>,
}

/// All `Diablo_Stencil_Mesh.pkma` renderers bound for one particle program.
#[derive(Clone, Debug)]
pub struct StencilProgram {
    pub key: String,
    pub renderers: Vec<StencilRenderer>,
}

/// Per-particle `AlphaThreshold` parameters sampled for `VS#3` / `PS#1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlphaSample {
    pub mask_uv: [f32; 4],
    pub cursor: [f32; 2],
}

/// One live enabled stencil mask mesh instance collected for the current frame.
#[derive(Clone, Debug)]
pub struct StencilSample {
    pub program_key: String,
    pub layer: usize,
    pub renderer: usize,
    pub mesh_path: String,
    pub anim: Option<StencilAnim>,
    pub alpha_threshold: Option<AlphaThresholdProps>,
    pub local: M4,
    pub effect_world: M4,
    pub world: M4,
    pub mirrored: bool,
    pub clip_time: Option<f32>,
    pub alpha: Option<AlphaSample>,
}

/// `(layer, renderer)` of every `Diablo_Stencil_Mesh.pkma` renderer in `program`.
pub fn stencil_renderers(program: &EffectProgram) -> Vec<(usize, usize)> {
    let model = program.model();
    let mut out = Vec::new();
    for (li, lp) in program.layers.iter().enumerate() {
        let Some(cache) = model.objects.iter().find(|o| o.uid_is(&lp.source_uid)) else {
            continue;
        };
        for (ri, rid) in cache.links("Renderers").into_iter().enumerate() {
            if model
                .object(rid)
                .is_some_and(|r| r.string("FeatureSetPath").eq_ignore_ascii_case(FAMILY))
            {
                out.push((li, ri));
            }
        }
    }
    out
}

fn resolve_model_path(raw: &str, exists: &impl Fn(&str) -> bool) -> Result<String> {
    let lower = raw.to_ascii_lowercase();
    let lod0 = format!("{}_lod0.model", lower.trim_end_matches(".model"));
    [lower.clone(), lod0]
        .into_iter()
        .find(|p| exists(p))
        .ok_or_else(|| bad(format!("stencil mesh model not installed: {lower}")))
}

impl StencilProgram {
    /// Inspect and bind every `Diablo_Stencil_Mesh.pkma` renderer of `program`.
    /// Returns `Ok(None)` when the program has no stencil-mesh renderers.
    pub fn bind(
        key: &str,
        program: &EffectProgram,
        plans: &[capture::LayerPlan],
        read: &impl Fn(&str) -> Option<Vec<u8>>,
        exists: &impl Fn(&str) -> bool,
    ) -> Result<Option<Self>> {
        let found = stencil_renderers(program);
        if found.is_empty() {
            return Ok(None);
        }
        let model = program.model();
        let mut renderers = Vec::with_capacity(found.len());
        for (li, ri) in found {
            let cache = model
                .objects
                .iter()
                .find(|o| o.uid_is(&program.layers[li].source_uid))
                .ok_or_else(|| bad(format!("stencil {key} L{li}: missing layer cache")))?;
            let rr = cache
                .links("Renderers")
                .get(ri)
                .and_then(|&u| model.object(u))
                .ok_or_else(|| bad(format!("stencil {key} L{li}/R{ri}: missing renderer")))?;
            let props: Vec<_> = rr
                .links("Properties")
                .into_iter()
                .filter_map(|u| model.object(u))
                .collect();
            let prop = |name: &str| props.iter().find(|o| o.string("PropertyName") == name);
            let text = |name: &str| {
                prop(name)
                    .map(|o| o.string("PropertyValueStr"))
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            };
            let word = |name: &str| {
                prop(name)
                    .and_then(|o| o.bytes("PropertyValueNumeric").get(..4))
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            };

            need(
                word("GeometryMesh").is_some_and(|w| w != 0),
                &format!("stencil {key} L{li}/R{ri}: requires GeometryMesh"),
            )?;
            let raw_mesh = text("General.Mesh")
                .ok_or_else(|| bad(format!("stencil {key} L{li}/R{ri}: missing General.Mesh")))?;
            let mesh_path = resolve_model_path(&raw_mesh, exists)?;

            let anim = if word("Animation").is_some_and(|w| w != 0) {
                let skeleton = text("Animation.Skeleton").ok_or_else(|| {
                    bad(format!("stencil {key} L{li}/R{ri}: missing Animation.Skeleton"))
                })?;
                let file = text("Animation.AnimationFile").ok_or_else(|| {
                    bad(format!(
                        "stencil {key} L{li}/R{ri}: missing Animation.AnimationFile"
                    ))
                })?;
                let speed = f32::from_bits(word("Animation.Speed").unwrap_or(1.0f32.to_bits()));
                need(
                    speed.is_finite() && speed > 0.0,
                    &format!("stencil {key} L{li}/R{ri}: invalid Animation.Speed {speed}"),
                )?;
                let loops = word("Animation.LoopCount").unwrap_or(0);
                let clip_name = Path::new(&file)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| bad(format!("stencil {key} L{li}/R{ri}: invalid clip name")))?;
                let bundle = bundle_path(&file);
                let duration = read(&bundle).and_then(|bytes| {
                    let mut r = Reader::new(&bytes).ok()?;
                    let clip = d2r_animation::decode::read_animation(&mut r, clip_name).ok()?;
                    (clip.duration.is_finite() && clip.duration > 0.0).then_some(clip.duration)
                });
                need(
                    duration.is_some(),
                    &format!("stencil {key} L{li}/R{ri}: clip {clip_name} not readable in {bundle}"),
                )?;
                Some(StencilAnim {
                    skeleton,
                    file,
                    speed,
                    loops,
                    duration,
                })
            } else {
                None
            };

            let alpha_threshold = if word("AlphaThreshold").is_some_and(|w| w != 0) {
                need(
                    anim.is_none(),
                    &format!(
                        "stencil {key} L{li}/R{ri}: combined Animation + AlphaThreshold is unsupported"
                    ),
                )?;
                let mask_path = text("AlphaThreshold.Mask").ok_or_else(|| {
                    bad(format!("stencil {key} L{li}/R{ri}: missing AlphaThreshold.Mask"))
                })?;
                let remap_path = text("AlphaThreshold.AlphaRemap").ok_or_else(|| {
                    bad(format!(
                        "stencil {key} L{li}/R{ri}: missing AlphaThreshold.AlphaRemap"
                    ))
                })?;
                let mask_wrap = sample_policy_index(word("AlphaThreshold.MaskSample").unwrap_or(0)) == 0;
                let remap_wrap = sample_policy_index(word("AlphaThreshold.RemapSample").unwrap_or(0)) == 0;
                let invert = word("AlphaThreshold.Invert").is_some_and(|w| w != 0);
                let mip_bias = word("General.MipBias").map_or(0.0, f32::from_bits);
                Some(AlphaThresholdProps {
                    mask_path,
                    remap_path,
                    mask_wrap,
                    remap_wrap,
                    invert,
                    mip_bias: if mip_bias.is_finite() { mip_bias } else { 0.0 },
                })
            } else {
                None
            };

            let plan = plans
                .get(li)
                .ok_or_else(|| bad(format!("stencil {key} L{li}: missing layer plan")))?;
            let find_unnamed = |semantic: u32| {
                plan.inputs
                    .iter()
                    .find(|i| i.renderer == ri && i.name.is_empty() && i.semantic == semantic)
                    .and_then(|i| {
                        i.slot
                            .map(|s| (Input::Slot(usize::from(s)), i.native_type))
                            .or_else(|| i.constant.map(|c| (Input::Constant(c), i.native_type)))
                    })
            };
            let find_named = |name: &str| {
                plan.inputs
                    .iter()
                    .find(|i| i.renderer == ri && i.name == name)
                    .and_then(|i| {
                        i.slot
                            .map(|s| Input::Slot(usize::from(s)))
                            .or_else(|| i.constant.map(Input::Constant))
                    })
            };
            let pos = find_unnamed(0)
                .map(|(inp, _)| inp)
                .ok_or_else(|| bad(format!("stencil {key} L{li}/R{ri}: missing position input")))?;
            let enable = find_unnamed(2).map(|(inp, _)| inp);
            let scale = find_unnamed(1);
            let rot = find_unnamed(14).map(|(inp, _)| inp);
            let (mask_uv, remap_cursor) = if alpha_threshold.is_some() {
                (
                    find_named("AlphaThreshold.AlphaThresholdMaskUVScaleAndOffset"),
                    find_named("AlphaThreshold.AlphaThresholdRemapCursor"),
                )
            } else {
                (None, None)
            };

            renderers.push(StencilRenderer {
                layer: li,
                renderer: ri,
                mesh_path,
                anim,
                alpha_threshold,
                enable,
                pos,
                scale,
                rot,
                mask_uv,
                remap_cursor,
            });
        }
        Ok(Some(Self {
            key: key.to_owned(),
            renderers,
        }))
    }

    /// Sample all live enabled particles of this program's stencil renderers.
    pub fn sample(&self, inst: &EffectInstance, effect_world: M4, out: &mut Vec<StencilSample>) {
        for r in &self.renderers {
            let Some(pool) = inst.pools.get(r.layer) else {
                continue;
            };
            let ec = pool.ext_count;
            for (pi, p) in pool.particles.iter().enumerate() {
                if p.is_dead() || pool.ext.len() < (pi + 1) * ec {
                    continue;
                }
                let ext = &pool.ext[pi * ec..(pi + 1) * ec];
                if let Some(en) = r.enable {
                    if en.read(ext).is_none_or(|w| w[0] == 0) {
                        continue;
                    }
                }
                let Some(pos_w) = r.pos.read(ext) else {
                    continue;
                };
                let pos = [
                    f32::from_bits(pos_w[0]),
                    f32::from_bits(pos_w[1]),
                    f32::from_bits(pos_w[2]),
                ];
                let scl = match r.scale {
                    Some((inp, ty)) => {
                        let Some(w) = inp.read(ext) else { continue };
                        if ty == 31 {
                            let s = f32::from_bits(w[0]);
                            [s, s, s]
                        } else {
                            [
                                f32::from_bits(w[0]),
                                f32::from_bits(w[1]),
                                f32::from_bits(w[2]),
                            ]
                        }
                    }
                    None => [1.0, 1.0, 1.0],
                };
                let rot = match r.rot {
                    Some(inp) => {
                        let Some(w) = inp.read(ext) else { continue };
                        w.map(f32::from_bits)
                    }
                    None => [0.0, 0.0, 0.0, 1.0],
                };
                if !pose_drawable(pos, scl, rot) {
                    continue;
                }
                let local = mat(&mat(&scale(scl), &rotation(rot)), &translate(pos));
                let world = mat(&local, &effect_world);
                let mirrored = crate::map_standard::mirror_selector(&world);
                let clip_time = r.anim.as_ref().and_then(|a| {
                    let duration = a.duration?;
                    let age = inst.scene_time() - p.init_scene_time;
                    Some(a.clip_time(if age.is_finite() { age } else { 0.0 }, duration))
                });
                let alpha = r.alpha_threshold.as_ref().map(|_| {
                    let mask_uv = r
                        .mask_uv
                        .and_then(|i| i.read(ext))
                        .map(|w| w.map(f32::from_bits))
                        .filter(|v| v.iter().all(|x| x.is_finite()))
                        .unwrap_or([1.0, 1.0, 0.0, 0.0]);
                    let cursor = r
                        .remap_cursor
                        .and_then(|i| i.read(ext))
                        .map(|w| [f32::from_bits(w[0]), f32::from_bits(w[1])])
                        .filter(|v| v.iter().all(|x| x.is_finite()))
                        .unwrap_or([0.0, 0.0]);
                    AlphaSample { mask_uv, cursor }
                });
                out.push(StencilSample {
                    program_key: self.key.clone(),
                    layer: r.layer,
                    renderer: r.renderer,
                    mesh_path: r.mesh_path.clone(),
                    anim: r.anim.clone(),
                    alpha_threshold: r.alpha_threshold.clone(),
                    local,
                    effect_world,
                    world,
                    mirrored,
                    clip_time,
                    alpha,
                });
            }
        }
    }
}

fn pose_drawable(pos: [f32; 3], scl: [f32; 3], rot: [f32; 4]) -> bool {
    pos.iter().chain(&scl).chain(&rot).all(|x| x.is_finite())
        && scl.iter().all(|s| *s != 0.0)
        && rot.iter().any(|q| *q != 0.0)
}

type ProgramCache = BTreeMap<String, Option<Arc<StencilProgram>>>;
fn program_cache() -> &'static Mutex<ProgramCache> {
    static CACHE: OnceLock<Mutex<ProgramCache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cached_program(
    key: &str,
    program: &EffectProgram,
    plans: Option<&[capture::LayerPlan]>,
    root: &Path,
) -> Option<Arc<StencilProgram>> {
    let mut cache = program_cache().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(entry) = cache.get(key) {
        return entry.clone();
    }
    let extracted = root.join(".local/extracted");
    let read = |rel: &str| d2r_assets::gamefiles::read_under(&extracted, rel).ok();
    let exists = |rel: &str| d2r_assets::gamefiles::read_under(&extracted, rel).is_ok();
    let owned_plans;
    let plans = match plans {
        Some(p) => p,
        None => {
            let Ok(p) = capture::plan(program) else {
                cache.insert(key.to_owned(), None);
                return None;
            };
            owned_plans = p;
            &owned_plans
        }
    };
    let bound = match StencilProgram::bind(key, program, plans, &read, &exists) {
        Ok(Some(p)) => {
            println!(
                "906 stencil mesh {key}: {} renderer(s) bound ({ENV}=0 off)",
                p.renderers.len()
            );
            Some(Arc::new(p))
        }
        Ok(None) => None,
        Err(e) => {
            eprintln!("906 stencil mesh {key} REFUSED: {e}");
            None
        }
    };
    cache.insert(key.to_owned(), bound.clone());
    bound
}

/// The started effects whose program draws a stencil mask, with that program.
fn masked_effects(native: &super::native_particles::NativeSet, root: &Path) -> Vec<(Arc<super::native_particles::NativeEffect>, Arc<StencilProgram>)> {
    let bound = |e: &Arc<super::native_particles::NativeEffect>| Some((e.clone(), cached_program(&e.effect.key, &e.program, Some(&e.plans), root)?));
    native.started.iter().filter_map(bound).collect()
}

/// Fast check: whether any live cast or native map/object particle instance carries a stencil mask mesh.
pub fn has_live(streamer: &super::ParticleStreamer, root: &Path) -> bool {
    if !on() {
        return false;
    }
    if streamer.casts.iter().any(|c| {
        c.stencil_input()
            .is_some_and(|(key, inst, _)| cached_program(key, &inst.program, None, root).is_some())
    }) {
        return true;
    }
    if let Some(native) = streamer.native.as_ref() {
        let masked = masked_effects(native, root);
        return !masked.is_empty() && native.sims.values().any(|sim| masked.iter().any(|(e, _)| Arc::ptr_eq(e, sim.effect())));
    }
    false
}

/// Collect all live enabled stencil mask mesh instances from casts and native map/object effects.
pub fn collect_samples(streamer: &super::ParticleStreamer, root: &Path) -> Vec<StencilSample> {
    if !on() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for cast in &streamer.casts {
        let Some((key, inst, world)) = cast.stencil_input() else {
            continue;
        };
        if let Some(prog) = cached_program(key, &inst.program, None, root) {
            prog.sample(inst, world, &mut out);
        }
    }
    if let Some(native) = streamer.native.as_ref() {
        let masked = masked_effects(native, root);
        if !masked.is_empty() {
            for sim in native.sims.values() {
                if let Some((_, prog)) = masked.iter().find(|(e, _)| Arc::ptr_eq(e, sim.effect())) {
                    prog.sample(&sim.inst, *sim.world(), &mut out);
                }
            }
        }
    }
    out
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

/// Select an authenticated DXBC slice from `vs_popcorn_stencil_v.bin` or `ps_popcorn_stencil_p.bin`.
fn select_stencil_shader(
    source: &mut dyn AssetSource,
    path: &str,
    stage: Stage,
    options: &[(&str, &str)],
    expected_sha: &str,
) -> Result<SourceShader> {
    let asset = source.read(path)?;
    let bytes = asset.bytes();
    let resource = ShaderResource::parse(bytes)?;
    let opts: Vec<(&str, &str)> = resource
        .symbols
        .iter()
        .map(|s| {
            let val = options
                .iter()
                .find(|(n, _)| *n == s.name)
                .map_or("0", |(_, v)| *v);
            (s.name.as_str(), val)
        })
        .collect();
    let key = resource.key(&opts)?;
    let code = resource.dxbc(key)?;
    let digest = sha256_hex(code);
    need(
        digest == expected_sha,
        &format!("stencil shader {path} key {key}: digest {digest} != expected {expected_sha}"),
    )?;
    let id = SourceIdentity {
        path: path.into(),
        resource_sha256: asset.sha256_hex(),
        resource_bytes: bytes.len() as u64,
        offset: (code.as_ptr() as usize - bytes.as_ptr() as usize) as u64,
        byte_count: code.len() as u64,
        dxbc_sha256: digest,
        stage,
    };
    SourceShader::from_authenticated_slice(id, code.into()).map_err(bad)
}

/// Prepared original shader pairs (`vs_popcorn_stencil_v` / `ps_popcorn_stencil_p`).
pub struct StencilShaders {
    pub plain: PreparedGraphics,
    pub alpha: PreparedGraphics,
}

impl StencilShaders {
    pub fn prepare(source: &mut dyn AssetSource) -> Result<Self> {
        let plain_vs = select_stencil_shader(
            source,
            VS_PATH,
            Stage::Vertex,
            &[("MESH", "0"), ("ALPHA_REMAP", "0"), ("SKINNING_MODE", "0")],
            PLAIN_VS_SHA,
        )?;
        let plain_ps = select_stencil_shader(
            source,
            PS_PATH,
            Stage::Fragment,
            &[("ALPHA_REMAP", "0")],
            PLAIN_PS_SHA,
        )?;
        let alpha_vs = select_stencil_shader(
            source,
            VS_PATH,
            Stage::Vertex,
            &[("MESH", "1"), ("ALPHA_REMAP", "1"), ("SKINNING_MODE", "0")],
            ALPHA_VS_SHA,
        )?;
        let alpha_ps = select_stencil_shader(
            source,
            PS_PATH,
            Stage::Fragment,
            &[("ALPHA_REMAP", "1")],
            ALPHA_PS_SHA,
        )?;

        let draw = DrawContract {
            revision: DRAW_REVISION.into(),
            topology: "triangle-list".into(),
            base_group: 0,
            base_binding: 127,
        };
        let target = crate::background_iridia::background_target();
        let dir = super::pair_cache::current();

        let prepare_pair =
            |profile: &str, vs: &SourceShader, ps: &SourceShader, stream_bytes: Option<usize>| -> Result<PreparedGraphics> {
                let mut cv = super::particle_gpu::shader_caller(vs)?;
                let cp = super::particle_gpu::shader_caller(ps)?;
                if let Some(sb) = stream_bytes {
                    let raw = cv
                        .resources
                        .iter_mut()
                        .find(|r| matches!(r.resource, K::RawBuffer { .. }) && r.register == 4)
                        .ok_or_else(|| bad("stencil VS missing raw t4 declaration"))?;
                    raw.resource = K::RawBuffer {
                        view: BufferView {
                            source_first_element: 0,
                            source_num_elements: (sb / 4) as u64,
                            source_stride_bytes: 4,
                            source_resource_bytes: sb as u64,
                        },
                    };
                }
                let cache = super::pair_cache::entry(
                    dir.as_deref(),
                    profile,
                    vs,
                    ps,
                    &cv,
                    &cp,
                    &draw,
                    &target,
                );
                if let Some(p) = cache.as_ref().and_then(|e| e.load(profile, vs, ps)) {
                    return Ok(p);
                }
                let p = d2r_shader_iridia::prepare_controlled_graphics(
                    profile, vs, ps, &cv, &cp, &draw, &target, None,
                )
                .map_err(bad)?;
                p.validate_for_profile(profile, vs.identity(), ps.identity())
                    .map_err(bad)?;
                if let Some(entry) = cache {
                    entry.store(&p);
                }
                Ok(p)
            };

        let plain = prepare_pair("stencil-mesh/plain", &plain_vs, &plain_ps, None)?;
        let alpha = prepare_pair(
            "stencil-mesh/alpha-threshold",
            &alpha_vs,
            &alpha_ps,
            Some(ALPHA_STREAM_BYTES),
        )?;
        Ok(Self { plain, alpha })
    }
}

/// CPU-decoded mesh geometry (rigid or pre-sampled animation pose variants).
struct MeshPoseSet {
    /// For each sub-mesh: `[variant][vertex]` positions (`[x, y, z, 1.0]` for Plain, `[x, y, z, 0.0]` + UV for Alpha).
    parts: Vec<GpuMeshPart>,
    duration: Option<f32>,
}

struct GpuMeshPart {
    /// One vertex buffer per pose variant (1 for static meshes).
    variants: Vec<wgpu::Buffer>,
    indices: wgpu::Buffer,
    index_count: u32,
}

fn load_mesh_poses(
    device: &wgpu::Device,
    src: &mut dyn AssetSource,
    mesh_path: &str,
    anim: Option<&StencilAnim>,
    alpha_layout: bool,
) -> Result<MeshPoseSet> {
    let mesh_bytes = src.read(mesh_path)?;
    let parsed = model::read_model(&mut Reader::new(mesh_bytes.bytes()).map_err(bad)?).map_err(bad)?;
    need(!parsed.meshes.is_empty(), &format!("stencil mesh {mesh_path}: no meshes"))?;

    if let Some(anim) = anim {
        let sk_bytes = src.read(&anim.skeleton)?;
        let skel = skeleton::read_skeleton(&mut Reader::new(sk_bytes.bytes()).map_err(bad)?).map_err(bad)?;
        let clip_name = Path::new(&anim.file)
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| bad("stencil anim clip name"))?;
        let bundle = src.read(&bundle_path(&anim.file))?;
        let clip = d2r_animation::decode::read_animation(
            &mut Reader::new(bundle.bytes()).map_err(bad)?,
            clip_name,
        )
        .map_err(bad)?;
        let duration = clip.duration;
        need(duration.is_finite() && duration > 0.0, "stencil clip duration")?;
        let n_variants = StencilAnim::variant_count(duration);

        let mut parts = Vec::with_capacity(parsed.meshes.len());
        for mesh in &parsed.meshes {
            if mesh.indices.is_empty() || mesh.vertices.is_empty() {
                continue;
            }
            enum Bind {
                Skinned(Vec<u32>),
                Rigid(usize),
                Static,
            }
            let bind = if mesh.skinned {
                Bind::Skinned(actor::bone_palette(mesh, &skel).map_err(bad)?)
            } else if let Some(b) = mesh
                .rigid_bone
                .as_deref()
                .and_then(|name| skel.bones.iter().position(|s| s.name == name))
            {
                Bind::Rigid(b)
            } else {
                Bind::Static
            };
            let mut variants = Vec::with_capacity(n_variants);
            for k in 0..n_variants {
                let t = (k as f32 / ANIM_HZ).min(duration);
                let pose = d2r_animation::pose_original(&skel, &clip, t).map_err(bad)?;
                let mut verts = Vec::<[f32; 4]>::with_capacity(mesh.vertices.len());
                for v in &mesh.vertices {
                    let pos = match &bind {
                        Bind::Skinned(palette) => {
                            let mut skin = [0.0f32; 16];
                            for (&slot, weight) in
                                v.joints.iter().zip(v.weights).filter(|(_, w)| *w != 0.0)
                            {
                                let bone = *palette
                                    .get(slot as usize)
                                    .ok_or_else(|| bad("stencil mesh joint outside palette"))?;
                                for (dst, s) in skin.iter_mut().zip(pose.skin[bone as usize]) {
                                    *dst += s * weight;
                                }
                            }
                            Mat4::from_cols_array(&skin)
                                .transform_point3(Vec3::from_array(v.position))
                                .to_array()
                        }
                        Bind::Rigid(bone) => Mat4::from_cols_array(&pose.skin[*bone])
                            .transform_point3(Vec3::from_array(v.position))
                            .to_array(),
                        Bind::Static => v.position,
                    };
                    verts.push([pos[0], pos[1], pos[2], 1.0]);
                }
                variants.push(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("stencil animated pose vertices"),
                    contents: bytemuck::cast_slice(&verts),
                    usage: wgpu::BufferUsages::VERTEX,
                }));
            }
            let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("stencil animated indices"),
                contents: bytemuck::cast_slice(&mesh.indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            parts.push(GpuMeshPart {
                variants,
                indices,
                index_count: mesh.indices.len() as u32,
            });
        }
        return Ok(MeshPoseSet {
            parts,
            duration: Some(duration),
        });
    }

    let mut parts = Vec::with_capacity(parsed.meshes.len());
    for mesh in &parsed.meshes {
        if mesh.indices.is_empty() || mesh.vertices.is_empty() {
            continue;
        }
        let vb = if alpha_layout {
            // 24-byte vertex: ATTR0 (xyzw with w=0 -> exp2(13*0)=1), ATTR3 (uv.xy).
            let mut raw = Vec::<[f32; 6]>::with_capacity(mesh.vertices.len());
            for v in &mesh.vertices {
                raw.push([v.position[0], v.position[1], v.position[2], 0.0, v.uv[0], v.uv[1]]);
            }
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("stencil alpha-threshold vertices"),
                contents: bytemuck::cast_slice(&raw),
                usage: wgpu::BufferUsages::VERTEX,
            })
        } else {
            let mut raw = Vec::<[f32; 4]>::with_capacity(mesh.vertices.len());
            for v in &mesh.vertices {
                raw.push([v.position[0], v.position[1], v.position[2], 1.0]);
            }
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("stencil plain vertices"),
                contents: bytemuck::cast_slice(&raw),
                usage: wgpu::BufferUsages::VERTEX,
            })
        };
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("stencil static indices"),
            contents: bytemuck::cast_slice(&mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        parts.push(GpuMeshPart {
            variants: vec![vb],
            indices,
            index_count: mesh.indices.len() as u32,
        });
    }
    Ok(MeshPoseSet {
        parts,
        duration: None,
    })
}

fn upload_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    src: &mut dyn AssetSource,
    cache: &mut BTreeMap<String, wgpu::TextureView>,
    path: &str,
) -> Result<wgpu::TextureView> {
    if let Some(view) = cache.get(path) {
        return Ok(view.clone());
    }
    let tex: Texture = d2r_assets::texture::read_texture(src.read(path)?.bytes())?;
    let dxgi = tex.source_view_format()?.dxgi_format();
    let format = match dxgi {
        83 => Some(wgpu::TextureFormat::Bc5RgUnorm),
        28 => Some(wgpu::TextureFormat::Rgba8Unorm),
        _ => crate::map_assets::dxgi_format(dxgi).map(|f| f.0),
    }
    .ok_or_else(|| bad(format!("stencil texture {path} DXGI {dxgi}")))?;
    let data: Vec<u8> = tex.mips.iter().flat_map(|m| m.bytes.iter().copied()).collect();
    let image = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some(path),
            size: wgpu::Extent3d {
                width: tex.width,
                height: tex.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: tex.mips.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &data,
    );
    let view = image.create_view(&Default::default());
    cache.insert(path.to_owned(), view.clone());
    Ok(view)
}

struct CompiledPair {
    pipelines: [wgpu::RenderPipeline; 2], // [normal, mirrored]
    layouts: [Option<wgpu::BindGroupLayout>; 2],
    rows: [Vec<BindingManifestEntry>; 2],
    transport: Option<wgpu::Buffer>,
}

fn compile_pair(
    device: &wgpu::Device,
    label: &str,
    pair: &PreparedGraphics,
    alpha_layout: bool,
) -> Result<CompiledPair> {
    use crate::iridia_pipeline::create_shader_module;
    let rows = [
        pair.vertex.binding_layout().map_err(bad)?.resources,
        pair.fragment.binding_layout().map_err(bad)?.resources,
    ]
    .map(|v| {
        v.into_iter()
            .filter(|r| r.physical_binding_required)
            .collect::<Vec<_>>()
    });
    let transport = pair.vertex.draw_transport().map_err(bad)?.is_some().then(|| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("stencil base vertex/instance zero"),
            contents: &[0; 16],
            usage: wgpu::BufferUsages::UNIFORM,
        })
    });
    let make_bgl = |i: usize, vis: wgpu::ShaderStages| -> Result<Option<wgpu::BindGroupLayout>> {
        let mut entries = rows[i]
            .iter()
            .map(|r| super::particle_gpu::layout_entry_with_lighting(r, vis))
            .collect::<Result<Vec<_>>>()?;
        if i == 0 && transport.is_some() {
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: 127,
                visibility: vis,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(16),
                },
                count: None,
            });
        }
        if entries.is_empty() {
            return Ok(None);
        }
        Ok(Some(device.create_bind_group_layout(
            &wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &entries,
            },
        )))
    };
    let layouts = [
        make_bgl(0, wgpu::ShaderStages::VERTEX)?,
        make_bgl(1, wgpu::ShaderStages::FRAGMENT)?,
    ];
    let bgl_slice: Vec<Option<&wgpu::BindGroupLayout>> = if layouts[1].is_some() {
        vec![layouts[0].as_ref(), layouts[1].as_ref()]
    } else if layouts[0].is_some() {
        vec![layouts[0].as_ref()]
    } else {
        vec![]
    };
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &bgl_slice,
        immediate_size: 0,
    });
    let ve = pair.vertex.entry_point().map_err(bad)?;
    let pe = pair.fragment.entry_point().map_err(bad)?;
    let vs = create_shader_module(device, pair.vertex.payload(), naga::ShaderStage::Vertex, ve)?;
    let ps = create_shader_module(device, pair.fragment.payload(), naga::ShaderStage::Fragment, pe)?;

    let plain_attrs = [wgpu::VertexAttribute {
        shader_location: 0,
        offset: 0,
        format: wgpu::VertexFormat::Float32x4,
    }];
    let alpha_attrs = [
        wgpu::VertexAttribute {
            shader_location: 0,
            offset: 0,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            shader_location: 1,
            offset: 0,
            format: wgpu::VertexFormat::Float32x3,
        },
        wgpu::VertexAttribute {
            shader_location: 2,
            offset: 0,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            shader_location: 3,
            offset: 16,
            format: wgpu::VertexFormat::Float32x2,
        },
    ];
    let vb_layout = if alpha_layout {
        wgpu::VertexBufferLayout {
            array_stride: 24,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &alpha_attrs,
        }
    } else {
        wgpu::VertexBufferLayout {
            array_stride: 16,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &plain_attrs,
        }
    };
    let build_pipe = |mirrored: bool| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &vs,
                entry_point: Some(ve),
                compilation_options: Default::default(),
                buffers: &[Some(vb_layout.clone())],
            },
            primitive: stencil_primitive(mirrored),
            depth_stencil: Some(stencil_depth_state()),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &ps,
                entry_point: Some(pe),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    Ok(CompiledPair {
        pipelines: [build_pipe(false), build_pipe(true)],
        layouts,
        rows,
        transport,
    })
}

const HOLE_WGSL: &str = r#"
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@group(0) @binding(0) var scene_depth: texture_depth_2d;

@fragment
fn capture(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(scene_depth, vec2<i32>(p.xy), 0), 0.0, 0.0, 0.0);
}

@group(0) @binding(0) var saved_depth: texture_2d<f32>;
@group(0) @binding(1) var stencil_mask: texture_2d<u32>;

@fragment
fn restore_hole(@builtin(position) p: vec4<f32>) -> @builtin(frag_depth) f32 {
    let c = vec2<i32>(p.xy);
    let s = textureLoad(stencil_mask, c, 0).x;
    if ((s & 4u) == 0u) {
        discard;
    }
    return textureLoad(saved_depth, c, 0).x;
}
"#;

struct HoleTargets {
    extent: [u32; 2],
    depth_view: wgpu::TextureView,
    _mask_tex: wgpu::Texture,
    mask_ds_view: wgpu::TextureView,
    _saved_tex: wgpu::Texture,
    saved_v: wgpu::TextureView,
    capture_pipe: wgpu::RenderPipeline,
    capture_bg: wgpu::BindGroup,
    restore_pipe: wgpu::RenderPipeline,
    restore_bg: wgpu::BindGroup,
}

impl HoleTargets {
    fn new(device: &wgpu::Device, depth_view: &wgpu::TextureView) -> Result<Self> {
        let depth = depth_view.texture();
        let extent = [depth.width(), depth.height()];
        let depth_fmt = depth.format();
        let mask_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("PopcornStencil mask target"),
            size: wgpu::Extent3d {
                width: extent[0],
                height: extent[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: MASK_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let mask_ds_view = mask_tex.create_view(&Default::default());
        let mask_stencil_view = mask_tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("PopcornStencil stencil aspect"),
            aspect: wgpu::TextureAspect::StencilOnly,
            ..Default::default()
        });
        let saved_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("PopcornStencil pre-terrain depth"),
            size: wgpu::Extent3d {
                width: extent[0],
                height: extent[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let saved_v = saved_tex.create_view(&Default::default());
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("PopcornStencil terrain depth hole"),
            source: wgpu::ShaderSource::Wgsl(HOLE_WGSL.into()),
        });
        let cap_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("PopcornStencil capture layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let res_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("PopcornStencil restore layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let cap_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("PopcornStencil capture pl"),
            bind_group_layouts: &[Some(&cap_bgl)],
            immediate_size: 0,
        });
        let res_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("PopcornStencil restore pl"),
            bind_group_layouts: &[Some(&res_bgl)],
            immediate_size: 0,
        });
        let capture_pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("PopcornStencil capture depth"),
            layout: Some(&cap_pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("capture"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R32Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let restore_pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("PopcornStencil restore depth inside mask"),
            layout: Some(&res_pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_fmt,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("restore_hole"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        });
        let capture_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("PopcornStencil capture bg"),
            layout: &cap_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&crate::scene_marks::depth_read_view(depth_view)),
            }],
        });
        let restore_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("PopcornStencil restore bg"),
            layout: &res_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&saved_v),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&mask_stencil_view),
                },
            ],
        });
        Ok(Self {
            extent,
            depth_view: depth_view.clone(),
            _mask_tex: mask_tex,
            mask_ds_view,
            _saved_tex: saved_tex,
            saved_v,
            capture_pipe,
            capture_bg,
            restore_pipe,
            restore_bg,
        })
    }
}

struct CoreGpu {
    plain: CompiledPair,
    alpha: CompiledPair,
    samplers: [wgpu::Sampler; 2], // [0] WRAP, [1] CLAMP
    meshes: BTreeMap<String, MeshPoseSet>,
    textures: BTreeMap<String, wgpu::TextureView>,
}

/// Scene-owned GPU state for `Diablo_Stencil_Mesh.pkma` mask passes.
/// Lazily initialized on the first frame that carries a live stencil mask particle.
#[derive(Default)]
pub struct StencilMeshGpu {
    core: Option<CoreGpu>,
    targets: Option<HoleTargets>,
    failed: bool,
    logged_draws: u64,
}

fn write_mat4(dst: &mut [u8], offset: usize, m: &M4) {
    for (i, v) in m.iter().enumerate() {
        dst[offset + i * 4..offset + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
}

impl StencilMeshGpu {
    pub fn release(&mut self) {
        self.core = None;
        self.targets = None;
    }

    fn ensure_core(&mut self, device: &wgpu::Device, root: &Path) -> Result<&mut CoreGpu> {
        if self.core.is_none() {
            let mut src = ExtractedFolder::new(root.join(".local/extracted"))?;
            let shaders = StencilShaders::prepare(&mut src)?;
            let plain = compile_pair(device, "PopcornStencil plain", &shaders.plain, false)?;
            let alpha = compile_pair(device, "PopcornStencil alpha", &shaders.alpha, true)?;
            let table = crate::map_environment::original_sampler_table(root)?;
            let samplers = [
                device.create_sampler(&crate::map_environment::wgpu_sampler(&table[0])?),
                device.create_sampler(&crate::map_environment::wgpu_sampler(&table[1])?),
            ];
            self.core = Some(CoreGpu {
                plain,
                alpha,
                samplers,
                meshes: BTreeMap::new(),
                textures: BTreeMap::new(),
            });
        }
        Ok(self.core.as_mut().unwrap())
    }

    fn ensure_targets(
        &mut self,
        device: &wgpu::Device,
        depth_view: &wgpu::TextureView,
    ) -> Result<&HoleTargets> {
        let depth = depth_view.texture();
        let extent = [depth.width(), depth.height()];
        let stale = self
            .targets
            .as_ref()
            .is_none_or(|t| t.extent != extent || t.depth_view != *depth_view);
        if stale {
            self.targets = Some(HoleTargets::new(device, depth_view)?);
        }
        Ok(self.targets.as_ref().unwrap())
    }

    /// Encode the `PopcornStencil` pass into the dedicated stencil mask target.
    /// Returns `true` when at least one stencil mesh was drawn and terrain cutout must run.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_mask(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        root: &Path,
        depth_view: &wgpu::TextureView,
        samples: &[StencilSample],
        view: &M4,
        projection: &M4,
        lod_bias: f32,
    ) -> bool {
        if !on() || self.failed || samples.is_empty() {
            return false;
        }
        match self.encode_mask_inner(
            device, queue, encoder, root, depth_view, samples, view, projection, lod_bias,
        ) {
            Ok(drawn) => drawn,
            Err(e) => {
                eprintln!("906 stencil mesh WITHHELD ({e})");
                self.failed = true;
                false
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_mask_inner(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        root: &Path,
        depth_view: &wgpu::TextureView,
        samples: &[StencilSample],
        view: &M4,
        projection: &M4,
        lod_bias: f32,
    ) -> Result<bool> {
        self.ensure_targets(device, depth_view)?;
        self.ensure_core(device, root)?;
        let core = self.core.as_mut().unwrap();
        let mut src = ExtractedFolder::new(root.join(".local/extracted"))?;
        let vp = mat(view, projection);

        // Preload meshes and AlphaThreshold textures referenced by this frame's samples.
        struct PreparedDraw {
            alpha: bool,
            mirrored: bool,
            mesh_key: String,
            variant: usize,
            g0: Option<wgpu::BindGroup>,
            g1: Option<wgpu::BindGroup>,
        }
        let mut draws: Vec<PreparedDraw> = Vec::with_capacity(samples.len());

        for s in samples {
            let is_alpha = s.alpha_threshold.is_some();
            let mesh_key = match &s.anim {
                Some(a) => format!("{}|{}|{}", s.mesh_path, a.skeleton, a.file),
                None if is_alpha => format!("{}|alpha", s.mesh_path),
                None => s.mesh_path.clone(),
            };
            if !core.meshes.contains_key(&mesh_key) {
                let loaded = load_mesh_poses(
                    device,
                    &mut src,
                    &s.mesh_path,
                    s.anim.as_ref(),
                    is_alpha,
                )?;
                core.meshes.insert(mesh_key.clone(), loaded);
            }
            let pose_set = &core.meshes[&mesh_key];
            if pose_set.parts.is_empty() {
                continue;
            }
            let variant = match (s.anim.as_ref(), s.clip_time, pose_set.duration) {
                (Some(a), Some(t), Some(d)) => a.variant_at(t, d),
                _ => 0,
            };

            if let Some(ap) = &s.alpha_threshold {
                let alpha_sample = s.alpha.unwrap_or(AlphaSample {
                    mask_uv: [1.0, 1.0, 0.0, 0.0],
                    cursor: [0.0, 0.0],
                });
                let mask_view =
                    upload_texture(device, queue, &mut src, &mut core.textures, &ap.mask_path)?;
                let remap_view =
                    upload_texture(device, queue, &mut src, &mut core.textures, &ap.remap_path)?;

                let mut cb3 = [0u8; 512];
                write_mat4(&mut cb3, 80, &s.effect_world);
                write_mat4(&mut cb3, 208, &vp);
                let cb3_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("stencil alpha cb3"),
                    contents: &cb3,
                    usage: wgpu::BufferUsages::UNIFORM,
                });

                let mut cb4_words = [0u32; 128];
                cb4_words[9] = u32::from(ap.invert); // cb4[2].y
                cb4_words[25] = ap.mip_bias.to_bits(); // cb4[6].y
                cb4_words[61] = ALPHA_UV_OFFSET_FLOAT4; // cb4[15].y
                cb4_words[62] = ALPHA_CURSOR_OFFSET_BYTES as u32; // cb4[15].z
                cb4_words[70] = 0; // cb4[17].z (local matrix array offset)
                let cb4_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("stencil alpha cb4"),
                    contents: bytemuck::cast_slice(&cb4_words),
                    usage: wgpu::BufferUsages::UNIFORM,
                });

                let mut cb10 = [0u8; 1024];
                cb10[212..216].copy_from_slice(&lod_bias.to_le_bytes()); // cb10[13].y
                let cb10_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("stencil alpha cb10"),
                    contents: &cb10,
                    usage: wgpu::BufferUsages::UNIFORM,
                });

                let mut stream = vec![0u8; ALPHA_STREAM_BYTES];
                write_mat4(&mut stream, 0, &s.local);
                let uv_off = (ALPHA_UV_OFFSET_FLOAT4 as usize) * 16;
                for (i, v) in alpha_sample.mask_uv.iter().enumerate() {
                    stream[uv_off + i * 4..uv_off + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
                }
                for (i, v) in alpha_sample.cursor.iter().enumerate() {
                    stream[ALPHA_CURSOR_OFFSET_BYTES + i * 4..ALPHA_CURSOR_OFFSET_BYTES + i * 4 + 4]
                        .copy_from_slice(&v.to_le_bytes());
                }
                let t4_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("stencil alpha stream t4"),
                    contents: &stream,
                    usage: wgpu::BufferUsages::STORAGE,
                });

                let g0 = core.alpha.layouts[0].as_ref().map(|bgl| {
                    let mut entries = Vec::new();
                    for r in &core.alpha.rows[0] {
                        let resource = match (r.class, r.register) {
                            (R::ConstantBuffer, 3) => cb3_buf.as_entire_binding(),
                            (R::ConstantBuffer, 4) => cb4_buf.as_entire_binding(),
                            (R::ShaderResource, 4) => t4_buf.as_entire_binding(),
                            _ => continue,
                        };
                        entries.push(wgpu::BindGroupEntry {
                            binding: r.binding,
                            resource,
                        });
                    }
                    if let Some(tb) = &core.alpha.transport {
                        entries.push(wgpu::BindGroupEntry {
                            binding: 127,
                            resource: tb.as_entire_binding(),
                        });
                    }
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("stencil alpha vs bg"),
                        layout: bgl,
                        entries: &entries,
                    })
                });
                let g1 = core.alpha.layouts[1].as_ref().map(|bgl| {
                    let mut entries = Vec::new();
                    let s8 = &core.samplers[if ap.mask_wrap { 0 } else { 1 }];
                    let s9 = &core.samplers[if ap.remap_wrap { 0 } else { 1 }];
                    for r in &core.alpha.rows[1] {
                        let resource = match (r.class, r.register) {
                            (R::ConstantBuffer, 4) => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &cb4_buf,
                                offset: 0,
                                size: NonZeroU64::new(256),
                            }),
                            (R::ConstantBuffer, 10) => cb10_buf.as_entire_binding(),
                            (R::ShaderResource, 10) => wgpu::BindingResource::TextureView(&mask_view),
                            (R::ShaderResource, 11) => wgpu::BindingResource::TextureView(&remap_view),
                            (R::Sampler, 8) => wgpu::BindingResource::Sampler(s8),
                            (R::Sampler, 9) => wgpu::BindingResource::Sampler(s9),
                            _ => continue,
                        };
                        entries.push(wgpu::BindGroupEntry {
                            binding: r.binding,
                            resource,
                        });
                    }
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("stencil alpha ps bg"),
                        layout: bgl,
                        entries: &entries,
                    })
                });
                draws.push(PreparedDraw {
                    alpha: true,
                    mirrored: s.mirrored,
                    mesh_key,
                    variant,
                    g0,
                    g1,
                });
            } else {
                let mut cb3 = [0u8; 512];
                write_mat4(&mut cb3, 80, &s.world);
                write_mat4(&mut cb3, 208, &vp);
                let cb3_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("stencil plain cb3"),
                    contents: &cb3,
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let g0 = core.plain.layouts[0].as_ref().map(|bgl| {
                    let mut entries = Vec::new();
                    for r in &core.plain.rows[0] {
                        if matches!((r.class, r.register), (R::ConstantBuffer, 3)) {
                            entries.push(wgpu::BindGroupEntry {
                                binding: r.binding,
                                resource: cb3_buf.as_entire_binding(),
                            });
                        }
                    }
                    if let Some(tb) = &core.plain.transport {
                        entries.push(wgpu::BindGroupEntry {
                            binding: 127,
                            resource: tb.as_entire_binding(),
                        });
                    }
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("stencil plain vs bg"),
                        layout: bgl,
                        entries: &entries,
                    })
                });
                draws.push(PreparedDraw {
                    alpha: false,
                    mirrored: s.mirrored,
                    mesh_key,
                    variant,
                    g0,
                    g1: None,
                });
            }
        }

        if draws.is_empty() {
            return Ok(false);
        }

        let targets = self.targets.as_ref().unwrap();
        let core = self.core.as_ref().unwrap();
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("PopcornStencil mask pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.mask_ds_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Store,
                    }),
                }),
                ..Default::default()
            });
            pass.set_stencil_reference(STENCIL_REF);
            for d in &draws {
                let pair = if d.alpha { &core.alpha } else { &core.plain };
                pass.set_pipeline(&pair.pipelines[usize::from(d.mirrored)]);
                if let Some(g0) = &d.g0 {
                    pass.set_bind_group(0, g0, &[]);
                }
                if let Some(g1) = &d.g1 {
                    pass.set_bind_group(1, g1, &[]);
                }
                let pose_set = &core.meshes[&d.mesh_key];
                for part in &pose_set.parts {
                    let v = d.variant.min(part.variants.len() - 1);
                    pass.set_vertex_buffer(0, part.variants[v].slice(..));
                    pass.set_index_buffer(part.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..part.index_count, 0, 0..1);
                }
            }
        }
        self.logged_draws += draws.len() as u64;
        if log_on() {
            println!(
                "906 stencil mesh: drew {} stencil mask(s) (total {})",
                draws.len(),
                self.logged_draws
            );
            if self.logged_draws <= 5 {
                for s in samples {
                    println!(
                        "906 stencil sample {}: L{}/R{} alpha={:?} clip_t={:?} pos=[{:.2},{:.2},{:.2}]",
                        s.program_key, s.layer, s.renderer, s.alpha, s.clip_time, s.world[12], s.world[13], s.world[14]
                    );
                }
            }
        }
        Ok(true)
    }

    /// Capture the pre-terrain scene depth immediately before the terrain depth prepass.
    pub fn capture_pre_terrain_depth(
        &self,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("PopcornStencil capture pre-terrain depth"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.saved_v,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&targets.capture_pipe);
        pass.set_bind_group(0, &targets.capture_bg, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Restore pre-terrain depth everywhere `(stencil & 4) != 0` immediately after terrain depth.
    /// Inside the mask, terrain depth is removed so subterranean meshes pass depth and the
    /// subsequent depth-EQUAL terrain colour pass skips the masked pixels.
    pub fn apply_terrain_hole(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        depth_view: &wgpu::TextureView,
    ) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("PopcornStencil apply terrain depth hole"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: crate::scene_marks::stencil_keep(depth_view),
            }),
            ..Default::default()
        });
        pass.set_pipeline(&targets.restore_pipe);
        pass.set_bind_group(0, &targets.restore_bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The eight installed programs with `Diablo_Stencil_Mesh.pkma` renderers and their renderer counts.
    const INSTALLED_STENCIL_PROGRAMS: [(&str, usize); 8] = [
        ("data/hd/vfx/particles/character/enemy/nihlathakboss/vfx_nihlathakboss_death_eruption_crack.particles", 1),
        ("data/hd/vfx/particles/character/enemy/sandmaggot1/vfx_sandmaggot_skill1.particles", 1),
        ("data/hd/vfx/particles/missiles/expansion_eruption_crack/vfx_expansion_eruption_crack.particles", 4),
        ("data/hd/vfx/particles/missiles/expansion_ice_cave_eruption/ice_cave_eruption.particles", 1),
        ("data/hd/vfx/particles/missiles/korlic_coldfissure/vfx_korlic_coldfissure.particles", 4),
        ("data/hd/vfx/particles/objects/env_organic/anya_yet_again/fx_anya_yet_again_ice_cracks.particles", 1),
        ("data/hd/vfx/particles/objects/vfx_only/fissure/vfx_fissure_lava.particles", 1),
        ("data/hd/vfx/particles/overlays/warlock/apocalypse/vfx_chaos_apocalypse.particles", 4),
    ];

    struct Installed(&'static d2r_assets::gamefiles::GameFiles);
    impl AssetSource for Installed {
        fn read(&mut self, original_path: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
            Ok(d2r_assets::source::AssetBytes::new(
                original_path,
                self.0.read(original_path)?,
            ))
        }
    }

    #[test]
    fn stencil_pipeline_state_and_switch_rules() {
        assert!(on_from(None));
        assert!(on_from(Some("1")));
        assert!(!on_from(Some("0")));
        assert!(!on_from(Some(" off ")));

        let ds = stencil_depth_state();
        assert_eq!(ds.format, MASK_FORMAT);
        assert_eq!(ds.depth_write_enabled, Some(false));
        assert_eq!(ds.depth_compare, Some(wgpu::CompareFunction::Always));
        assert_eq!(ds.stencil.read_mask, 0x00);
        assert_eq!(ds.stencil.write_mask, 0x04);
        assert_eq!(ds.stencil.front.compare, wgpu::CompareFunction::Always);
        assert_eq!(ds.stencil.front.pass_op, wgpu::StencilOperation::Replace);
        assert_eq!(STENCIL_REF, 4);

        let normal = stencil_primitive(false);
        assert_eq!(normal.front_face, wgpu::FrontFace::Ccw);
        assert_eq!(normal.cull_mode, Some(wgpu::Face::Back));
        let mirrored = stencil_primitive(true);
        assert_eq!(mirrored.front_face, wgpu::FrontFace::Ccw);
        assert_eq!(mirrored.cull_mode, Some(wgpu::Face::Front));

        assert_eq!(sample_policy_index(0), 1); // default CLAMP
        assert_eq!(sample_policy_index(1), 0); // WRAP
        assert_eq!(sample_policy_index(0x101), 0); // low byte 1 -> WRAP
        assert_eq!(sample_policy_index(2), 1); // CLAMP
    }

    #[test]
    fn anim_clip_time_respects_loop_count() {
        let once = StencilAnim {
            skeleton: String::new(),
            file: String::new(),
            speed: 1.6,
            loops: 1,
            duration: Some(2.0),
        };
        assert!((once.clip_time(0.5, 2.0) - 0.8).abs() < 1e-5);
        assert!((once.clip_time(5.0, 2.0) - 2.0).abs() < 1e-5);
        assert_eq!(once.variant_at(2.0, 2.0), StencilAnim::variant_count(2.0) - 1);

        let loop_forever = StencilAnim { loops: 0, speed: 1.0, ..once };
        assert!((loop_forever.clip_time(2.5, 2.0) - 0.5).abs() < 1e-5);
    }

    /// Every installed program naming `Diablo_Stencil_Mesh.pkma` binds cleanly with zero refusals,
    /// its models, animations and textures exist in installed game files, and the CPU simulation
    /// produces valid finite stencil samples.
    #[test]
    #[ignore = "reads every installed particle program and stencil assets from D2R_GAME_FILES"]
    fn installed_stencil_mesh_programs_resolve_and_bind() {
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        let game = d2r_assets::gamefiles::require();
        let mut paths: Vec<String> = game
            .paths()
            .filter(|p| p.starts_with("data/hd/vfx/particles/") && p.ends_with(".particles"))
            .map(str::to_owned)
            .collect();
        paths.sort();

        let read = |rel: &str| game.read(rel).ok();
        let exists = |rel: &str| game.read(rel).is_ok();

        let mut found = Vec::new();
        let mut total_renderers = 0usize;
        for f in &paths {
            let bytes = game.read(f).unwrap();
            if !bytes
                .windows(b"Diablo_Stencil_Mesh".len())
                .any(|w| w.eq_ignore_ascii_case(b"Diablo_Stencil_Mesh"))
            {
                continue;
            }
            let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
            let plans = capture::plan(&program).unwrap();
            let bound = StencilProgram::bind(f, &program, &plans, &read, &exists)
                .unwrap_or_else(|e| panic!("{f} REFUSED: {e}"))
                .unwrap_or_else(|| panic!("{f}: expected bound stencil renderers"));

            for r in &bound.renderers {
                // Verify model reads cleanly with non-empty geometry.
                let mb = game.read(&r.mesh_path).unwrap();
                let parsed = model::read_model(&mut Reader::new(&mb).unwrap()).unwrap();
                assert!(!parsed.meshes.is_empty(), "{f} {}", r.mesh_path);
                if let Some(a) = &r.anim {
                    let sb = game.read(&a.skeleton).unwrap();
                    let skel = skeleton::read_skeleton(&mut Reader::new(&sb).unwrap()).unwrap();
                    for m in &parsed.meshes {
                        if m.skinned {
                            actor::bone_palette(m, &skel).unwrap();
                        }
                    }
                    assert!(a.duration.is_some_and(|d| d > 0.0), "{f} anim duration");
                }
                if let Some(ap) = &r.alpha_threshold {
                    for tp in [&ap.mask_path, &ap.remap_path] {
                        let tb = game.read(tp).unwrap();
                        let tex = d2r_assets::texture::read_texture(&tb).unwrap();
                        tex.source_view_format().unwrap();
                    }
                }
            }

            // Simulate on CPU to confirm the PVM inputs read without error.
            let cfg = InstanceConfig {
                seed: SeedPolicy::Reference,
                slot_rule: SlotRule::ReferenceAddsSlot,
                allow_reference_stubs: true,
                ..Default::default()
            };
            let mut inst = EffectInstance::new(program.clone(), cfg).unwrap();
            let mut samples = Vec::new();
            let mut max_live = 0usize;
            let mut first_alpha: Option<AlphaSample> = None;
            for _ in 0..120 {
                inst.tick_frame(1.0 / 60.0).unwrap();
                samples.clear();
                bound.sample(&inst, super::super::ident(), &mut samples);
                if first_alpha.is_none() {
                    first_alpha = samples.iter().find_map(|s| s.alpha);
                }
                max_live = max_live.max(samples.len());
            }
            let std_bodies = crate::map_particles::standard_body::Bodies::find(
                &program,
                |_, _| false,
                exists,
            );
            let std_summary = match std_bodies {
                Ok(Some(b)) => format!("{} standard_body", b.bodies.len()),
                Ok(None) => "0 standard_body".to_string(),
                Err(e) => format!("standard_body err({e})"),
            };
            println!(
                "STENCIL BOUND {f}: {} renderers, max_live={max_live} over 120 frames, {std_summary}, alpha={first_alpha:?}",
                bound.renderers.len()
            );
            total_renderers += bound.renderers.len();
            found.push((f.clone(), bound.renderers.len()));
        }

        let expected: Vec<(String, usize)> = INSTALLED_STENCIL_PROGRAMS
            .iter()
            .map(|(p, n)| ((*p).to_owned(), *n))
            .collect();
        assert_eq!(found, expected, "all 8 installed stencil programs accounted for");
        assert_eq!(total_renderers, 17);
    }

    /// Both original `vs_popcorn_stencil_v` / `ps_popcorn_stencil_p` shader pairs translate and
    /// validate through `dxbc-shader-translator` without modifying translator sources.
    #[test]
    #[ignore = "reads installed shader bundles and invokes dxbc-shader-translator"]
    fn installed_stencil_mesh_shaders_translate_cleanly() {
        let game = d2r_assets::gamefiles::require();
        let mut src = Installed(game);
        let shaders = StencilShaders::prepare(&mut src).unwrap();
        assert_eq!(shaders.plain.vertex.identity().source.dxbc_sha256, PLAIN_VS_SHA);
        assert_eq!(shaders.plain.fragment.identity().source.dxbc_sha256, PLAIN_PS_SHA);
        assert_eq!(shaders.alpha.vertex.identity().source.dxbc_sha256, ALPHA_VS_SHA);
        assert_eq!(shaders.alpha.fragment.identity().source.dxbc_sha256, ALPHA_PS_SHA);
        println!(
            "STENCIL SHADERS OK: plain=({}/{}) alpha=({}/{})",
            &PLAIN_VS_SHA[..8],
            &PLAIN_PS_SHA[..8],
            &ALPHA_VS_SHA[..8],
            &ALPHA_PS_SHA[..8],
        );
    }

    /// All 8 installed stencil-mask programs' companion `Diablo_Standard_Mesh` layers: every crack
    /// program carrying `Diablo_Standard_Mesh` renderers routes through `standard_body`, binds its
    /// exact companion count with zero refusals, and resolves every animated clip cleanly; programs
    /// without `Diablo_Standard_Mesh` renderers stay unrouted.
    #[test]
    fn installed_stencil_programs_companion_standard_bodies_route_and_bind() {
        use crate::map_particles::standard_body;
        let game = d2r_assets::gamefiles::require();
        let expected: [(&str, usize); 8] = [
            ("data/hd/vfx/particles/character/enemy/nihlathakboss/vfx_nihlathakboss_death_eruption_crack.particles", 5),
            ("data/hd/vfx/particles/character/enemy/sandmaggot1/vfx_sandmaggot_skill1.particles", 0),
            ("data/hd/vfx/particles/missiles/expansion_eruption_crack/vfx_expansion_eruption_crack.particles", 7),
            ("data/hd/vfx/particles/missiles/expansion_ice_cave_eruption/ice_cave_eruption.particles", 1),
            ("data/hd/vfx/particles/missiles/korlic_coldfissure/vfx_korlic_coldfissure.particles", 7),
            ("data/hd/vfx/particles/objects/env_organic/anya_yet_again/fx_anya_yet_again_ice_cracks.particles", 1),
            ("data/hd/vfx/particles/objects/vfx_only/fissure/vfx_fissure_lava.particles", 0),
            ("data/hd/vfx/particles/overlays/warlock/apocalypse/vfx_chaos_apocalypse.particles", 4),
        ];
        assert_eq!(expected.len(), INSTALLED_STENCIL_PROGRAMS.len());
        let read = |p: &str| game.read(p).ok();
        let exists = |p: &str| game.read(p).is_ok();
        for ((program_path, want_bodies), (listed_path, _)) in expected.iter().zip(&INSTALLED_STENCIL_PROGRAMS) {
            assert_eq!(program_path, listed_path);
            let program = Arc::new(EffectProgram::bind(&game.read(program_path).unwrap()).unwrap());
            let found = standard_body::Bodies::find(&program, |_, _| false, exists)
                .unwrap_or_else(|e| panic!("{program_path}: companion Standard body refused: {e}"));
            let routed = standard_body::routed(program_path);
            if *want_bodies == 0 {
                assert!(!routed, "{program_path} has no Diablo_Standard_Mesh layer and must not be routed");
                assert!(found.is_none(), "{program_path} unexpectedly found Standard bodies");
                println!("STENCIL COMPANION {program_path}: 0 standard_body (unrouted)");
            } else {
                assert!(routed, "{program_path} must be routed through standard_body");
                let mut bodies = found.unwrap_or_else(|| panic!("{program_path}: missing expected Standard bodies"));
                assert_eq!(bodies.bodies.len(), *want_bodies, "{program_path}: companion Standard body count");
                let warnings = bodies.animate(read);
                assert!(warnings.is_empty(), "{program_path}: clip warnings {warnings:?}");
                println!(
                    "STENCIL COMPANION {program_path}: {} standard_body bound and routed (0 refusals)",
                    bodies.bodies.len()
                );
            }
        }
    }
}
