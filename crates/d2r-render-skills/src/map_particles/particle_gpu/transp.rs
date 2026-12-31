//! transp (OP3 lower-GPU support): the original Transparency Quality reduced-resolution transparent particle
//! passes on the map particle path. Rules: `d2r_quality::transparency` (STATIC unless marked there).
//!
//! Selector: `D2R_TRANSPARENCY_QUALITY` = `high` / `very-high` / `ultra` or the stored value 3..5
//! (`d2r_quality::Row::TransparencyQuality`). Ultra (the default) builds nothing here: every draw stays on
//! the former full-resolution path, byte for byte.
//!
//! Below Ultra, per frame:
//! 1. depth mips: the translated original `vs_fullscreen_v` + `ps_generate_depth_mips_p` (checkerboard min/max
//!    of a 2x2 gather) write a half-size depth from the scene depth, and a quarter-size depth from that;
//! 2. per level L (quarter, then half): the weighted draws of level L into the level's sum / revealage
//!    (cleared 0 / 1) and the additive draws into the level's additive target (cleared 0), with the level's
//!    depth read-only, the level's viewport, and the soft-depth reciprocal of the level's extent;
//! 3. the full weighted pass as before (level-0 draws), then "Additive Tonemap L" (translated
//!    `vs_additive_tonemap` + `ps_additive_tonemap`) and "Upsample L->L-1" (translated
//!    `vs_transparent_upsample` + `ps_transparent_upsample`), for L = 2 then 1, into the next level's sum,
//!    revealage and additive target;
//! 4. the original resolve with t13 = the full-size additive target the last upsample wrote (the former path
//!    binds a 1x1 zero there), then the full additive pass as before.
//!
//! Labelled choices (UNRESOLVED in the original, see the wiki page "Options quality tiers"):
//! - upsample permutation 0 (low quality, three outputs); the UPSAMPLE_QUALITY default was not read;
//! - upsample blend: sum ONE+ONE, revealage RGB ZERO+SRC_COLOR and alpha ZERO+SRC_ALPHA (products of the two
//!   levels' transmittance), additive ONE+ONE;
//! - level extents `floor(size / 2)` per level; tonemap target at the level's extent and the HDR format;
//! - s1 linear clamp, s3 point clamp; `vs_fullscreen_v` CB3 = the resolve's host constants (rows 2/3: uv scale 1,
//!   offset 0);
//! - draws through the posed caster depth (Paladin auras) and opaque draws stay at level 0;
//! - lit draws: the lit PS CB3 rows 0..2 values equal to the full extent or its reciprocal are replaced by the
//!   level's (HYPOTHESIS: those rows address the light tiles from SV_Position).
//! - Bestiary previews keep the full path (gameplay preparation only).
use super::*;
use d2r_quality::transparency::{self as tq, Tier};

/// The selected tier (read once).
pub(super) fn tier() -> Tier {
    static T: std::sync::OnceLock<Tier> = std::sync::OnceLock::new();
    *T.get_or_init(|| Tier::from_stored(d2r_quality::QualitySettings::from_process_env().transparency_quality))
}

const PROFILE: &str = "map-original-transparent-levels";
const VS_FULLSCREEN: &str = "data/hd/shaders/vs_fullscreen_v.bin";
const PS_DEPTH_MIPS: &str = "data/hd/shaders/ps_generate_depth_mips_p.bin";
const VS_TONEMAP: &str = "data/hd/shaders/vs_additive_tonemap.bin";
const PS_TONEMAP: &str = "data/hd/shaders/ps_additive_tonemap.bin";
const VS_UPSAMPLE: &str = "data/hd/shaders/vs_transparent_upsample.bin";
const PS_UPSAMPLE: &str = "data/hd/shaders/ps_transparent_upsample.bin";
/// Upsample permutation (labelled choice: low quality, three outputs).
pub(super) const UPSAMPLE_PERMUTATION: u32 = 0;
const CB: u64 = 256;

/// One translated pair as WGSL text in the resolve09 namespace (CB b = register, t 32 + register, s 64 + register;
/// group 0 = VS, group 1 = PS).
pub(super) struct PairText {
    pub(super) name: &'static str,
    pub(super) vs: String,
    pub(super) ps: String,
}

fn dxbc(bin: &[u8], what: &str, permutation: u32) -> std::result::Result<Vec<u8>, String> {
    let r = d2r_assets::shader_container::ShaderResource::parse(bin).map_err(|e| format!("{what}: {}", e.0))?;
    Ok(r.dxbc(permutation).map_err(|e| format!("{what}: {}", e.0))?.to_vec())
}
fn source(bytes: &[u8], stage: Stage) -> std::result::Result<SourceShader, String> {
    let hash = d2r_shader_iridia::sha256(bytes);
    let id = SourceIdentity { path: format!("retained-source/{hash}.dxbc"), resource_sha256: hash.clone(), resource_bytes: bytes.len() as u64, offset: 0, byte_count: bytes.len() as u64, dxbc_sha256: hash, stage };
    let owned = bytes.to_vec();
    d2r_shader_iridia::extract_original(&id, |_| Ok(owned)).map_err(|e| e.to_string())
}
fn target() -> d2r_shader_iridia::TargetContract {
    d2r_shader_iridia::TargetContract {
        revision: "d2r-iridia50-target-v1".into(),
        backend: "vulkan".into(),
        max_bind_groups: 4,
        max_bindings_per_bind_group: 128,
        max_uniform_buffer_binding_size: 65536,
        max_storage_buffer_binding_size: 268_435_456,
        compute: None,
    }
}

/// Translates the three pairs from the installed containers: `read(path)` returns a container's bytes.
pub(super) fn translate(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>) -> std::result::Result<[PairText; 3], String> {
    use d2r_shader_iridia::stage_link::{DrawContract, DRAW_REVISION};
    let list = DrawContract { revision: DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 };
    let one = |name: &'static str, vs: &str, ps: &str, perm: u32| -> std::result::Result<PairText, String> {
        let v = source(&dxbc(&read(vs)?, vs, 0)?, Stage::Vertex)?;
        let f = source(&dxbc(&read(ps)?, ps, perm)?, Stage::Fragment)?;
        let c = crate::resolve_translate::contract;
        let pair = d2r_shader_iridia::prepare_graphics_pair(PROFILE, &v, &f, &c(&v, 0)?, &c(&f, 1)?, &list, &target(), None).map_err(|e| format!("{name}: {e}"))?;
        let text = |p: &d2r_shader_iridia::PreparedShader| p.wgsl().map(str::to_owned).map_err(|e| format!("{name}: {e}"));
        Ok(PairText { name, vs: text(&pair.vertex)?, ps: text(&pair.fragment)? })
    };
    Ok([
        one("depth mips", VS_FULLSCREEN, PS_DEPTH_MIPS, 0)?,
        one("additive tonemap", VS_TONEMAP, PS_TONEMAP, 0)?,
        one("transparent upsample", VS_UPSAMPLE, PS_UPSAMPLE, UPSAMPLE_PERMUTATION)?,
    ])
}

/// The level of every record of one effect, from its `effect.json` (source program, record part -> layer and
/// renderer) and the program's `General.DrawResolution` inputs. A record without that mapping stays full.
pub(super) fn effect_levels(effect: &ParticleEffect, tier: Tier) -> std::result::Result<(Vec<u8>, usize), String> {
    if let Some(d) = &effect.direct_pvm {
        let drs = tq::draw_resolutions(&d.program)?;
        let mut unmapped = 0;
        let levels = d
            .templates
            .iter()
            .map(|t| {
                let dr = drs.get(t.convert.layer).and_then(|l| l.get(t.convert.renderer as usize)).copied();
                unmapped += dr.is_none() as usize;
                tier.level(dr.unwrap_or(0))
            })
            .collect();
        return Ok((levels, unmapped));
    }
    let json = super::super::pack::with_files(&effect.bundle, |fs| fs.read(&effect.bundle.join("effect.json")).map_err(|e| e.to_string()))?;
    let json: serde_json::Value = serde_json::from_slice(&json).map_err(|e| format!("effect.json: {e}"))?;
    let Some(src) = json["source"].as_str() else { return Ok((vec![0; effect.records.len()], effect.records.len())) };
    let files = d2r_assets::gamefiles::active().ok_or("GameFiles inactive")?;
    let bytes = files.read(src).map_err(|e| format!("{src}: {}", e.0))?;
    let program = d2r_particles::pvm::EffectProgram::bind(&bytes).map_err(|e| format!("{src}: {e:?}"))?;
    let drs = tq::draw_resolutions(&program)?;
    let rows = json["records"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut unmapped = 0;
    let levels = effect
        .records
        .iter()
        .map(|r| {
            let row = rows.iter().find(|j| j["part"].as_u64() == Some(r.part as u64));
            let dr = row.and_then(|j| Some(*drs.get(j["layer"].as_u64()? as usize)?.get(j["renderer"].as_u64()? as usize)?));
            unmapped += dr.is_none() as usize;
            tier.level(dr.unwrap_or(0))
        })
        .collect();
    Ok((levels, unmapped))
}

/// Pipelines and constant inputs, built once (extent independent).
pub(super) struct Programs {
    mips: wgpu::RenderPipeline,
    tone: wgpu::RenderPipeline,
    up: wgpu::RenderPipeline,
    empty: wgpu::BindGroup,
    mips_vs: wgpu::BindGroup,
    quad20: wgpu::Buffer,
    quad16: wgpu::Buffer,
    point: wgpu::Sampler,
    linear: wgpu::Sampler,
}

/// Bind group layout of one stage from the WGSL's declared bindings of `group` (resolve09 namespace).
fn layout(device: &wgpu::Device, wgsl: &str, group: u32, stage: wgpu::ShaderStages, depth_source: bool) -> wgpu::BindGroupLayout {
    let entries: Vec<_> = crate::resolve_translate::declared_bindings(wgsl)
        .into_iter()
        .filter(|(g, _)| *g == group)
        .map(|(_, binding)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: stage,
            ty: match binding {
                0..32 => wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: NonZeroU64::new(CB) },
                32..64 => wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: !depth_source }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                _ => wgpu::BindingType::Sampler(if depth_source { wgpu::SamplerBindingType::NonFiltering } else { wgpu::SamplerBindingType::Filtering }),
            },
            count: None,
        })
        .collect();
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("transp translated stage"), entries: &entries })
}

/// Vertex attributes for the locations the vertex entry declares, all at offset 0 (the original quads feed only
/// ATTR0 and, for `vs_fullscreen_v`, ATTR3 at offset 12 of a 20-byte vertex).
fn attributes(wgsl: &str, fullscreen: bool) -> Vec<wgpu::VertexAttribute> {
    let entry = wgsl.split("@vertex").nth(1).and_then(|s| s.split("->").next()).unwrap_or("");
    entry
        .split("@location(")
        .skip(1)
        .filter_map(|s| {
            let loc: u32 = s.split(')').next()?.trim().parse().ok()?;
            let ty = s.split(':').nth(1)?.trim();
            let n = if ty.starts_with("vec4") { 4 } else if ty.starts_with("vec3") { 3 } else if ty.starts_with("vec2") { 2 } else { 1 };
            let format = [wgpu::VertexFormat::Float32, wgpu::VertexFormat::Float32x2, wgpu::VertexFormat::Float32x3, wgpu::VertexFormat::Float32x4][n - 1];
            let offset = if fullscreen && loc == 3 { 12 } else { 0 };
            Some(wgpu::VertexAttribute { format, offset, shader_location: loc })
        })
        .collect()
}

impl Programs {
    pub(super) fn prepare(device: &wgpu::Device, texts: &[PairText; 3]) -> Result<Self> {
        let hdr = crate::formats::hdr_format();
        let add = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let reveal = wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add },
            alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::SrcAlpha, operation: wgpu::BlendOperation::Add },
        };
        let empty_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("transp empty"), entries: &[] });
        let empty = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("transp empty"), layout: &empty_layout, entries: &[] });
        let build = |t: &PairText, fullscreen: bool, depth_source: bool, targets: &[Option<wgpu::ColorTargetState>], depth: Option<wgpu::DepthStencilState>| -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
            let vs = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(t.name), source: wgpu::ShaderSource::Wgsl(t.vs.as_str().into()) });
            let ps = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(t.name), source: wgpu::ShaderSource::Wgsl(t.ps.as_str().into()) });
            let g0 = layout(device, &t.vs, 0, wgpu::ShaderStages::VERTEX, false);
            let g1 = layout(device, &t.ps, 1, wgpu::ShaderStages::FRAGMENT, depth_source);
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(t.name), bind_group_layouts: &[Some(&g0), Some(&g1)], immediate_size: 0 });
            let attrs = attributes(&t.vs, fullscreen);
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(t.name),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &vs, entry_point: Some("main"), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: if fullscreen { 20 } else { 16 }, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })] },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
                depth_stencil: depth,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState { module: &ps, entry_point: Some("main"), compilation_options: Default::default(), targets }),
                multiview_mask: None,
                cache: None,
            });
            (pipeline, g0)
        };
        let depth = wgpu::DepthStencilState { format: crate::map_terrain::scene_depth_format(), depth_write_enabled: Some(true), depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(), bias: Default::default() };
        let (mips, mips_g0) = build(&texts[0], true, true, &[], Some(depth));
        let (tone, _) = build(&texts[1], false, false, &[Some(wgpu::ColorTargetState { format: hdr, blend: None, write_mask: wgpu::ColorWrites::ALL })], None);
        let up_targets = [
            Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::Rgba16Float, blend: Some(wgpu::BlendState { color: add, alpha: add }), write_mask: wgpu::ColorWrites::ALL }),
            Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::Rgba16Float, blend: Some(reveal), write_mask: wgpu::ColorWrites::ALL }),
            Some(wgpu::ColorTargetState { format: hdr, blend: Some(wgpu::BlendState { color: add, alpha: add }), write_mask: wgpu::ColorWrites::ALL }),
        ];
        let (up, _) = build(&texts[2], false, false, &up_targets, None);
        let uniform = |label, bytes: &[u8]| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: bytes, usage: wgpu::BufferUsages::UNIFORM });
        let vs_cb = uniform("transp vs_fullscreen_v CB3 (resolve host constants)", &crate::actor_resolve::constants());
        let mips_vs = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("transp depth mips VS"),
            layout: &mips_g0,
            entries: &crate::resolve_translate::declared_bindings(&texts[0].vs).into_iter().filter(|b| b.0 == 0).map(|(_, binding)| wgpu::BindGroupEntry { binding, resource: vs_cb.as_entire_binding() }).collect::<Vec<_>>(),
        });
        let quad20 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("transp fullscreen quad 6x20B"), contents: &crate::actor_resolve::quad_bytes(), usage: wgpu::BufferUsages::VERTEX });
        let corners: [[f32; 4]; 6] = [[-1., 1., 0., 1.], [1., 1., 0., 1.], [-1., -1., 0., 1.], [-1., -1., 0., 1.], [1., 1., 0., 1.], [1., -1., 0., 1.]];
        let quad16 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("transp clip quad 6x16B"), contents: &corners.iter().flatten().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>(), usage: wgpu::BufferUsages::VERTEX });
        let sampler = |label, filter| device.create_sampler(&wgpu::SamplerDescriptor { label: Some(label), mag_filter: filter, min_filter: filter, ..Default::default() });
        Ok(Self { mips, tone, up, empty, mips_vs, quad20, quad16, point: sampler("transp s3 point clamp", wgpu::FilterMode::Nearest), linear: sampler("transp s1 linear clamp", wgpu::FilterMode::Linear) })
    }
}

/// One reduced level's targets and groups.
pub(super) struct Level {
    pub(super) extent: [u32; 2],
    _depth: wgpu::Texture,
    pub(super) depth: wgpu::TextureView,
    _sum: wgpu::Texture,
    pub(super) sum: wgpu::TextureView,
    _reveal: wgpu::Texture,
    pub(super) reveal: wgpu::TextureView,
    _add: wgpu::Texture,
    pub(super) add: wgpu::TextureView,
    _tone: wgpu::Texture,
    tone: wgpu::TextureView,
    mips_ps: wgpu::BindGroup,
    tone_ps: wgpu::BindGroup,
    up_ps: wgpu::BindGroup,
}

/// Extent-bound state: the reduced-resolution level targets.
pub(super) struct Targets {
    pub(super) levels: Vec<Level>,
}

pub(super) struct Transp {
    pub(super) tier: Tier,
    /// Effect key -> level of each record.
    levels: BTreeMap<String, Arc<[u8]>>,
    pub(super) unmapped: usize,
    pub(super) programs: Programs,
    pub(super) targets: Option<Targets>,
    /// Frames that took the reduced path, half draws, quarter draws (the runtime count lines).
    counts: [std::sync::atomic::AtomicU64; 3],
}

fn cb_bytes(rows: &[(usize, [f32; 4])]) -> [u8; CB as usize] {
    let mut b = [0u8; CB as usize];
    for (r, v) in rows {
        for (i, x) in v.iter().enumerate() {
            b[r * 16 + i * 4..r * 16 + i * 4 + 4].copy_from_slice(&x.to_le_bytes());
        }
    }
    b
}

impl Transp {
    /// The reduced path for gameplay preparation below Ultra; `None` keeps every draw on the former path.
    pub(super) fn prepare(device: &wgpu::Device, catalogue: &Catalogue, gameplay: bool) -> Option<Self> {
        let tier = tier();
        if tier.top() == 0 || !gameplay {
            return None;
        }
        let t0 = std::time::Instant::now();
        let read = |p: &str| -> std::result::Result<Vec<u8>, String> { d2r_assets::gamefiles::active().ok_or("GameFiles inactive")?.read(p).map_err(|e| e.0) };
        let made = translate(&read).map_err(bad).and_then(|texts| Programs::prepare(device, &texts));
        let programs = match made {
            Ok(p) => p,
            Err(e) => {
                println!("906 transp: Transparency Quality {tier:?} REFUSED, every particle stays full resolution ({e})");
                return None;
            }
        };
        let mut me = Self { tier, levels: BTreeMap::new(), unmapped: 0, programs, targets: None, counts: Default::default() };
        me.prime(catalogue, catalogue.effects.keys());
        let n = |l: u8| me.levels.values().flat_map(|v| v.iter()).filter(|x| **x == l).count();
        println!("906 transp: Transparency Quality {tier:?}: records full {} half {} quarter {} (unmapped {}), {:.0} ms", n(0), n(1), n(2), me.unmapped, t0.elapsed().as_secs_f64() * 1e3);
        Some(me)
    }

    /// Levels of effects not seen yet (parallel; a failed effect stays full, one line).
    pub(super) fn prime<'a>(&mut self, catalogue: &Catalogue, keys: impl Iterator<Item = &'a String>) {
        let mut todo: Vec<&Arc<ParticleEffect>> = keys.filter(|k| !self.levels.contains_key(*k)).filter_map(|k| catalogue.effects.get(k)).collect();
        todo.sort_by(|a, b| a.key.cmp(&b.key));
        todo.dedup_by(|a, b| a.key == b.key);
        if todo.is_empty() {
            return;
        }
        let tier = self.tier;
        let next = std::sync::atomic::AtomicUsize::new(0);
        let results: Vec<std::sync::OnceLock<std::result::Result<(Vec<u8>, usize), String>>> = (0..todo.len()).map(|_| Default::default()).collect();
        std::thread::scope(|s| {
            for _ in 0..todo.len().min(8) {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(e) = todo.get(i) else { break };
                    let _ = results[i].set(effect_levels(e, tier));
                });
            }
        });
        for (e, r) in todo.iter().zip(results) {
            let (levels, unmapped) = match r.into_inner().expect("every job ran") {
                Ok(x) => x,
                Err(err) => {
                    println!("906 transp {}: draw resolution unavailable, records stay full ({err})", e.key);
                    (vec![0; e.records.len()], e.records.len())
                }
            };
            self.unmapped += unmapped;
            self.levels.insert(e.key.clone(), levels.into());
        }
    }

    pub(super) fn level(&self, key: &str, record: usize, behind_caster: bool, pass: ParticlePass) -> u8 {
        if behind_caster || pass == ParticlePass::Opaque {
            return 0;
        }
        self.levels.get(key).and_then(|v| v.get(record)).copied().unwrap_or(0)
    }

    /// Extent the draw is exported for (its level's target).
    pub(super) fn extent(&self, key: &str, record: usize, behind_caster: bool, pass: ParticlePass, full: [u32; 2]) -> [u32; 2] {
        tq::level_extent(full, self.level(key, record, behind_caster, pass))
    }

    /// Builds the extent-bound targets over the scene `depth` (the view the soft depth reads).
    pub(super) fn targets(&self, device: &wgpu::Device, depth: &wgpu::TextureView, extent: [u32; 2]) -> Targets {
        let p = &self.programs;
        let hdr = crate::formats::hdr_format();
        let tex = |label, e: [u32; 2], format| {
            let t = device.create_texture(&wgpu::TextureDescriptor { label: Some(label), size: wgpu::Extent3d { width: e[0], height: e[1], depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, texture_binding_view_dimension: None, view_formats: &[] });
            let v = t.create_view(&Default::default());
            (t, v)
        };
        let uniform = |label, rows: &[(usize, [f32; 4])]| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: &cb_bytes(rows), usage: wgpu::BufferUsages::UNIFORM });
        let group = |pipeline: &wgpu::RenderPipeline, label, entries: &[wgpu::BindGroupEntry]| device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout: &pipeline.get_bind_group_layout(1), entries });
        let mut levels: Vec<Level> = Vec::new();
        for l in 1..=self.tier.top() {
            let e = tq::level_extent(extent, l);
            let dest = tq::level_extent(extent, l - 1);
            let (dt, dv) = tex("transp level depth", e, crate::map_terrain::scene_depth_format());
            let (st, sv) = tex("transp level OIT sum", e, wgpu::TextureFormat::Rgba16Float);
            let (rt, rv) = tex("transp level OIT revealage", e, wgpu::TextureFormat::Rgba16Float);
            let (at, av) = tex("transp level additive", e, hdr);
            let (tt, tv) = tex("transp level additive tonemap", e, hdr);
            let source = levels.last().map_or(depth, |x| &x.depth);
            let mips_ps = group(&p.mips, "transp depth mips t10 s3", &[wgpu::BindGroupEntry { binding: 42, resource: wgpu::BindingResource::TextureView(source) }, wgpu::BindGroupEntry { binding: 67, resource: wgpu::BindingResource::Sampler(&p.point) }]);
            let tone_cb = uniform("transp tonemap CB3", &[(0, [0., 0., 1. / e[0] as f32, 1. / e[1] as f32])]);
            let tone_ps = group(&p.tone, "transp tonemap", &[wgpu::BindGroupEntry { binding: 3, resource: tone_cb.as_entire_binding() }, wgpu::BindGroupEntry { binding: 42, resource: wgpu::BindingResource::TextureView(&av) }, wgpu::BindGroupEntry { binding: 67, resource: wgpu::BindingResource::Sampler(&p.point) }]);
            let up_cb = uniform("transp upsample CB3", &[(0, [0., 0., 1. / (2 * e[0]) as f32, 1. / (2 * e[1]) as f32]), (1, [dest[0] as f32, dest[1] as f32, 0., 0.])]);
            let up_ps = group(&p.up, "transp upsample", &[
                wgpu::BindGroupEntry { binding: 3, resource: up_cb.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 44, resource: wgpu::BindingResource::TextureView(&sv) },
                wgpu::BindGroupEntry { binding: 45, resource: wgpu::BindingResource::TextureView(&rv) },
                wgpu::BindGroupEntry { binding: 46, resource: wgpu::BindingResource::TextureView(&tv) },
                wgpu::BindGroupEntry { binding: 65, resource: wgpu::BindingResource::Sampler(&p.linear) },
            ]);
            levels.push(Level { extent: e, _depth: dt, depth: dv, _sum: st, sum: sv, _reveal: rt, reveal: rv, _add: at, add: av, _tone: tt, tone: tv, mips_ps, tone_ps, up_ps });
        }
        // The runtime extents and the bytes of the level targets (one line per creation or resize).
        let bytes = |f: wgpu::TextureFormat, e: [u32; 2]| f.block_copy_size(None).unwrap_or(4) as u64 * e[0] as u64 * e[1] as u64;
        let depth_f = crate::map_terrain::scene_depth_format();
        let mut total = 0u64;
        let mut list = Vec::new();
        for l in &levels {
            total += bytes(depth_f, l.extent) + 2 * bytes(wgpu::TextureFormat::Rgba16Float, l.extent) + 2 * bytes(hdr, l.extent);
            list.push(format!("level {} {}x{}", list.len() + 1, l.extent[0], l.extent[1]));
        }
        println!("transp targets: full {}x{}, {}; level targets {:.1} MiB", extent[0], extent[1], list.join(", "), total as f64 / 1048576.0);
        Targets { levels }
    }

    /// The targets when this frame routes any draw below level 0.
    pub(super) fn frame(&self, items: &[Item], records: &RecordTable) -> Option<&Targets> {
        self.targets.as_ref().filter(|_| {
            items.iter().any(|it| {
                let r = records.key_by_id(it.record_id);
                self.level(&r.0, r.1, it.behind_caster, it.pass) > 0
            })
        })
    }
}

/// Lit PS CB3 rows 0..2 (`bank[2560..2608]`): values equal to the full extent or its reciprocal become the level's.
pub(super) fn patch_lit_rows(rows: &mut [u8], full: [u32; 2], level: [u32; 2]) {
    if full == level {
        return;
    }
    for w in rows[..48].chunks_exact_mut(4) {
        let x = f32::from_le_bytes(w.try_into().unwrap());
        let y = (0..2).find_map(|i| {
            let (f, l) = (full[i] as f32, level[i] as f32);
            if x == f {
                Some(l)
            } else if x != 0. && ((x - 1. / f) / x).abs() < 1e-6 {
                Some(1. / l)
            } else {
                None
            }
        });
        if let Some(y) = y {
            w.copy_from_slice(&y.to_le_bytes());
        }
    }
}

impl MapParticlesGpu {
    /// The export extent of a draw (`self.extent` unless the reduced path routes it to a smaller level).
    pub(super) fn extent(&self, key: &str, record: usize, behind_caster: bool, pass: ParticlePass) -> [u32; 2] {
        self.transp.as_ref().map_or(self.extent, |t| t.extent(key, record, behind_caster, pass, self.extent))
    }
    /// Level of a frame item (0 without the reduced path).
    pub(super) fn level(&self, it: &Item) -> u8 {
        self.transp.as_ref().map_or(0, |t| {
            let r = self.records.key_by_id(it.record_id);
            t.level(&r.0, r.1, it.behind_caster, it.pass)
        })
    }

    /// Steps 1 and 2: depth mips, then every reduced level's weighted and additive draws (quarter first).
    pub(super) fn encode_levels(&self, t: &Targets, encoder: &mut wgpu::CommandEncoder, timestamps: Option<wgpu::RenderPassTimestampWrites<'_>>, st: &mut ParticleGpuStats) -> Result<()> {
        use std::sync::atomic::Ordering::Relaxed;
        let me = self.transp.as_ref().expect("targets belong to the reduced path");
        let p = &me.programs;
        let mut ts = timestamps;
        for l in &t.levels {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ORIGINAL generate depth mips (transp)"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &l.depth, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                timestamp_writes: ts.take(),
                ..Default::default()
            });
            pass.set_pipeline(&p.mips);
            pass.set_bind_group(0, &p.mips_vs, &[]);
            pass.set_bind_group(1, &l.mips_ps, &[]);
            pass.set_vertex_buffer(0, p.quad20.slice(..));
            pass.set_viewport(0., 0., l.extent[0] as f32, l.extent[1] as f32, 0., 1.);
            pass.draw(0..6, 0..1);
        }
        for (i, l) in t.levels.iter().enumerate().rev() {
            let level = i as u8 + 1;
            for kind in [ParticlePass::Weighted, ParticlePass::Additive] {
                let items: Vec<&Item> = self.frame_items.iter().filter(|x| x.pass == kind && self.level(x) == level).collect();
                let clear = |v| wgpu::Operations { load: wgpu::LoadOp::Clear(v), store: wgpu::StoreOp::Store };
                let colors = if kind == ParticlePass::Weighted {
                    vec![
                        Some(wgpu::RenderPassColorAttachment { view: &l.sum, depth_slice: None, resolve_target: None, ops: clear(wgpu::Color::TRANSPARENT) }),
                        Some(wgpu::RenderPassColorAttachment { view: &l.reveal, depth_slice: None, resolve_target: None, ops: clear(wgpu::Color::WHITE) }),
                    ]
                } else {
                    vec![Some(wgpu::RenderPassColorAttachment { view: &l.add, depth_slice: None, resolve_target: None, ops: clear(wgpu::Color::TRANSPARENT) })]
                };
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(if level == 2 { "887 original map particle pass (quarter, transp)" } else { "887 original map particle pass (half, transp)" }),
                    color_attachments: &colors,
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &l.depth, depth_ops: None, stencil_ops: None }),
                    ..Default::default()
                });
                pass.set_viewport(0., 0., l.extent[0] as f32, l.extent[1] as f32, 0., 1.);
                pass.set_scissor_rect(0, 0, l.extent[0], l.extent[1]);
                self.draw_group(&mut pass, &items, st.war_cry_frame.as_deref_mut())?;
                let n = items.iter().filter(|x| x.ring != usize::MAX).count();
                if level == 2 { st.quarter_draws += n } else { st.half_draws += n }
                me.counts[level as usize].fetch_add(n as u64, Relaxed);
            }
        }
        let frames = me.counts[0].fetch_add(1, Relaxed) + 1;
        if frames == 1 || frames == 60 || frames % 300 == 0 {
            let ext: Vec<String> = t.levels.iter().map(|l| format!("{}x{}", l.extent[0], l.extent[1])).collect();
            println!("906 transp frames on the reduced path {frames}: pass extents {} (full {}x{}); draws so far half {} quarter {}", ext.join(" "), self.extent[0], self.extent[1], me.counts[1].load(Relaxed), me.counts[2].load(Relaxed));
        }
        Ok(())
    }

    /// Step 3 (after the full weighted and optional full additive pass): additive tonemap and upsample, quarter -> half -> full.
    pub(super) fn encode_upsample(&self, t: &Targets, encoder: &mut wgpu::CommandEncoder, load_full_additive: bool) {
        let p = &self.transp.as_ref().expect("targets belong to the reduced path").programs;
        for (i, l) in t.levels.iter().enumerate().rev() {
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ORIGINAL Additive Tonemap (transp)"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &l.tone, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } })],
                    ..Default::default()
                });
                pass.set_pipeline(&p.tone);
                pass.set_bind_group(0, &p.empty, &[]);
                pass.set_bind_group(1, &l.tone_ps, &[]);
                pass.set_vertex_buffer(0, p.quad16.slice(..));
                pass.set_viewport(0., 0., l.extent[0] as f32, l.extent[1] as f32, 0., 1.);
                pass.draw(0..6, 0..1);
            }
            let (sum, reveal, add, extent, add_ops) = match i {
                0 => (
                    &self.sum_view,
                    &self.reveal_view,
                    &self.add_view,
                    self.extent,
                    if load_full_additive { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) },
                ),
                _ => {
                    let d = &t.levels[i - 1];
                    (&d.sum, &d.reveal, &d.add, d.extent, wgpu::LoadOp::Load)
                }
            };
            let load = |view, load| Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(if i == 1 { "ORIGINAL Upsample 2->1 (transp)" } else { "ORIGINAL Upsample 1->0 (transp)" }),
                color_attachments: &[load(sum, wgpu::LoadOp::Load), load(reveal, wgpu::LoadOp::Load), load(add, add_ops)],
                ..Default::default()
            });
            pass.set_pipeline(&p.up);
            pass.set_bind_group(0, &p.empty, &[]);
            pass.set_bind_group(1, &l.up_ps, &[]);
            pass.set_vertex_buffer(0, p.quad16.slice(..));
            pass.set_viewport(0., 0., extent[0] as f32, extent[1] as f32, 0., 1.);
            pass.draw(0..6, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lit_rows_follow_the_level() {
        let mut rows = [0u8; 208];
        let put = |rows: &mut [u8], i: usize, x: f32| rows[i * 4..i * 4 + 4].copy_from_slice(&x.to_le_bytes());
        put(&mut rows, 4, 1920.);
        put(&mut rows, 5, 1080.);
        put(&mut rows, 6, (1.0f64 / 1920.) as f32);
        put(&mut rows, 7, (1.0f64 / 1080.) as f32);
        put(&mut rows, 8, 0.5);
        put(&mut rows, 20, 1920.);
        patch_lit_rows(&mut rows, [1920, 1080], [960, 540]);
        let get = |i: usize| f32::from_le_bytes(rows[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!([get(4), get(5), get(8), get(20)], [960., 540., 0.5, 1920.], "rows 0..2 only");
        assert!((get(6) - 1. / 960.).abs() < 1e-9 && (get(7) - 1. / 540.).abs() < 1e-9);
    }

    /// One launch: the three installed pairs translate, declare the expected bindings, and every installed
    /// packed effect resolves its record levels (counts printed for the report).
    #[test]
    fn installed_pairs_and_levels() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.0);
        let texts = translate(&read).expect("translate the three pairs");
        let b = |s: &str| crate::resolve_translate::declared_bindings(s);
        assert_eq!(b(&texts[0].vs), vec![(0, 3)], "vs_fullscreen_v CB3");
        assert_eq!(b(&texts[0].ps), vec![(1, 42), (1, 67)], "depth mips t10 s3");
        assert!(texts[0].ps.contains("frag_depth"), "depth mips writes the depth");
        assert_eq!(b(&texts[1].vs), vec![]);
        assert_eq!(b(&texts[1].ps), vec![(1, 3), (1, 42), (1, 67)], "tonemap CB3 t10 s3");
        assert_eq!(b(&texts[2].vs), vec![]);
        assert_eq!(b(&texts[2].ps), vec![(1, 3), (1, 44), (1, 45), (1, 46), (1, 65)], "upsample CB3 t12 t13 t14 s1");
        for t in &texts {
            println!("transp {} VS locations {:?} attributes {:?}", t.name, crate::resolve_translate::vertex_locations(&t.vs), attributes(&t.vs, t.name == "depth mips"));
        }
        assert_eq!(attributes(&texts[0].vs, true).iter().map(|a| (a.shader_location, a.offset)).collect::<Vec<_>>().iter().filter(|a| a.0 == 3).count(), 1, "fullscreen uv at ATTR3");
    }
}
