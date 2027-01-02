//! perf item 3c: the monsters' Standard body groups skinned on the GPU by the ORIGINAL
//! skinned vertex program (`vs_models_v` key 4, DXBC 62ab1cfb), not on the CPU.
//!
//! Before 3c every monster unit was skinned on the CPU every frame (`skin_mesh`, re-encoded to
//! raw20) and drawn with the static `vs_models_v` key 0 (86f4e86f). That is the labelled
//! substitution "VS static vs_models_v key 0 on CPU-skinned vertices instead of skinned key 4" of
//! map_actor. SOURCE: the original draws actors with key 4, the unchanged raw28 rows of the mesh
//! plus a per-draw bone palette in b2 (24576 bytes). Evidence: wiki "Model part admission",
//! "Bank45 template and IBL globals" (key 4 reads b0 b3 b10 + the b2 palette),
//! docs/rust/SHADERS.md (ActorVertex4 b0 / b2 24576 / b3). The map host already draws the player's
//! hair and skin groups this way (`map_hair`, `map_skin`: ActorVertex4 + `palette_bytes`).
//!
//! What this module changes, and nothing else:
//! - VS: the ActorVertex4 stage exactly as prepared for the player hair (`map_hair::prepare_pair`,
//!   ActorVertex4 + HairOpaque6, the hair caller contract: CB0, CB2 palette, CB3, draw word);
//! - vertex input: the kind's unchanged raw28 rows and indices, uploaded once per kind and shared by
//!   every unit (one copy per model);
//! - per unit and mesh: one palette buffer (CB2) and one group 0. The used rows of the palette are
//!   rewritten when the pose changes, in the `palette_bytes` layout (entry j at j * 48, previous pose
//!   at entry 256 + j);
//! - the PS module, its group-1 layout and every group-1 binding are the qualified Standard PS
//!   (`ps_models_p` 7a396f77) of the raw20 path, unchanged (`bind_draws`, same pass state,
//!   same targets).
//!
//! Labelled host policies (HYPOTHESIS, not presented as native):
//! - previous pose = current pose (the Standard PS writes no velocity; the key-4 VS's previous
//!   position output, if any, is not read by it);
//! - palette rows beyond the mesh palette stay zero (the original fill of unused entries is UNRESOLVED;
//!   the key-4 VS indexes only entries of the mesh palette, the raw joints).
//!
//! `D2R_GPUSKIN=0` turns it off (the CPU skin + raw20 path as before). A failure to prepare or
//! create the pipeline turns it off for the session with one console line.
//!
//! Status: CPU tests only (no GPU result, no human approval).
use super::{bad, ActorGpu, ActorGroup, ActorSet, BoundDraws, BANK_BYTES};
use crate::map_standard::{BindingKind, Reflected, StandardPipeline, StandardStage};
use crate::map_terrain::BankRing;
use crate::palette_ahead::{Packed, Plan, Set};
use crate::palette_pack::BufferPlan;
use crate::{need, Result};
use serde_json::{json, Value};
use std::sync::{Arc, OnceLock};

/// True unless `D2R_GPUSKIN=0`.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_GPUSKIN").map_or(true, |v| v.trim() != "0"))
}

/// One output or input of a stage interface: (location or builtin name, naga type text,
/// interpolation text).
pub type Io = (String, String, String);

fn io_of(module: &naga::Module, b: &Option<naga::Binding>, ty: naga::Handle<naga::Type>, out: &mut Vec<Io>) {
    match b {
        Some(naga::Binding::Location { location, interpolation, sampling, .. }) => {
            out.push((format!("location {location}"), format!("{:?}", module.types[ty].inner), format!("{interpolation:?}/{sampling:?}")))
        }
        Some(naga::Binding::BuiltIn(bi)) => out.push((format!("builtin {bi:?}"), format!("{:?}", module.types[ty].inner), String::new())),
        None => {
            if let naga::TypeInner::Struct { members, .. } = &module.types[ty].inner {
                for m in members {
                    io_of(module, &m.binding, m.ty, out);
                }
            }
        }
    }
}
/// The stage's entry-point outputs (vertex) or inputs (fragment), sorted.
pub fn interface(s: &StandardStage, outputs: bool) -> Vec<Io> {
    let ep = &s.module.entry_points[0];
    let mut v = vec![];
    if outputs {
        if let Some(r) = &ep.function.result {
            io_of(&s.module, &r.binding, r.ty, &mut v);
        }
    } else {
        for a in &ep.function.arguments {
            io_of(&s.module, &a.binding, a.ty, &mut v);
        }
    }
    v.sort();
    v
}

/// The key-4 stage as reflected SPIR-V (the hair pair's vertex stage).
#[cfg(feature = "map-shadow")]
pub fn key4_stage(shaders: &crate::map_hair::HairShaders, limits: &wgpu::Limits) -> Result<StandardStage> {
    use d2r_shader::actor::ActorShader as A;
    use d2r_shader_iridia::shader_payload::ShaderPayload;
    let contracts = crate::map_hair::hair_contracts()?;
    let target = crate::map_hair::ActorHairPrograms::target(limits);
    let pair = crate::map_hair::prepare_pair(shaders, &contracts, &target, (A::ActorVertex4, A::HairOpaque6)).map_err(|e| bad(format!("gpuskin ActorVertex4: {e}")))?;
    let w: Vec<u8> = match pair.vertex.payload() {
        ShaderPayload::ControlledSpirv { words, .. } => words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        other => return Err(bad(format!("gpuskin: controlled SPIR-V expected, got {}", other.kind()))),
    };
    crate::map_standard::reflect_stage(&w, &d2r_shader_iridia::sha256(&w), w.len() as u64, naga::ShaderStage::Vertex)
}

/// The key-4 Standard pipeline (one per session): ActorVertex4 + the unchanged Standard PS module.
pub struct SkinPipeline {
    pipeline: wgpu::RenderPipeline,
    cutout: Option<wgpu::RenderPipeline>,
    layout0: wgpu::BindGroupLayout,
    vertex_bindings: Vec<Reflected>,
    vs_module: wgpu::ShaderModule,
    vs_entry: String,
    pub receipt: Value,
}
/// raw28 attribute formats in [`crate::map_hair::RAW28`] order (as `map_skin`): Position snorm16x4,
/// weights unorm8x4, joints uint8x4, Normal / Tangent snorm8x4, TextureCoordinates0 half2.
const RAW28_FORMATS: [wgpu::VertexFormat; 6] = [
    wgpu::VertexFormat::Snorm16x4,
    wgpu::VertexFormat::Unorm8x4,
    wgpu::VertexFormat::Uint8x4,
    wgpu::VertexFormat::Snorm8x4,
    wgpu::VertexFormat::Snorm8x4,
    wgpu::VertexFormat::Float16x2,
];
impl SkinPipeline {
    /// Creates a key-4 render pipeline reusing an existing `layout0` and compiled `vs_models_v`
    /// key-4 shader module so per-mesh bone-palette bind groups from the standard key-4 pipeline
    /// bind directly without extra group-0 copies or vertex-stage recompilation.
    pub(crate) fn new_pipeline_with_layout0_module(
        device: &wgpu::Device,
        layout0: &wgpu::BindGroupLayout,
        layout1: &wgpu::BindGroupLayout,
        ps: &(wgpu::ShaderModule, String),
        vs: (&wgpu::ShaderModule, &str),
        label: &str,
    ) -> Result<wgpu::RenderPipeline> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(layout0), Some(layout1)],
            immediate_size: 0,
        });
        let attrs: Vec<wgpu::VertexAttribute> = crate::map_hair::RAW28
            .iter()
            .zip(RAW28_FORMATS)
            .enumerate()
            .map(|(i, ((off, ..), format))| wgpu::VertexAttribute { format, offset: *off as u64, shader_location: i as u32 })
            .collect();
        let targets = crate::formats::opaque_formats()
            .map(|format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL }));
        let (ps, ps_entry) = ps;
        let (vs_module, vs_entry) = vs;
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: vs_module,
                entry_point: Some(vs_entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 28, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
            },
            primitive: crate::map_standard::standard_primitive(false),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::scene_marks::scene_depth_format(device),
                depth_write_enabled: Some(true),
                depth_compare: Some(crate::map_terrain::HOST_DEPTH.compare()),
                stencil: crate::scene_marks::marks_units(crate::scene_marks::scene_depth_format(device)),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: ps, entry_point: Some(ps_entry), compilation_options: Default::default(), targets: &targets }),
            multiview_mask: None,
            cache: None,
        });
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("gpuskin pipeline validation: {e}")));
        }
        Ok(pipeline)
    }

    /// Creates a key-4 render pipeline reusing an existing `layout0` (so per-mesh bone-palette
    /// bind groups built for the standard key-4 pipeline bind directly without extra group-0 copies).
    #[allow(dead_code)]
    pub(crate) fn new_pipeline_with_layout0(
        device: &wgpu::Device,
        layout0: &wgpu::BindGroupLayout,
        layout1: &wgpu::BindGroupLayout,
        ps: &(wgpu::ShaderModule, String),
        vs4: &StandardStage,
        label: &str,
    ) -> Result<wgpu::RenderPipeline> {
        let vs = crate::shader_checks::game_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("original vs_models_v key 4 (ActorVertex4)"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(vs4.module.clone())),
            },
        );
        Self::new_pipeline_with_layout0_module(device, layout0, layout1, ps, (&vs, &vs4.entry), label)
    }

    /// `layout1` and `ps` are the Standard pipeline's group-1 layout and PS module + entry
    /// ([`StandardPipeline::actor_layouts`], `ps`), cloned so the pipeline can be made on a worker.
    pub fn new(device: &wgpu::Device, layout1: &wgpu::BindGroupLayout, ps: &(wgpu::ShaderModule, String), ps_ir: &naga::Module, vs4: &StandardStage) -> Result<Self> {
        let t0 = std::time::Instant::now();
        // The hair caller contract of ActorVertex4: CB0 / CB3 1536-byte roots, CB2 the 24576-byte palette, the draw word.
        for r in &vs4.bindings {
            let ok = r.group == 0
                && match (r.binding, &r.kind) {
                    (0 | 3, BindingKind::Uniform { size }) => *size <= 1536,
                    (2, BindingKind::Uniform { size }) => *size <= crate::map_hair::PALETTE_BYTES as u64,
                    (127, BindingKind::Uniform { .. }) => true,
                    _ => false,
                };
            need(ok, &format!("gpuskin: key-4 VS binding {r:?} outside the ActorVertex4 caller (CB0, CB2, CB3, draw word)"))?;
        }
        need(vs4.bindings.iter().any(|r| r.binding == 2), "gpuskin: key-4 VS reads the CB2 palette")?;
        let e0: Vec<_> = vs4.bindings.iter().map(|r| crate::map_standard::layout_entry(r, wgpu::ShaderStages::VERTEX)).collect();
        let layout0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("key-4 actor group 0 (roots 0/3, palette, draw word)"), entries: &e0 });
        let vs_module = crate::shader_checks::game_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("original vs_models_v key 4 (ActorVertex4)"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(vs4.module.clone())),
            },
        );
        let pipeline = Self::new_pipeline_with_layout0_module(
            device,
            &layout0,
            layout1,
            ps,
            (&vs_module, &vs4.entry),
            "actor key 4 (original vs_models_v-4 + qualified Standard ps_models_p)",
        )?;
        let cutout = match crate::standard_cutout::cutout_fragment(ps_ir) {
            Ok(cut_ir) => {
                let cut_ps = crate::shader_checks::game_module(
                    device,
                    wgpu::ShaderModuleDescriptor {
                        label: Some("actor key 4 cutout ps_models_p"),
                        source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(cut_ir)),
                    },
                );
                match Self::new_pipeline_with_layout0_module(
                    device,
                    &layout0,
                    layout1,
                    &(cut_ps, ps.1.clone()),
                    (&vs_module, &vs4.entry),
                    "actor key 4 cutout (vs_models_v-4 + cutout ps_models_p)",
                ) {
                    Ok(p) => Some(p),
                    Err(e) => {
                        eprintln!("gpuskin cutout pipeline withheld: {e}");
                        None
                    }
                }
            }
            Err(e) => {
                eprintln!("gpuskin cutout shader withheld: {e}");
                None
            }
        };
        let receipt = json!({
            "vs": "original vs_models_v key 4 (ActorVertex4, the player hair's prepared stage)", "vs_payload_sha256": vs4.payload_sha256,
            "ps": "qualified Standard ps_models_p of the raw20 actor path (module unchanged)",
            "vertex_input": "unchanged raw28 rows, one copy per kind", "palette": "CB2 per unit and mesh, palette_bytes layout, used rows only",
            "policies": ["previous pose = current pose (no velocity output read)", "palette rows outside the mesh palette stay zero (UNRESOLVED)"],
            "create_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Self { pipeline, cutout, layout0, vertex_bindings: vs4.bindings.clone(), vs_module, vs_entry: vs4.entry.clone(), receipt })
    }
}

// The session pipeline belongs to one device. A world close
// ([`release`], `WorldScene::close`) forgets it, and the reopened world's device makes its own (a new
// wgpu instance's device compares equal to the closed one, so a kept pipeline would bind across devices).
static PIPELINE: std::sync::Mutex<Option<std::result::Result<Arc<SkinPipeline>, String>>> = std::sync::Mutex::new(None);
/// Cached key-4 primary alpha-threshold pipeline (`vs_models_v-4` + `ps_models_p` `ALPHA_THRESHOLD=1`),
/// sharing `PIPELINE`'s group-0 layout so per-mesh bone-palette bind groups bind directly.
#[cfg(all(feature = "map-shadow", feature = "iridia-adapter"))]
static ALPHA_THRESHOLD_PIPELINE: std::sync::Mutex<Option<(u64, crate::standard_translate::StandardVariant, Arc<StandardPipeline>, Arc<wgpu::RenderPipeline>)>> =
    std::sync::Mutex::new(None);
/// Cached key-4 variant pipelines (`vs_models_v-4` + variant `ps_models_p` such as key 8 or 104),
/// keyed by `(device life, variant StandardPipeline::pipeline)`, sharing `PIPELINE`'s group-0 layout
/// so bone-palette bind groups from a primary key-4 `ActorGpu` bind directly.
#[cfg(feature = "map-shadow")]
static VARIANT_PIPELINES: std::sync::Mutex<Vec<(u64, wgpu::RenderPipeline, wgpu::RenderPipeline)>> =
    std::sync::Mutex::new(Vec::new());
/// Set once the worker of [`start_ahead`] is spawned (per device life).
static AHEAD: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
/// Device lives ended by [`release`]: a pipeline made for an earlier life is not kept.
static LIFE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn made() -> Option<std::result::Result<Arc<SkinPipeline>, String>> {
    PIPELINE.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

fn ahead() -> bool {
    AHEAD.lock().unwrap_or_else(|p| p.into_inner()).is_some()
}

/// The world's device is gone; the next device makes its own pipeline.
pub fn release() {
    LIFE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    *PIPELINE.lock().unwrap_or_else(|p| p.into_inner()) = None;
    *AHEAD.lock().unwrap_or_else(|p| p.into_inner()) = None;
    #[cfg(all(feature = "map-shadow", feature = "iridia-adapter"))]
    {
        *ALPHA_THRESHOLD_PIPELINE.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
    #[cfg(feature = "map-shadow")]
    {
        VARIANT_PIPELINES.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }
}

/// Pairs the session key-4 vertex shader (`vs_models_v` key 4) with a variant `StandardPipeline`
/// fragment shader (such as `ps_models_p` key 8 for monster status tints or key 104 for hero/hireling
/// tints), reusing `SkinPipeline::layout0` so primary bone-palette bind groups bind directly.
/// Cached per `(device life, variant.pipeline)`.
#[cfg(feature = "map-shadow")]
pub fn variant_pipeline(
    device: &wgpu::Device,
    variant: &StandardPipeline,
    label: &str,
) -> Result<wgpu::RenderPipeline> {
    let life = LIFE.load(std::sync::atomic::Ordering::SeqCst);
    {
        let cache = VARIANT_PIPELINES.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((_, _, rp)) = cache.iter().find(|(l, k, _)| *l == life && *k == variant.pipeline) {
            return Ok(rp.clone());
        }
    }
    let pipe = made()
        .ok_or_else(|| bad("gpuskin variant: session key-4 pipeline absent"))?
        .map_err(bad)?;
    let rp = SkinPipeline::new_pipeline_with_layout0_module(
        device,
        &pipe.layout0,
        &variant.actor_layouts().0[1],
        &variant.ps,
        (&pipe.vs_module, &pipe.vs_entry),
        label,
    )?;
    if LIFE.load(std::sync::atomic::Ordering::SeqCst) == life {
        let mut cache = VARIANT_PIPELINES.lock().unwrap_or_else(|p| p.into_inner());
        cache.retain(|(l, _, _)| *l == life);
        if !cache.iter().any(|(_, k, _)| *k == variant.pipeline) {
            cache.push((life, variant.pipeline.clone(), rp.clone()));
        }
    }
    Ok(rp)
}

#[cfg(all(feature = "map-shadow", feature = "iridia-adapter"))]
fn cached_alpha_threshold(life: u64, variant: crate::standard_translate::StandardVariant) -> Option<(Arc<StandardPipeline>, Arc<wgpu::RenderPipeline>)> {
    let guard = ALPHA_THRESHOLD_PIPELINE.lock().unwrap_or_else(|p| p.into_inner());
    guard.as_ref().filter(|(l, v, _, _)| *l == life && *v == variant).map(|(_, _, at_std, at_pipe)| (Arc::clone(at_std), Arc::clone(at_pipe)))
}

#[cfg(all(feature = "map-shadow", feature = "iridia-adapter"))]
fn alpha_threshold_pipeline(
    life: u64,
    device: &wgpu::Device,
    standard: &StandardPipeline,
    pipe: &SkinPipeline,
) -> Result<(Arc<StandardPipeline>, Arc<wgpu::RenderPipeline>)> {
    static BUILD: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let variant = standard.variant();
    if let Some(hit) = cached_alpha_threshold(life, variant) {
        return Ok(hit);
    }
    let _build = BUILD.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(hit) = cached_alpha_threshold(life, variant) {
        return Ok(hit);
    }
    let _span = d2r_assets::hitch::span("gpuskin alpha-threshold pipeline");
    let at_std = crate::map_standard::primary_threshold_pipeline(device, standard)?;
    let at_pipe = Arc::new(SkinPipeline::new_pipeline_with_layout0_module(
        device,
        &pipe.layout0,
        &at_std.actor_layouts().0[1],
        &at_std.ps,
        (&pipe.vs_module, &pipe.vs_entry),
        "actor key 4 alpha-threshold (original vs_models_v-4 + ps_models_p ALPHA_THRESHOLD=1)",
    )?);
    let mut slot = ALPHA_THRESHOLD_PIPELINE.lock().unwrap_or_else(|p| p.into_inner());
    if LIFE.load(std::sync::atomic::Ordering::SeqCst) == life {
        *slot =
            Some((life, variant, Arc::clone(&at_std), Arc::clone(&at_pipe)));
    }
    Ok((at_std, at_pipe))
}

/// Makes the key-4 alpha-threshold pipeline on a worker, once per device life, as soon as the session pipeline exists:
/// the first monster with cut-out textures took over 100 ms for it on the frame thread.
#[cfg(all(feature = "map-shadow", feature = "iridia-adapter"))]
pub fn start_alpha_ahead(device: &wgpu::Device, standard: &StandardPipeline) {
    static STARTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
    let life = LIFE.load(std::sync::atomic::Ordering::SeqCst);
    if STARTED.load(std::sync::atomic::Ordering::Relaxed) == life || !on() {
        return;
    }
    let Some(Ok(pipe)) = made() else { return };
    STARTED.store(life, std::sync::atomic::Ordering::Relaxed);
    let (device, standard) = (device.clone(), standard.clone());
    // A worker belongs to the device life that supplied its layouts. Never
    // relabel them with a later generation if the worker starts during close.
    let spawned = crate::host_jobs::Builder::new().name("gpuskin alpha ahead".into()).spawn(move || {
        if crate::host_jobs::closing() || LIFE.load(std::sync::atomic::Ordering::SeqCst) != life {
            return;
        }
        if let Err(e) = alpha_threshold_pipeline(life, &device, &standard, &pipe) {
            println!("906 GPUSKIN alpha-threshold pipeline not made ahead ({e})");
        }
    });
    if let Err(e) = spawned {
        println!("906 GPUSKIN alpha-threshold worker not started ({e}); the pipeline is made at its first bind");
    }
}

/// Makes the session pipeline from the inputs (one console line: on, or WITHHELD for the session).
#[cfg(feature = "map-shadow")]
fn make(device: &wgpu::Device, layout1: &wgpu::BindGroupLayout, ps: &(wgpu::ShaderModule, String), ps_ir: &naga::Module, set: &ActorSet, origin: &str) -> std::result::Result<Arc<SkinPipeline>, String> {
    let life = LIFE.load(std::sync::atomic::Ordering::SeqCst);
    // One maker at a time (the OnceLock's wait before): the worker and the frame thread never both make it.
    let mut slot = PIPELINE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(p) = slot.as_ref() {
        return p.clone();
    }
    let made = (|| {
            let t0 = std::time::Instant::now();
            let r = (|| -> Result<SkinPipeline> {
                let shaders = set.shaders.as_ref().ok_or_else(|| bad("gpuskin: installed shader containers absent"))?;
                let vs4 = key4_stage(shaders, &device.limits())?;
                SkinPipeline::new(device, layout1, ps, ps_ir, &vs4)
            })();
            match r {
                Ok(mut p) => {
                    p.receipt["made_on"] = json!(origin);
                    p.receipt["prepare_and_create_ms"] = json!(t0.elapsed().as_secs_f64() * 1e3);
                    println!("906 GPUSKIN on: {}", p.receipt);
                    Ok(Arc::new(p))
                }
                Err(e) => {
                    println!("906 GPUSKIN WITHHELD for the session (CPU skin + raw20 path): {e:?}");
                    Err(format!("{e:?}"))
                }
            }
        })();
    if LIFE.load(std::sync::atomic::Ordering::SeqCst) == life {
        *slot = Some(made.clone());
    }
    made
}

/// Starts making the session pipeline and
/// every listed kind's shared key-4 meshes on a worker thread, once, at the first monster stage (the priming
/// frames before the start gate opens). Units bound before it is ready use the CPU skin + raw20 path and are
/// bound again through key 4 once it is ready ([`rebind_ready`]). AUTHORED host scheduling; same
/// pipeline, same buffers. `D2R_GPUSKIN_AHEAD=0` = the former first-bind creation on the frame thread.
#[cfg(feature = "map-shadow")]
pub fn start_ahead(device: &wgpu::Device, standard: &StandardPipeline, sets: impl FnOnce() -> Vec<Arc<ActorSet>>) {
    if !on() || made().is_some() || ahead() || std::env::var("D2R_GPUSKIN_AHEAD").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    let sets = sets();
    let Some(first) = sets.first().cloned() else { return };
    let started = *AHEAD.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(std::time::Instant::now);
    let (device, layout1, ps, ps_ir) = (device.clone(), standard.actor_layouts().0[1].clone(), standard.ps.clone(), standard.ps_ir.clone());
    let spawned = std::thread::Builder::new().name("gpuskin ahead".into()).spawn(move || {
        if make(&device, &layout1, &ps, &ps_ir, &first, "worker ahead of the first monster").is_ok() {
            for set in &sets {
                let _ = set_skin(&device, set);
            }
            println!("906 GPUSKIN ahead ready after {:.0} ms ({} kinds' shared key-4 meshes)", started.elapsed().as_secs_f64() * 1e3, sets.len());
        }
    });
    if let Err(e) = spawned {
        println!("906 GPUSKIN ahead worker not started ({e}); the pipeline is made at the first key-4 bind");
    }
}

/// The shared key-4 meshes of a kind loaded after [`start_ahead`] ran, made on the
/// calling worker thread (the kind's loader) once the session pipeline is made. false: off, the pipeline is still
/// pending or withheld (the first bind makes or skips the meshes as before), or the kind's meshes are withheld.
#[cfg(feature = "map-shadow")]
pub fn warm_set(device: &wgpu::Device, set: &ActorSet) -> bool {
    on() && made().is_some_and(|p| p.is_ok()) && set_skin(device, set).is_ok()
}

/// `D2R_KIND_AHEAD=1` enables the kind prewarm ([`warm_kinds`] and the
/// monster renderer's starters at install).
pub fn kind_ahead_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_KIND_AHEAD").is_ok_and(|v| v.trim() == "1"))
}

/// Sets already handed to a [`warm_kinds`] worker: (device life, set address).
static WARMED: std::sync::Mutex<Vec<(u64, usize)>> = std::sync::Mutex::new(Vec::new());

/// Forgets `set` before its release (a later set can get the same address); the bytes of its shared meshes.
pub fn retire_set(set: &Arc<ActorSet>) -> u64 {
    let address = Arc::as_ptr(set) as usize;
    WARMED.lock().unwrap_or_else(|p| p.into_inner()).retain(|(_, a)| *a != address);
    set.skin4.get().and_then(|s| s.as_ref().ok()).map_or(0, |s| s.bytes())
}

/// The shared key-4 meshes of `sets` made on one worker thread when the session pipeline exists
/// already. [`start_ahead`] returns before the kinds' meshes once the pipeline is made (the player's first bind
/// makes it on the frame thread at the world open), so kinds installed up front made their meshes at their first
/// unit bind on the frame thread (16-23 ms frames in the frame bench). Each set is queued once per device life; a
/// frame bind that reaches a set the worker is making waits for that set only (`OnceLock`). Returns the number of
/// sets queued (0: off, no pipeline yet, or nothing left to make).
#[cfg(feature = "map-shadow")]
pub fn warm_kinds(device: &wgpu::Device, sets: impl FnOnce() -> Vec<Arc<ActorSet>>) -> usize {
    if !on() || !kind_ahead_on() || !made().is_some_and(|p| p.is_ok()) {
        return 0;
    }
    let life = LIFE.load(std::sync::atomic::Ordering::SeqCst);
    let todo: Vec<Arc<ActorSet>> = {
        let mut warmed = WARMED.lock().unwrap_or_else(|p| p.into_inner());
        warmed.retain(|(l, _)| *l == life);
        sets().into_iter()
            .filter(|s| s.skin4.get().is_none())
            .filter(|s| {
                let key = (life, Arc::as_ptr(s) as usize);
                !warmed.contains(&key) && { warmed.push(key); true }
            })
            .collect()
    };
    if todo.is_empty() {
        return 0;
    }
    let (n, device) = (todo.len(), device.clone());
    let spawned = std::thread::Builder::new().name("gpuskin kinds ahead".into()).spawn(move || {
        let t0 = std::time::Instant::now();
        let made = todo.iter().filter(|s| {
            let _h = d2r_assets::hitch::span(format!("gpuskin kind meshes {}", s.entity));
            set_skin(&device, s).is_ok()
        }).count();
        println!("906 GPUSKIN kinds ahead: {made} of {} kinds' shared key-4 meshes made on a worker in {:.0} ms (pipeline made before the kinds; D2R_KIND_AHEAD=0: at the first unit bind)", todo.len(), t0.elapsed().as_secs_f64() * 1e3);
    });
    match spawned {
        Ok(_) => n,
        Err(e) => {
            println!("906 GPUSKIN kinds ahead worker not started ({e}); meshes made at the first unit bind");
            0
        }
    }
}

/// The session's key-4 pipeline. While the worker of [`start_ahead`] is making it, Err("pending")
/// without waiting (the unit binds through the CPU skin path this frame); without a worker it is made here at
/// the first call (Err: withheld for the session, one line).
#[cfg(feature = "map-shadow")]
pub fn skin_pipeline(device: &wgpu::Device, standard: &StandardPipeline, set: &ActorSet) -> std::result::Result<Arc<SkinPipeline>, String> {
    if let Some(p) = made() {
        return p;
    }
    if ahead() {
        static NOTE: std::sync::Once = std::sync::Once::new();
        NOTE.call_once(|| println!("906 GPUSKIN pending: the pipeline is still made on the worker; units bound now use the CPU skin and are bound again through key 4 once it is ready"));
        return Err(PENDING.into());
    }
    make(device, &standard.actor_layouts().0[1], &standard.ps, &standard.ps_ir, set, "frame thread at the first key-4 bind")
}
const PENDING: &str = "gpuskin pending (made on the worker)";

/// True while the worker of [`start_ahead`] is still making the session pipeline.
pub fn pending() -> bool {
    made().is_none() && ahead()
}

/// True when a unit bound through the CPU skin path while the pipeline was pending should be bound again:
/// the key-4 pipeline is ready and the kind's key-4 meshes are not withheld.
pub fn rebind_ready(set: &ActorSet) -> bool {
    on() && made().is_some_and(|p| p.is_ok()) && set.skin4.get().map_or(true, |s| s.is_ok())
}

/// True when the session's key-4 pipeline exists and `set` has its shared key-4 meshes: units of the kind then
/// need no CPU skin (preskin computes only the pose).
pub fn skips_cpu_skin(set: &ActorSet) -> bool {
    on() && made().is_some_and(|p| p.is_ok()) && set.skin4.get().is_some_and(|s| s.is_ok())
}

/// perf item 3a (map_view): the bind-pose radius of `set` about the actor origin, model space:
/// max |position| over every drawn mesh vertex (falling back to hidden object-effect part meshes for
/// effects-only actors such as `willowisp1/3` so culling and hover boxes stay non-zero).
pub fn bind_radius(set: &ActorSet) -> f32 {
    let drawn = set.meshes.iter().flat_map(|m| m.vertices.iter()).map(|v| (v.position[0] * v.position[0] + v.position[1] * v.position[1] + v.position[2] * v.position[2]).sqrt()).filter(|r| r.is_finite()).fold(0f32, f32::max);
    if drawn > 0.0 || !set.meshes.is_empty() {
        return drawn;
    }
    set.parts.iter().flat_map(|p| p.bind_positions()).map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt()).filter(|r| r.is_finite()).fold(0f32, f32::max)
}

/// The kind's shared key-4 meshes (one copy per kind): raw28 vertex buffer, u32 index buffer, mesh palette.
pub struct SetSkin {
    meshes: Vec<(wgpu::Buffer, wgpu::Buffer, Vec<u32>)>,
    /// The packed palette layout of a unit of the kind, when every mesh's raw joints lie
    /// inside its palette and the rows fit (`palette_pack`); None = one palette buffer per mesh.
    pack: Option<crate::palette_pack::Pack>,
    /// loadperf Report 86: multi-bucket packed palette layout when single-bucket `pack`
    /// overflows `PREV` (`D2R_PALETTE_MULTIPACK=0` off).
    multipack: Option<crate::palette_pack::MultiPack>,
    /// The palette buffers of a unit bound packed, multipacked or with one buffer per mesh.
    plans: [Arc<Vec<BufferPlan>>; 3],
}
impl SetSkin {
    fn bytes(&self) -> u64 {
        self.meshes.iter().map(|(vb, ib, _)| vb.size() + ib.size()).sum()
    }
    fn new(device: &wgpu::Device, set: &ActorSet) -> Result<Self> {
        use wgpu::util::DeviceExt;
        let mut meshes = vec![];
        let mut joints = true;
        for m in set.meshes.iter() {
            let raw = m.raw28.as_ref().ok_or_else(|| bad(format!("gpuskin: mesh {} is not raw28", m.name)))?;
            need(raw.len() == m.vertices.len() * 28, "gpuskin: one raw28 row per drawn vertex")?;
            need(m.palette.len() <= crate::map_hair::PREVIOUS_ENTRY, "gpuskin: mesh palette fits 256 entries")?;
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1142 kind raw28 (shared)"), contents: raw, usage: wgpu::BufferUsages::VERTEX });
            let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1142 kind u32 indices (shared)"), contents: super::bytemuck_u32(&m.indices), usage: wgpu::BufferUsages::INDEX });
            joints &= crate::palette_pack::joints_within(raw, m.palette.len());
            meshes.push((vb, ib, m.palette.clone()));
        }
        let lens: Vec<usize> = meshes.iter().map(|m| m.2.len()).collect();
        let pack = if joints { crate::palette_pack::layout(&lens) } else { None };
        let multipack = if joints && pack.is_none() && crate::palette_pack::multipack_on() {
            crate::palette_pack::layout_multi(&lens)
        } else {
            None
        };
        println!("{}", crate::palette_pack::line(&set.entity, &lens, joints, pack.as_ref()));
        let bones = |mi: usize| meshes[mi].2.clone();
        let packed = pack.iter().map(|p| BufferPlan { entries: p.bases.iter().enumerate().map(|(mi, &base)| (bones(mi), base)).collect(), extent: p.extent, size: p.size });
        let buckets = multipack.iter().flat_map(|m| &m.buckets).map(|b| BufferPlan { entries: b.meshes.iter().map(|&(mi, base)| (bones(mi), base)).collect(), extent: b.extent, size: b.size });
        let plans = [packed.collect(), buckets.collect(), meshes.iter().map(|m| BufferPlan::single(&m.2)).collect()].map(Arc::new);
        Ok(Self { meshes, pack, multipack, plans })
    }
}
fn set_skin(device: &wgpu::Device, set: &ActorSet) -> Result<Arc<SetSkin>> {
    set.skin4
        .get_or_init(|| {
            SetSkin::new(device, set).map(Arc::new).map_err(|e| {
                println!("906 GPUSKIN {} WITHHELD for this kind (CPU skin + raw20 path): {e:?}", set.entity);
                format!("{e:?}")
            })
        })
        .clone()
        .map_err(bad)
}

/// The used rows of one mesh palette in the [`crate::map_hair::palette_bytes`] layout: entry j row
/// `axis` = column `axis` of the row-vector skin matrix of palette bone j (48 bytes per entry).
pub fn palette_rows(skin: &[[f32; 16]], palette: &[u32], out: &mut Vec<u8>) -> Result<()> {
    out.clear();
    out.reserve(palette.len() * 48);
    for &bone in palette {
        let m = skin.get(bone as usize).ok_or_else(|| bad("gpuskin: palette bone outside the pose"))?;
        for axis in 0..3 {
            for row in 0..4 {
                let v = m[row * 4 + axis];
                need(v.is_finite(), "gpuskin: finite skin matrix")?;
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    Ok(())
}

/// Zero-alloc variant of [`palette_rows`] writing directly into `dst[..palette.len() * 48]`.
fn palette_rows_into(skin: &[[f32; 16]], palette: &[u32], dst: &mut [u8]) -> Result<()> {
    let mut finite = true;
    for (&bone, dst) in palette.iter().zip(dst[..palette.len() * 48].chunks_exact_mut(48)) {
        let m = skin.get(bone as usize).ok_or_else(|| bad("gpuskin: palette bone outside the pose"))?;
        let rows: [f32; 12] = std::array::from_fn(|i| m[i % 4 * 4 + i / 4]);
        finite &= rows.iter().fold(true, |ok, v| ok & v.is_finite());
        for (dst, v) in dst.chunks_exact_mut(4).zip(rows) {
            dst.copy_from_slice(&v.to_le_bytes());
        }
    }
    need(finite, "gpuskin: finite skin matrix")
}

impl ActorGpu {
    /// True for a unit bound by [`bind_unit`].
    pub fn is_skin4(&self) -> bool {
        !self.palettes.is_empty()
    }
    /// First GPU palette buffer posed by [`Self::write_palettes`]; `None` when CPU-skinned.
    pub fn pose_buffer(&self) -> Option<&wgpu::Buffer> {
        self.palettes.first().map(|p| &p.0)
    }
    /// Per-mesh palette `(buffer, byte_offset, bones)` for `set` when GPU-skinned.
    pub(crate) fn pose_windows<'a>(&'a self, set: &'a ActorSet) -> Option<Vec<(&'a wgpu::Buffer, u64, &'a [u32])>> {
        let kind = set.skin4.get()?.as_ref().ok()?;
        if self.palettes.is_empty() || self.palettes.len() != kind.meshes.len() {
            return None;
        }
        Some(self.palettes.iter().zip(&kind.meshes).map(|((buf, _, offset), m)| (buf, *offset, &m.2[..])).collect())
    }
    /// Rewrites the used palette rows of every mesh for a new pose (current and previous = current).
    pub fn write_palettes(&self, w: &mut dyn crate::upload::Write, skin: &[[f32; 16]]) -> Result<()> {
        let (plans, buffers) = self.palette_buffers.as_ref().ok_or_else(|| bad("gpuskin: kind meshes absent"))?;
        let mut stack = [0u8; crate::palette_pack::PREV];
        for (plan, buf) in plans.iter().zip(buffers).filter(|(p, _)| p.extent != 0) {
            let current = &mut stack[..plan.extent];
            plan.pack(skin, current)?;
            w.write(buf, 0, current);
            w.write(buf, crate::palette_pack::PREV as u64, current);
        }
        Ok(())
    }
    /// [`Self::write_palettes`] from the bytes a worker packed for the same pose, else written here.
    pub fn stage_palettes(&self, up: &mut crate::upload::Writer<'_>, skin: &[[f32; 16]], ahead: Option<&Packed>) -> Result<()> {
        if let (Some(p), Some((plans, buffers))) = (ahead, &self.palette_buffers)
            && p.copy(up, Set::Body, plans, None, |i| &buffers[i])
        {
            return Ok(());
        }
        self.write_palettes(up, skin)
    }
    /// Adds the body palettes to `plan` ([`crate::palette_ahead`]).
    pub fn plan_palettes(&self, plan: &mut Plan) {
        if let Some((plans, _)) = &self.palette_buffers {
            plan.add(Set::Body, plans, None);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaletteMode<'a> {
    Packed(&'a crate::palette_pack::Pack),
    Multipacked(&'a crate::palette_pack::MultiPack),
    PerMesh,
}

impl<'a> PaletteMode<'a> {
    fn select(
        pack: Option<&'a crate::palette_pack::Pack>,
        multipack: Option<&'a crate::palette_pack::MultiPack>,
        pack_on: bool,
        multipack_on: bool,
        align_ok: bool,
    ) -> Self {
        if pack_on && align_ok {
            if let Some(p) = pack {
                return Self::Packed(p);
            }
            if multipack_on && let Some(mp) = multipack {
                return Self::Multipacked(mp);
            }
        }
        Self::PerMesh
    }

    fn mesh_offset(self, mesh: usize) -> u64 {
        match self {
            Self::Packed(p) => p.bases[mesh] as u64,
            Self::Multipacked(mp) => mp.mesh_slot[mesh].1 as u64,
            Self::PerMesh => 0,
        }
    }
}

/// [`ActorGpu::bind_views`] for the key-4 path: the same per-draw groups (`bind_draws`), the kind's
/// shared raw28 meshes, per mesh one palette (written from `skin`) and one group 0, the key-4 pipeline.
#[cfg(feature = "map-shadow")]
#[allow(clippy::too_many_arguments)]
pub fn bind_unit(
    device: &wgpu::Device,
    pipeline: &StandardPipeline,
    ring: &BankRing,
    set: &ActorSet,
    skin: &[[f32; 16]],
    source_bank: Vec<u8>,
    first_bank: &[u8],
    donor_images: &[(u32, wgpu::TextureView)],
    views: &[(String, wgpu::TextureView)],
) -> Result<ActorGpu> {
    need(on(), "gpuskin off (D2R_GPUSKIN=0)")?;
    let pipe = skin_pipeline(device, pipeline, set).map_err(bad)?;
    bind_unit_with_pipeline(device, pipeline, &pipe, ring, set, skin, source_bank, first_bank, donor_images, views)
}

/// Bind a key-4 skin with a material-specific fragment pipeline outside the Standard session cache.
#[cfg(feature = "map-shadow")]
#[allow(clippy::too_many_arguments)]
pub fn bind_unit_with_pipeline(
    device: &wgpu::Device,
    pipeline: &StandardPipeline,
    pipe: &SkinPipeline,
    ring: &BankRing,
    set: &ActorSet,
    skin: &[[f32; 16]],
    source_bank: Vec<u8>,
    first_bank: &[u8],
    donor_images: &[(u32, wgpu::TextureView)],
    views: &[(String, wgpu::TextureView)],
) -> Result<ActorGpu> {
    use wgpu::util::DeviceExt;
    need(on(), "gpuskin off (D2R_GPUSKIN=0)")?;
    need(first_bank.len() == BANK_BYTES && source_bank.len() == BANK_BYTES, "whole28 banks")?;
    let kind = { let _h = d2r_assets::hitch::span("unit bind: skin"); set_skin(device, set)? };
    let meshes: Vec<(&str, &[ActorGroup])> = set.meshes.iter().map(|m| (m.name.as_str(), m.groups.as_slice())).collect();
    #[cfg(feature = "iridia-adapter")]
    let primary_at = if set
        .meshes
        .iter()
        .any(|m| m.groups.iter().any(|g| g.threshold.as_ref().is_some_and(|t| t.alpha_threshold == 1)))
    {
        match alpha_threshold_pipeline(LIFE.load(std::sync::atomic::Ordering::SeqCst), device, pipeline, &pipe) {
            Ok(pair) => Some(pair),
            Err(e) => {
                eprintln!("gpuskin primary alpha-threshold fallback for {}: {e}", set.entity);
                None
            }
        }
    } else {
        None
    };
    #[cfg(not(feature = "iridia-adapter"))]
    let primary_at: Option<(Arc<StandardPipeline>, Arc<wgpu::RenderPipeline>)> = None;
    let primary_at_ref = primary_at.as_ref().map(|(s, p)| (s.as_ref(), p.as_ref(), None));
    let draws_span = d2r_assets::hitch::span("unit bind: materials");
    let BoundDraws { source_buffer, root16, draws, bound } = super::bind_material_draws(
        device,
        pipeline,
        ring,
        &meshes,
        &source_bank,
        first_bank,
        donor_images,
        views,
        &pipeline.lights,
        None,
        &[],
        None,
        None,
        primary_at_ref,
    )?;
    drop(draws_span);
    let ring_root = |r: u64| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &ring.buffer, offset: r * 1536, size: wgpu::BufferSize::new(1536) });
    let mut palettes = vec![];
    let mut rows = Vec::new();
    // One palette buffer for the unit, each mesh's window at its base (palette_pack).
    let mode = PaletteMode::select(
        kind.pack.as_ref(),
        kind.multipack.as_ref(),
        crate::palette_pack::on(),
        crate::palette_pack::multipack_on(),
        crate::palette_pack::ALIGN % device.limits().min_uniform_buffer_offset_alignment as usize == 0,
    );
    let packed = match mode {
        PaletteMode::Packed(pack) => {
            let mut all = Vec::with_capacity(kind.meshes.len());
            for (.., palette) in &kind.meshes {
                palette_rows(skin, palette, &mut rows)?;
                all.push(std::mem::take(&mut rows));
            }
            Some((pack, device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1142 unit palettes (CB2, packed hitch)"), contents: &pack.initial(all.iter().map(|r| &r[..])), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST })))
        }
        _ => None,
    };
    let multipacked = match mode {
        PaletteMode::Multipacked(mp) => {
            let mut bucket_bufs = Vec::with_capacity(mp.buckets.len());
            for bucket in &mp.buckets {
                let mut full = vec![0u8; bucket.size];
                for &(mi, base) in &bucket.meshes {
                    let palette = &kind.meshes[mi].2;
                    let n = palette.len() * 48;
                    palette_rows_into(skin, palette, &mut full[base..base + n])?;
                }
                let prev = crate::palette_pack::PREV;
                full.copy_within(0..bucket.extent, prev);
                bucket_bufs.push(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("1142 unit palettes (CB2, multipack)"),
                    contents: &full,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                }));
            }
            Some((mp, bucket_bufs))
        }
        _ => None,
    };
    for (mesh, (.., palette)) in kind.meshes.iter().enumerate() {
        let offset = mode.mesh_offset(mesh);
        if let Some((_, buf)) = &packed {
            // Binding 2 = the mesh's window of the unit's packed buffer.
            let window = wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: buf, offset, size: wgpu::BufferSize::new(crate::palette_pack::WINDOW as u64) });
            let mut e0 = vec![];
            for r in &pipe.vertex_bindings {
                let resource = match r.binding {
                    0 => ring_root(0),
                    3 => ring_root(3),
                    2 => window.clone(),
                    127 => pipeline.draw_word().as_entire_binding(),
                    _ => return Err(bad("gpuskin: unbound key-4 VS binding")),
                };
                e0.push(wgpu::BindGroupEntry { binding: r.binding, resource });
            }
            let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1142 key-4 actor mesh (packed palette)"), layout: &pipe.layout0, entries: &e0 });
            palettes.push((buf.clone(), group0, offset));
            continue;
        }
        if let Some((mp, bucket_bufs)) = &multipacked {
            let (bi, _) = mp.mesh_slot[mesh];
            let buf = &bucket_bufs[bi];
            let window = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: buf,
                offset,
                size: wgpu::BufferSize::new(crate::palette_pack::WINDOW as u64),
            });
            let mut e0 = vec![];
            for r in &pipe.vertex_bindings {
                let resource = match r.binding {
                    0 => ring_root(0),
                    3 => ring_root(3),
                    2 => window.clone(),
                    127 => pipeline.draw_word().as_entire_binding(),
                    _ => return Err(bad("gpuskin: unbound key-4 VS binding")),
                };
                e0.push(wgpu::BindGroupEntry { binding: r.binding, resource });
            }
            let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1142 key-4 actor mesh (multipack)"), layout: &pipe.layout0, entries: &e0 });
            palettes.push((buf.clone(), group0, offset));
            continue;
        }
        let mut bytes = vec![0u8; crate::map_hair::PALETTE_BYTES];
        palette_rows(skin, palette, &mut rows)?;
        bytes[..rows.len()].copy_from_slice(&rows);
        let prev = crate::map_hair::PREVIOUS_ENTRY * 48;
        bytes[prev..prev + rows.len()].copy_from_slice(&rows);
        let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1142 unit palette (CB2)"), contents: &bytes, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        let mut e0 = vec![];
        for r in &pipe.vertex_bindings {
            let resource = match r.binding {
                0 => ring_root(0),
                3 => ring_root(3),
                2 => buf.as_entire_binding(),
                127 => pipeline.draw_word().as_entire_binding(),
                _ => return Err(bad("gpuskin: unbound key-4 VS binding")),
            };
            e0.push(wgpu::BindGroupEntry { binding: r.binding, resource });
        }
        let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1142 key-4 actor mesh"), layout: &pipe.layout0, entries: &e0 });
        palettes.push((buf, group0, offset));
    }
    let palette_buffers = match (&packed, &multipacked) {
        (Some((_, buf)), _) => (kind.plans[0].clone(), vec![buf.clone()]),
        (None, Some((_, bufs))) => (kind.plans[1].clone(), bufs.clone()),
        (None, None) => (kind.plans[2].clone(), palettes.iter().map(|p| p.0.clone()).collect()),
    };
    let group0 = palettes.first().map(|p| p.1.clone()).ok_or_else(|| bad("gpuskin: no drawn mesh"))?;
    let mirrored = crate::map_standard::mirror_selector(&crate::map_standard::root0_world(&source_bank[..1536]));
    need(!mirrored, "actor world is not mirrored")?;
    Ok(ActorGpu {
        source_bank,
        _source_buffer: source_buffer,
        root16,
        group0,
        vbs: kind.meshes.iter().map(|(vb, ib, _)| (vb.clone(), ib.clone())).collect(),
        draws,
        pipeline: pipe.pipeline.clone(),
        cutout: pipe.cutout.clone(),
        highlight_pipeline: None,
        receipt: json!({"draws": bound, "skinning": "GPU, original vs_models_v key 4 (perf item 3c)", "root0_from": "canonical setter over the donor bank with actor world rows"}),
        palettes,
        palette_buffers: Some(palette_buffers),
        root16_written: Default::default(),
        threshold: None,
    })
}

/// Binds a variant [`StandardPipeline`] (such as `ps_models_p` key 8 for monster status tints or
/// key 104 for hero/hireling tints) directly over an existing primary [`ActorGpu`]'s geometry.
///
/// - When `primary.is_skin4()` is true, pairs `vs_models_v` key 4 with `variant.ps` reusing the
///   session key-4 group-0 layout, and shares `primary`'s raw28 vertex/index buffers and per-mesh
///   bone-palette group-0 bind groups (no CPU skeleton evaluation, no CPU vertex skinning, and no
///   duplicate vertex or palette buffers).
/// - When `primary.is_skin4()` is false (raw20 CPU-skin fallback), uses `variant.pipeline` and
///   shares `primary`'s already-posed raw20 vertex/index buffers (no second CPU skinning pass).
#[allow(clippy::too_many_arguments)]
pub fn bind_variant_shared(
    device: &wgpu::Device,
    variant: &StandardPipeline,
    ring: &BankRing,
    set: &ActorSet,
    primary: &ActorGpu,
    first_bank: &[u8],
    donor_images: &[(u32, wgpu::TextureView)],
    views: &[(String, wgpu::TextureView)],
    emissive: &[usize],
    warlock: Option<(&crate::warlock_gpu::WarlockEffectTextures, u32)>,
    label: &str,
) -> Result<ActorGpu> {
    need(first_bank.len() == BANK_BYTES, "whole28 bank")?;
    need(primary.vbs.len() == set.meshes.len(), "shared variant mesh count")?;
    let meshes: Vec<(&str, &[ActorGroup])> = set.meshes.iter().map(|m| (m.name.as_str(), m.groups.as_slice())).collect();
    let BoundDraws { source_buffer, root16, draws, bound } = super::bind_material_draws(
        device,
        variant,
        ring,
        &meshes,
        &primary.source_bank,
        first_bank,
        donor_images,
        views,
        &variant.lights,
        None,
        emissive,
        None,
        warlock,
        None,
    )?;
    let mirrored = crate::map_standard::mirror_selector(&crate::map_standard::root0_world(&primary.source_bank[..1536]));
    need(!mirrored, "actor world is not mirrored")?;
    if primary.is_skin4() {
        #[cfg(feature = "map-shadow")]
        {
            need(primary.palettes.len() == set.meshes.len(), "shared key-4 palette count")?;
            let rp = variant_pipeline(device, variant, label)?;
            return Ok(ActorGpu {
                source_bank: primary.source_bank.clone(),
                _source_buffer: source_buffer,
                root16,
                group0: primary.group0.clone(),
                vbs: primary.vbs.clone(),
                draws,
                pipeline: rp,
                cutout: None,
                highlight_pipeline: None,
                receipt: json!({
                    "draws": bound,
                    "skinning": "GPU, original vs_models_v key 4 shared with primary bone palettes",
                    "sharedGeometry": true,
                }),
                palettes: primary.palettes.clone(),
                palette_buffers: primary.palette_buffers.clone(),
                root16_written: Default::default(),
                threshold: None,
            });
        }
        #[cfg(not(feature = "map-shadow"))]
        {
            return Err(bad("gpuskin variant requires map-shadow feature"));
        }
    }
    let ring_root = |r: u64| wgpu::BindingResource::Buffer(wgpu::BufferBinding {
        buffer: &ring.buffer,
        offset: r * 1536,
        size: wgpu::BufferSize::new(1536),
    });
    let (layouts, vertex_bindings, _) = variant.actor_layouts();
    let mut e0 = Vec::with_capacity(vertex_bindings.len());
    for r in vertex_bindings {
        let resource = match r.binding {
            0 => ring_root(0),
            3 => ring_root(3),
            127 => variant.draw_word().as_entire_binding(),
            _ => return Err(bad("unbound variant VS binding")),
        };
        e0.push(wgpu::BindGroupEntry { binding: r.binding, resource });
    }
    let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: &layouts[0],
        entries: &e0,
    });
    Ok(ActorGpu {
        source_bank: primary.source_bank.clone(),
        _source_buffer: source_buffer,
        root16,
        group0,
        vbs: primary.vbs.clone(),
        draws,
        pipeline: variant.pipeline.clone(),
        cutout: None,
        highlight_pipeline: None,
        receipt: json!({
            "draws": bound,
            "skinning": "CPU raw20 shared with primary vertex buffers",
            "sharedGeometry": true,
        }),
        palettes: Vec::new(),
        palette_buffers: None,
        root16_written: Default::default(),
        threshold: None,
    })
}

/// Checks that every non-builtin fragment input of `ps` is matched in location, type, and
/// interpolation/sampling by a vertex output of `vs`. Returns any unmatched fragment inputs.
pub fn unmatched_fragment_inputs(vs: &StandardStage, ps: &StandardStage) -> Vec<Io> {
    let outputs = interface(vs, true);
    interface(ps, false)
        .into_iter()
        .filter(|i| !i.0.starts_with("builtin") && !outputs.iter().any(|o| o.0 == i.0 && o.1 == i.1 && o.2 == i.2))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// CPU: the compact palette rows equal the used ranges of `palette_bytes` (current and previous).
    #[test]
    fn palette_rows_match_palette_bytes() {
        let skin: Vec<[f32; 16]> = (0..40).map(|b| std::array::from_fn(|i| b as f32 * 100. + i as f32 * 0.5 - 3.)).collect();
        let palette = vec![7u32, 0, 39, 12, 12, 3];
        let full = crate::map_hair::palette_bytes(&skin, &palette, &skin).unwrap();
        let mut rows = Vec::new();
        palette_rows(&skin, &palette, &mut rows).unwrap();
        assert_eq!(rows.len(), palette.len() * 48);
        assert_eq!(&full[..rows.len()], &rows[..]);
        let prev = crate::map_hair::PREVIOUS_ENTRY * 48;
        assert_eq!(&full[prev..prev + rows.len()], &rows[..]);
        assert!(full[rows.len()..prev].iter().all(|b| *b == 0) && full[prev + rows.len()..].iter().all(|b| *b == 0));
    }

    #[test]
    fn palette_rows_into_matches_palette_rows_and_release_resets_variant_cache() {
        let skin: Vec<[f32; 16]> = (0..16).map(|b| std::array::from_fn(|i| (b * 13 + i) as f32 * 0.25 - 1.5)).collect();
        let palette = vec![15u32, 2, 0, 9];
        let mut expected = Vec::new();
        palette_rows(&skin, &palette, &mut expected).unwrap();
        let mut dst = vec![0xAAu8; palette.len() * 48];
        palette_rows_into(&skin, &palette, &mut dst).unwrap();
        assert_eq!(dst, expected);

        let before = LIFE.load(std::sync::atomic::Ordering::SeqCst);
        release();
        let after = LIFE.load(std::sync::atomic::Ordering::SeqCst);
        assert!(after > before, "release must advance device life");
        #[cfg(feature = "map-shadow")]
        assert!(VARIANT_PIPELINES.lock().unwrap_or_else(|p| p.into_inner()).is_empty());
    }

    #[test]
    fn multipack_eligible_meshes_use_zero_offsets_when_packing_disabled() {
        // Three meshes exceeding one PREV bucket (12288 B) but packable into two multipack buckets
        // where mesh 1 shares bucket 0 at a nonzero aligned offset.
        let lens = [100usize, 100, 200];
        assert!(crate::palette_pack::layout(&lens).is_none());
        let mp = crate::palette_pack::layout_multi(&lens).expect("multipack-eligible layout");
        assert!(mp.mesh_slot.iter().any(|&(_, base)| base > 0), "multipack layout must include a nonzero offset");

        // Packing disabled (D2R_PALETTE_PACK=0): fallback per-mesh buffers must use offset 0.
        let disabled = PaletteMode::select(None, Some(&mp), false, true, true);
        assert_eq!(disabled, PaletteMode::PerMesh);
        for i in 0..lens.len() {
            assert_eq!(disabled.mesh_offset(i), 0, "mesh {i} must use offset 0 when packing is disabled");
        }

        // Multipack disabled (D2R_PALETTE_MULTIPACK=0) or alignment mismatch: offset 0.
        let mp_off = PaletteMode::select(None, Some(&mp), true, false, true);
        assert_eq!(mp_off, PaletteMode::PerMesh);
        assert!((0..lens.len()).all(|i| mp_off.mesh_offset(i) == 0));

        let bad_align = PaletteMode::select(None, Some(&mp), true, true, false);
        assert_eq!(bad_align, PaletteMode::PerMesh);
        assert!((0..lens.len()).all(|i| bad_align.mesh_offset(i) == 0));

        // Packing + multipack enabled: preserves bucket offsets.
        let enabled = PaletteMode::select(None, Some(&mp), true, true, true);
        assert_eq!(enabled, PaletteMode::Multipacked(&mp));
        for (i, &(_, base)) in mp.mesh_slot.iter().enumerate() {
            assert_eq!(enabled.mesh_offset(i), base as u64);
        }

        // Single-buffer pack disabled also falls back to offset 0.
        let small = [20usize, 20];
        let pack = crate::palette_pack::layout(&small).expect("single-buffer pack layout");
        assert!(pack.bases[1] > 0);
        assert_eq!(PaletteMode::select(Some(&pack), None, false, true, true), PaletteMode::PerMesh);
        assert_eq!(PaletteMode::select(Some(&pack), None, false, true, true).mesh_offset(1), 0);
        assert_eq!(PaletteMode::select(Some(&pack), None, true, true, true).mesh_offset(1), pack.bases[1] as u64);
    }

    #[test]
    fn unmatched_fragment_inputs_checks_location_type_and_interpolation() {
        let make_stage = |wgsl: &str, stage: naga::ShaderStage| -> StandardStage {
            let module = naga::front::wgsl::parse_str(wgsl).expect("valid wgsl");
            let entry = module.entry_points[0].name.clone();
            let _ = stage;
            StandardStage {
                module,
                entry,
                bindings: Vec::new(),
                locations: Vec::new(),
                payload_sha256: String::new(),
                words: std::sync::Arc::from([]),
            }
        };
        let vs = make_stage(
            r#"
            struct VsOut {
                @builtin(position) pos: vec4<f32>,
                @location(0) uv: vec2<f32>,
                @location(1) normal: vec3<f32>,
            }
            @vertex fn vs_main() -> VsOut {
                return VsOut(vec4<f32>(0.0), vec2<f32>(0.0), vec3<f32>(0.0));
            }
            "#,
            naga::ShaderStage::Vertex,
        );
        let ps_ok = make_stage(
            r#"
            @fragment fn ps_main(@builtin(position) p: vec4<f32>, @location(0) uv: vec2<f32>, @location(1) n: vec3<f32>) -> @location(0) vec4<f32> {
                return vec4<f32>(uv, n.x + p.x, 1.0);
            }
            "#,
            naga::ShaderStage::Fragment,
        );
        assert!(unmatched_fragment_inputs(&vs, &ps_ok).is_empty());

        let ps_bad = make_stage(
            r#"
            @fragment fn ps_main(@location(0) uv: vec2<f32>, @location(2) missing: vec4<f32>) -> @location(0) vec4<f32> {
                return vec4<f32>(uv, missing.xy);
            }
            "#,
            naga::ShaderStage::Fragment,
        );
        let missing = unmatched_fragment_inputs(&vs, &ps_bad);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].0, "location 2");
    }
    /// CPU: the installed key-4 VS (as prepared for the player hair, ActorVertex4) against the map's
    /// Standard pair. Needs the installed game (GameFiles from the environment) and D2R_EXTRACTED.
    #[cfg(all(feature = "map-shadow", feature = "map-traversal"))]
    #[test]
    #[ignore = "needs the installed game: D2R_EXTRACTED=<extracted tree> --include-ignored"]
    fn key4_vertex_links_to_the_standard_pixel() {
        use crate::standard_translate as st;
        d2r_assets::gamefiles::init_from_env().expect("GameFiles init");
        let g = d2r_assets::gamefiles::active().expect("installed game");
        let r = |p: &'static str| st::Installed::from_container(p, g.read(p).unwrap_or_else(|e| panic!("{p}: {}", e.0))).unwrap();
        let s = st::translate(&r(st::VS_BIN), &r(st::PS_BIN)).unwrap();
        let rs = |b: &Vec<u8>, stage| crate::map_standard::reflect_stage(b, &d2r_shader_iridia::sha256(b), b.len() as u64, stage).unwrap();
        let (vs0, ps0) = (rs(&s.files[0].1, naga::ShaderStage::Vertex), rs(&s.files[1].1, naga::ShaderStage::Fragment));
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").unwrap())).unwrap();
        let hair = crate::map_hair::HairShaders::read(&mut src).unwrap();
        let vs4 = key4_stage(&hair, &wgpu::Limits::default()).unwrap();
        let (o0, o4, i0) = (interface(&vs0, true), interface(&vs4, true), interface(&ps0, false));
        println!("GPUSKIN key0 VS outputs {o0:#?}\nkey4 VS outputs {o4:#?}\nStandard PS inputs {i0:#?}");
        println!("GPUSKIN key0 VS bindings {:?} locations {:?}", vs0.bindings.iter().map(|b| (b.group, b.binding, format!("{:?}", b.kind))).collect::<Vec<_>>(), vs0.locations);
        println!("GPUSKIN key4 VS bindings {:?} locations {:?}", vs4.bindings.iter().map(|b| (b.group, b.binding, format!("{:?}", b.kind))).collect::<Vec<_>>(), vs4.locations);
        let missing: Vec<_> = i0.iter().filter(|i| !i.0.starts_with("builtin") && !o4.iter().any(|o| o.0 == i.0 && o.1 == i.1 && o.2 == i.2)).collect();
        println!("GPUSKIN PS inputs not matched by key-4 outputs: {missing:?}; key4 outputs == key0 outputs: {}", o4 == o0);
        assert!(missing.is_empty());
    }
}
