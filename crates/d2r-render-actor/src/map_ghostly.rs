//! Installed material passes used when a Ghostly Champion has half visibility.
use crate::{Error, Result};
use d2r_assets::gr2::Reader;

pub const OPACITY: f32 = 0.5;

/// Original Standard material texture slots past t10..t13 that the threshold options add:
/// t14 `ThresholdTexture` when Secondary alpha threshold or Material threshold is enabled,
/// t17..t19 the second map set when Material threshold is enabled. A name the material has no
/// `Maps` entry for binds the original `black4x4_alb.texture`, as in the original texture helper.
pub const THRESHOLD_MAPS: [(u32, &str); 4] = [(14, "ThresholdTexture"), (17, "AlbedoTexture2"), (18, "NormalTexture2"), (19, "ORMTexture2")];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Material {
    variant: bool,
    pub skin: bool,
    pub double_sided: bool,
    /// Original ALPHA_THRESHOLD request: Primary enable byte + 2 x Secondary enable byte (0..=3).
    alpha_threshold: u8,
    /// Original MATERIAL_THRESHOLD request: Material threshold enable byte != 0.
    material_threshold: bool,
    pub block: [u32; 4],
}

impl Material {
    pub(crate) const HAIR: Self = Self { variant: false, skin: false, double_sided: true, alpha_threshold: 0, material_threshold: false, block: [0; 4] };
    /// The threshold maps this material's original request names (see [`THRESHOLD_MAPS`]).
    pub(crate) fn threshold_maps(&self) -> impl Iterator<Item = (u32, &'static str)> {
        let secondary = self.alpha_threshold >= 2;
        let material = self.material_threshold;
        THRESHOLD_MAPS.into_iter().filter(move |(slot, _)| if *slot == 14 { secondary || material } else { material })
    }

    /// Optional material maps bound by this Ghostly shader key that default to `black4x4_alb.texture`
    /// when absent or empty in the model's `Maps` table (`MaskTexture` for `COLOR_VARIANT=1`,
    /// `ThicknessTexture` for `SKIN_LIGHTING=1`, and any active threshold maps).
    pub(crate) fn fallback_maps(&self) -> impl Iterator<Item = &'static str> {
        self.variant.then_some("MaskTexture").into_iter()
            .chain(self.skin.then_some("ThicknessTexture"))
            .chain(self.threshold_maps().map(|(_, name)| name))
    }
}

pub(crate) fn material(reader: &mut Reader, mesh: usize, index: u32, block: [u32; 4]) -> Result<Option<Material>> {
    let root = reader.root();
    let field = reader.find(root, "Meshes")?;
    let Some(&node) = reader.array(field)?.get(mesh) else { return Ok(None) };
    let field = reader.find(node, "MaterialBindings")?;
    let Some(&binding) = reader.array(field)?.get(index as usize) else { return Ok(None) };
    let field = reader.find(binding, "Material")?;
    let material = reader.object(field)?;
    if !material.data.valid() || !material.type_ref.valid() || !reader.has(material, "ExtendedData")? { return Ok(None); }
    let field = reader.find(material, "ExtendedData")?;
    let ext = reader.object(field)?;
    if !ext.data.valid() || !ext.type_ref.valid() || !reader.has(ext, "technique")? { return Ok(None); }
    let field = reader.find(ext, "technique")?;
    let variant = match reader.string(field)?.as_str() {
        "VariantMaterial" => true,
        "StandardMaterial" => false,
        _ => return Ok(None),
    };
    // The original reads the first byte of each property and treats an absent one as zero.
    let mut byte = |name| -> Result<u8> {
        if !reader.has(ext, name)? { return Ok(0); }
        let field = reader.find(ext, name)?;
        Ok(reader.bytes(field.data, 1)?[0])
    };
    // ghostly130: the original request is ALPHA_THRESHOLD = Primary + 2 x Secondary (raw enable
    // bytes) for the layer depth, weighted and dither programs and MATERIAL_THRESHOLD = Material
    // threshold != 0 for the weighted program; every Standard/Variant group gets the fade passes.
    let alpha_threshold = u32::from(byte("PrimaryAlphaThresholdEnabled")?) + 2 * u32::from(byte("SecondaryAlphaThresholdEnabled")?);
    let material_threshold = byte("MaterialThresholdEnabled")? != 0;
    let skin = byte("SkinShading")? != 0;
    let double_sided = byte("IsDoubleSided")? != 0;
    if alpha_threshold > 3 {
        // the installed programs declare ALPHA_THRESHOLD 0..=3 only
        println!("906 Bestiary Ghostly: mesh {mesh} material {index} requests ALPHA_THRESHOLD {alpha_threshold} (no installed program); group drawn Normal");
        return Ok(None);
    }
    Ok(Some(Material { variant, skin, alpha_threshold: alpha_threshold as u8, material_threshold, double_sided, block }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Pass { Depth, Weighted, Dither }
impl Pass {
    pub(crate) fn label(self) -> &'static str {
        match self { Self::Depth => "Ghostly layer depth", Self::Weighted => "Ghostly weighted colour EQUAL", Self::Dither => "Ghostly dithered linear depth MIN" }
    }
    pub(crate) fn targets(self) -> Vec<Option<wgpu::ColorTargetState>> {
        match self {
            Self::Depth => vec![],
            Self::Weighted => crate::map_hair_weighted::weighted_targets().to_vec(),
            Self::Dither => {
                let minimum = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Min };
                vec![Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::R32Float, blend: Some(wgpu::BlendState {color: minimum, alpha: minimum}), write_mask: wgpu::ColorWrites::RED })]
            }
        }
    }
    fn program(self, material: Material, shaders: &crate::map_hair::HairShaders) -> Result<(&'static str, u32)> {
        let threshold = ["0", "1", "2", "3"][usize::from(material.alpha_threshold.min(3))];
        let skin = if material.skin { "1" } else { "0" };
        let family = match self { Self::Depth => "ps_models_shadows_p", Self::Weighted => "ps_models_p", Self::Dither => "ps_ghost_depth_dither_p" };
        let bytes = shaders.get(&format!("data/hd/shaders/{family}.bin")).map_err(Error::Invalid)?;
        let metadata = d2r_assets::shader_container::ShaderResource::parse(&bytes)?;
        let pairs: &[(&str, &str)] = match self {
            Self::Weighted => &[("MATERIAL_THRESHOLD",if material.material_threshold { "1" } else { "0" }),("COLOR_VARIANT",if material.variant { "1" } else { "0" }),
                ("ALPHA_THRESHOLD",threshold),("ALPHA_BLEND","1"),("SKIN_LIGHTING",skin)],
            _ => &[("ALPHA_THRESHOLD",threshold)],
        };
        Ok((family, metadata.key(pairs)?))
    }
}

#[cfg(feature = "map-particles")]
mod gpu {
    use super::*;
    use crate::{map_actor::ActorSet, map_hair::HairShaders, map_hair_weighted::{WeightedTargets, resolve_wgsl},
        map_skin::{SkinGpu, SkinMesh, SurfacePass, prepare_lookup, shared_lookup}, precise_stage::PreciseOwner};
    use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::Arc};
    pub struct Gpu {
        batches: Vec<[SkinGpu;3]>,
        pub covers: Vec<(usize,u32)>,
        targets: Arc<Targets>,
    }
    pub struct Targets {
        weighted: WeightedTargets,
        depth: wgpu::Texture,
        depth_view: wgpu::TextureView,
    }

    /// The CPU inputs of one unit's Ghostly passes, taken on the frame thread
    /// (cheap) and handed to [`prepare`] on a worker thread.
    #[derive(Clone)]
    pub struct Plan {
        root: PathBuf,
        materials: Arc<BTreeMap<Material, Vec<SkinMesh>>>,
        shaders: HairShaders,
        hair_variants: Vec<u8>,
    }

    /// The device work of one [`Plan`]: translated programs, compiled pipelines (kept in the
    /// shared surface cache), the skin lookup and the uploaded mask and thickness maps.
    pub struct Prepared {
        shaders: HairShaders,
        programs: BTreeMap<(&'static str, u32), d2r_shader_iridia::PreparedGraphics>,
        lut: Option<wgpu::Texture>,
        textures: Vec<(String, wgpu::TextureView)>,
        geometry: BTreeMap<usize, (wgpu::Buffer, wgpu::Buffer)>,
        pub ms: f64,
    }

    impl Plan {
        /// `None`: the unit has no Ghostly material, or the device cannot draw the source passes
        /// exactly (it stays Normal and says why).
        pub fn new(owner: &PreciseOwner, root: &Path, actor: &ActorSet) -> Result<Option<Self>> {
            let materials = actor.ghost_meshes()?;
            if materials.is_empty() && actor.hair.is_empty() { return Ok(None); }
            // The source extra linear-depth pass MIN-blends R32Float; without the device feature no
            // exact equivalent exists here, so the unit stays Normal and says why.
            if !owner.device().features().contains(wgpu::Features::FLOAT32_BLENDABLE) {
                println!("906 Bestiary Ghostly unavailable: device lacks FLOAT32_BLENDABLE (source R32Float MIN linear depth); unit drawn Normal");
                return Ok(None);
            }
            let mut shaders = actor.shaders.clone().ok_or_else(||Error::Invalid("Ghostly actor lacks source shader inputs".into()))?;
            for family in ["vs_models_shadows_v","ps_models_shadows_p","vs_models_v","ps_models_p","ps_ghost_depth_dither_p",crate::map_skin::LUT_SOURCE.0] {
                let file = if family == crate::map_skin::LUT_SOURCE.0 { family.to_owned() } else { format!("data/hd/shaders/{family}.bin") };
                if shaders.get(&file).is_err() {
                    let bytes = d2r_assets::gamefiles::read_under(&root.join(".local/extracted"), &file)
                        .map_err(|e|Error::Invalid(format!("{file}: {e}")))?;
                    shaders.files.push((file,Arc::from(bytes),"installed game"));
                }
            }
            let hair_variants = crate::map_hair::ghost_hair_variants(&actor.hair);
            Ok(Some(Self { root: root.to_path_buf(), materials: Arc::new(materials), shaders, hair_variants }))
        }
    }

    /// The slow part of a Ghostly bind: program translation, module and pipeline compiles (kept
    /// in the shared caches), the skin lookup dispatch and the installed map reads and uploads.
    /// Runs on a worker thread while the frame thread keeps drawing the unit as it is.
    pub fn prepare(owner: &PreciseOwner, plan: &Plan) -> Result<Prepared> {
        let start = std::time::Instant::now();
        let (device, queue) = (owner.device(), owner.queue());
        let limits = device.limits();
        let mut programs = BTreeMap::new();
        for material in plan.materials.keys() {
            for kind in [Pass::Depth, Pass::Weighted, Pass::Dither] {
                let (family,key) = kind.program(*material,&plan.shaders)?;
                if let std::collections::btree_map::Entry::Vacant(entry) = programs.entry((family,key)) {
                    entry.insert(crate::map_zombie_surface::actor_pair(&plan.shaders,&limits,kind != Pass::Weighted,family,key)?);
                }
                crate::map_skin::surface_pipeline(owner, &programs[&(family,key)], SurfacePass::Ghost(kind, *material))?;
            }
        }
        if !plan.hair_variants.is_empty() {
            crate::map_hair::prewarm_ghost_hair(owner, &plan.root, &plan.shaders, &plan.hair_variants)?;
        }
        let lut = if plan.materials.keys().any(|m| m.skin) {
            Some(shared_lookup(owner,&prepare_lookup(&plan.shaders,&limits)?.0)?)
        } else {None};
        let mut paths = std::collections::BTreeSet::new();
        for (material, meshes) in plan.materials.iter() {
            for group in meshes.iter().flat_map(|mesh| &mesh.groups) {
                for field in ["MaskTexture", "ThicknessTexture"] {
                    if (field == "MaskTexture" && !material.variant) || (field == "ThicknessTexture" && !material.skin) { continue; }
                    if let Some(path) = group.maps.get(field) { paths.insert(path.clone()); }
                }
                // ghostly130: t14 / t17..t19 (absent names were set to the original black4x4 by `ghost_meshes`)
                for (_, field) in material.threshold_maps() {
                    if let Some(path) = group.maps.get(field) { paths.insert(path.clone()); }
                }
            }
        }
        let mut pending = Vec::new();
        for path in paths {
            let bytes = d2r_assets::gamefiles::read_under(&plan.root.join(".local/extracted"),&path)?;
            pending.push((path,d2r_assets::texture::read_texture(&bytes)?));
        }
        let textures = crate::map_actor::upload_textures(device,queue,&pending)?;
        let mut geometry = BTreeMap::new();
        for mesh in plan.materials.values().flatten() {
            geometry.entry(mesh.body_mesh).or_insert_with(|| crate::map_skin::upload_surface_mesh(device, mesh));
        }
        Ok(Prepared { geometry, shaders: plan.shaders.clone(), programs, lut, textures, ms: start.elapsed().as_secs_f64() * 1e3 })
    }

    impl Targets {
        pub fn extent(&self) -> [u32; 2] { self.weighted.extent }
        pub fn new(owner: &PreciseOwner, extent: [u32; 2]) -> Result<Self> {
            let (device, queue) = (owner.device(), owner.queue());
            let (vs,fs,source)=resolve_wgsl().map_err(Error::Invalid)?;
            let targets=WeightedTargets::with_retained_reveal(device,queue,extent,(&vs,&fs,&source))?;
            let depth=device.create_texture(&wgpu::TextureDescriptor { label:Some("Ghostly layer depth"),size:wgpu::Extent3d {width:extent[0],height:extent[1],depth_or_array_layers:1},mip_level_count:1,sample_count:1,dimension:wgpu::TextureDimension::D2,format:crate::map_terrain::scene_depth_format(),usage:wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::COPY_DST,texture_binding_view_dimension: None, view_formats:&[] });
            let depth_view=depth.create_view(&Default::default());
            Ok(Self { weighted: targets, depth, depth_view })
        }
    }

    impl Gpu {
        /// Binds a prepared plan on the frame thread: buffers and bind groups only.
        #[allow(clippy::too_many_arguments)]
        pub fn bind(owner: &PreciseOwner, plan: &Plan, prepared: &Prepared, opaque: &crate::map_actor::ActorGpu, emissive: bool, views: &[(String,wgpu::TextureView)],
            lights: &[wgpu::Buffer;3], bank: &[u8], donor: &[(u32,wgpu::TextureView)], extent: [u32;2]) -> Result<Self> {
            Self::bind_shared(owner, plan, prepared, opaque, emissive, views, lights, bank, donor, Arc::new(Targets::new(owner, extent)?))
        }
        #[allow(clippy::too_many_arguments)]
        pub fn bind_shared(owner: &PreciseOwner, plan: &Plan, prepared: &Prepared, opaque: &crate::map_actor::ActorGpu, emissive: bool, views: &[(String,wgpu::TextureView)],
            lights: &[wgpu::Buffer;3], bank: &[u8], donor: &[(u32,wgpu::TextureView)], targets: Arc<Targets>) -> Result<Self> {
            let device = owner.device();
            println!("906 Bestiary Ghostly device feature FLOAT32_BLENDABLE present ({:?})", owner.adapter_info().backend);
            let mut views = views.to_vec();
            for (path, view) in &prepared.textures {
                if !views.iter().any(|(p,_)| p == path) { views.push((path.clone(), view.clone())); }
            }
            let mut batches = Vec::new(); let mut covers = Vec::new();
            for (material,meshes) in plan.materials.iter() {
                let mut material = *material;
                if !emissive { material.block[3] = 0; }
                let bind = |kind:Pass| -> Result<SkinGpu> {
                    let (family,key) = kind.program(material,&prepared.shaders)?;
                    let program = prepared.programs.get(&(family,key)).ok_or_else(|| Error::Invalid(format!("Ghostly program {family}/{key} was not prepared")))?;
                    let mut gpu = SkinGpu::bind_surface_geometry(owner,&plan.root,program,if kind == Pass::Weighted && material.skin {prepared.lut.clone()} else {None},
                        SurfacePass::Ghost(kind,material),meshes,&views,lights,bank,donor,None,Some(&prepared.geometry))?;
                    if emissive && kind == Pass::Weighted { gpu.bind_animated_materials(device, opaque)?; }
                    Ok(gpu)
                };
                let batch = [bind(Pass::Depth)?,bind(Pass::Weighted)?,bind(Pass::Dither)?];
                covers.extend_from_slice(&batch[0].covers);
                batches.push(batch);
            }
            println!("906 Bestiary Ghostly original body groups={} material batches={} visibility={}",covers.len(),batches.len(),OPACITY);
            Ok(Self{batches,covers,targets})
        }
        pub fn extent(&self)->[u32;2]{self.targets.extent()}
        pub fn reveal(&self)->&wgpu::TextureView{&self.targets.weighted.reveal_view}
        pub fn stage(&mut self, queue:&wgpu::Queue, bank:&[u8], source:&[u8], palette:&[[f32;16]], authored:bool)->Result<()> {
            for batch in &mut self.batches {for pass in batch {pass.stage_surface(queue,bank,source,palette,authored)?;}}
            Ok(())
        }
        #[cfg(feature = "map-atmosphere")]
        pub fn dither(&self, hair: Option<&crate::map_hair::HairGpu>, queue:&wgpu::Queue, encoder:&mut wgpu::CommandEncoder, linear:crate::map_assao::LinearDepthTarget<'_>, opaque_depth:&wgpu::TextureView, excluded:&[(usize,u32)]) {
            for batch in &self.batches { batch[2].stage_linear_depth(queue, &linear); }
            if let Some(hair) = hair { hair.stage_ghost_depth(queue, &linear); }
            let mut pass=encoder.begin_render_pass(&wgpu::RenderPassDescriptor{label:Some(Pass::Dither.label()),
                color_attachments:&[Some(wgpu::RenderPassColorAttachment{view:linear.view,depth_slice:None,resolve_target:None,ops:wgpu::Operations{load:wgpu::LoadOp::Load,store:wgpu::StoreOp::Store}})],
                depth_stencil_attachment:Some(wgpu::RenderPassDepthStencilAttachment{view:opaque_depth,depth_ops:None,stencil_ops:None}),..Default::default()});
            for batch in &self.batches {batch[2].record_except(&mut pass,excluded);}
            if let Some(hair) = hair { hair.record_ghost(&mut pass, Pass::Dither); }
        }
        pub fn encode(&self, hair: Option<&crate::map_hair::HairGpu>, encoder:&mut wgpu::CommandEncoder, opaque_depth:&wgpu::Texture, hdr:&wgpu::Texture, view:&wgpu::TextureView, excluded:&[(usize,u32)])->Result<()> {
            encoder.copy_texture_to_texture(opaque_depth.as_image_copy(),self.targets.depth.as_image_copy(),self.targets.depth.size());
            let ds=||wgpu::RenderPassDepthStencilAttachment{view:&self.targets.depth_view,depth_ops:Some(wgpu::Operations{load:wgpu::LoadOp::Load,store:wgpu::StoreOp::Store}),stencil_ops:None};
            {
                let mut pass=encoder.begin_render_pass(&wgpu::RenderPassDescriptor{label:Some(Pass::Depth.label()),color_attachments:&[],depth_stencil_attachment:Some(ds()),..Default::default()});
                for batch in &self.batches {batch[0].record_except(&mut pass,excluded);}
                if let Some(hair) = hair { hair.record_ghost(&mut pass, Pass::Depth); }
            }
            {
                let colour=|view,clear|Some(wgpu::RenderPassColorAttachment{view,depth_slice:None,resolve_target:None,ops:wgpu::Operations{load:wgpu::LoadOp::Clear(clear),store:wgpu::StoreOp::Store}});
                let mut pass=encoder.begin_render_pass(&wgpu::RenderPassDescriptor{label:Some(Pass::Weighted.label()),
                    color_attachments:&[colour(&self.targets.weighted.sum_view,wgpu::Color::TRANSPARENT),colour(&self.targets.weighted.reveal_view,wgpu::Color::WHITE)],depth_stencil_attachment:Some(ds()),..Default::default()});
                for batch in &self.batches {batch[1].record_except(&mut pass,excluded);}
                if let Some(hair) = hair { hair.record_ghost(&mut pass, Pass::Weighted); }
            }
            self.targets.weighted.resolve.encode(encoder,hdr,view)
        }
    }
}
#[cfg(feature = "map-particles")]
pub use gpu::{Gpu, Plan, Prepared, Targets, prepare};

#[cfg(test)]
mod ghostly_tests {
    use super::*;

    #[test]
    fn threshold_maps_follow_the_original_slot_conditions() {
        let names = |alpha_threshold: u8, material_threshold: bool| -> Vec<u32> {
            Material { alpha_threshold, material_threshold, ..Material::HAIR }.threshold_maps().map(|(slot, _)| slot).collect()
        };
        // primary only: no extra slot (t10 albedo alpha); secondary: t14; material: t14 + t17..t19
        assert_eq!(names(0, false), Vec::<u32>::new());
        assert_eq!(names(1, false), Vec::<u32>::new());
        assert_eq!(names(2, false), vec![14]);
        assert_eq!(names(3, false), vec![14]);
        assert_eq!(names(0, true), vec![14, 17, 18, 19]);
        assert_eq!(names(3, true), vec![14, 17, 18, 19]);
    }

    #[test]
    fn fallback_maps_cover_variant_skin_and_threshold_slots() {
        let maps = |variant, skin, alpha_threshold, material_threshold| -> Vec<&'static str> {
            Material { variant, skin, alpha_threshold, material_threshold, ..Material::HAIR }.fallback_maps().collect()
        };
        assert!(maps(false, false, 0, false).is_empty());
        assert_eq!(maps(true, false, 0, false), vec!["MaskTexture"]);
        assert_eq!(maps(false, true, 0, false), vec!["ThicknessTexture"]);
        assert_eq!(maps(true, true, 2, false), vec!["MaskTexture", "ThicknessTexture", "ThresholdTexture"]);
        assert_eq!(
            maps(true, false, 1, true),
            vec!["MaskTexture", "ThresholdTexture", "AlbedoTexture2", "NormalTexture2", "ORMTexture2"],
        );
    }
}
