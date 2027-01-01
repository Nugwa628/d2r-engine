//! Original opaque DetailNormalMaterial props in character-select and gameplay world scenes.
use crate::actor_mips::ActorTexturePayload;
use crate::map_actor::{ActorGpu, ActorGroup, ActorMesh, ActorPose, actor_source_bank, upload_textures};
use crate::map_standard::{StandardPipeline, StandardProgram, mirror_selector, reflect_stage, standard_directional_set_guards};
use crate::map_standard_blend::ExtraStep;
use crate::map_terrain::BankRing;
use crate::{Error, Result, need};
use d2r_assets::{gamefiles, gr2::{Node, Reader}, model, texture};
use d2r_map::generation::{model_import::ModelRoots, window_packets::water_materials::{ForwardPlace, RAW20}};
use d2r_shader_iridia as shader;
use std::{collections::{BTreeMap, BTreeSet}, path::Path, sync::Arc};

pub const TECHNIQUE: &str = "DetailNormalMaterial";
const VS: &str = "data/hd/shaders/vs_models_v.bin";
const PS: &str = "data/hd/shaders/ps_detail_normal_p.bin";
const MAPS: [&str; 4] = ["AlbedoTexture", "NormalTexture", "ORMTexture", "DetailNormalTexture"];
const LIVE_IMAGES: [u32; 7] = [10, 11, 12, 13, 34, 35, 37];

fn bad(e: impl ToString) -> Error { Error::Invalid(format!("Cinematic {TECHNIQUE}: {}", e.to_string())) }

fn programs(vs_bytes: &[u8], ps_bytes: &[u8], limits: &wgpu::Limits) -> Result<StandardProgram> {
    use crate::alpha_threshold::{contract, source};
    use shader::{Stage, caller_projection::map_variant_body as projection, resource_contract::ResourceContractKind, stage_link::*};
    let vs = source(VS, vs_bytes, 0, Stage::Vertex).map_err(bad)?;
    // The source permutation table labels key 0 ALPHA_BLEND=0.
    let ps = source(PS, ps_bytes, 0, Stage::Fragment).map_err(bad)?;
    let vertex = contract(&vs, 0).map_err(bad)?;
    let fragment = contract(&ps, 1).map_err(bad)?;
    let declared = fragment.resources.iter().filter_map(|r| {
        matches!(r.resource, ResourceContractKind::Texture { .. }).then_some(r.register)
    }).collect::<BTreeSet<_>>();
    need(LIVE_IMAGES.iter().all(|slot| declared.contains(slot)), "DetailNormal physical images")?;
    let null = declared.into_iter().filter(|slot| !LIVE_IMAGES.contains(slot)).collect::<Vec<_>>();
    // The existing Standard-family structural projection checks the typed slots
    // and exact sample forms before replacing null reads. Its material t13 stays live.
    let capability = projection::MapVariantBodyCapability::seal(&vs, &ps, &null).map_err(bad)?;
    let fragment = shader::projected_caller_contract(&ps, &fragment, capability.projection()).map_err(bad)?;
    let draw = DrawContract { revision: DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 };
    let pair = shader::prepare_controlled_graphics(projection::PROFILE, &vs, &ps, &vertex, &fragment, &draw,
        &crate::map_water::target(limits, false), Some(capability.projection())).map_err(bad)?;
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
    let receipt = serde_json::json!({"vertex": vs.identity(), "fragment": ps.identity(), "physical_images": LIVE_IMAGES, "typed_null_images": null});
    Ok(StandardProgram { vertex, fragment, receipt })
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
    if !mat.data.valid() || !r.has(mat, "ExtendedData").map_err(bad)? { return Ok(None); }
    let ext = object(r, mat, "ExtendedData")?;
    if !ext.data.valid() || !r.has(ext, "technique").map_err(bad)? { return Ok(None); }
    let technique = r.find(ext, "technique").map_err(bad)?;
    if r.string(technique).map_err(bad)? != TECHNIQUE { return Ok(None); }
    let mut value = |name| -> Result<u32> {
        if !r.has(ext, name).map_err(bad)? {
            return Ok(1.0f32.to_bits());
        }
        let field = r.find(ext, name).map_err(bad)?;
        need(field.member.kind == 10 && field.member.array == 0, "DetailNormal scalar type")?;
        let value = r.number(field, 0).map_err(bad)?;
        need(value.is_finite(), "finite DetailNormal scalar")?;
        Ok(value.to_bits())
    };
    // ps_detail_normal_p b4[0].x scales UV; .y scales the sampled normal XY.
    Ok(Some([value("DetailTilingRate")?, value("DetailIntensity")?, 0, 0]))
}

fn meshes(bytes: &[u8], visible: u32) -> Result<(Vec<ActorMesh>, Option<crate::forward_bounds::LocalBox>)> {
    let mut r = Reader::new(bytes).map_err(bad)?;
    let model = model::read_model(&mut r).map_err(bad)?;
    let root = r.root();
    let nodes = array(&mut r, root, "Meshes")?;
    need(nodes.len() == model.meshes.len(), "original DetailNormal mesh records")?;
    let mut result = Vec::new();
    let mut local = None;
    for (mesh, node) in model.meshes.into_iter().zip(nodes) {
        if visible & mesh.render_layer == 0 { continue; }
        let bindings = array(&mut r, node, "MaterialBindings")?;
        let mut groups = Vec::new();
        for section in mesh.groups {
            let Some(binding) = bindings.get(section.material as usize) else { continue };
            let Some(block) = select_material(&mut r, *binding)? else { continue };
            let range = section.first_index as usize..(section.first_index as usize + section.index_count as usize);
            need(section.index_count > 0 && section.index_count % 3 == 0 && mesh.indices.get(range).is_some(), "DetailNormal triangle range")?;
            let maps = MAPS.iter().map(|name| {
                let path = section.texture_maps.get(*name).filter(|s| !s.is_empty()).ok_or_else(|| bad(format!("missing {name}")))?;
                Ok(((*name).into(), path.replace('\\', "/").to_ascii_lowercase()))
            }).collect::<Result<_>>()?;
            groups.push(ActorGroup { first_index: section.first_index, index_count: section.index_count, material_name: section.material_name, maps, block, threshold: None });
        }
        if groups.is_empty() { continue; }
        let raw = mesh.raw_vertices;
        need(!mesh.skinned && raw.stride() == 20 && raw.fields().len() == RAW20.len() && raw.fields().iter().zip(RAW20)
            .all(|(field, (name, kind, lanes, offset, size))| field.name == name && field.original_kind == kind
                && field.array_len == lanes && field.offset == offset && field.byte_size == size), "original DetailNormal raw20 vertices")?;
        for v in &mesh.vertices { crate::forward_bounds::extend(&mut local, v.position); }
        result.push(ActorMesh { name: mesh.name, raw20: raw.bytes().to_vec(), indices: Arc::new(mesh.indices), groups: Arc::new(groups) });
    }
    Ok((result, local))
}

type ModelKey = (String, u32);
type Box3 = [[f32; 3]; 2];

fn model_box(meshes: &[ActorMesh]) -> Option<Box3> {
    let mut all = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    let mut any = false;
    for mesh in meshes {
        if mesh.raw20.len() < 20 || mesh.raw20.len() % 20 != 0 {
            return None;
        }
        for row in mesh.raw20.chunks_exact(20) {
            let p = d2r_map::caster_bounds::raw20_position(row);
            for k in 0..3 {
                all[0][k] = all[0][k].min(p[k]);
                all[1][k] = all[1][k].max(p[k]);
            }
            any = true;
        }
    }
    any.then_some(all)
}

fn world_box(local: &Box3, world: &[f32; 16]) -> Option<Box3> {
    let mut r = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    for c in 0..8 {
        let p: [f32; 3] = std::array::from_fn(|k| local[(c >> k) & 1][k]);
        for k in 0..3 {
            let v = p[0] * world[k] + p[1] * world[4 + k] + p[2] * world[8 + k] + world[12 + k];
            if !v.is_finite() {
                return None;
            }
            r[0][k] = r[0][k].min(v);
            r[1][k] = r[1][k].max(v);
        }
    }
    Some(r)
}

struct Instance {
    model: usize,
    root0: [u8; crate::shared_bank::ROOT],
    transpose: [f32; 16],
    root0_offset: u32,
    bank_offset: u32,
}

pub struct DetailNormalPass {
    models: Vec<ActorGpu>,
    donor_source: Vec<u8>,
    instances: Vec<Instance>,
    section_draws: usize,
    ring: BankRing,
}

struct WorldInstance {
    owner_key: String,
    model: usize,
    root0: [u8; crate::shared_bank::ROOT],
    transpose: [f32; 16],
    bounds: Option<Box3>,
}

/// Gameplay world DetailNormalMaterial pass (Act I cliffs, Act III stairs/riverbanks, Act V mountains).
/// Filters instances to currently drawn windows and allows mirrored placements (`actor_source_bank` sets
/// `TANGENT_SIGN_AT = -1.0`; `StandardPipeline` draws unculled).
pub struct WorldDetailNormalPass {
    models: Vec<ActorGpu>,
    donor_source: Vec<u8>,
    instances: Vec<WorldInstance>,
    active: Vec<(usize, u32, u32, Option<Box3>)>,
    depth_first: Option<[wgpu::RenderPipeline; 2]>,
    root16_done: Vec<bool>,
    ring: BankRing,
    first_logged: bool,
    /// L18map: world XZ extent of this pass's placements per owner window key.
    owner_bounds: BTreeMap<String, [f32; 4]>,
}

pub struct PreparedDetailNormal {
    pipeline: StandardPipeline,
    meshes: BTreeMap<ModelKey, Vec<ActorMesh>>,
    views: Vec<(String, wgpu::TextureView)>,
    placements: Vec<ForwardPlace>,
    ring: BankRing,
    local_bounds: BTreeMap<ModelKey, crate::forward_bounds::LocalBox>,
    depth_first: bool,
}

impl PreparedDetailNormal {
    pub fn load(root: &Path, device: &wgpu::Device, queue: &wgpu::Queue, placements: Vec<ForwardPlace>) -> Result<Option<Self>> {
        if placements.is_empty() { return Ok(None); }
        let roots = ModelRoots::endless(root);
        let read = |path: &str| roots.read(path).map_err(|error| bad(format!("{path}: {error}")));
        let shader_root = root.join(crate::map_reflections::SHADER_SOURCE_ROOT);
        let program = programs(&gamefiles::read_under(&shader_root, VS)?, &gamefiles::read_under(&shader_root, PS)?, &device.limits())?;
        let pipeline = StandardPipeline::new(device, &program)?;
        let ring = BankRing::new(device, 3, placements.len().clamp(2, 512) as u32)?;
        let keys = placements.iter().map(|place| (place.model.clone(), place.visible)).collect::<BTreeSet<_>>();
        let mut source_meshes = BTreeMap::new();
        let mut local_bounds = BTreeMap::new();
        let mut paths = BTreeSet::new();
        for key in keys {
            let meshes = match meshes(&read(&key.0)?, key.1) {
                Ok((m, local)) => {
                    if let Some(local) = local.filter(|_| !m.is_empty()) { local_bounds.insert(key.clone(), local); }
                    m
                }
                Err(error) => {
                    println!("906 world {TECHNIQUE} skip {}: {error}", key.0);
                    continue;
                }
            };
            for group in meshes.iter().flat_map(|mesh| mesh.groups.iter()) { paths.extend(group.maps.values().cloned()); }
            if !meshes.is_empty() { source_meshes.insert(key, meshes); }
        }
        if source_meshes.is_empty() { return Ok(None); }
        let textures = paths.into_iter().map(|path| {
            let texture = texture::read_texture(&read(&path)?).map_err(|error| bad(format!("{path}: {error}")))?;
            Ok((path, texture))
        }).collect::<Result<Vec<_>>>()?;
        let views = upload_textures(device, queue, &textures)?;
        let depth_first = crate::map_standard_blend::depth_first(&program.fragment.module);
        Ok(Some(Self { pipeline, meshes: source_meshes, views, placements, ring, local_bounds, depth_first }))
    }

    pub fn bind(self, device: &wgpu::Device, standard: &StandardPipeline,
        donor: &crate::map_standard::StandardWindow) -> Result<DetailNormalPass> {
        let Self { mut pipeline, meshes: source_meshes, views, placements, ring, .. } = self;
        pipeline.lights = standard.lights.clone();
        pipeline.use_samplers([standard.sampler(0).clone(), standard.sampler(1).clone()]);
        let (source, environment) = donor.actor_donor()?;
        let empty = Arc::new(ActorTexturePayload::resident(vec![]));
        let mut models = Vec::with_capacity(source_meshes.len());
        let mut model_index = BTreeMap::new();
        let mut sections = 0;
        let mut model_sections = Vec::with_capacity(source_meshes.len());
        let donor_source = actor_source_bank(&source, &d2r_animation::identity())?;
        for (key, meshes) in source_meshes {
            let count: usize = meshes.iter().map(|mesh| mesh.groups.len()).sum();
            sections += count;
            let pose = ActorPose { meshes, textures: empty.clone(), root_rotation: [0., 0., 0., 1.], receipt: Arc::new(serde_json::Value::Null) };
            let gpu = ActorGpu::bind_detail_views(device, &pipeline, &ring, &pose, donor_source.clone(), &source, &environment, &views)?;
            model_index.insert(key, models.len());
            models.push(gpu);
            model_sections.push(count);
        }
        let mut instances = Vec::new();
        let mut section_draws = 0usize;
        for place in placements {
            let key = (place.model.clone(), place.visible);
            let Some(&model) = model_index.get(&key) else { continue };
            let world = crate::map_water::f32_world(&place.world);
            need(!mirror_selector(&world), "original cinematic DetailNormal placement is not mirrored")?;
            section_draws += model_sections[model];
            let sb = actor_source_bank(&source, &world)?;
            let transpose = crate::standard_rock_component::source_bank_normal_transpose(&sb)?;
            let root0: [u8; crate::shared_bank::ROOT] = sb[..crate::shared_bank::ROOT].try_into().unwrap();
            instances.push(Instance { model, root0, transpose, root0_offset: 0, bank_offset: 0 });
        }
        println!("906 Cinematic original {TECHNIQUE}: {} instances, {} models, {sections} source sections, {section_draws} section draws, {} textures",
            instances.len(), models.len(), views.len());
        Ok(DetailNormalPass { models, donor_source, instances, section_draws, ring })
    }

    pub fn bind_world(self, device: &wgpu::Device, standard: &StandardPipeline,
        donor: &crate::map_standard::StandardWindow) -> Result<WorldDetailNormalPass> {
        let Self { mut pipeline, meshes: source_meshes, views, placements, ring, local_bounds, depth_first } = self;
        pipeline.lights = standard.lights.clone();
        pipeline.use_samplers([standard.sampler(0).clone(), standard.sampler(1).clone()]);
        let depth_first_pipes = pipeline.prez.as_ref().filter(|_| depth_first).map(|p| [p.depth[0].clone(), p.equal[0].clone()]);
        let (source, environment) = donor.actor_donor()?;
        let empty = Arc::new(ActorTexturePayload::resident(vec![]));
        let mut models = Vec::with_capacity(source_meshes.len());
        let mut model_boxes = Vec::with_capacity(source_meshes.len());
        let mut model_index = BTreeMap::new();
        let mut sections = 0;
        let donor_source = actor_source_bank(&source, &d2r_animation::identity())?;
        for (key, meshes) in source_meshes {
            sections += meshes.iter().map(|mesh| mesh.groups.len()).sum::<usize>();
            model_boxes.push(model_box(&meshes));
            let pose = ActorPose { meshes, textures: empty.clone(), root_rotation: [0., 0., 0., 1.], receipt: Arc::new(serde_json::Value::Null) };
            let gpu = ActorGpu::bind_detail_views(device, &pipeline, &ring, &pose, donor_source.clone(), &source, &environment, &views)?;
            model_index.insert(key, models.len());
            models.push(gpu);
        }
        let mut instances = Vec::new();
        let mut placed = Vec::new();
        for place in placements {
            let key = (place.model.clone(), place.visible);
            let Some(&model) = model_index.get(&key) else { continue };
            let world = crate::map_water::f32_world(&place.world);
            let owner_key = format!("{}-{}", place.window[0], place.window[1]);
            if let Some(b) = local_bounds.get(&key).and_then(|local| crate::forward_bounds::placed_xz(local, &place.world)) {
                placed.push((owner_key.clone(), b));
            }
            let bounds = model_boxes[model].as_ref().and_then(|b| world_box(b, &world));
            let sb = actor_source_bank(&source, &world)?;
            let transpose = crate::standard_rock_component::source_bank_normal_transpose(&sb)?;
            let root0: [u8; crate::shared_bank::ROOT] = sb[..crate::shared_bank::ROOT].try_into().unwrap();
            instances.push(WorldInstance { owner_key, model, root0, transpose, bounds });
        }
        let owner_bounds = crate::forward_bounds::per_owner(placed);
        println!("906 world original {TECHNIQUE}: {} instances, {} models, {sections} source sections, {} textures",
            instances.len(), models.len(), views.len());
        let root16_done = vec![false; models.len()];
        Ok(WorldDetailNormalPass { models, donor_source, instances, active: Vec::new(), depth_first: depth_first_pipes, root16_done, ring, first_logged: false, owner_bounds })
    }
}

impl DetailNormalPass {
    pub fn load(root: &Path, device: &wgpu::Device, queue: &wgpu::Queue, standard: &StandardPipeline,
        donor: &crate::map_standard::StandardWindow, placements: &[ForwardPlace]) -> Result<Option<Self>> {
        PreparedDetailNormal::load(root, device, queue, placements.to_vec())?
            .map(|prepared| prepared.bind(device, standard, donor)).transpose()
    }


    pub fn prepare(&mut self, queue: &wgpu::Queue, ordinal: u64, bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>, directional_count: u32) -> Result<()> {
        if self.instances.is_empty() {
            return Ok(());
        }
        self.ring.begin_frame(ordinal);
        let shared = bank(&self.donor_source)?;
        standard_directional_set_guards(&shared, directional_count)?;
        for m in &self.models {
            m.write_root16(queue, &shared)?;
        }
        let shared_offset = self.ring.stage(&shared)?;
        let mut r0 = [0u8; crate::shared_bank::ROOT];
        for instance in &mut self.instances {
            crate::shared_bank::root0_with_transpose_into(&instance.root0, &instance.transpose, &shared, &mut r0)?;
            if let Ok(root0_offset) = self.ring.stage_root(&r0) {
                instance.root0_offset = root0_offset;
                instance.bank_offset = shared_offset;
            } else {
                let full = crate::shared_bank::full(&shared, &r0);
                let off = self.ring.stage(&full)?;
                instance.root0_offset = off;
                instance.bank_offset = off;
            }
        }
        self.ring.flush(queue);
        Ok(())
    }

    pub fn instance_count(&self) -> usize {
        self.instances.len()
    }

    pub fn section_draws(&self) -> usize {
        self.section_draws
    }

    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        for instance in &self.instances {
            self.models[instance.model].record_split(pass, instance.root0_offset, instance.bank_offset);
        }
    }
}

impl WorldDetailNormalPass {
    /// L18map: world XZ extent of the placements per owner window key (`"x-z"`).
    pub fn owner_bounds(&self) -> &BTreeMap<String, [f32; 4]> { &self.owner_bounds }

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
                self.models[inst.model].write_root16(queue, current)?;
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
            self.active.push((inst.model, root0_offset, bank_offset, inst.bounds));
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
        for &(model, root0_offset, bank_offset, _) in &self.active {
            self.models[model].record_split(pass, root0_offset, bank_offset);
        }
    }

    pub fn record_step(&self, pass: &mut wgpu::RenderPass<'_>, clip: &[f32; 16], step: ExtraStep) {
        for &(model, root0_offset, bank_offset, bounds) in &self.active {
            if bounds.is_some_and(|b| !crate::map_shadows::box_in_clip(&b, clip)) {
                continue;
            }
            let gpu = &self.models[model];
            match (step, &self.depth_first) {
                (ExtraStep::Depth, Some([depth, _])) => gpu.record_depth(pass, depth, root0_offset, bank_offset),
                (ExtraStep::Equal, Some([_, equal])) => gpu.record_colour(pass, equal, root0_offset, bank_offset),
                _ => gpu.record_split(pass, root0_offset, bank_offset),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piece_box_holds_every_vertex() {
        let mesh = |points: &[[i16; 3]]| ActorMesh {
            name: String::new(),
            raw20: points
                .iter()
                .flat_map(|p| {
                    let mut row = [0u8; 20];
                    for (k, v) in p.iter().chain([&0]).enumerate() {
                        row[k * 2..k * 2 + 2].copy_from_slice(&v.to_le_bytes());
                    }
                    row
                })
                .collect(),
            indices: Default::default(),
            groups: Default::default(),
        };
        let meshes = [mesh(&[[-9000, 0, 40], [300, 32000, -700]]), mesh(&[[25000, -31000, 8000]])];
        let local = model_box(&meshes).unwrap();
        for world in [
            [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 500., -3., 800., 1.],
            [0., 0., -7., 0., 0., 7., 0., 0., 7., 0., 0., 0., -40., 2., 60., 1.],
            [-2., 0., 0., 0., 0., 1.4, 1.4, 0., 0., -1.4, 1.4, 0., 0., 0., 0., 1.],
        ] {
            let b = world_box(&local, &world).unwrap();
            for row in meshes.iter().flat_map(|m| m.raw20.chunks_exact(20)) {
                let p = d2r_map::caster_bounds::raw20_position(row);
                for k in 0..3 {
                    let v = p[0] * world[k] + p[1] * world[4 + k] + p[2] * world[8 + k] + world[12 + k];
                    assert!(b[0][k] - 1e-3 <= v && v <= b[1][k] + 1e-3, "{b:?} {v}");
                }
            }
        }
        assert!(model_box(&[]).is_none() && model_box(&[mesh(&[])]).is_none());
    }
}
