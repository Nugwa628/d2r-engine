//! Original opaque StandardBlend world geometry (`vs_models_blend_v` #0 + `ps_models_blend_p` #0).
//!
//! Covers Lut Gholein adobe mud-brick house walls (`act2_town_building_adobe/building01..07`) and
//! all other two-layer vertex-colour-blended `StandardBlend` map props across Acts I-V.
//!
//! Static contract (verified against the installed shaders):
//! - Vertex layout (`RAW24`, 24 B): Position Snorm16x4 @0, Normal Snorm8x4 @8, Tangent Snorm8x4 @12,
//!   DiffuseColor0 Unorm8x4 @16, TextureCoordinates0 Float16x2 @20 (shader locations 0..4).
//! - Texture slots: `t10..t12` Bottom (`AlbedoTextureBottom`, `NormalTextureBottom`, `ORMTextureBottom`),
//!   `t13..t15` Top (`AlbedoTextureTop`, `NormalTextureTop`, `ORMTextureTop`), fallback
//!   `data/hd/global/textures/black4x4_alb.texture`; donor `t34, t35, t37`.
//! - PS `b4[0].x`: `BlendThreshold` (f32 bits; 0.5 default when absent).
//! - Off switch: `D2R_WORLD_STANDARD_BLEND=0`.
use crate::map_actor::{actor_source_bank, upload_textures};
use crate::map_standard::{
    BindingKind, DYNAMIC_PER_DRAW, Reflected, StandardPipeline, StandardProgram,
    StandardWindow, reflect_stage, standard_directional_set_guards, standard_primitive,
    steady_state_root16,
};
use crate::map_terrain::{BANK_BYTES, BankRing};
use crate::{Error, Result, need};
use d2r_assets::{gamefiles, gr2::{Node, Reader}, model, texture};
use d2r_map::generation::{model_import::ModelRoots, window_packets::water_materials::ForwardPlace};
use d2r_shader_iridia as shader;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use wgpu::util::DeviceExt;

pub const TECHNIQUE: &str = "StandardBlend";
const VS: &str = "data/hd/shaders/vs_models_blend_v.bin";
const PS: &str = "data/hd/shaders/ps_models_blend_p.bin";
const FALLBACK_TEX: &str = "data/hd/global/textures/black4x4_alb.texture";
/// Original material texture helper table: Bottom t10..t12, Top t13..t15.
const MAPS: [(u32, &str); 6] = [
    (10, "AlbedoTextureBottom"),
    (11, "NormalTextureBottom"),
    (12, "ORMTextureBottom"),
    (13, "AlbedoTextureTop"),
    (14, "NormalTextureTop"),
    (15, "ORMTextureTop"),
];
const LIVE_IMAGES: [u32; 9] = [10, 11, 12, 13, 14, 15, 34, 35, 37];
/// Original raw24 StandardBlend vertex layout (matches `vs_models_blend_v` ISGN ATTR0..ATTR4).
const RAW24: [(&str, u32, u32, u32, u32); 5] = [
    ("Position", 17, 4, 0, 8),
    ("Normal", 13, 4, 8, 4),
    ("Tangent", 13, 4, 12, 4),
    ("DiffuseColor0", 14, 4, 16, 4),
    ("TextureCoordinates0", 21, 2, 20, 4),
];

fn bad(e: impl ToString) -> Error {
    Error::Invalid(format!("World {TECHNIQUE}: {}", e.to_string()))
}

fn programs(vs_bytes: &[u8], ps_bytes: &[u8], limits: &wgpu::Limits) -> Result<StandardProgram> {
    use crate::alpha_threshold::{contract, source};
    use shader::{
        Stage, caller_projection::map_variant_body as projection,
        resource_contract::ResourceContractKind, stage_link::*,
    };
    let vs = source(VS, vs_bytes, 0, Stage::Vertex).map_err(bad)?;
    let ps = source(PS, ps_bytes, 0, Stage::Fragment).map_err(bad)?;
    let vertex = contract(&vs, 0).map_err(bad)?;
    let fragment = contract(&ps, 1).map_err(bad)?;
    let declared = fragment
        .resources
        .iter()
        .filter_map(|r| matches!(r.resource, ResourceContractKind::Texture { .. }).then_some(r.register))
        .collect::<BTreeSet<_>>();
    need(LIVE_IMAGES.iter().all(|slot| declared.contains(slot)), "StandardBlend physical images")?;
    let null = declared.into_iter().filter(|slot| !LIVE_IMAGES.contains(slot)).collect::<Vec<_>>();
    let capability = projection::MapVariantBodyCapability::seal(&vs, &ps, &null).map_err(bad)?;
    let fragment = shader::projected_caller_contract(&ps, &fragment, capability.projection()).map_err(bad)?;
    let draw = DrawContract {
        revision: DRAW_REVISION.into(),
        topology: "triangle-list".into(),
        base_group: 0,
        base_binding: 127,
    };
    let pair = shader::prepare_controlled_graphics(
        projection::PROFILE,
        &vs,
        &ps,
        &vertex,
        &fragment,
        &draw,
        &crate::map_water::target(limits, false),
        Some(capability.projection()),
    )
    .map_err(bad)?;
    pair.validate_artifact().map_err(bad)?;
    let reflect = |stage: &shader::PreparedShader, naga_stage| {
        let shader::shader_payload::ShaderPayload::ControlledSpirv { words, .. } = stage.payload() else {
            return Err(bad("expected original controlled SPIR-V"));
        };
        let bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>();
        reflect_stage(&bytes, &shader::sha256(&bytes), bytes.len() as u64, naga_stage)
    };
    let vertex = reflect(&pair.vertex, naga::ShaderStage::Vertex)?;
    let fragment = reflect(&pair.fragment, naga::ShaderStage::Fragment)?;
    let receipt = serde_json::json!({
        "vertex": vs.identity(),
        "fragment": ps.identity(),
        "physical_images": LIVE_IMAGES,
        "typed_null_images": null,
    });
    Ok(StandardProgram { vertex, fragment, receipt })
}

fn layout_entry(r: &Reflected, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    let dynamic = matches!(r.kind, BindingKind::Uniform { .. })
        && ((r.group == 0 && (r.binding == 0 || r.binding == 3))
            || (r.group == 1 && matches!(r.binding, 0 | 1 | 3 | 10)));
    let ty = match &r.kind {
        BindingKind::Uniform { size } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: wgpu::BufferSize::new(*size),
        },
        BindingKind::Storage { min } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(*min),
        },
        BindingKind::Texture { cube } => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: if *cube { wgpu::TextureViewDimension::Cube } else { wgpu::TextureViewDimension::D2 },
            multisampled: false,
        },
        BindingKind::Sampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        BindingKind::ComparisonSampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
        BindingKind::TextureArray => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
        BindingKind::DepthArray => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
    };
    wgpu::BindGroupLayoutEntry { binding: r.binding, visibility: vis, ty, count: None }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtraStep {
    Depth,
    Equal,
    Both,
}

pub fn depth_first(fragment: &naga::Module) -> bool {
    use naga::{Binding, BuiltIn, Statement as S};
    fn plain(block: &naga::Block) -> bool {
        block.iter().all(|s| match s {
            S::Kill | S::ImageStore { .. } | S::ImageAtomic { .. } | S::Atomic { .. } => false,
            S::Block(b) => plain(b),
            S::If { accept, reject, .. } => plain(accept) && plain(reject),
            S::Switch { cases, .. } => cases.iter().all(|c| plain(&c.body)),
            S::Loop { body, continuing, .. } => plain(body) && plain(continuing),
            _ => true,
        })
    }
    let own = |b: &Option<Binding>| matches!(b, Some(Binding::BuiltIn(BuiltIn::FragDepth | BuiltIn::SampleMask)));
    let [entry] = fragment.entry_points.as_slice() else { return false };
    let Some(result) = entry.function.result.as_ref().filter(|_| entry.stage == naga::ShaderStage::Fragment) else {
        return false;
    };
    let members = match &fragment.types[result.ty].inner {
        naga::TypeInner::Struct { members, .. } => members.as_slice(),
        _ => &[],
    };
    !own(&result.binding)
        && !members.iter().any(|m| own(&m.binding))
        && plain(&entry.function.body)
        && fragment.functions.iter().all(|(_, f)| plain(&f.body))
}

struct BlendPipeline {
    pipeline: wgpu::RenderPipeline,
    depth_first: Option<[wgpu::RenderPipeline; 2]>,
    layouts: [wgpu::BindGroupLayout; 2],
    vertex_bindings: Vec<Reflected>,
    fragment_bindings: Vec<Reflected>,
    draw_word: wgpu::Buffer,
}

impl BlendPipeline {
    fn new(device: &wgpu::Device, program: &StandardProgram) -> Result<Self> {
        need(
            device.limits().max_dynamic_uniform_buffers_per_pipeline_layout as usize >= DYNAMIC_PER_DRAW,
            "6 dynamic bank roots",
        )?;
        let e0: Vec<_> = program.vertex.bindings.iter().map(|r| layout_entry(r, wgpu::ShaderStages::VERTEX)).collect();
        let e1: Vec<_> = program.fragment.bindings.iter().map(|r| layout_entry(r, wgpu::ShaderStages::FRAGMENT)).collect();
        let dynamic = e0
            .iter()
            .chain(&e1)
            .filter(|e| matches!(e.ty, wgpu::BindingType::Buffer { has_dynamic_offset: true, .. }))
            .count();
        need(dynamic == DYNAMIC_PER_DRAW, "StandardBlend reads exactly 6 dynamic bank roots")?;
        let layouts = [e0, e1].map(|e| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("1204 StandardBlend group"),
                entries: &e,
            })
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("1204 StandardBlend layout"),
            bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1])],
            immediate_size: 0,
        });
        let mut vertex_ir = program.vertex.module.clone();
        if crate::map_standard::prez_on() {
            crate::shader_checks::invariant_vertex_position(&mut vertex_ir).map_err(bad)?;
        }
        let vs = crate::shader_checks::game_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("1204 StandardBlend VS (vs_models_blend_v)"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(vertex_ir)),
            },
        );
        let ps = crate::shader_checks::game_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("1204 StandardBlend PS (ps_models_blend_p)"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(program.fragment.module.clone())),
            },
        );
        let attrs = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Snorm16x4, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Snorm8x4, offset: 8, shader_location: 1 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Snorm8x4, offset: 12, shader_location: 2 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Unorm8x4, offset: 16, shader_location: 3 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float16x2, offset: 20, shader_location: 4 },
        ];
        let targets = crate::formats::opaque_formats()
            .map(|format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL }));
        let depth_fmt = crate::scene_marks::scene_depth_format(device);
        let make = |label: &str, step: Option<ExtraStep>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &vs,
                    entry_point: Some(&program.vertex.entry),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: 24,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &attrs,
                    })],
                },
                primitive: standard_primitive(false),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_fmt,
                    depth_write_enabled: Some(step != Some(ExtraStep::Equal)),
                    depth_compare: Some(if step == Some(ExtraStep::Equal) {
                        wgpu::CompareFunction::Equal
                    } else {
                        crate::map_terrain::HOST_DEPTH.compare()
                    }),
                    stencil: if step == Some(ExtraStep::Equal) {
                        crate::scene_marks::keeps_off_units(depth_fmt)
                    } else {
                        Default::default()
                    },
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: (step != Some(ExtraStep::Depth)).then(|| wgpu::FragmentState {
                    module: &ps,
                    entry_point: Some(&program.fragment.entry),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = make("Original StandardBlend world props", None);
        let depth_first_pipes = depth_first(&program.fragment.module).then(|| {
            [
                make("StandardBlend world props, depth", Some(ExtraStep::Depth)),
                make("StandardBlend world props, colour (depth EQUAL)", Some(ExtraStep::Equal)),
            ]
        });
        let draw_word = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("StandardBlend draw word"),
            contents: &[0u8; 16],
            usage: wgpu::BufferUsages::UNIFORM,
        });
        Ok(Self {
            pipeline,
            depth_first: depth_first_pipes,
            layouts,
            vertex_bindings: program.vertex.bindings.clone(),
            fragment_bindings: program.fragment.bindings.clone(),
            draw_word,
        })
    }
}

fn array(r: &mut Reader, node: Node, name: &str) -> Result<Vec<Node>> {
    let field = r.find(node, name).map_err(bad)?;
    r.array(field).map_err(bad)
}

fn object(r: &mut Reader, node: Node, name: &str) -> Result<Node> {
    let field = r.find(node, name).map_err(bad)?;
    r.object(field).map_err(bad)
}

fn select_material(r: &mut Reader, binding: Node) -> Result<Option<[u32; 4]>> {
    let mat = object(r, binding, "Material")?;
    if !mat.data.valid() || !r.has(mat, "ExtendedData").map_err(bad)? {
        return Ok(None);
    }
    let ext = object(r, mat, "ExtendedData")?;
    if !ext.data.valid() || !r.has(ext, "technique").map_err(bad)? {
        return Ok(None);
    }
    let technique = r.find(ext, "technique").map_err(bad)?;
    if r.string(technique).map_err(bad)? != TECHNIQUE {
        return Ok(None);
    }
    let threshold = if r.has(ext, "BlendThreshold").map_err(bad)? {
        let field = r.find(ext, "BlendThreshold").map_err(bad)?;
        let v = r.number(field, 0).map_err(bad)?;
        if v.is_finite() { v.to_bits() } else { 0.5f32.to_bits() }
    } else {
        0.5f32.to_bits()
    };
    Ok(Some([threshold, 0, 0, 0]))
}

struct BlendGroup {
    first_index: u32,
    index_count: u32,
    maps: [(u32, String); 6],
    block: [u32; 4],
}

struct BlendMesh {
    raw24: Vec<u8>,
    indices: Vec<u32>,
    groups: Vec<BlendGroup>,
}

fn meshes(bytes: &[u8], visible: u32) -> Result<(Vec<BlendMesh>, Option<crate::forward_bounds::LocalBox>)> {
    let mut r = Reader::new(bytes).map_err(bad)?;
    let model = model::read_model(&mut r).map_err(bad)?;
    let root = r.root();
    let nodes = array(&mut r, root, "Meshes")?;
    need(nodes.len() == model.meshes.len(), "original StandardBlend mesh records")?;
    let mut result = Vec::new();
    let mut local = None;
    for (mesh, node) in model.meshes.into_iter().zip(nodes) {
        if visible & mesh.render_layer == 0 {
            continue;
        }
        let bindings = array(&mut r, node, "MaterialBindings")?;
        let mut groups = Vec::new();
        for section in mesh.groups {
            let Some(binding) = bindings.get(section.material as usize) else { continue };
            let Some(block) = select_material(&mut r, *binding)? else { continue };
            let range = section.first_index as usize..(section.first_index as usize + section.index_count as usize);
            need(
                section.index_count > 0 && section.index_count % 3 == 0 && mesh.indices.get(range).is_some(),
                "StandardBlend triangle range",
            )?;
            let maps: [(u32, String); 6] = std::array::from_fn(|i| {
                let (slot, name) = MAPS[i];
                let path = section
                    .texture_maps
                    .get(name)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.replace('\\', "/").to_ascii_lowercase())
                    .unwrap_or_else(|| FALLBACK_TEX.into());
                (slot, path)
            });
            groups.push(BlendGroup {
                first_index: section.first_index,
                index_count: section.index_count,
                maps,
                block,
            });
        }
        if groups.is_empty() {
            continue;
        }
        let raw = mesh.raw_vertices;
        let ok24 = !mesh.skinned
            && raw.stride() == 24
            && raw.fields().len() == RAW24.len()
            && raw.fields().iter().zip(RAW24).all(|(f, (n, k, a, o, b))| {
                f.name == n && f.original_kind == k && f.array_len == a && f.offset == o && f.byte_size == b
            });
        if !ok24 {
            continue;
        }
        for v in &mesh.vertices {
            crate::forward_bounds::extend(&mut local, v.position);
        }
        result.push(BlendMesh {
            raw24: raw.bytes().to_vec(),
            indices: mesh.indices,
            groups,
        });
    }
    Ok((result, local))
}

type ModelKey = (String, u32);

struct BlendDraw {
    group1: wgpu::BindGroup,
    first: u32,
    count: u32,
    mesh: usize,
}

struct BlendModelGpu {
    _source_buffer: wgpu::Buffer,
    root16: wgpu::Buffer,
    root16_written: Vec<u8>,
    group0: wgpu::BindGroup,
    vbs: Vec<(wgpu::Buffer, wgpu::Buffer)>,
    draws: Vec<BlendDraw>,
}

impl BlendModelGpu {
    fn write_root16(&mut self, queue: &wgpu::Queue, bank: &[u8]) {
        let r16 = steady_state_root16(&bank[16 * 1536..17 * 1536]);
        if self.root16_written != r16 {
            crate::frame_upload::write(queue, &self.root16, 0, &r16);
            self.root16_written = r16;
        }
    }

    fn record_split(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline, root0_offset: u32, bank_offset: u32) {
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.group0, &[root0_offset, bank_offset]);
        for d in &self.draws {
            let (vb, ib) = &self.vbs[d.mesh];
            pass.set_bind_group(1, &d.group1, &[bank_offset, bank_offset, bank_offset, bank_offset]);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
        }
    }
}

struct BlendInstance {
    owner_key: String,
    model: usize,
    root0: [u8; crate::shared_bank::ROOT],
    transpose: [f32; 16],
}

pub struct PreparedStandardBlend {
    pipeline: BlendPipeline,
    meshes: BTreeMap<ModelKey, Vec<BlendMesh>>,
    views: Vec<(String, wgpu::TextureView)>,
    placements: Vec<ForwardPlace>,
    ring: BankRing,
    local_bounds: BTreeMap<ModelKey, crate::forward_bounds::LocalBox>,
}

pub struct WorldStandardBlendPass {
    pipeline: wgpu::RenderPipeline,
    depth_first: Option<[wgpu::RenderPipeline; 2]>,
    models: Vec<BlendModelGpu>,
    donor_source: Vec<u8>,
    instances: Vec<BlendInstance>,
    active: Vec<(usize, u32, u32)>,
    root16_done: Vec<bool>,
    ring: BankRing,
    first_logged: bool,
    /// L18map: world XZ extent of this pass's placements per owner window key.
    owner_bounds: BTreeMap<String, [f32; 4]>,
}

impl PreparedStandardBlend {
    pub fn load(
        root: &Path,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        placements: Vec<ForwardPlace>,
    ) -> Result<Option<Self>> {
        if placements.is_empty() {
            return Ok(None);
        }
        let roots = ModelRoots::endless(root);
        let read = |path: &str| roots.read(path).map_err(|error| bad(format!("{path}: {error}")));
        let shader_root = root.join(crate::map_reflections::SHADER_SOURCE_ROOT);
        let program = programs(
            &gamefiles::read_under(&shader_root, VS)?,
            &gamefiles::read_under(&shader_root, PS)?,
            &device.limits(),
        )?;
        let pipeline = BlendPipeline::new(device, &program)?;
        let ring = BankRing::new(device, 3, placements.len().clamp(2, 512) as u32)?;
        let keys = placements
            .iter()
            .map(|place| (place.model.clone(), place.visible))
            .collect::<BTreeSet<_>>();
        let mut source_meshes = BTreeMap::new();
        let mut local_bounds = BTreeMap::new();
        let mut paths = BTreeSet::new();
        for key in keys {
            let ms = match meshes(&read(&key.0)?, key.1) {
                Ok((m, local)) => {
                    if let Some(local) = local.filter(|_| !m.is_empty()) {
                        local_bounds.insert(key.clone(), local);
                    }
                    m
                }
                Err(e) => {
                    println!("906 world {TECHNIQUE} skip {}: {e}", key.0);
                    continue;
                }
            };
            for g in ms.iter().flat_map(|m| &m.groups) {
                for (_, path) in &g.maps {
                    paths.insert(path.clone());
                }
            }
            if !ms.is_empty() {
                source_meshes.insert(key, ms);
            }
        }
        if source_meshes.is_empty() {
            return Ok(None);
        }
        let textures = paths
            .into_iter()
            .map(|path| {
                let tex = texture::read_texture(&read(&path)?).map_err(|error| bad(format!("{path}: {error}")))?;
                Ok((path, tex))
            })
            .collect::<Result<Vec<_>>>()?;
        let views = upload_textures(device, queue, &textures)?;
        Ok(Some(Self {
            pipeline,
            meshes: source_meshes,
            views,
            placements,
            ring,
            local_bounds,
        }))
    }

    pub fn bind_world(
        self,
        device: &wgpu::Device,
        standard: &StandardPipeline,
        donor: &StandardWindow,
    ) -> Result<WorldStandardBlendPass> {
        let Self { pipeline, meshes: source_meshes, views, placements, ring, local_bounds } = self;
        let (source, environment) = donor.actor_donor()?;
        need(source.len() == BANK_BYTES, "whole28 donor bank")?;
        let view_of = |path: &str| -> Result<&wgpu::TextureView> {
            views
                .iter()
                .find(|(p, _)| p == path)
                .map(|(_, v)| v)
                .ok_or_else(|| bad(format!("uploaded {path}")))
        };
        let ring_root = |r: u64| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &ring.buffer,
                offset: r * 1536,
                size: wgpu::BufferSize::new(1536),
            })
        };
        let mut models = Vec::with_capacity(source_meshes.len());
        let mut model_index = BTreeMap::new();
        let mut sections = 0usize;
        let donor_source = actor_source_bank(&source, &d2r_animation::identity())?;
        for (key, ms) in source_meshes {
            let source_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("1204 StandardBlend source bank"),
                contents: &source,
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let r16 = steady_state_root16(&source[16 * 1536..17 * 1536]);
            let root16 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("1204 StandardBlend root16"),
                contents: &r16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bank_root = |r: u64| {
                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &source_buffer,
                    offset: r * 1536,
                    size: wgpu::BufferSize::new(1536),
                })
            };
            let mut e0 = Vec::new();
            for r in &pipeline.vertex_bindings {
                let resource = match r.binding {
                    0 => ring_root(0),
                    3 => ring_root(3),
                    127 => pipeline.draw_word.as_entire_binding(),
                    b => return Err(bad(format!("unbound StandardBlend VS binding {b}"))),
                };
                e0.push(wgpu::BindGroupEntry { binding: r.binding, resource });
            }
            let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("1204 StandardBlend group0"),
                layout: &pipeline.layouts[0],
                entries: &e0,
            });
            let mut vbs = Vec::with_capacity(ms.len());
            let mut draws = Vec::new();
            for (mi, m) in ms.into_iter().enumerate() {
                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("1204 StandardBlend raw24"),
                    contents: &m.raw24,
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let idx_bytes: Vec<u8> = m.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
                let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("1204 StandardBlend u32 indices"),
                    contents: &idx_bytes,
                    usage: wgpu::BufferUsages::INDEX,
                });
                vbs.push((vb, ib));
                for g in m.groups {
                    sections += 1;
                    let mut b4_root = source[18 * 1536..19 * 1536].to_vec();
                    for (k, w) in g.block.iter().enumerate() {
                        b4_root[k * 4..k * 4 + 4].copy_from_slice(&w.to_le_bytes());
                    }
                    let b4_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("1204 StandardBlend material block (PS b4)"),
                        contents: &b4_root,
                        usage: wgpu::BufferUsages::UNIFORM,
                    });
                    let mut e1 = Vec::new();
                    for r in &pipeline.fragment_bindings {
                        let resource = match (r.binding, &r.kind) {
                            (0 | 1 | 3 | 10, BindingKind::Uniform { .. }) => ring_root(14 + r.binding as u64),
                            (2, BindingKind::Uniform { .. }) => root16.as_entire_binding(),
                            (4, BindingKind::Uniform { .. }) => b4_buf.as_entire_binding(),
                            (6, BindingKind::Uniform { .. }) => bank_root(20),
                            (36, _) => standard.lights[0].as_entire_binding(),
                            (37, _) => standard.lights[1].as_entire_binding(),
                            (40, _) => standard.lights[2].as_entire_binding(),
                            (96, _) => wgpu::BindingResource::Sampler(standard.sampler(0)),
                            (97, _) => wgpu::BindingResource::Sampler(standard.sampler(1)),
                            (b, BindingKind::Texture { .. }) => {
                                let slot = b - 32;
                                if let Some((_, path)) = g.maps.iter().find(|(s, _)| *s == slot) {
                                    wgpu::BindingResource::TextureView(view_of(path)?)
                                } else {
                                    let v = environment
                                        .iter()
                                        .find(|(s, _)| *s == slot)
                                        .ok_or_else(|| bad(format!("donor image t{slot}")))?;
                                    wgpu::BindingResource::TextureView(&v.1)
                                }
                            }
                            _ => return Err(bad(format!("unbound StandardBlend PS binding {r:?}"))),
                        };
                        e1.push(wgpu::BindGroupEntry { binding: r.binding, resource });
                    }
                    let group1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("1204 StandardBlend draw"),
                        layout: &pipeline.layouts[1],
                        entries: &e1,
                    });
                    draws.push(BlendDraw {
                        group1,
                        first: g.first_index,
                        count: g.index_count,
                        mesh: mi,
                    });
                }
            }
            model_index.insert(key, models.len());
            models.push(BlendModelGpu {
                _source_buffer: source_buffer,
                root16,
                root16_written: r16,
                group0,
                vbs,
                draws,
            });
        }
        let mut instances = Vec::new();
        let mut placed = Vec::new();
        for place in placements {
            let key = (place.model.clone(), place.visible);
            let Some(&model) = model_index.get(&key) else {
                continue;
            };
            let world = crate::map_water::f32_world(&place.world);
            let owner_key = format!("{}-{}", place.window[0], place.window[1]);
            if let Some(b) = local_bounds.get(&key).and_then(|local| crate::forward_bounds::placed_xz(local, &place.world)) {
                placed.push((owner_key.clone(), b));
            }
            let sb = actor_source_bank(&source, &world)?;
            let transpose = crate::standard_rock_component::source_bank_normal_transpose(&sb)?;
            let root0: [u8; crate::shared_bank::ROOT] = sb[..crate::shared_bank::ROOT].try_into().unwrap();
            instances.push(BlendInstance {
                owner_key,
                model,
                root0,
                transpose,
            });
        }
        println!(
            "906 world original {TECHNIQUE}: {} instances, {} models, {sections} source sections, {} textures, depth first {}",
            instances.len(),
            models.len(),
            views.len(),
            pipeline.depth_first.is_some()
        );
        let root16_done = vec![false; models.len()];
        Ok(WorldStandardBlendPass {
            pipeline: pipeline.pipeline,
            depth_first: pipeline.depth_first,
            models,
            donor_source,
            instances,
            active: Vec::new(),
            root16_done,
            ring,
            first_logged: false,
            owner_bounds: crate::forward_bounds::per_owner(placed),
        })
    }
}

impl WorldStandardBlendPass {
    /// L18map: world XZ extent of the placements per owner window key (`"x-z"`).
    pub fn owner_bounds(&self) -> &BTreeMap<String, [f32; 4]> {
        &self.owner_bounds
    }

    pub fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        ordinal: u64,
        drawn_keys: &BTreeSet<String>,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        directional_count: u32,
    ) -> Result<()> {
        self.active.clear();
        if drawn_keys.is_empty() || self.instances.is_empty() {
            return Ok(());
        }
        let mut shared: Option<(Vec<u8>, u32)> = None;
        self.root16_done.fill(false);
        let mut r0 = [0u8; crate::shared_bank::ROOT];
        for inst in &self.instances {
            if !drawn_keys.contains(&inst.owner_key) {
                continue;
            }
            if shared.is_none() {
                self.ring.begin_frame(ordinal);
                let current = bank(&self.donor_source)?;
                standard_directional_set_guards(&current, directional_count)?;
                let Ok(offset) = self.ring.stage(&current) else {
                    break;
                };
                shared = Some((current, offset));
            }
            let (current, shared_offset) = shared.as_ref().unwrap();
            if !self.root16_done[inst.model] {
                self.models[inst.model].write_root16(queue, current);
                self.root16_done[inst.model] = true;
            }
            crate::shared_bank::root0_with_transpose_into(&inst.root0, &inst.transpose, current, &mut r0)?;
            let (root0_offset, bank_offset) = match self.ring.stage_root(&r0) {
                Ok(off) => (off, *shared_offset),
                Err(_) => {
                    let full = crate::shared_bank::full(current, &r0);
                    let Ok(off) = self.ring.stage(&full) else {
                        break;
                    };
                    (off, off)
                }
            };
            self.active.push((inst.model, root0_offset, bank_offset));
        }
        if shared.is_some() {
            self.ring.flush(queue);
        }
        if !self.first_logged && !self.active.is_empty() {
            self.first_logged = true;
            println!(
                "906 world original {TECHNIQUE} first frame: {} active instances of {}",
                self.active.len(),
                self.instances.len()
            );
        }
        Ok(())
    }

    pub fn depth_first(&self) -> bool {
        self.depth_first.is_some()
    }

    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.record_step(pass, ExtraStep::Both);
    }

    pub fn record_step(&self, pass: &mut wgpu::RenderPass<'_>, step: ExtraStep) {
        let pipeline = match (step, &self.depth_first) {
            (ExtraStep::Depth, Some([depth, _])) => depth,
            (ExtraStep::Equal, Some([_, equal])) => equal,
            _ => &self.pipeline,
        };
        for &(model, root0_offset, bank_offset) in &self.active {
            self.models[model].record_split(pass, pipeline, root0_offset, bank_offset);
        }
    }
}

#[cfg(test)]
mod depth_first_tests {
    use super::*;

    fn fits(text: &str) -> bool {
        depth_first(&naga::front::wgsl::parse_str(text).unwrap())
    }

    #[test]
    fn only_plain_pixel_program_draws_depth_first() {
        assert!(fits("struct O { @location(0) a: vec4f, @location(1) b: vec4f }
            @fragment fn main(@location(0) c: vec4f) -> O { var s = c; for (var i = 0; i < 4; i++) { if (s.x > 1.0) { break; } s += c; } return O(s, c); }"));
        assert!(!fits("@fragment fn main(@location(0) c: vec4f) -> @location(0) vec4f { for (var i = 0; i < 4; i++) { if (c.x > 1.0) { discard; } } return c; }"));
        assert!(!fits("fn cut(a: f32) { if (a < 0.5) { discard; } } @fragment fn main(@location(0) c: vec4f) -> @location(0) vec4f { cut(c.a); return c; }"));
        assert!(!fits("struct O { @location(0) a: vec4f, @builtin(frag_depth) z: f32 } @fragment fn main(@location(0) c: vec4f) -> O { return O(c, c.x); }"));
        assert!(!fits("@vertex fn main(@location(0) c: vec4f) -> @builtin(position) vec4f { return c; }"));
    }

    #[test]
    fn depth_first_ends_with_same_pixel() {
        for scene in 0..3u32 {
            for order in 0..3u32.pow(4) {
                let draws: Vec<u32> = (0..4).map(|i| order / 3u32.pow(i) % 3).collect();
                let (mut z, mut colour) = (scene, None);
                for (i, &d) in draws.iter().enumerate() {
                    if d >= z {
                        (z, colour) = (d, Some(i));
                    }
                }
                let first = draws.iter().fold(scene, |z, &d| z.max(d));
                let equal = draws.iter().enumerate().filter(|(_, d)| **d == first).map(|(i, _)| i).next_back();
                assert_eq!((z, colour), (first, equal));
            }
        }
    }
}
