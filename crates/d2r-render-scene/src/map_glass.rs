//! glass: the original GlassMaterial surface of object and item models (Crystal Sword
//! blade, camp lantern glass, bottles), drawn after the water and lava draws in the forward position of pass key
//! 0x400000.
//!
//! Programs: the original `vs_glass_v` / `ps_glass_p` (installed `data/hd/shaders`), the keys the GlassMaterial
//! constructor selects (`d2r_map` `window_packets::glass`): VS FORWARD_SCATTERING + 2 x SKINNING_MODE with
//! SKINNING_MODE 0 (the host's CPU-posed raw20 rows, as the Standard object draws), PS FORWARD_SCATTERING +
//! 2 x COLOR_VARIANT. Translated with the glass typed-NULL authority `map_glass` (glass2: its own profile
//! `map-glass-typed-null1211-v1`, the structural rule of the lava one over the glass source pair: the Water
//! source-null set t33, t39, t40, t44..t48 bound as typed NULL descriptors, as the water and lava passes do).
//!
//! Readiness: the four pairs prepare in parallel into one process-wide slot ([`preload`]), started at
//! character select and again with the scene's other preloaded programs, so a cold translator cache is paid before
//! the loading screen ends; the pipelines are created in parallel. `d2r-client prepare-casts` warms the cache too.
//!
//! Inputs, by grade:
//! * geometry, b4 material block (VS and PS) and maps: the model's GlassMaterial groups
//!   (`map_actor::glass`), STATIC by the constructor's layout;
//! * frame / camera / light roots: the bank ring offsets of the same instance's Standard draw (the canonical setter
//!   over the donor window's bank, HOST POLICY as the Standard object draws); PS b2 = that draw's root 16, b6 = root 20
//!   of the donor source bank; t4 / t5 / t8 the Standard light grid; t34 / t37 the donor window's images;
//! * t30..t32: read only under `cb2[20].x & 16` (decal receiver bit of root 16); bound to a zero array, as the
//!   AlphaThreshold pass outside decal receiver windows (HOST POLICY);
//! * t43: one copy per frame of the HDR scene colour after the water and lava draws (the program refracts it);
//! * pass row states (STATIC). The constructor writes only textures and two constant records
//!   to its pass-0x400000 row. For the other fields,
//!   the row keeps the initializer defaults: blend disabled on every target, fill SOLID, cull BACK with
//!   FrontCounterClockwise, depth enabled / write / GREATER, stencil off, triangle list. The port: cull BACK (CCW
//!   front, as every model pass) and the mirrored variant cull FRONT for mirrored placements;
//! * draw order: the 0x400000 executor draws its item list in list order (no sort by technique), so glass, water and
//!   lava items interleave by that order; how the list is ordered is UNRESOLVED. The port draws glass after the water
//!   and lava draws, the map placements first.
//!
//! Memory: programs, pipelines and samplers are shared; per glass group one b4 buffer and the model's maps (shared
//! payload views); per (group, bind) one pair of bind groups, cached while drawn.
//! Off: `D2R_GLASS=0` (the groups stay refused, as before).
use crate::map_actor::glass::{self as ga, GlassDraw, GlassMaterialGpu, GlassSource};
use crate::map_environment::OriginalSampler;
use crate::map_water::{Kind, Refl, dynamic, layout_entry, reflect, sampler_desc, target};
use crate::{Error, Result, need};
use d2r_map::generation::window_packets::glass as gl;
use d2r_shader_iridia::{self as shader, caller_projection::map_glass, resource_contract as rc, stage_link::*};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use wgpu::util::DeviceExt;

fn bad(e: impl ToString) -> Error {
    Error::Invalid(format!("glass: {}", e.to_string()))
}
type Read<'a> = dyn FnMut(&str) -> Result<Vec<u8>> + 'a;

/// The Water source-null set bound as typed NULL descriptors (`map_glass` NULLS).
pub const NULL_IMAGES: [u32; 8] = [33, 39, 40, 44, 45, 46, 47, 48];
/// The scene-colour image of the PS (t43): its own group, so the per-draw groups never change with the target.
pub const SCENE_IMAGE: u32 = 43;
const FRAME_GROUP: u32 = 2;
/// The decal arrays `ps_glass_p` declares (read under the decal receiver bit only).
pub const DECAL_ARRAYS: [u32; 3] = [30, 31, 32];
/// (VS key, PS key) pairs the constructor can select with SKINNING_MODE 0.
pub const PAIRS: [(u32, u32); 4] = [(0, 0), (1, 1), (0, 4), (1, 5)];

/// One prepared original pair.
pub struct GlassProgram {
    pub vs_key: u32,
    pub ps_key: u32,
    pub pair: Arc<shader::PreparedGraphics>,
    pub receipt: Value,
}
/// Prepared original glass programs (once, shared by every glass draw).
pub struct GlassPrograms {
    pub programs: Vec<GlassProgram>,
    /// Pairs that did not prepare, with the reason (their groups are not drawn; logged).
    pub withheld: Vec<String>,
    pub receipt: Value,
}
impl GlassPrograms {
    /// `read(path)`: installed original resource bytes. The pairs prepare in parallel (glass2: the translator
    /// serves concurrent requests; one pair after the other cost about 5 s on a cold cache).
    pub fn prepare(read: &mut Read<'_>, limits: &wgpu::Limits) -> Result<Self> {
        let t0 = std::time::Instant::now();
        let (vb, pb) = (read(gl::VS_BIN)?, read(gl::PS_BIN)?);
        let results: Vec<((u32, u32), std::result::Result<GlassProgram, String>)> = std::thread::scope(|s| {
            let jobs: Vec<_> = PAIRS
                .iter()
                .map(|&(vk, pk)| {
                    let (vb, pb) = (&vb, &pb);
                    let h = std::thread::Builder::new().name(format!("1211 glass pair {vk}/{pk}")).spawn_scoped(s, move || prepare_pair(vb, pb, vk, pk, limits).map_err(|e| e.to_string()));
                    ((vk, pk), h)
                })
                .collect();
            jobs.into_iter()
                .map(|(k, h)| (k, h.map_err(|e| format!("thread: {e}")).and_then(|h| h.join().unwrap_or_else(|_| Err("prepare panicked".into())))))
                .collect()
        });
        let mut programs = vec![];
        let mut withheld = vec![];
        for ((vk, pk), r) in results {
            match r {
                Ok(p) => programs.push(p),
                Err(e) => withheld.push(format!("vs key {vk} / ps key {pk}: {e}")),
            }
        }
        need(!programs.is_empty(), &format!("no glass pair prepared: {withheld:?}"))?;
        let receipt = json!({"profile": map_glass::PROFILE, "pairs": programs.iter().map(|p| p.receipt.clone()).collect::<Vec<_>>(), "withheld": withheld, "prepare_ms": t0.elapsed().as_secs_f64() * 1e3, "parallel": true});
        Ok(Self { programs, withheld, receipt })
    }
}

/// The process-wide prepared glass programs (one preparation per shader root and limits, shared by every
/// world opened in this process). Filled by [`preload`] (character select, the scene's preloads) or by the first
/// [`programs`] call.
type Prepared = std::result::Result<Arc<GlassPrograms>, String>;
struct Slot {
    root: PathBuf,
    limits: wgpu::Limits,
    state: Arc<(Mutex<Option<Prepared>>, Condvar)>,
    started: std::time::Instant,
}
static SLOT: Mutex<Option<Slot>> = Mutex::new(None);

fn prepare_at(shader_root: &Path, limits: &wgpu::Limits) -> Prepared {
    let mut read = |p: &str| -> Result<Vec<u8>> { d2r_assets::gamefiles::read_under(shader_root, p).map_err(|e| bad(format!("{p}: {e:?}"))) };
    GlassPrograms::prepare(&mut read, limits).map(Arc::new).map_err(|e| e.to_string())
}

/// Starts preparing the glass programs of `shader_root` on a thread of its own (nothing when they are prepared or
/// preparing already for the same root and limits). `why`: the caller, for the console.
pub fn preload(shader_root: &Path, limits: &wgpu::Limits, why: &str) {
    if !crate::map_actor::glass::glass_on() {
        return;
    }
    let mut slot = SLOT.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|s| s.root == shader_root && s.limits == *limits) {
        return;
    }
    let state: Arc<(Mutex<Option<Prepared>>, Condvar)> = Arc::default();
    let (root, l, st) = (shader_root.to_path_buf(), limits.clone(), state.clone());
    let spawned = std::thread::Builder::new().name("1211 glass programs preload".into()).spawn(move || {
        let t0 = std::time::Instant::now();
        let r = prepare_at(&root, &l);
        match &r {
            Ok(p) => println!("1211 glass programs preloaded: {} pairs in {:.0} ms ({} withheld)", p.programs.len(), t0.elapsed().as_secs_f64() * 1e3, p.withheld.len()),
            Err(e) => println!("1211 glass programs preload WITHHELD ({e}); prepared again when the glass pass loads"),
        }
        let (m, c) = &*st;
        *m.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        c.notify_all();
    });
    match spawned {
        Ok(_) => {
            println!("1211 glass programs preload started ({why})");
            *slot = Some(Slot { root: shader_root.to_path_buf(), limits: limits.clone(), state, started: std::time::Instant::now() });
        }
        Err(e) => println!("1211 glass programs preload not started ({e})"),
    }
}

/// The prepared glass programs of `shader_root`: the preloaded ones (waiting for a preload still running), else
/// prepared here and kept for the process. A failed preparation is not kept (the next call prepares again).
pub fn programs(shader_root: &Path, limits: &wgpu::Limits) -> Result<Arc<GlassPrograms>> {
    let found = {
        let slot = SLOT.lock().unwrap_or_else(|e| e.into_inner());
        slot.as_ref().filter(|s| s.root == shader_root && s.limits == *limits).map(|s| (s.state.clone(), s.started))
    };
    let (state, started) = match found {
        Some(f) => f,
        None => {
            preload(shader_root, limits, "glass pass load");
            let slot = SLOT.lock().unwrap_or_else(|e| e.into_inner());
            match slot.as_ref().filter(|s| s.root == shader_root && s.limits == *limits) {
                Some(s) => (s.state.clone(), s.started),
                None => return prepare_at(shader_root, limits).map_err(bad),
            }
        }
    };
    let t0 = std::time::Instant::now();
    let (m, c) = &*state;
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    while g.is_none() {
        g = c.wait(g).unwrap_or_else(|e| e.into_inner());
    }
    let r = g.clone().expect("prepared");
    drop(g);
    println!("1211 glass programs taken: waited {:.0} ms, {:.0} ms after the preload started", t0.elapsed().as_secs_f64() * 1e3, started.elapsed().as_secs_f64() * 1e3);
    if r.is_err() {
        let mut slot = SLOT.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|s| Arc::ptr_eq(&s.state, &state)) {
            *slot = None;
        }
    }
    r.map_err(bad)
}

/// The raster state of the glass pipelines: cull BACK (the pass row default, CCW front as every model
/// pass), the mirrored variant cull FRONT (`map_standard::mirrored_primitive`). Diagnostic only:
/// `D2R_GLASS_CULL=0` draws both faces (the glass-material port).
pub fn glass_primitive(mirrored: bool) -> wgpu::PrimitiveState {
    static CULL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let cull = *CULL.get_or_init(|| {
        let on = std::env::var("D2R_GLASS_CULL").map_or(true, |v| v.trim() != "0");
        if !on {
            println!("1211 glass cull OFF (D2R_GLASS_CULL=0, diagnostic; the pass row culls BACK)");
        }
        on
    });
    let base = wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Ccw, cull_mode: cull.then_some(wgpu::Face::Back), ..Default::default() };
    if mirrored && cull { crate::map_standard::mirrored_primitive(base) } else { base }
}

/// The source pair, caller contracts and the translated pair of one (VS key, PS key).
pub fn prepare_pair(vb: &[u8], pb: &[u8], vs_key: u32, ps_key: u32, limits: &wgpu::Limits) -> Result<GlassProgram> {
    let vs = crate::alpha_threshold::source(gl::VS_BIN, vb, vs_key, shader::Stage::Vertex).map_err(bad)?;
    let ps = crate::alpha_threshold::source(gl::PS_BIN, pb, ps_key, shader::Stage::Fragment).map_err(bad)?;
    let vc = crate::alpha_threshold::contract(&vs, 0).map_err(bad)?;
    let mut pc = crate::alpha_threshold::contract(&ps, 1).map_err(bad)?;
    for r in &mut pc.resources {
        if r.class == rc::RegisterClass::ShaderResource && r.register == SCENE_IMAGE {
            r.group = FRAME_GROUP;
        }
    }
    let declared: Vec<u32> = pc.resources.iter().filter(|r| matches!(r.resource, rc::ResourceContractKind::Texture { .. })).map(|r| r.register).collect();
    let missing: Vec<u32> = NULL_IMAGES.iter().chain(&[10, 11, 12, SCENE_IMAGE]).copied().filter(|s| !declared.contains(s)).collect();
    need(missing.is_empty(), &format!("ps_glass_p key {ps_key} declares the glass images (missing {missing:?})"))?;
    let cap = map_glass::MapGlassCapability::seal(&vs, &ps, &NULL_IMAGES).map_err(bad)?;
    let projected = shader::projected_caller_contract(&ps, &pc, cap.projection()).map_err(bad)?;
    let draw = DrawContract { revision: DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 };
    let pair = shader::prepare_controlled_graphics(map_glass::PROFILE, &vs, &ps, &vc, &projected, &draw, &target(limits, false), Some(cap.projection())).map_err(bad)?;
    pair.validate_for_profile(map_glass::PROFILE, vs.identity(), ps.identity()).map_err(bad)?;
    pair.validate_artifact().map_err(bad)?;
    let id = |s: &shader::SourceShader| json!({"path": s.identity().path, "offset": s.identity().offset, "bytes": s.identity().byte_count, "dxbc_sha256": s.identity().dxbc_sha256});
    let receipt = json!({"vs_key": vs_key, "ps_key": ps_key, "vertex": id(&vs), "fragment": id(&ps), "authority": cap.receipt(), "declared_images": declared, "null_images": NULL_IMAGES});
    Ok(GlassProgram { vs_key, ps_key, pair: Arc::new(pair), receipt })
}

struct Pipe {
    pipeline: wgpu::RenderPipeline,
    /// The mirrored raster variant (cull FRONT) for mirrored map placements.
    mirrored: wgpu::RenderPipeline,
    layouts: [wgpu::BindGroupLayout; 3],
    vs: Vec<Refl>,
    ps: Vec<Refl>,
    /// Dynamic VS bank bindings in binding order (binding 0 = the instance's root 0).
    vs_dyn: Vec<u32>,
    n1: usize,
    g2: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}
struct Cached {
    g0: wgpu::BindGroup,
    g1: wgpu::BindGroup,
    /// Keeps the keyed allocations alive (the key is their addresses).
    _keep: (Arc<GlassMaterialGpu>, Arc<GlassSource>),
    last: u64,
}

/// The glass pass of the world scene (one pipeline per prepared pair, shared samplers).
pub struct GlassPass {
    pipes: BTreeMap<(u32, u32), Pipe>,
    samplers: BTreeMap<u32, wgpu::Sampler>,
    draw_word: wgpu::Buffer,
    zero_array: wgpu::TextureView,
    scene: Option<(wgpu::Texture, wgpu::TextureView)>,
    cache: HashMap<(usize, usize, (u32, u32)), Cached>,
    frame: u64,
    frames_drawn: u64,
    draws_last_frame: usize,
    unprepared: BTreeSet<(u32, u32)>,
    failed: BTreeSet<String>,
    pub receipt: Value,
}

impl GlassPass {
    /// `samplers`: the original global sampler table.
    pub fn load(device: &wgpu::Device, queue: &wgpu::Queue, programs: &GlassPrograms, samplers: &[OriginalSampler], hdr_format: wgpu::TextureFormat) -> Result<Self> {
        let t0 = std::time::Instant::now();
        let mut pipes = BTreeMap::new();
        let mut sampler_map = BTreeMap::new();
        let mut rows = vec![];
        let mut withheld = programs.withheld.clone();
        // The pipelines (and their shader compiles) of the pairs are created in parallel.
        let built: Vec<Result<Pipe>> = std::thread::scope(|s| {
            let jobs: Vec<_> = programs.programs.iter().map(|p| std::thread::Builder::new().name(format!("1211 glass pipeline {}/{}", p.vs_key, p.ps_key)).spawn_scoped(s, move || Self::pipe(device, p, hdr_format))).collect();
            jobs.into_iter().map(|h| h.map_err(|e| bad(format!("thread: {e}"))).and_then(|h| h.join().unwrap_or_else(|_| Err(bad("pipeline creation panicked"))))).collect()
        });
        for (p, built) in programs.programs.iter().zip(built) {
            match built {
                Ok(pipe) => {
                    for r in pipe.vs.iter().chain(&pipe.ps) {
                        if let Kind::Sampler { comparison } = r.kind {
                            let s = r.binding - 96;
                            if sampler_map.contains_key(&s) {
                                continue;
                            }
                            let o = samplers.iter().find(|o| o.register == s).ok_or_else(|| bad(format!("original sampler s{s} absent")))?;
                            need((o.filter & 0x80 != 0) == comparison, &format!("s{s}: comparison filter matches the declaration"))?;
                            sampler_map.insert(s, device.create_sampler(&sampler_desc(o)?));
                        }
                    }
                    rows.push(json!({"vs_key": p.vs_key, "ps_key": p.ps_key, "vs_bindings": pipe.vs.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>(),
                        "ps_bindings": pipe.ps.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>()}));
                    pipes.insert((p.vs_key, p.ps_key), pipe);
                }
                Err(e) => withheld.push(format!("pipeline vs key {} / ps key {}: {e}", p.vs_key, p.ps_key)),
            }
        }
        need(!pipes.is_empty(), &format!("no glass pipeline: {withheld:?}"))?;
        let draw_word = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1211 original draw base 0"), contents: &d2r_shader::draw::uniform_bytes(0), usage: wgpu::BufferUsages::UNIFORM });
        let zero = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("1211 glass zero decal array (t30..t32)"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                texture_binding_view_dimension: None,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &[0; 4],
        );
        let zero_array = zero.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
        for w in &withheld {
            println!("1211 glass WITHHELD: {w}");
        }
        let receipt = json!({
            "programs": programs.receipt, "pipelines": rows, "withheld": withheld,
            "static": ["b4 rows 0..3 = constructor block (IOR, tint, distance override; forward scattering; mesh bbMin / bbMax)", "t10 Albedo / t11 Normal / t12 ORM / t13 Mask / t14 Thickness (constructor slot order)",
                "pass row 0x400000 keeps the row initializer defaults (the constructor writes no state record): blend disabled, fill solid, cull BACK, FrontCounterClockwise, depth enabled / write / GREATER, stencil off, triangle list",
                "mirrored placements: cull FRONT (the model passes' mirrored variant)"],
            "hypotheses": ["PS b2 / b6, t34 / t37: the instance's Standard draw inputs (donor window)"],
            "unresolved": ["draw order: the 0x400000 executor draws its item list in list order; the list order was not traced (port: after the lava draws, map placements first)",
                "t30..t32 decal arrays: read only under the decal receiver bit; whether retail glass receives decals was not checked (port: zero arrays, no decal reaches glass)"],
            "host_policy": ["frame / camera / light roots = the Standard draw's bank ring offsets of the same instance (map placements: the lava pass donor rule)"],
            "authority": map_glass::PROFILE,
            "load_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        println!("1211 glass pass: {} pipelines ({:?}), {} WITHHELD, programs {:.0} ms, load {:.0} ms", pipes.len(), pipes.keys().collect::<Vec<_>>(), withheld.len(),
            programs.receipt["prepare_ms"].as_f64().unwrap_or(0.), t0.elapsed().as_secs_f64() * 1e3);
        Ok(Self { pipes, samplers: sampler_map, draw_word, zero_array, scene: None, cache: HashMap::new(), frame: 0, frames_drawn: 0, draws_last_frame: 0, unprepared: BTreeSet::new(), failed: BTreeSet::new(), receipt })
    }

    fn pipe(device: &wgpu::Device, p: &GlassProgram, hdr_format: wgpu::TextureFormat) -> Result<Pipe> {
        let vs = reflect(&p.pair.vertex, naga::ShaderStage::Vertex)?;
        let ps = reflect(&p.pair.fragment, naga::ShaderStage::Fragment)?;
        need(vs.bindings.iter().all(|r| r.group == 0) && ps.bindings.iter().all(|r| r.group == 1 || r.group == FRAME_GROUP || r.group == 0 && r.binding == 127), "glass bindings in groups 0/1/2")?;
        // vs_glass_v SKINNING_MODE 0 reads Position (0), Normal (1), Tangent (2), TextureCoordinates0 (3) of raw20.
        need(vs.locations.contains(&0) && vs.locations.iter().all(|l| *l < 4), &format!("glass VS reads raw20 locations within 0..3 (actual {:?})", vs.locations))?;
        need(ps.locations == [0], &format!("glass PS writes o0 only (actual {:?})", ps.locations))?;
        let mut e = [vec![], vec![], vec![]];
        for r in &vs.bindings {
            e[r.group as usize].push(layout_entry(r, wgpu::ShaderStages::VERTEX));
        }
        for r in &ps.bindings {
            if let Some(x) = e[r.group as usize].iter_mut().find(|x| x.binding == r.binding) {
                x.visibility |= wgpu::ShaderStages::FRAGMENT;
            } else {
                e[r.group as usize].push(layout_entry(r, wgpu::ShaderStages::FRAGMENT));
            }
        }
        let dynamic_count = e.iter().flatten().filter(|x| matches!(x.ty, wgpu::BindingType::Buffer { has_dynamic_offset: true, .. })).count();
        need(dynamic_count as u32 <= device.limits().max_dynamic_uniform_buffers_per_pipeline_layout, "glass dynamic bank roots within the device limit")?;
        let layouts = e.map(|e| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("1211 glass group"), entries: &e }));
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("1211 glass"), bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1]), Some(&layouts[2])], immediate_size: 0 });
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let vm = crate::iridia_pipeline::create_shader_module(device, p.pair.vertex.payload(), naga::ShaderStage::Vertex, &vs.entry)?;
        let fm = crate::iridia_pipeline::create_shader_module(device, p.pair.fragment.payload(), naga::ShaderStage::Fragment, &ps.entry)?;
        let attrs: Vec<wgpu::VertexAttribute> = crate::map_standard::RAW20
            .iter()
            .enumerate()
            .map(|(i, (f, o))| {
                Ok(wgpu::VertexAttribute {
                    format: match f {
                        d2r_map::renderer_prep::VertexFormat::Snorm16x4 => wgpu::VertexFormat::Snorm16x4,
                        d2r_map::renderer_prep::VertexFormat::Snorm8x4 => wgpu::VertexFormat::Snorm8x4,
                        d2r_map::renderer_prep::VertexFormat::Float16x2 => wgpu::VertexFormat::Float16x2,
                        other => return Err(bad(format!("raw20 format {other:?}"))),
                    },
                    offset: *o as u64,
                    shader_location: i as u32,
                })
            })
            .collect::<Result<_>>()?;
        let make = |mirrored: bool| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(if mirrored { "1211 original glass (forward, pass 0x400000, mirrored)" } else { "1211 original glass (forward, pass 0x400000)" }),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &vm,
                entry_point: Some(&vs.entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
            },
            primitive: glass_primitive(mirrored),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::scene_marks::scene_depth_format(device),
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &fm, entry_point: Some(&ps.entry), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: hdr_format, blend: None, write_mask: wgpu::ColorWrites::ALL })] }),
            multiview_mask: None,
            cache: None,
        });
        let pipeline = make(false);
        let mirrored = make(true);
        if let Some(err) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("glass pipeline: {err}")));
        }
        let mut vs_dyn: Vec<u32> = vs.bindings.iter().filter(|r| dynamic(r.group, r.binding) && matches!(r.kind, Kind::Uniform(_))).map(|r| r.binding).collect();
        vs_dyn.sort_unstable();
        let n1 = ps.bindings.iter().filter(|r| r.group == 1 && dynamic(r.group, r.binding) && matches!(r.kind, Kind::Uniform(_))).count();
        Ok(Pipe { pipeline, mirrored, layouts, vs: vs.bindings, ps: ps.bindings, vs_dyn, n1, g2: None })
    }

    fn bind(&self, device: &wgpu::Device, pipe: &Pipe, m: &GlassMaterialGpu, s: &GlassSource) -> Result<(wgpu::BindGroup, wgpu::BindGroup)> {
        let ring_root = |r: u64| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &s.ring, offset: r * 1536, size: wgpu::BufferSize::new(1536) });
        let sampler = |b: u32| self.samplers.get(&(b - 96)).ok_or_else(|| bad(format!("sampler s{}", b - 96)));
        let tex = |slot: u32| -> Result<&wgpu::TextureView> {
            if let Some((_, v)) = m.images.iter().find(|(t, _)| *t == slot) {
                return Ok(v);
            }
            if DECAL_ARRAYS.contains(&slot) {
                return Ok(&self.zero_array);
            }
            s.donor_images.iter().find(|(t, _)| *t == slot).map(|(_, v)| v).ok_or_else(|| bad(format!("{}: no image for t{slot}", m.label)))
        };
        let mut e0 = vec![];
        for r in &pipe.vs {
            let res = match (r.binding, &r.kind) {
                (0 | 3 | 10, Kind::Uniform(_)) => ring_root(r.binding as u64),
                (4, Kind::Uniform(_)) => m.cb4.as_entire_binding(),
                (127, Kind::Uniform(_)) => self.draw_word.as_entire_binding(),
                (b, Kind::Sampler { .. }) if b >= 96 => wgpu::BindingResource::Sampler(sampler(b)?),
                _ => return Err(bad(format!("unbound glass VS binding {r:?}"))),
            };
            e0.push(wgpu::BindGroupEntry { binding: r.binding, resource: res });
        }
        let mut e1 = vec![];
        for r in pipe.ps.iter().filter(|r| r.group != FRAME_GROUP) {
            if r.group == 0 {
                if !e0.iter().any(|x| x.binding == r.binding) {
                    e0.push(wgpu::BindGroupEntry { binding: r.binding, resource: self.draw_word.as_entire_binding() });
                }
                continue;
            }
            let res = match (r.binding, &r.kind) {
                (0 | 1 | 3 | 10, Kind::Uniform(_)) => ring_root(14 + r.binding as u64),
                (2, Kind::Uniform(_)) => s.root16.as_entire_binding(),
                (4, Kind::Uniform(_)) => m.cb4.as_entire_binding(),
                (6, Kind::Uniform(_)) => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &s.source, offset: 20 * 1536, size: wgpu::BufferSize::new(1536) }),
                (36, Kind::Storage { .. }) => s.lights[0].as_entire_binding(),
                (37, Kind::Storage { .. }) => s.lights[1].as_entire_binding(),
                (40, Kind::Storage { .. }) => s.lights[2].as_entire_binding(),
                (b, Kind::Texture { .. }) if (32..96).contains(&b) => wgpu::BindingResource::TextureView(tex(b - 32)?),
                (b, Kind::Sampler { .. }) if b >= 96 => wgpu::BindingResource::Sampler(sampler(b)?),
                _ => return Err(bad(format!("unbound glass PS binding {r:?}"))),
            };
            e1.push(wgpu::BindGroupEntry { binding: r.binding, resource: res });
        }
        if pipe.vs.iter().any(|r| r.binding == 127) && !e0.iter().any(|x| x.binding == 127) {
            e0.push(wgpu::BindGroupEntry { binding: 127, resource: self.draw_word.as_entire_binding() });
        }
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let g0 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1211 glass VS"), layout: &pipe.layouts[0], entries: &e0 });
        let g1 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1211 glass PS"), layout: &pipe.layouts[1], entries: &e1 });
        if let Some(err) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("{}: bind groups: {err}", m.label)));
        }
        Ok((g0, g1))
    }

    /// Record this frame's glass draws: `env` (the map placements, glass2), then the draws queued by this
    /// frame's Standard props pass; one HDR scene-colour copy (t43) before them. Returns the draws recorded.
    pub fn encode(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture, hdr_v: &wgpu::TextureView, depth_v: &wgpu::TextureView, env: Vec<GlassDraw>) -> Result<usize> {
        self.frame += 1;
        self.draws_last_frame = 0;
        let mut draws: Vec<GlassDraw> = env;
        draws.extend(ga::take_frame());
        if draws.is_empty() {
            return Ok(0);
        }
        let size = hdr.size();
        if self.scene.as_ref().is_none_or(|(t, _)| t.size() != size || t.format() != hdr.format()) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("1211 glass t43 scene colour copy"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: hdr.format(),
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                texture_binding_view_dimension: None,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            self.scene = Some((texture, view));
            for p in self.pipes.values_mut() {
                p.g2 = None;
            }
        }
        let (scene_t, scene_v) = self.scene.as_ref().unwrap();
        encoder.copy_texture_to_texture(hdr.as_image_copy(), scene_t.as_image_copy(), size);
        for p in self.pipes.values_mut() {
            if p.g2.is_none() {
                let mut e2 = vec![];
                for r in p.ps.iter().filter(|r| r.group == FRAME_GROUP) {
                    need(r.binding == 32 + SCENE_IMAGE, &format!("frame image binding {}", r.binding))?;
                    e2.push(wgpu::BindGroupEntry { binding: r.binding, resource: wgpu::BindingResource::TextureView(scene_v) });
                }
                p.g2 = Some((scene_v.clone(), device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1211 glass frame image"), layout: &p.layouts[2], entries: &e2 })));
            }
        }
        // Bind groups for this frame's (group, bind) pairs.
        for d in &draws {
            let pk = (d.material.vs_key, d.material.ps_key);
            let key = (Arc::as_ptr(&d.material) as usize, Arc::as_ptr(&d.source) as usize, pk);
            if let Some(c) = self.cache.get_mut(&key) {
                c.last = self.frame;
                continue;
            }
            let Some(pipe) = self.pipes.get(&pk) else {
                if self.unprepared.insert(pk) {
                    println!("1211 glass WITHHELD: {} needs vs key {} / ps key {} (not prepared)", d.material.label, pk.0, pk.1);
                }
                continue;
            };
            match self.bind(device, pipe, &d.material, &d.source) {
                Ok((g0, g1)) => {
                    self.cache.insert(key, Cached { g0, g1, _keep: (d.material.clone(), d.source.clone()), last: self.frame });
                }
                Err(e) => {
                    if self.failed.insert(d.material.label.clone()) {
                        println!("1211 glass WITHHELD: {e}");
                    }
                }
            }
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("1211 original glass pass 0x400000"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: hdr_v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: depth_v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: None }),
            ..Default::default()
        });
        let mut current: Option<((u32, u32), bool)> = None;
        let mut o0 = Vec::with_capacity(4);
        let mut o1 = Vec::with_capacity(4);
        for d in &draws {
            let pk = (d.material.vs_key, d.material.ps_key);
            let key = (Arc::as_ptr(&d.material) as usize, Arc::as_ptr(&d.source) as usize, pk);
            let (Some(pipe), Some(c)) = (self.pipes.get(&pk), self.cache.get(&key)) else { continue };
            if current != Some((pk, d.mirrored)) {
                pass.set_pipeline(if d.mirrored { &pipe.mirrored } else { &pipe.pipeline });
                pass.set_bind_group(2, &pipe.g2.as_ref().unwrap().1, &[]);
                current = Some((pk, d.mirrored));
            }
            o0.clear();
            o0.extend(pipe.vs_dyn.iter().map(|b| if *b == 0 { d.root0 } else { d.frame }));
            o1.clear();
            o1.resize(pipe.n1, d.frame);
            pass.set_bind_group(0, &c.g0, &o0);
            pass.set_bind_group(1, &c.g1, &o1);
            pass.set_vertex_buffer(0, d.vb.slice(..));
            pass.set_index_buffer(d.ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
            self.draws_last_frame += 1;
        }
        drop(pass);
        let frame = self.frame;
        self.cache.retain(|_, c| frame - c.last < 600);
        self.frames_drawn += 1;
        Ok(self.draws_last_frame)
    }

    pub fn frames_drawn(&self) -> u64 {
        self.frames_drawn
    }
    pub fn draws_last_frame(&self) -> usize {
        self.draws_last_frame
    }
    /// Receipt with this run's counters.
    pub fn report(&self) -> Value {
        let mut r = self.receipt.clone();
        r["frames_drawn"] = self.frames_drawn.into();
        r["draws_last_frame"] = self.draws_last_frame.into();
        r["bind_groups"] = self.cache.len().into();
        r["unprepared"] = self.unprepared.iter().map(|k| format!("{k:?}")).collect::<Vec<_>>().into();
        r["failed"] = self.failed.iter().cloned().collect::<Vec<_>>().into();
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every glass pair the constructor selects (VS 0/1 with PS 0, 1, 4, 5) prepares from the
    /// installed programs through the translator, with the glass images and t43 declared. Reads `D2R_GAME_FILES`.
    #[test]
    fn installed_glass_pairs_prepare() {
        let g = d2r_assets::gamefiles::require();
        let (vb, pb) = (g.read(gl::VS_BIN).unwrap(), g.read(gl::PS_BIN).unwrap());
        let limits = wgpu::Limits::default();
        let mut failed = vec![];
        for (vk, pk) in PAIRS {
            let t0 = std::time::Instant::now();
            match prepare_pair(&vb, &pb, vk, pk, &limits) {
                Ok(p) => println!("glass pair vs {vk} ps {pk} prepared in {:?}: {}", t0.elapsed(), p.receipt),
                Err(e) => failed.push(format!("vs {vk} ps {pk}: {e:?}")),
            }
        }
        assert!(failed.is_empty(), "glass pairs refused: {failed:#?}");
        // The process-wide slot prepares the four pairs once (in parallel) under the glass profile and
        // hands the same programs to every later caller.
        let root = std::path::Path::new("glass2-shader-root");
        let t0 = std::time::Instant::now();
        preload(root, &limits, "test");
        let a = programs(root, &limits).unwrap();
        println!("glass2 slot: {} pairs in {:?} (parallel), receipt {}", a.programs.len(), t0.elapsed(), a.receipt);
        let b = programs(root, &limits).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "one preparation per process");
        assert_eq!(a.programs.len(), PAIRS.len());
        assert!(a.withheld.is_empty());
        assert_eq!(a.receipt["profile"], map_glass::PROFILE);
        assert_eq!(map_glass::PROFILE, "map-glass-typed-null1211-v1");
        for p in &a.programs {
            assert_eq!(p.receipt["authority"]["profile"], map_glass::PROFILE, "vs {} ps {}", p.vs_key, p.ps_key);
            assert_eq!(p.receipt["authority"]["null_images"], json!(NULL_IMAGES));
        }
    }

    /// The pass row's raster state (cull BACK, FrontCounterClockwise) and the mirrored variant.
    #[test]
    fn glass_raster_follows_the_pass_row() {
        let n = glass_primitive(false);
        assert_eq!((n.topology, n.front_face, n.cull_mode, n.polygon_mode), (wgpu::PrimitiveTopology::TriangleList, wgpu::FrontFace::Ccw, Some(wgpu::Face::Back), wgpu::PolygonMode::Fill));
        let m = glass_primitive(true);
        assert_eq!((m.front_face, m.cull_mode), (wgpu::FrontFace::Ccw, Some(wgpu::Face::Front)));
    }
}
