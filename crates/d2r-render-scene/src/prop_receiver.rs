//! The in-world Standard props receive the directional shadows.
//!
//! The original main receiver draws use `vs_models_v` with `ps_models_p[0]`, the same Standard
//! pair as the streamed props. The pixel shader's DXBC
//! compares t39 (directional array, s6) layer 0 with b10[14..17] at quality b10[31].w and layer 1 (character shadow)
//! with b10[18..21] at b10[33].w, selected by the key light's b1[2].w = 0. The original therefore has no separate
//! non-receiving prop program: the props receive whenever the frame's shadow rows are live.
//!
//! Before (HOST CHOICE, labelled `StandardModelsDoNotReceive` in `map_shadows::unresolved`): the in-world windows bound
//! `standard_translate::map_program()`, the same pair with the shadow inputs nulled and the rows qualified at 0.
//!
//! Here: a second Standard pipeline from `standard_translate::shadow_receiver_program()` (the installed pair with
//! t71 / t72 live), sharing the scene pipeline's light buffers and source samplers. The binder binds the in-world
//! windows through it (`StandardWindow::bind_own_shadows_with_bounds`) with t71 = the scene's directional array
//! (both slices), s3 / s6 = the scene's shadow samplers, and PS CB6 = a zero buffer: no in-world spot casts, so every
//! spot slot reads visibility 1 (W <= 0, as the front-end receiver's unpublished slots). t72 is the directional array as
//! well; it is only read through a published CB6 slot, which never exists here. The scene writes the frame's
//! `ReceiverRows` (the same rows as the terrain, slice 1 included) into those windows' banks; a frame without a shadow
//! fit keeps the rows at 0 (no shadow term, as the terrain's shadows-off path).
//!
//! HOST CHOICES (labelled): the windows bind with the quality at the open, the frame guard accepts the live quality
//! (Options > Video > Shadow Quality); foliage, grass and units keep their own receivers. grunge-dark: the
//! AlphaThreshold colour and grunge passes of these windows read the same bank rows; they are shadow receiver pairs
//! bound to [`PropReceiver::shadows`] (`crate::map_alpha_threshold` module docs).
//! Off: `D2R_PROP_RECEIVER=0` (the non-receiving pair, as before).
use std::sync::Arc;

use crate::map_shadows as sh;
use crate::map_standard::{StandardPipeline, StandardShadows};

/// Default on; `D2R_PROP_RECEIVER=0` binds the in-world props with the non-receiving pair (old behaviour).
pub fn prop_receiver_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PROP_RECEIVER").map_or(true, |v| v.trim() != "0"))
}

/// The receiver pipeline and the shadow inputs every in-world Standard window binds.
pub struct PropReceiver {
    pub pipeline: Arc<StandardPipeline>,
    directional: wgpu::TextureView,
    point_clamp: wgpu::Sampler,
    comparison: wgpu::Sampler,
    spot_matrices: wgpu::Buffer,
    quality: u32,
    /// receives_decals: the pipeline is the decal receiver (`crate::model_decals`).
    pub receives_decals: bool,
    /// The world spot shadow maps (t72) when the world spot shadow pass is on.
    spots: Option<SpotMaps>,
}

/// The in-world spot shadow pass (the `shadowCaster` spots of the map presets). Default on;
/// `D2R_WORLD_SPOT_SHADOW=0` keeps the casting spots WITHHELD in the world (as before).
pub fn world_spot_shadow_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_WORLD_SPOT_SHADOW").map_or(true, |v| v.trim() != "0"))
}

/// The D16 spot shadow array of the in-world receivers (t72; the source's t40 layout: 512x512,
/// 4 layers, one per shadow slot, cleared to the reverse-depth far value = lit).
pub struct SpotMaps {
    pub view: wgpu::TextureView,
    pub layers: Vec<wgpu::TextureView>,
}

impl SpotMaps {
    fn new(device: &wgpu::Device) -> Self {
        let maps = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("1211 world spot shadow D16 array (t72)"),
            size: wgpu::Extent3d { width: sh::SPOT_RESOLUTION, height: sh::SPOT_RESOLUTION, depth_or_array_layers: crate::spot_lights::SPOT_SLOTS as u32 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: sh::SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let view = maps.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            aspect: wgpu::TextureAspect::DepthOnly,
            ..Default::default()
        });
        let layers = (0..crate::spot_lights::SPOT_SLOTS as u32)
            .map(|layer| maps.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            }))
            .collect();
        Self { view, layers }
    }
}

/// The receiver pipeline build started beside the scene build ([`PropReceiver::start`]).
pub struct Start {
    job: Job,
    started: std::time::Instant,
}
enum Job {
    Thread(std::thread::JoinHandle<Result<(StandardPipeline, bool), String>>),
    Here(Box<dyn FnOnce(&wgpu::Device) -> Result<(StandardPipeline, bool), String> + Send>),
}
/// The receiver program (installed pair, shadow inputs live) and its pipeline.
fn build_fallback(device: &wgpu::Device) -> Result<StandardPipeline, String> {
    let program = crate::standard_translate::shadow_receiver_program().map_err(|e| format!("prop receiver program: {e}"))?;
    StandardPipeline::new(device, &program).map_err(|e| format!("prop receiver pipeline: {e}"))
}
/// The decal receiver (t30..t32 live as well) when `D2R_MODEL_DECALS` is on; a
/// refusal falls back to the shadow receiver, labelled. The bool says which pipeline was built.
fn build(device: &wgpu::Device) -> Result<(StandardPipeline, bool), String> {
    use crate::standard_translate::StandardVariant as V;
    let (mut p, decals) = build_pipeline(device)?;
    install_ghost(device, &mut p, if decals { V::Decal } else { V::Shadow });
    Ok((p, decals))
}
fn build_pipeline(device: &wgpu::Device) -> Result<(StandardPipeline, bool), String> {
    if crate::model_decals::on() {
        let decal = crate::standard_translate::decal_receiver_program().map_err(|e| format!("decal receiver program: {e}"))
            .and_then(|program| StandardPipeline::new(device, &program).map_err(|e| format!("decal receiver pipeline: {e}")));
        match decal {
            Ok(p) => return Ok((p, true)),
            Err(e) => println!("1209 model decals WITHHELD ({e}): the props bind the shadow receiver pair, bit 16 cleared"),
        }
    }
    build_fallback(device).map(|p| (p, false))
}

/// Installs the original roof fade rows (layer depth, weighted colour, ghost depth dither) on a
/// Standard pipeline of `variant` (the same typed-NULL set as its colour pair). A refusal keeps the constant-alpha
/// stand-in on that pipeline, labelled. Off: `D2R_ROOF_GHOST=0`.
pub fn install_ghost(device: &wgpu::Device, pipeline: &mut StandardPipeline, variant: crate::standard_translate::StandardVariant) {
    if std::env::var("D2R_ROOF_GHOST").is_ok_and(|v| v.trim() == "0") {
        println!("1211 roof ghost rows OFF (D2R_ROOF_GHOST=0): fading roofs keep the constant-alpha stand-in");
        return;
    }
    let started = std::time::Instant::now();
    let done = (|| -> Result<serde_json::Value, String> {
        let (program, key) = crate::standard_translate::weighted_program(variant)?;
        let dither = crate::standard_translate::dither_pair().map_err(|e| println!("1211 roof ghost dither WITHHELD ({e})")).ok();
        pipeline.install_ghost(device, &program, key, &crate::map_hair_weighted::weighted_targets(), dither.as_ref()).map_err(|e| format!("{e:?}"))?;
        Ok(pipeline.ghost().map(|g| g.receipt.clone()).unwrap_or_default())
    })();
    match done {
        Ok(r) => println!("1211 roof ghost rows ready on the {variant:?} Standard pipeline in {:.0} ms: weighted ps_models_p#{} ({}), dither {} (D2R_ROOF_GHOST=0 = stand-in)",
            started.elapsed().as_secs_f64() * 1e3, r["weighted_key"], r["weighted_ps_bindings"], if r["dither"].is_null() { "withheld" } else { "on" }),
        Err(e) => println!("1211 roof ghost rows WITHHELD on the {variant:?} Standard pipeline ({e}): fading roofs keep the constant-alpha stand-in"),
    }
}

/// PS CB6 keeps the full original declaration (as the front-end receiver).
const CB6_BYTES: u64 = 1536;

impl PropReceiver {
    /// Starts the receiver program's translation and pipeline build on its own thread (loadperf: the world open does not
    /// wait for it until the binder starts). None with the gate off or the scene's shadows off.
    pub fn start(device: &wgpu::Device, shadows: bool) -> Option<Start> {
        if !prop_receiver_on() {
            println!("1208 prop receiver OFF (D2R_PROP_RECEIVER=0): in-world Standard props bind the non-receiving pair");
            return None;
        }
        if !shadows {
            println!("1208 prop receiver not opened: the scene's shadows are off");
            return None;
        }
        let device = device.clone();
        let started = std::time::Instant::now();
        let job = match std::thread::Builder::new().name("1208 prop receiver pipeline".into()).spawn(move || build(&device)) {
            Ok(h) => Job::Thread(h),
            Err(e) => {
                println!("1208 prop receiver: thread not started ({e}); built at the binder start");
                Job::Here(Box::new(build))
            }
        };
        Some(Start { job, started })
    }

    /// Joins the build started by [`Self::start`]. `shared`: the scene's Standard pipeline (its light buffers and source
    /// samplers are shared); `targets`: the scene's directional shadow array and samplers.
    pub fn finish(start: Option<Start>, device: &wgpu::Device, shared: &StandardPipeline, targets: &sh::ShadowTargets) -> Result<Option<Arc<Self>>, String> {
        Self::finish_with_decals(start, device, shared, targets, None)
    }

    /// receives_decals: [`Self::finish`]; a decal receiver pipeline binds `decals`' grid and arrays (without them
    /// it is not used: the shadow receiver is built instead).
    pub fn finish_with_decals(start: Option<Start>, device: &wgpu::Device, shared: &StandardPipeline, targets: &sh::ShadowTargets,
        decals: Option<&crate::model_decals::ModelDecals>) -> Result<Option<Arc<Self>>, String> {
        let Some(Start { job, started }) = start else { return Ok(None) };
        let waited = std::time::Instant::now();
        let (mut pipeline, mut receives_decals) = match job {
            Job::Thread(h) => h.join().map_err(|_| "prop receiver build thread panicked".to_string())??,
            Job::Here(f) => f(device)?,
        };
        if receives_decals && decals.is_none() {
            println!("1209 model decals WITHHELD (no decal arrays / grid): the props bind the shadow receiver pair, bit 16 cleared");
            pipeline = build_fallback(device)?;
            install_ghost(device, &mut pipeline, crate::standard_translate::StandardVariant::Shadow);
            receives_decals = false;
        }
        let waited_ms = waited.elapsed().as_secs_f64() * 1e3;
        pipeline.use_samplers(shared.source_samplers());
        pipeline.lights = shared.lights.clone();
        if let Some(d) = decals.filter(|_| receives_decals) {
            // receives_decals: own t4 / t5 / t8 (the shared grid, and the decal-carrying grid in decal frames).
            pipeline.lights = d.grid.clone();
            pipeline.decal_arrays = Some(d.views());
            println!("1209 model decals ready: in-world Standard props bind the decal receiver pair (t30..t32 = the terrain decal arrays, own decal-carrying t4/t5/t8; bit 16 on their banks in decal frames; off: D2R_MODEL_DECALS=0)");
        }
        let spot_matrices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("1208 prop receiver PS CB6 (no in-world spot casters: zero rows)"),
            size: CB6_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let quality = sh::shadow_quality();
        // The world spot shadow maps the scene's world spot pass renders (t72, CB6 above).
        let spots = world_spot_shadow_on().then(|| SpotMaps::new(device));
        println!("1208 prop receiver ready: installed Standard pair with the directional shadow array live (t71 both slices, CB6 zero), quality {quality} at the open, built in {:.0} ms beside the scene build, {waited_ms:.0} ms waited at the binder start (off: D2R_PROP_RECEIVER=0)", started.elapsed().as_secs_f64() * 1e3 - waited_ms);
        Ok(Some(Arc::new(Self {
            pipeline: Arc::new(pipeline),
            directional: targets.array_view.clone(),
            point_clamp: targets.s3.clone(),
            comparison: targets.s6.clone(),
            spot_matrices,
            quality,
            receives_decals,
            spots,
        })))
    }

    /// The world spot shadow maps and the receivers' CB6 (None: the pass is off).
    pub fn spot_maps(&self) -> Option<(&SpotMaps, &wgpu::Buffer)> {
        self.spots.as_ref().map(|m| (m, &self.spot_matrices))
    }

    pub fn shadows(&self) -> StandardShadows<'_> {
        StandardShadows {
            directional: &self.directional,
            spots: self.spots.as_ref().map_or(&self.directional, |m| &m.view),
            point_clamp: &self.point_clamp,
            comparison: &self.comparison,
            spot_matrices: &self.spot_matrices,
            quality: self.quality,
        }
    }
}

/// Whether a bound window is an in-world prop receiver (bound with a live quality 1..4; the front-end spot receiver
/// binds quality 0 and writes its own rows).
pub fn is_prop_receiver(shadow_quality: Option<u32>) -> bool {
    shadow_quality.is_some_and(|q| q > 0)
}

/// Writes the frame's receiver rows into a prop receiver window's bank. An error (a bank whose key light does not select
/// slice0 * slice1) leaves the rows at 0 for that bank: no shadow term, logged once.
pub fn patch_bank(rows: Option<&sh::ReceiverRows>, bank: &mut [u8]) {
    let Some(rows) = rows else { return };
    if let Err(e) = rows.patch_terrain_bank(bank) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        // `patch_terrain_bank` checks before it writes, so the bank is unchanged.
        ONCE.call_once(|| println!("1208 prop receiver: a window bank kept its rows at 0 ({e}); logged once"));
    }
}

#[cfg(test)]
mod behavior_tests {
    use super::*;

    #[test]
    fn prop_receiver_windows_are_the_live_quality_binds() {
        assert!(!is_prop_receiver(None));
        assert!(!is_prop_receiver(Some(0)), "front-end spot receiver");
        assert!((1..=4).all(|q| is_prop_receiver(Some(q))));
    }
}
