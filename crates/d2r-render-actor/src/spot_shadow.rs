//! The receivers of the front-end spot shadow pass (hooks of the actor binds).
//!
//! The front-end stage (`world_host::frontend::spot_shadow`) owns the original spot shadow maps (t40,
//! D16 512x512x4), their receiver matrices (PS CB6) and a Standard pipeline from the shadow receiver program whose
//! light buffers hold the private grid with the casting spots. It installs them here; the actor binds route through
//! [`bind_views`], [`lights`] and [`bind_skin`] (realm HOOK lines in `map_actor`):
//!
//! - a body or held item bound to the installed receiver pipeline binds that pass's CB6 / t40 at quality 0 (the ES
//!   character-select receiver rule: t39 is never sampled at quality 0, so the spot array stands in for it);
//! - its skin binds the same CB6 / t40 (the skin surface's own shadow inputs) and the private grid;
//! - its hair keeps the SHARED grid (the hair binds a NULL t40 and no CB6 of this pass, so the casting spots stay
//!   out of it: PARTIAL, labelled);
//! - every other pipeline binds exactly as before (no receiver installed or a different pipeline).
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};

use crate::map_standard::{StandardPipeline, StandardShadows};

/// The installed receiver inputs of the open front-end stage.
pub struct Receiver {
    /// The Standard shadow receiver pipeline; its `lights` hold the private grid (casting spots included).
    pub pipeline: Arc<StandardPipeline>,
    /// t40: the spot shadow D16 array (all layers).
    pub spot_view: wgpu::TextureView,
    /// s3 (point clamp) and s6 (comparison, border 0) of the original quality-0 table.
    pub point_clamp: wgpu::Sampler,
    pub comparison: wgpu::Sampler,
    /// PS CB6: the four receiver matrices (published slots; zero rows = unpublished, visibility 1).
    pub spot_matrices: wgpu::Buffer,
    /// The host's shared light buffers (no casting spots), for the receivers without this pass's CB6 / t40.
    pub shared_lights: [wgpu::Buffer; 3],
    pub act1_skin: Option<d2r_shader_iridia::PreparedGraphics>,
    pub act1_skin_active: AtomicBool,
}

impl Receiver {
    pub fn shadows(&self) -> StandardShadows<'_> {
        StandardShadows {
            directional: &self.spot_view,
            spots: &self.spot_view,
            point_clamp: &self.point_clamp,
            comparison: &self.comparison,
            spot_matrices: &self.spot_matrices,
            quality: 0,
        }
    }
}

static RECEIVER: Mutex<Option<Arc<Receiver>>> = Mutex::new(None);
/// Keys of the stage windows whose Standard draws were rebound to the receiver pipeline
/// (`StandardWindow::rebind_receiver`); their frame banks get the receiver's spot texel offsets.
static RECEIVER_WINDOWS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Installs (Some) or removes (None) the front-end receiver. Either way the receiver window list starts empty.
pub fn install(r: Option<Arc<Receiver>>) {
    *RECEIVER.lock().unwrap_or_else(|e| e.into_inner()) = r;
    RECEIVER_WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Puts the spot shadow texel offsets in a frame bank: CB10[48].zw of the receiver = 1.5 / 512, 0.5 / 512 (source
/// constants of the spot shadow pass; root 24 = PS CB10).
pub fn write_spot_offsets(bank: &mut [u8]) {
    let at = 24 * 1536 + 48 * 16 + 8;
    let size = crate::map_shadows::SPOT_RESOLUTION as f32;
    if let Some(dst) = bank.get_mut(at..at + 8) {
        dst.copy_from_slice(bytemuck::cast_slice(&[1.5 / size, 0.5 / size]));
    }
}

/// Records a stage window rebound to the receiver pipeline.
pub fn receiver_window(key: &str) {
    let mut w = RECEIVER_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    if !w.iter().any(|k| k == key) {
        w.push(key.to_string());
    }
}

pub fn is_receiver_window(key: &str) -> bool {
    let w = RECEIVER_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    !w.is_empty() && w.iter().any(|k| k == key)
}

/// HOOK target of the scene's model-window bank writer: a rebound stage window's frame bank gets the receiver's
/// spot texel offsets; every other window's bank is unchanged.
pub fn window_bank(key: &str, bank: &mut [u8]) {
    if is_receiver_window(key) {
        write_spot_offsets(bank);
    }
}

/// The installed receiver when `pipeline` is its pipeline.
pub fn receiver_for(pipeline: &StandardPipeline) -> Option<Arc<Receiver>> {
    RECEIVER.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|r| std::ptr::eq(&*r.pipeline, pipeline)).cloned()
}

/// The installed receiver pipeline (the stage binds its heroes and held items with it).
pub fn pipeline() -> Option<Arc<StandardPipeline>> {
    RECEIVER.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|r| r.pipeline.clone())
}

pub fn select_act1_skin(active: bool) {
    if let Some(receiver) = RECEIVER.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        receiver.act1_skin_active.store(active, Ordering::Relaxed);
    }
}

pub fn act1_skin_active(pipeline: &StandardPipeline) -> bool {
    receiver_for(pipeline).is_some_and(|receiver| {
        receiver.act1_skin.is_some() && receiver.act1_skin_active.load(Ordering::Relaxed)
    })
}

/// Keep the four original Skin152 t40 depth comparisons for the real stage spot array.
pub fn prepare_act1_skin(
    root: &std::path::Path,
    limits: &wgpu::Limits,
) -> Result<d2r_shader_iridia::PreparedGraphics, String> {
    use crate::map_hair::{ActorHairPrograms, HairShaders, read_installed};
    use d2r_shader::actor::{ActorShader, profile};
    use d2r_shader_iridia::{
        caller_projection::{CallerCapability, NullImageFixture},
        resource_contract::CallerContract,
        stage_link::{DRAW_REVISION, DrawContract},
    };
    let vertex = profile(ActorShader::ActorVertex4);
    let fragment = profile(ActorShader::ActorSkin152);
    let mut source = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted"))
        .map_err(|error| error.to_string())?;
    let mut shaders = HairShaders::default();
    for path in [&vertex.path, &fragment.path] {
        let (bytes, origin) = read_installed(&mut source, path).map_err(|error| error.to_string())?;
        shaders.files.push((path.clone(), bytes, origin));
    }
    let vs = crate::actor_prepare::source_from(&shaders, &vertex).map_err(|error| error.to_string())?;
    let ps = crate::actor_prepare::source_from(&shaders, &fragment).map_err(|error| error.to_string())?;
    let contracts = crate::map_skin::skin_contracts().map_err(|error| error.to_string())?;
    let contract = |key: &str| serde_json::from_value::<CallerContract>(contracts["actor"][key]["caller"].clone())
        .map_err(|error| error.to_string());
    let vertex_contract = contract("ActorVertex4")?;
    let physical = contract("ActorSkin152")?;
    let fixtures: Vec<NullImageFixture> = crate::map_skin::skin_null_fixtures().map_err(|error| error.to_string())?
        .into_iter().map(serde_json::from_value).collect::<Result<_, _>>().map_err(|error| error.to_string())?;
    let capability = CallerCapability::seal_act1_select_skin(fixtures)?;
    let fragment_contract = d2r_shader_iridia::projected_caller_contract(&ps, &physical, &capability)
        .map_err(|error| error.to_string())?;
    let draw = DrawContract {revision: DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127};
    let prepared = d2r_shader_iridia::prepare_controlled_graphics(
        &fragment.identity, &vs, &ps, &vertex_contract, &fragment_contract,
        &draw, &ActorHairPrograms::target(limits), Some(&capability),
    ).map_err(|error| error.to_string())?;
    prepared.validate_for_profile(&fragment.identity, vs.identity(), ps.identity())
        .map_err(|error| error.to_string())?;
    Ok(prepared)
}

/// HOOK target of `ActorGpu::bind_views` call sites: the receiver's CB6 / t40 for its pipeline, else unchanged.
#[allow(clippy::too_many_arguments)]
pub fn bind_views(
    device: &wgpu::Device,
    pipeline: &StandardPipeline,
    ring: &crate::map_terrain::BankRing,
    pose: &crate::map_actor::ActorPose,
    source_bank: Vec<u8>,
    first_bank: &[u8],
    donor_images: &[(u32, wgpu::TextureView)],
    views: &[(String, wgpu::TextureView)],
) -> crate::Result<crate::map_actor::ActorGpu> {
    use crate::map_actor::ActorGpu;
    match receiver_for(pipeline) {
        Some(r) => ActorGpu::bind_views_with_t13(device, pipeline, ring, pose, source_bank, first_bank, donor_images, views, &pipeline.lights, None, &[], None, Some(r.shadows())),
        None => ActorGpu::bind_views(device, pipeline, ring, pose, source_bank, first_bank, donor_images, views),
    }
}

/// HOOK target of the hair bind: the shared grid for the receiver pipeline (module notes), else `pipeline.lights`.
pub fn lights(pipeline: &StandardPipeline) -> [wgpu::Buffer; 3] {
    match receiver_for(pipeline) {
        Some(r) => r.shared_lights.clone(),
        None => pipeline.lights.clone(),
    }
}

/// HOOK target of the skin bind: with the receiver pipeline the skin surface binds this pass's CB6 / t40 and the
/// private grid; else `SkinGpu::bind` unchanged.
#[allow(clippy::too_many_arguments)]
pub fn bind_skin(
    owner: &crate::precise_stage::PreciseOwner,
    root: &std::path::Path,
    programs: &crate::map_skin::SkinPrograms,
    meshes: &[crate::map_skin::SkinMesh],
    views: &[(String, wgpu::TextureView)],
    pipeline: &StandardPipeline,
    first_bank: &[u8],
    donor_images: &[(u32, wgpu::TextureView)],
) -> crate::Result<crate::map_skin::SkinGpu> {
    bind_skin_with_warlock(owner, root, programs, meshes, views, pipeline, first_bank, donor_images, None)
}

#[allow(clippy::too_many_arguments)]
pub fn bind_skin_with_warlock(
    owner: &crate::precise_stage::PreciseOwner,
    root: &std::path::Path,
    programs: &crate::map_skin::SkinPrograms,
    meshes: &[crate::map_skin::SkinMesh],
    views: &[(String, wgpu::TextureView)],
    pipeline: &StandardPipeline,
    first_bank: &[u8],
    donor_images: &[(u32, wgpu::TextureView)],
    warlock: Option<(&d2r_assets::warlock_effects::ModelEffects, u32, &crate::warlock_gpu::WarlockEffectTextures, &d2r_shader_iridia::PreparedGraphics)>,
) -> crate::Result<crate::map_skin::SkinGpu> {
    use crate::map_skin::{SkinGpu, SurfacePass, skin_lut};
    let receiver = receiver_for(pipeline);
    let mut gpu = if let Some(r) = receiver.as_ref() {
        // The lookup has no inputs; one image per device (`shared_lookup`, as the Ghostly and Zombie
        // surfaces take it) instead of a compute module, pipeline, image and dispatch per actor.
        // `D2R_SKIN_LUT_SHARED=0`: rendered by every bind, as before.
        let lut = if crate::caster_shared::lut_shared() { crate::map_skin::shared_lookup(owner, &programs.lut)? } else { skin_lut(owner.device(), owner.queue(), programs)? };
        let act1 = r.act1_skin.as_ref().filter(|_| r.act1_skin_active.load(Ordering::Relaxed));
        let bind = |program| SkinGpu::bind_surface(
            owner, root, program, Some(lut.clone()), SurfacePass::PlayerSkin, meshes,
            views, &pipeline.lights, first_bank, donor_images, Some(r.shadows()),
        );
        let (mut gpu, act1) = if let Some(program) = act1 {
            match bind(program) {
                Ok(gpu) => (gpu, Some(program)),
                Err(error) => {
                    eprintln!("realm Act I Character Select skin spot bind WITHHELD ({error})");
                    (bind(&programs.skin)?, None)
                }
            }
        } else {
            (bind(&programs.skin)?, None)
        };
        gpu.receipt["programs"] = programs.receipt.clone();
        if let Some(program) = act1 {
            gpu.receipt["programs"]["skin"]["ps"] = serde_json::json!(program.fragment.identity().payload_sha256);
            gpu.receipt["spot_shadow"] = serde_json::json!("front-end stage skin spots: original Skin152 t40 / s6 comparisons, CB6 and private spot grid");
        } else {
            gpu.receipt["spot_shadow"] = serde_json::json!("front-end spot grid and CB6; legacy Skin152 t40 comparison results projected to zero");
        }
        gpu
    } else {
        SkinGpu::bind(owner, root, programs, meshes, views, &pipeline.lights, first_bank, donor_images)?
    };
    if let Some((def, mask_channel, textures, warlock_program)) = warlock {
        // Keep face, head, eyes, teeth, and left hand on the base skin pipeline (receiving live
        // `t40` spot shadows on Act I Select and Character Create) and isolate the Fresnel
        // `ps_models_p#152` shader to Warlock `rarm` skin groups when arm Fresnel is active.
        let rarm_meshes: Vec<_> = meshes.iter().filter(|m| m.is_rarm).cloned().collect();
        if !rarm_meshes.is_empty() {
            let lut = if crate::caster_shared::lut_shared() {
                crate::map_skin::shared_lookup(owner, &programs.lut)?
            } else {
                skin_lut(owner.device(), owner.queue(), programs)?
            };
            let rarm_gpu = SkinGpu::bind_surface_with_warlock(
                owner,
                root,
                warlock_program,
                Some(lut),
                SurfacePass::PlayerSkin,
                &rarm_meshes,
                views,
                &pipeline.lights,
                first_bank,
                donor_images,
                receiver.as_ref().map(|r| r.shadows()),
                None,
                Some((def, mask_channel, textures)),
            )?;
            gpu.warlock_rarm = Some(Box::new(rarm_gpu));
            gpu.warlock_rarm_active = true;
            gpu.receipt["warlock_fresnel_skin"] = serde_json::json!(true);
        }
    }
    Ok(gpu)
}
