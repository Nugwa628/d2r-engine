//! GPU resources, shader preparation, and render passes for Warlock model effects:
//! - Shared Fresnel and outline textures (`t20..t24`), cached once per device.
//! - Untinted `ps_models_p` key 96 (`FRESNEL=1`) and skin key 152 (`SKIN_LIGHTING=1, FRESNEL=1`)
//!   programs with live `t20..t24` bindings.
//! - Four-pass HDR weapon outline (`ps_models_outline_p` pass A, separable 1D box blur
//!   `ps_outline_blur_p` pass B1/B2, interior cutout pass C, and linear HDR composite
//!   `ps_combine_p` pass D before bloom and tonemapping).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use d2r_assets::texture::{TextureQuality, read_texture};
use d2r_assets::warlock_effects::{
    ModelEffects, ModelRole, OutlineBlurCb4, RuntimeState, WHITE_MASK_TEXTURE, write_cb2_slice,
};
use d2r_shader_iridia::{self as compiler, PreparedGraphics, PreparedShader, Stage};

use crate::alpha_threshold::{contract, default_target, source, triangle_list};
use crate::map_hair::HairShaders;
use crate::map_standard::{self as sm, BindingKind, Reflected, StandardPipeline, StandardProgram, StandardStage};
use crate::precise_stage::PreciseOwner;
use crate::{Error, Result};

pub const VS_MODELS_BIN: &str = "data/hd/shaders/vs_models_v.bin";
pub const PS_MODELS_BIN: &str = "data/hd/shaders/ps_models_p.bin";
pub const VS_FULLSCREEN_BIN: &str = "data/hd/shaders/vs_fullscreen_v.bin";
pub const PS_OUTLINE_BIN: &str = "data/hd/shaders/ps_models_outline_p.bin";
pub const PS_OUTLINE_BLUR_BIN: &str = "data/hd/shaders/ps_outline_blur_p.bin";
pub const PS_COMBINE_BIN: &str = "data/hd/shaders/ps_combine_p.bin";

/// Untinted Warlock `rarm` `ps_models_p` permutation (`FRESNEL=1`).
pub const FRESNEL_UNTINTED_KEY: u32 = 96;

/// Physical images bound for `ps_models_p` key 96 (`t10..t12`, `t20..t24`, `t34`, `t35`, `t37`).
const FRESNEL_ARM_PHYSICAL: [u32; 11] = [10, 11, 12, 20, 21, 22, 23, 24, 34, 35, 37];

/// Null-SRV slots for `ps_models_p` key 152 when `t20..t24` are kept physical and live.
const FRESNEL_SKIN_NULLS: [u32; 11] = [30, 31, 32, 33, 39, 40, 44, 45, 46, 47, 48];

/// Diagnostic gate for Warlock arm Fresnel (`D2R_WARLOCK_FRESNEL=0` disables it).
pub fn fresnel_enabled() -> bool {
    std::env::var("D2R_WARLOCK_FRESNEL").map_or(true, |v| v.trim() != "0")
}

/// Diagnostic gate for Warlock weapon outline (`D2R_WARLOCK_OUTLINE=0` disables it).
pub fn outline_enabled() -> bool {
    std::env::var("D2R_WARLOCK_OUTLINE").map_or(true, |v| v.trim() != "0")
}

fn bad(msg: impl ToString) -> Error {
    Error::Invalid(format!("warlock effects: {}", msg.to_string()))
}

fn read_game_file(root: &Path, rel: &str) -> Result<Vec<u8>> {
    let extracted = root.join(".local/extracted");
    if let Ok(bytes) = d2r_assets::gamefiles::read_under(&extracted, rel) {
        return Ok(bytes);
    }
    if let Some(game) = d2r_assets::gamefiles::active() {
        return game.read(rel).map_err(|e| bad(format!("{rel}: {e}")));
    }
    Err(bad(format!("cannot read {rel}")))
}

fn spirv_bytes(p: &PreparedShader) -> Result<Vec<u8>> {
    match p.payload() {
        compiler::shader_payload::ShaderPayload::ControlledSpirv { words, .. } => {
            Ok(words.iter().flat_map(|w| w.to_le_bytes()).collect())
        }
        other => Err(bad(format!("controlled SPIR-V payload expected, got {}", other.kind()))),
    }
}

/// Shared linear/UNORM textures bound to `t20..t24` for Warlock arm Fresnel and weapon outline.
/// Uploaded once per device and shared across all actor and outline instances.
pub struct WarlockEffectTextures {
    pub gradient_remap: wgpu::TextureView,
    pub noise_base: wgpu::TextureView,
    pub noise_blend: wgpu::TextureView,
    pub effect_gradient: wgpu::TextureView,
    pub mask_hand: wgpu::TextureView,
    pub mask_glove: wgpu::TextureView,
    pub mask_white: wgpu::TextureView,
}

impl WarlockEffectTextures {
    /// Returns the view for PS texture register `slot` (`20..=24`).
    ///
    /// For character parts (`model_type == 0x200`), `t24` selects `mask_hand` when
    /// `material_name` contains `"Body"` and `mask_glove` otherwise. For weapons and items,
    /// `t24` binds `white4x4_alb.texture`.
    pub fn view_for_slot(&self, slot: u32, model_type: u32, material_name: &str) -> Option<&wgpu::TextureView> {
        match slot {
            20 => Some(&self.gradient_remap),
            21 => Some(&self.noise_base),
            22 => Some(&self.noise_blend),
            23 => Some(&self.effect_gradient),
            24 => Some(if model_type == 0x200 {
                if material_name.contains("Body") {
                    &self.mask_hand
                } else {
                    &self.mask_glove
                }
            } else {
                &self.mask_white
            }),
            _ => None,
        }
    }
}

#[derive(Default)]
struct WarlockTextureCache(Mutex<HashMap<Vec<String>, Arc<WarlockEffectTextures>>>);

/// Uploads and caches the shared Warlock effect textures once per device.
pub fn shared_textures(
    owner: &PreciseOwner,
    root: &Path,
    def: &ModelEffects,
) -> Result<Arc<WarlockEffectTextures>> {
    let paths = vec![
        def.gradient_remap.clone(),
        def.noise_base.clone(),
        def.noise_blend.clone(),
        def.warlock_effect_gradient.clone(),
        def.warlock_effect_mask_hand.clone(),
        def.warlock_effect_mask_glove.clone(),
        WHITE_MASK_TEXTURE.to_owned(),
    ];
    let cache = owner.caches().get::<WarlockTextureCache>();
    if let Some(found) = cache.0.lock().unwrap_or_else(|p| p.into_inner()).get(&paths) {
        return Ok(found.clone());
    }
    let mut decoded = Vec::with_capacity(paths.len());
    for path in &paths {
        let bytes = read_game_file(root, path)?;
        let tex = read_texture(&bytes).map_err(|e| bad(format!("{path}: {e}")))?;
        decoded.push((path.clone(), tex));
    }
    let views = crate::map_actor::upload_textures_at(
        owner.device(),
        owner.queue(),
        &decoded,
        TextureQuality::VeryHigh,
    )?;
    let mut iter = views.into_iter().map(|(_, v)| v);
    let shared = Arc::new(WarlockEffectTextures {
        gradient_remap: iter.next().ok_or_else(|| bad("missing t20"))?,
        noise_base: iter.next().ok_or_else(|| bad("missing t21"))?,
        noise_blend: iter.next().ok_or_else(|| bad("missing t22"))?,
        effect_gradient: iter.next().ok_or_else(|| bad("missing t23"))?,
        mask_hand: iter.next().ok_or_else(|| bad("missing hand mask"))?,
        mask_glove: iter.next().ok_or_else(|| bad("missing glove mask"))?,
        mask_white: iter.next().ok_or_else(|| bad("missing white mask"))?,
    });
    Ok(cache
        .0
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(paths)
        .or_insert(shared)
        .clone())
}

fn fresnel_fragment_contract(declared: &[u32]) -> compiler::resource_contract::CallerContract {
    use compiler::resource_contract::{RegisterClass as C, ResourceContract, ResourceContractKind as K};
    let mut c = crate::standard_translate::fragment_contract();
    c.resources
        .retain(|r| r.class != C::ShaderResource || !matches!(r.resource, K::Texture { .. }));
    for &s in declared {
        let dimension = match s {
            33 | 34 => "cube",
            45..=48 => "d3",
            _ => "d2",
        };
        c.resources.push(ResourceContract {
            class: C::ShaderResource,
            register: s,
            space: 0,
            count: 1,
            group: 1,
            binding: 32 + s,
            resource: K::Texture {
                dimension: dimension.into(),
                arrayed: matches!(s, 30..=32 | 39 | 40),
                multisampled: false,
                sample: "float".into(),
            },
        });
    }
    c
}

/// Translates `vs_models_v` key 0 + `ps_models_p` key 96 (`FRESNEL=1`) with live `t20..t24`.
pub fn prepare_fresnel_arm_program(vs_container: &[u8], ps_container: &[u8]) -> Result<StandardProgram> {
    let vs = source(VS_MODELS_BIN, vs_container, 0, Stage::Vertex).map_err(bad)?;
    let ps = source(PS_MODELS_BIN, ps_container, FRESNEL_UNTINTED_KEY, Stage::Fragment).map_err(bad)?;
    let physical = contract(&ps, 1).map_err(bad)?;
    let declared: Vec<u32> = physical
        .resources
        .iter()
        .filter(|r| matches!(r.resource, compiler::resource_contract::ResourceContractKind::Texture { .. }))
        .map(|r| r.register)
        .collect();
    let nulls: Vec<u32> = declared
        .iter()
        .copied()
        .filter(|s| !FRESNEL_ARM_PHYSICAL.contains(s))
        .collect();
    let cap = compiler::caller_projection::map_variant_body::MapVariantBodyCapability::seal(&vs, &ps, &nulls)
        .map_err(|e| bad(format!("ps_models_p#{FRESNEL_UNTINTED_KEY} seal: {e}")))?;
    let fc = fresnel_fragment_contract(&declared);
    let projected = compiler::projected_caller_contract(&ps, &fc, cap.projection())
        .map_err(|e| bad(format!("ps_models_p#{FRESNEL_UNTINTED_KEY} projection: {e}")))?;
    let pair = compiler::prepare_controlled_graphics(
        compiler::caller_projection::map_variant_body::PROFILE,
        &vs,
        &ps,
        &crate::standard_translate::vertex_contract(),
        &projected,
        &triangle_list(),
        &default_target(),
        Some(cap.projection()),
    )
    .map_err(|e| bad(format!("ps_models_p#{FRESNEL_UNTINTED_KEY} pair: {e}")))?;
    let v = spirv_bytes(&pair.vertex)?;
    let f = spirv_bytes(&pair.fragment)?;
    let (vs_sha, ps_sha) = (compiler::sha256(&v), compiler::sha256(&f));
    let vertex = sm::reflect_stage(&v, &vs_sha, v.len() as u64, naga::ShaderStage::Vertex)?;
    let fragment = sm::reflect_stage(&f, &ps_sha, f.len() as u64, naga::ShaderStage::Fragment)?;
    let receipt = serde_json::json!({
        "pair": format!("vs_models_v#0 + ps_models_p#{FRESNEL_UNTINTED_KEY}"),
        "null_images": nulls,
        "vertex_sha256": vs_sha,
        "pixel_sha256": ps_sha,
    });
    Ok(StandardProgram { vertex, fragment, receipt })
}

#[derive(Default)]
struct WarlockArmPipelineCache(Mutex<Vec<([wgpu::Buffer; 3], Arc<StandardPipeline>)>>);

/// Compiles and caches the untinted Warlock `rarm` `ps_models_p#96` pipeline sharing `main`'s
/// light buffers and samplers.
pub fn shared_fresnel_arm_pipeline(
    owner: &PreciseOwner,
    root: &Path,
    main: &StandardPipeline,
) -> Result<Arc<StandardPipeline>> {
    let cache = owner.caches().get::<WarlockArmPipelineCache>();
    {
        let guard = cache.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((_, pipe)) = guard.iter().find(|(lights, _)| *lights == main.lights) {
            return Ok(pipe.clone());
        }
    }
    let vs = read_game_file(root, VS_MODELS_BIN)?;
    let ps = read_game_file(root, PS_MODELS_BIN)?;
    let program = prepare_fresnel_arm_program(&vs, &ps)?;
    let mut pipe = StandardPipeline::new(owner.device(), &program)?;
    pipe.lights = main.lights.clone();
    pipe.use_samplers([main.sampler(0).clone(), main.sampler(1).clone()]);
    let arc = Arc::new(pipe);
    let mut guard = cache.0.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((_, existing)) = guard.iter().find(|(lights, _)| *lights == main.lights) {
        return Ok(existing.clone());
    }
    guard.push((main.lights.clone(), arc.clone()));
    Ok(arc)
}

/// Translates `vs_models_v` key 4 + `ps_models_p` key 152 (`SKIN_LIGHTING=1, FRESNEL=1`)
/// using `MapVariantBodyCapability` so `t20..t24` stay physical and live (not nulled out).
pub fn prepare_fresnel_skin_program(
    shaders: &HairShaders,
    limits: &wgpu::Limits,
) -> Result<PreparedGraphics> {
    use d2r_shader::actor::{self, ActorShader as A};
    let vs_profile = actor::profile(A::ActorVertex4);
    let ps_profile = actor::profile(A::ActorSkin152);
    let vs = crate::actor_prepare::source_from(shaders, &vs_profile).map_err(bad)?;
    let ps = crate::actor_prepare::source_from(shaders, &ps_profile).map_err(bad)?;
    let contracts = crate::map_skin::skin_contracts()?;
    let contract_of = |key: &str| -> Result<compiler::resource_contract::CallerContract> {
        serde_json::from_value(contracts["actor"][key]["caller"].clone()).map_err(bad)
    };
    let vc = contract_of("ActorVertex4")?;
    let fc = contract_of("ActorSkin152")?;
    let cap = compiler::caller_projection::map_variant_body::MapVariantBodyCapability::seal(
        &vs,
        &ps,
        &FRESNEL_SKIN_NULLS,
    )
    .map_err(|e| bad(format!("fresnel skin seal: {e}")))?;
    let projected = compiler::projected_caller_contract(&ps, &fc, cap.projection())
        .map_err(|e| bad(format!("fresnel skin projection: {e}")))?;
    let target = crate::map_hair::ActorHairPrograms::target(limits);
    compiler::prepare_controlled_graphics(
        compiler::caller_projection::map_variant_body::PROFILE,
        &vs,
        &ps,
        &vc,
        &projected,
        &triangle_list(),
        &target,
        Some(cap.projection()),
    )
    .map_err(|e| bad(format!("fresnel skin pair: {e}")))
}

#[derive(Default)]
struct WarlockSkinProgramCache(Mutex<Option<Arc<PreparedGraphics>>>);

/// Caches the prepared live-FRESNEL `ps_models_p#152` skin program per device.
pub fn shared_fresnel_skin_program(
    owner: &PreciseOwner,
    shaders: &HairShaders,
) -> Result<Arc<PreparedGraphics>> {
    let cache = owner.caches().get::<WarlockSkinProgramCache>();
    if let Some(found) = cache.0.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        return Ok(found.clone());
    }
    let prepared = Arc::new(prepare_fresnel_skin_program(shaders, &owner.device().limits())?);
    let mut guard = cache.0.lock().unwrap_or_else(|p| p.into_inner());
    Ok(guard.get_or_insert(prepared).clone())
}

// ------------------------------------------------------------------ 4-pass weapon outline -----

/// CPU-prepared shader pairs for the 4-pass HDR Warlock weapon outline pipeline.
pub struct OutlinePrograms {
    pub outline_vs: StandardStage,
    pub outline_ps: StandardStage,
    pub blur_vs: StandardStage,
    pub blur_ps: StandardStage,
    pub combine_vs: StandardStage,
    pub combine_ps: StandardStage,
}

fn reflect_pair(pair: &PreparedGraphics, label: &str) -> Result<(StandardStage, StandardStage)> {
    let v = spirv_bytes(&pair.vertex)?;
    let f = spirv_bytes(&pair.fragment)?;
    let (vs_sha, ps_sha) = (compiler::sha256(&v), compiler::sha256(&f));
    let vs = sm::reflect_stage(&v, &vs_sha, v.len() as u64, naga::ShaderStage::Vertex)
        .map_err(|e| bad(format!("{label} VS reflect: {e}")))?;
    let ps = sm::reflect_stage(&f, &ps_sha, f.len() as u64, naga::ShaderStage::Fragment)
        .map_err(|e| bad(format!("{label} PS reflect: {e}")))?;
    Ok((vs, ps))
}

/// Translates the three original outline shader pairs (`ps_models_outline_p`, `ps_outline_blur_p`,
/// and `ps_combine_p`) with zero null-SRV projections.
pub fn prepare_outline_programs(
    vs_models: &[u8],
    vs_fullscreen: &[u8],
    ps_outline: &[u8],
    ps_blur: &[u8],
    ps_combine: &[u8],
) -> Result<OutlinePrograms> {
    let target = default_target();
    let draw = triangle_list();

    let vs_m = source(VS_MODELS_BIN, vs_models, 0, Stage::Vertex).map_err(bad)?;
    let ps_o = source(PS_OUTLINE_BIN, ps_outline, 0, Stage::Fragment).map_err(bad)?;
    let outline_pair = compiler::prepare_controlled_graphics(
        "warlock-models-outline-v1",
        &vs_m,
        &ps_o,
        &crate::standard_translate::vertex_contract(),
        &contract(&ps_o, 1).map_err(bad)?,
        &draw,
        &target,
        None,
    )
    .map_err(|e| bad(format!("ps_models_outline_p: {e}")))?;
    let (outline_vs, outline_ps) = reflect_pair(&outline_pair, "models_outline")?;

    let vs_f = source(VS_FULLSCREEN_BIN, vs_fullscreen, 0, Stage::Vertex).map_err(bad)?;
    let vs_f_contract = contract(&vs_f, 0).map_err(bad)?;

    let ps_b = source(PS_OUTLINE_BLUR_BIN, ps_blur, 0, Stage::Fragment).map_err(bad)?;
    let blur_pair = compiler::prepare_controlled_graphics(
        "warlock-outline-blur-v1",
        &vs_f,
        &ps_b,
        &vs_f_contract,
        &contract(&ps_b, 1).map_err(bad)?,
        &draw,
        &target,
        None,
    )
    .map_err(|e| bad(format!("ps_outline_blur_p: {e}")))?;
    let (blur_vs, blur_ps) = reflect_pair(&blur_pair, "outline_blur")?;

    let ps_c = source(PS_COMBINE_BIN, ps_combine, 0, Stage::Fragment).map_err(bad)?;
    let combine_pair = compiler::prepare_controlled_graphics(
        "warlock-outline-combine-v1",
        &vs_f,
        &ps_c,
        &vs_f_contract,
        &contract(&ps_c, 1).map_err(bad)?,
        &draw,
        &target,
        None,
    )
    .map_err(|e| bad(format!("ps_combine_p: {e}")))?;
    let (combine_vs, combine_ps) = reflect_pair(&combine_pair, "outline_combine")?;

    Ok(OutlinePrograms {
        outline_vs,
        outline_ps,
        blur_vs,
        blur_ps,
        combine_vs,
        combine_ps,
    })
}

fn static_layout_entry(r: &Reflected, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    let ty = match &r.kind {
        BindingKind::Uniform { size } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(*size),
        },
        BindingKind::Storage { min } => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(*min),
        },
        BindingKind::Texture { cube } => wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: if *cube {
                wgpu::TextureViewDimension::Cube
            } else {
                wgpu::TextureViewDimension::D2
            },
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
    wgpu::BindGroupLayoutEntry {
        binding: r.binding,
        visibility: vis,
        ty,
        count: None,
    }
}

struct OutlineTargets {
    extent: [u32; 2],
    hdr_format: wgpu::TextureFormat,
    rt_a: wgpu::Texture,
    rt_a_view: wgpu::TextureView,
    rt_b: wgpu::Texture,
    rt_b_view: wgpu::TextureView,
    /// Used when scene HDR format differs from `Rg11b10Ufloat`; otherwise Pass D reuses `rt_a`.
    hdr_copy: Option<(wgpu::Texture, wgpu::TextureView)>,
    blur_ps_v: wgpu::BindGroup,
    blur_ps_h: wgpu::BindGroup,
    combine_ps: wgpu::BindGroup,
}

/// Four-pass HDR weapon outline pass (`Rg11b10Ufloat` targets, reverse-Z `GreaterEqual`,
/// separable box blur, interior cutout, and linear HDR additive composite before bloom/tonemap).
pub struct WarlockOutlinePass {
    outline_pipeline: wgpu::RenderPipeline,
    blur_pipeline: wgpu::RenderPipeline,
    combine_pipeline: wgpu::RenderPipeline,
    blur_ps_layout: wgpu::BindGroupLayout,
    combine_ps_layout: wgpu::BindGroupLayout,
    blur_ps_bindings: Vec<Reflected>,
    combine_ps_bindings: Vec<Reflected>,
    quad_vb: wgpu::Buffer,
    fullscreen_vs_group: wgpu::BindGroup,
    cb2_weapon: wgpu::Buffer,
    cb10: wgpu::Buffer,
    cb4_v: wgpu::Buffer,
    cb4_h: wgpu::Buffer,
    _cb8_a: wgpu::Buffer,
    _cb8_c: wgpu::Buffer,
    outline_ps_a: wgpu::BindGroup,
    outline_ps_c: wgpu::BindGroup,
    sampler_clamp: wgpu::Sampler,
    targets: Option<OutlineTargets>,
    hdr_format: wgpu::TextureFormat,
}

impl WarlockOutlinePass {
    pub fn new(
        owner: &PreciseOwner,
        root: &Path,
        standard: &StandardPipeline,
        hdr_format: wgpu::TextureFormat,
        def: &ModelEffects,
    ) -> Result<Self> {
        use wgpu::util::DeviceExt;
        let device = owner.device();
        let textures = shared_textures(owner, root, def)?;
        let programs = prepare_outline_programs(
            &read_game_file(root, VS_MODELS_BIN)?,
            &read_game_file(root, VS_FULLSCREEN_BIN)?,
            &read_game_file(root, PS_OUTLINE_BIN)?,
            &read_game_file(root, PS_OUTLINE_BLUR_BIN)?,
            &read_game_file(root, PS_COMBINE_BIN)?,
        )?;

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let r11 = wgpu::TextureFormat::Rg11b10Ufloat;

        // Pass A & C: vs_models_v#0 + ps_models_outline_p#0
        // Group 0 uses StandardPipeline's exact vertex layout (b0 dyn, b3 dyn, b127 static)
        // so ModelInstances' existing group0 bind group binds directly.
        let outline_g0_entries: Vec<_> = programs
            .outline_vs
            .bindings
            .iter()
            .map(|r| sm::layout_entry(r, wgpu::ShaderStages::VERTEX))
            .collect();
        let outline_g0_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("warlock outline VS group 0"),
            entries: &outline_g0_entries,
        });
        let outline_g1_entries: Vec<_> = programs
            .outline_ps
            .bindings
            .iter()
            .map(|r| static_layout_entry(r, wgpu::ShaderStages::FRAGMENT))
            .collect();
        let outline_g1_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("warlock outline PS group 1"),
            entries: &outline_g1_entries,
        });
        let outline_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("warlock outline layout"),
            bind_group_layouts: &[Some(&outline_g0_layout), Some(&outline_g1_layout)],
            immediate_size: 0,
        });
        let outline_vs_mod = crate::shader_checks::game_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("warlock outline vs_models_v#0"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(programs.outline_vs.module.clone())),
            },
        );
        let outline_ps_mod = crate::shader_checks::game_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("warlock outline ps_models_outline_p#0"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(programs.outline_ps.module.clone())),
            },
        );
        let raw20_attrs = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Snorm16x4, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Snorm8x4, offset: 8, shader_location: 1 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Snorm8x4, offset: 12, shader_location: 2 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float16x2, offset: 16, shader_location: 3 },
        ];
        let outline_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("warlock outline models pass"),
            layout: Some(&outline_pl),
            vertex: wgpu::VertexState {
                module: &outline_vs_mod,
                entry_point: Some(&programs.outline_vs.entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 20,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &raw20_attrs,
                })],
            },
            primitive: sm::standard_primitive(false),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::scene_marks::scene_depth_format(device),
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &outline_ps_mod,
                entry_point: Some(&programs.outline_ps.entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: r11,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // Fullscreen quad vertex stage (shared by blur and combine).
        let fs_g0_entries: Vec<_> = programs
            .blur_vs
            .bindings
            .iter()
            .map(|r| static_layout_entry(r, wgpu::ShaderStages::VERTEX))
            .collect();
        let fs_g0_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("warlock outline fullscreen VS group 0"),
            entries: &fs_g0_entries,
        });
        let fs_attrs = [
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 12, shader_location: 3 },
        ];
        let fs_vs_mod = crate::shader_checks::game_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("warlock outline vs_fullscreen_v#0"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(programs.blur_vs.module.clone())),
            },
        );

        // Pass B: ps_outline_blur_p#0
        let blur_g1_entries: Vec<_> = programs
            .blur_ps
            .bindings
            .iter()
            .map(|r| static_layout_entry(r, wgpu::ShaderStages::FRAGMENT))
            .collect();
        let blur_ps_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("warlock outline blur PS group 1"),
            entries: &blur_g1_entries,
        });
        let blur_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("warlock outline blur layout"),
            bind_group_layouts: &[Some(&fs_g0_layout), Some(&blur_ps_layout)],
            immediate_size: 0,
        });
        let blur_ps_mod = crate::shader_checks::game_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("warlock outline ps_outline_blur_p#0"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(programs.blur_ps.module.clone())),
            },
        );
        let blur_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("warlock outline blur pass"),
            layout: Some(&blur_pl),
            vertex: wgpu::VertexState {
                module: &fs_vs_mod,
                entry_point: Some(&programs.blur_vs.entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 20,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &fs_attrs,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &blur_ps_mod,
                entry_point: Some(&programs.blur_ps.entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: r11,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // Pass D: ps_combine_p#0 (linear HDR addition before bloom & tonemap)
        let combine_g1_entries: Vec<_> = programs
            .combine_ps
            .bindings
            .iter()
            .map(|r| static_layout_entry(r, wgpu::ShaderStages::FRAGMENT))
            .collect();
        let combine_ps_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("warlock outline combine PS group 1"),
            entries: &combine_g1_entries,
        });
        let combine_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("warlock outline combine layout"),
            bind_group_layouts: &[Some(&fs_g0_layout), Some(&combine_ps_layout)],
            immediate_size: 0,
        });
        let combine_vs_mod = crate::shader_checks::game_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("warlock combine vs_fullscreen_v#0"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(programs.combine_vs.module.clone())),
            },
        );
        let combine_ps_mod = crate::shader_checks::game_module(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("warlock combine ps_combine_p#0"),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(programs.combine_ps.module.clone())),
            },
        );
        let combine_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("warlock outline HDR combine pass"),
            layout: Some(&combine_pl),
            vertex: wgpu::VertexState {
                module: &combine_vs_mod,
                entry_point: Some(&programs.combine_vs.entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 20,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &fs_attrs,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &combine_ps_mod,
                entry_point: Some(&programs.combine_ps.entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // Constant buffers & quad VB
        let quad_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("warlock outline fullscreen quad"),
            contents: &crate::actor_resolve::quad_bytes(),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let mut fs_cb3_bytes = [0u8; 1536];
        let resolve_cb = crate::actor_resolve::constants();
        fs_cb3_bytes[..resolve_cb.len()].copy_from_slice(&resolve_cb);
        let fs_cb3 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("warlock outline fullscreen CB3"),
            contents: &fs_cb3_bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let fs_vs_entries: Vec<_> = programs
            .blur_vs
            .bindings
            .iter()
            .map(|r| wgpu::BindGroupEntry {
                binding: r.binding,
                resource: fs_cb3.as_entire_binding(),
            })
            .collect();
        let fullscreen_vs_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("warlock outline fullscreen VS"),
            layout: &fs_g0_layout,
            entries: &fs_vs_entries,
        });

        let mut cb2_init = [0u8; 1536];
        write_cb2_slice(&mut cb2_init, Some(def), ModelRole::Weapon, None).map_err(bad)?;
        let cb2_weapon = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("warlock outline CB2 weapon"),
            contents: &cb2_init,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let cb10 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("warlock outline CB10 frame"),
            contents: &[0u8; 1536],
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let cb4_v = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("warlock outline CB4 blur vertical"),
            contents: &[0u8; 1536],
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let cb4_h = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("warlock outline CB4 blur horizontal"),
            contents: &[0u8; 1536],
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let cb8_a_bytes = [0u8; 1536];
        let mut cb8_c_bytes = [0u8; 1536];
        cb8_c_bytes[0..4].copy_from_slice(&1u32.to_le_bytes());
        let cb8_a = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("warlock outline CB8 pass A"),
            contents: &cb8_a_bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let cb8_c = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("warlock outline CB8 pass C"),
            contents: &cb8_c_bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });

        let sampler_wrap = standard.sampler(0).clone();
        let sampler_clamp = standard.sampler(1).clone();

        let make_outline_ps = |label: &str, cb8: &wgpu::Buffer| -> Result<wgpu::BindGroup> {
            let mut entries = Vec::with_capacity(programs.outline_ps.bindings.len());
            for r in &programs.outline_ps.bindings {
                let resource = match (r.binding, &r.kind) {
                    (2, BindingKind::Uniform { .. }) => cb2_weapon.as_entire_binding(),
                    (8, BindingKind::Uniform { .. }) => cb8.as_entire_binding(),
                    (10, BindingKind::Uniform { .. }) => cb10.as_entire_binding(),
                    (96, BindingKind::Sampler) => wgpu::BindingResource::Sampler(&sampler_wrap),
                    (97, BindingKind::Sampler) => wgpu::BindingResource::Sampler(&sampler_clamp),
                    (b @ 52..=56, BindingKind::Texture { .. }) => {
                        let view = textures
                            .view_for_slot(b - 32, 0, "")
                            .ok_or_else(|| bad(format!("missing outline texture t{}", b - 32)))?;
                        wgpu::BindingResource::TextureView(view)
                    }
                    _ => return Err(bad(format!("unexpected outline PS binding {r:?}"))),
                };
                entries.push(wgpu::BindGroupEntry { binding: r.binding, resource });
            }
            Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &outline_g1_layout,
                entries: &entries,
            }))
        };
        let outline_ps_a = make_outline_ps("warlock outline PS pass A", &cb8_a)?;
        let outline_ps_c = make_outline_ps("warlock outline PS pass C", &cb8_c)?;

        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("outline pipeline validation: {e}")));
        }

        Ok(Self {
            outline_pipeline,
            blur_pipeline,
            combine_pipeline,
            blur_ps_layout,
            combine_ps_layout,
            blur_ps_bindings: programs.blur_ps.bindings,
            combine_ps_bindings: programs.combine_ps.bindings,
            quad_vb,
            fullscreen_vs_group,
            cb2_weapon,
            cb10,
            cb4_v,
            cb4_h,
            _cb8_a: cb8_a,
            _cb8_c: cb8_c,
            outline_ps_a,
            outline_ps_c,
            sampler_clamp,
            targets: None,
            hdr_format,
        })
    }

    fn ensure_targets(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, extent: [u32; 2], hdr_format: wgpu::TextureFormat) -> Result<()> {
        if self
            .targets
            .as_ref()
            .is_some_and(|t| t.extent == extent && t.hdr_format == hdr_format)
        {
            return Ok(());
        }
        let [w, h] = extent;
        let r11 = wgpu::TextureFormat::Rg11b10Ufloat;
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST;
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let rt_a = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("warlock outline rt A"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: r11,
            usage,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let rt_b = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("warlock outline rt B"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: r11,
            usage,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let rt_a_view = rt_a.create_view(&Default::default());
        let rt_b_view = rt_b.create_view(&Default::default());
        let hdr_copy = (hdr_format != r11).then(|| {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("warlock outline HDR copy"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: hdr_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                texture_binding_view_dimension: None,
                view_formats: &[],
            });
            let view = tex.create_view(&Default::default());
            (tex, view)
        });

        let mut cb4_v_bytes = [0u8; 1536];
        cb4_v_bytes[..32].copy_from_slice(&OutlineBlurCb4::new(w, h, 0).to_le_bytes());
        queue.write_buffer(&self.cb4_v, 0, &cb4_v_bytes);

        let mut cb4_h_bytes = [0u8; 1536];
        cb4_h_bytes[..32].copy_from_slice(&OutlineBlurCb4::new(w, h, 1).to_le_bytes());
        queue.write_buffer(&self.cb4_h, 0, &cb4_h_bytes);

        let make_blur_ps = |label: &str, cb4: &wgpu::Buffer| -> Result<wgpu::BindGroup> {
            let mut entries = Vec::with_capacity(self.blur_ps_bindings.len());
            for r in &self.blur_ps_bindings {
                let resource = match (r.binding, &r.kind) {
                    (4, BindingKind::Uniform { .. }) => cb4.as_entire_binding(),
                    (10, BindingKind::Uniform { .. }) => self.cb10.as_entire_binding(),
                    (97, BindingKind::Sampler) => wgpu::BindingResource::Sampler(&self.sampler_clamp),
                    (42, BindingKind::Texture { .. }) => wgpu::BindingResource::TextureView(&rt_a_view),
                    _ => return Err(bad(format!("unexpected blur PS binding {r:?}"))),
                };
                entries.push(wgpu::BindGroupEntry { binding: r.binding, resource });
            }
            Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.blur_ps_layout,
                entries: &entries,
            }))
        };
        let blur_ps_v = make_blur_ps("warlock outline blur vertical", &self.cb4_v)?;
        let blur_ps_h = make_blur_ps("warlock outline blur horizontal", &self.cb4_h)?;

        let combine_src_view = hdr_copy.as_ref().map_or(&rt_a_view, |(_, v)| v);
        let mut combine_entries = Vec::with_capacity(self.combine_ps_bindings.len());
        for r in &self.combine_ps_bindings {
            let resource = match (r.binding, &r.kind) {
                (97, BindingKind::Sampler) => wgpu::BindingResource::Sampler(&self.sampler_clamp),
                (42, BindingKind::Texture { .. }) => wgpu::BindingResource::TextureView(combine_src_view),
                (43, BindingKind::Texture { .. }) => wgpu::BindingResource::TextureView(&rt_b_view),
                _ => return Err(bad(format!("unexpected combine PS binding {r:?}"))),
            };
            combine_entries.push(wgpu::BindGroupEntry { binding: r.binding, resource });
        }
        let combine_ps = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("warlock outline combine PS"),
            layout: &self.combine_ps_layout,
            entries: &combine_entries,
        });

        self.targets = Some(OutlineTargets {
            extent,
            hdr_format,
            rt_a,
            rt_a_view,
            rt_b,
            rt_b_view,
            hdr_copy,
            blur_ps_v,
            blur_ps_h,
            combine_ps,
        });
        Ok(())
    }

    pub fn hdr_format(&self) -> wgpu::TextureFormat {
        self.hdr_format
    }

    /// Executes the four-pass Warlock weapon outline and linearly adds the exterior blurred rim
    /// into `hdr` / `hdr_view` before bloom and tonemapping.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        hdr: &wgpu::Texture,
        hdr_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        seconds: f32,
        mip_bias: f32,
        def: &ModelEffects,
        state: Option<&RuntimeState>,
        mut record_weapons: impl FnMut(&mut wgpu::RenderPass<'_>, &wgpu::RenderPipeline, &wgpu::BindGroup) -> usize,
    ) -> Result<usize> {
        if !outline_enabled() {
            return Ok(0);
        }
        let extent = [hdr.width(), hdr.height()];
        if extent[0] == 0 || extent[1] == 0 {
            return Ok(0);
        }
        self.ensure_targets(device, queue, extent, hdr.format())?;

        // Update frame CB10 (elapsed seconds at CB10[2].w = offset 44; mip bias at CB10[13].y = offset 212)
        let mut cb10_bytes = [0u8; 1536];
        cb10_bytes[44..48].copy_from_slice(&seconds.to_le_bytes());
        cb10_bytes[212..216].copy_from_slice(&mip_bias.to_le_bytes());
        queue.write_buffer(&self.cb10, 0, &cb10_bytes);

        let mut cb2_bytes = [0u8; 1536];
        write_cb2_slice(&mut cb2_bytes, Some(def), ModelRole::Weapon, state).map_err(bad)?;
        queue.write_buffer(&self.cb2_weapon, 0, &cb2_bytes);

        let t = self.targets.as_ref().expect("outline targets initialized");
        let size = wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 };

        // Pass A: render weapon outline mask into cleared outline_rt_a (reverse-Z GreaterEqual, read-only depth).
        let drawn = {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("warlock outline pass A (mask)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.rt_a_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: None,
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            record_weapons(&mut pass, &self.outline_pipeline, &self.outline_ps_a)
        };
        if drawn == 0 {
            return Ok(0);
        }

        // Pass B1: vertical 1D box blur (rt_a -> rt_b).
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("warlock outline pass B1 (vertical blur)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.rt_b_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.blur_pipeline);
            pass.set_bind_group(0, &self.fullscreen_vs_group, &[]);
            pass.set_bind_group(1, &t.blur_ps_v, &[]);
            pass.set_vertex_buffer(0, self.quad_vb.slice(..));
            pass.draw(0..6, 0..1);
        }

        // Copy rt_b -> rt_a between separable passes.
        encoder.copy_texture_to_texture(t.rt_b.as_image_copy(), t.rt_a.as_image_copy(), size);

        // Pass B2: horizontal 1D box blur (rt_a -> rt_b).
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("warlock outline pass B2 (horizontal blur)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.rt_b_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.blur_pipeline);
            pass.set_bind_group(0, &self.fullscreen_vs_group, &[]);
            pass.set_bind_group(1, &t.blur_ps_h, &[]);
            pass.set_vertex_buffer(0, self.quad_vb.slice(..));
            pass.draw(0..6, 0..1);
        }

        // Pass C: interior cutout (LoadOp::Load on rt_b, CB8[0].x = 1 writes (0,0,0,1) over weapon pixels).
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("warlock outline pass C (interior cutout)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.rt_b_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: None,
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            record_weapons(&mut pass, &self.outline_pipeline, &self.outline_ps_c);
        }

        // Pass D: linear HDR additive composite (scene_hdr + rt_b) before bloom and tonemapping.
        let copy_dst = t.hdr_copy.as_ref().map_or(&t.rt_a, |(tex, _)| tex);
        encoder.copy_texture_to_texture(hdr.as_image_copy(), copy_dst.as_image_copy(), size);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("warlock outline pass D (linear HDR combine)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.combine_pipeline);
            pass.set_bind_group(0, &self.fullscreen_vs_group, &[]);
            pass.set_bind_group(1, &t.combine_ps, &[]);
            pass.set_vertex_buffer(0, self.quad_vb.slice(..));
            pass.draw(0..6, 0..1);
        }

        Ok(drawn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_warlock_shaders_translate_with_expected_bindings() {
        let game = d2r_assets::gamefiles::require();
        let vs_models = game.read(VS_MODELS_BIN).unwrap();
        let ps_models = game.read(PS_MODELS_BIN).unwrap();
        let vs_fs = game.read(VS_FULLSCREEN_BIN).unwrap();
        let ps_outline = game.read(PS_OUTLINE_BIN).unwrap();
        let ps_blur = game.read(PS_OUTLINE_BLUR_BIN).unwrap();
        let ps_combine = game.read(PS_COMBINE_BIN).unwrap();

        // Untinted FRESNEL arm program (key 96) keeps t20..t24 live.
        let arm96 = prepare_fresnel_arm_program(&vs_models, &ps_models).unwrap();
        let arm96_tex: Vec<u32> = arm96
            .fragment
            .bindings
            .iter()
            .filter(|r| matches!(r.kind, BindingKind::Texture { .. }))
            .map(|r| r.binding - 32)
            .collect();
        for t in [10, 11, 12, 20, 21, 22, 23, 24, 34, 37] {
            assert!(arm96_tex.contains(&t), "ps_models_p#96 missing t{t}: {arm96_tex:?}");
        }

        // Skin FRESNEL program (key 152) keeps t20..t24 live alongside skin maps t10..t16.
        let shaders = HairShaders {
            files: vec![
                (VS_MODELS_BIN.to_owned(), vs_models.clone().into(), "gamefiles"),
                (PS_MODELS_BIN.to_owned(), ps_models.clone().into(), "gamefiles"),
            ],
        };
        let skin152 = prepare_fresnel_skin_program(&shaders, &wgpu::Limits::default()).unwrap();
        let (_, skin_ps) = reflect_pair(&skin152, "skin152").unwrap();
        let skin152_tex: Vec<u32> = skin_ps
            .bindings
            .iter()
            .filter(|r| matches!(r.kind, BindingKind::Texture { .. }))
            .map(|r| r.binding - 32)
            .collect();
        for t in [10, 11, 12, 13, 15, 16, 20, 21, 22, 23, 24, 34, 37] {
            assert!(skin152_tex.contains(&t), "ps_models_p#152 missing t{t}: {skin152_tex:?}");
        }

        // Outline, blur, and combine programs all translate cleanly.
        let outline = prepare_outline_programs(&vs_models, &vs_fs, &ps_outline, &ps_blur, &ps_combine).unwrap();
        let outline_tex: Vec<u32> = outline
            .outline_ps
            .bindings
            .iter()
            .filter(|r| matches!(r.kind, BindingKind::Texture { .. }))
            .map(|r| r.binding - 32)
            .collect();
        for t in 20..=24 {
            assert!(outline_tex.contains(&t), "ps_models_outline_p#0 missing t{t}: {outline_tex:?}");
        }
        assert!(outline.blur_ps.bindings.iter().any(|r| r.binding == 42), "ps_outline_blur_p#0 missing t10");
        assert!(outline.blur_ps.bindings.iter().any(|r| r.binding == 4), "ps_outline_blur_p#0 missing b4");
        assert!(outline.combine_ps.bindings.iter().any(|r| r.binding == 42), "ps_combine_p#0 missing t10");
        assert!(outline.combine_ps.bindings.iter().any(|r| r.binding == 43), "ps_combine_p#0 missing t11");
    }
}
