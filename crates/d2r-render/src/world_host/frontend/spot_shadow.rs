//! The original spot shadow pass of the front-end stage (the `shadowCaster` spots of the create preset).
//!
//! Sources (wiki "Forge spot shadow pass design", the Act III cinematic spot shadow page, and the ES Bestiary
//! Cinematic's port `bestiary_cinematic_shadow`, read only; the same original writer):
//! - t40: a D16 512x512 array of 4 layers, sampled through s6 (comparison GREATER, border 0); one layer per shadow
//!   slot, cleared to 0 (reverse depth), layer 3 unused here (3 casting spots);
//! - casters: the original rigid spot caster program (`vs_models_shadows_v` key 2, VS b2 = two identity 3x4 rows)
//!   over the stage window's Standard models, gated by the caster cache mask `lightMask | 4`; depth bias 0 (the Act
//!   II capture shows no raster bias);
//! - view: `spot_lights::WorldSpotLight::shadow_clip` (reverse infinite, the packed cone cosine);
//! - receivers: PS CB6 slot k = inverse(grid view) * clip_k * texture bias; CB10[48].zw = 1.5 / 512, 0.5 / 512 in
//!   the bank (`write_spot_offsets`); the record's +20 index = slot k (record index, CB6 slot and layer agree, so the
//!   numbering is permutation-invariant);
//! - warm-up: the original renders one spot map per frame and publishes the slot from the frame after. This pass
//!   renders every map each frame and publishes slot k from the (k + 1)-th frame after the casters bind; an
//!   unpublished CB6 row is zero, which the receiver reads as visibility 1 (asm: W <= 0).
//!
//! PARTIAL (labelled):
//! - receivers are the stage heroes' bodies, their skin and their held items (the receiver pipeline of
//!   `crate::spot_shadow`) and, since report 22, the stage window's Standard draws (props and the mud path
//!   `terrain_act1_path01_01`, lightMask 19 & spot lightMask 1), rebound in place by [`SpotShadows::receive`]
//!   (`crate::standard_receiver`; off: `D2R_FE_STAGE_RECEIVERS=0`); since report 23 the window's frame
//!   banks carry the receiver's CB10[48].zw spot texel offsets (`crate::spot_shadow::window_bank`, a
//!   realm HOOK in the scene's model-window bank writer). The hair, the window's AlphaThreshold
//!   draws, the height-map terrain, foliage, grass and particles keep the shared grid, which never carries the
//!   casting spots;
//! - casters are the stage window's rigid Standard models; the heroes, the alpha-tested models and the foliage do
//!   not cast into the spot maps yet (the player caster mask is UNRESOLVED);
//! - HOST POLICY: the private grid packs the light sources of the previous scene frame (it is written before the
//!   scene frame), so a flickering camp light lags one frame on the receivers.
//!
//! Gate: `D2R_SPOT_SHADOW=0` keeps the pass off (the casting spots stay WITHHELD, as before).
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use crate::map_bind_input::CasterBindInput;
use crate::map_lights::{LightGrid, TiledLights};
use crate::map_shadows as sh;
use crate::spot_lights::{SPOT_SLOTS, WorldSpotLight};
use crate::spot_shadow::{Receiver, install};
use crate::standard_rock_component::AuthoredFrame;

use super::super::scene::Scene;

/// Two identity 3x4 row sets in VS b2 for the source's rigid spot draws (the Act II capture).
const RIGID_SPOT_ROWS: [f32; 24] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.];
/// The receiver CB6 keeps the full original declaration; the spot writer fills its first four matrices.
const CB6_BYTES: u64 = 1536;

/// Bind-time counts, before per-view culling. Proxies may collapse rows or emit several
/// draws, and non-proxied AlphaThreshold rows bypass the rigid caster entirely.
pub(in crate::world_host) fn caster_receipt(w: &sh::CasterWindow, input_rows: usize) -> String {
    caster_counts(input_rows, w.draw_count(), w.gated_count())
}

fn caster_counts(input_rows: usize, emitted_draws: usize, gated_rows: usize) -> String {
    format!("{emitted_draws} emitted draws from {input_rows} input model rows, {gated_rows} out of the mask")
}

/// Puts the spot shadow texel offsets in a frame bank (CB10[48].zw of the receiver, source constants).
pub fn write_spot_offsets(bank: &mut [u8]) {
    crate::spot_shadow::write_spot_offsets(bank);
}

/// `view * diag(1, 1, -1, 1)` of a row-vector camera view (the grid's view space).
fn view_flip(view: &[f32; 16]) -> [f32; 16] {
    std::array::from_fn(|i| view[i] * if i % 4 == 2 { -1.0 } else { 1.0 })
}

/// CB6 slot of one published clip for the camera `view`.
pub fn receiver_matrix(view: &[f32; 16], clip: &sh::M4) -> Result<sh::M4, String> {
    let inverse = sh::inverse(&view_flip(view)).ok_or("camera view inverse")?;
    Ok(sh::mul(&inverse, &sh::mul(clip, &sh::TEXTURE_BIAS)))
}

pub struct SpotShadows {
    receiver: Arc<Receiver>,
    casters: sh::CasterPipeline,
    rigid: wgpu::Buffer,
    layers: Vec<wgpu::TextureView>,
    /// Caster windows of the stage window, by caster cache mask.
    windows: BTreeMap<u32, sh::CasterWindow>,
    window_key: Option<String>,
    bound_frame: Option<u64>,
    /// The stage window rebound to the receiver pipeline: (key, bind input address).
    received: Option<(String, usize)>,
    frame: u64,
    last: Option<(LightGrid, Option<TiledLights>)>,
    /// Per slot: [caster draws drawn, culled] of the last frame; published.
    drawn: Vec<(u32, [usize; 2], bool)>,
    errors: Vec<String>,
}

impl SpotShadows {
    /// The pass resources and the installed receiver (None with the gate off). Call before the scene's first frame.
    pub fn open(scene: &Scene, root: &Path, enable_skin_spots: bool) -> Result<Option<Self>, String> {
        if std::env::var("D2R_SPOT_SHADOW").is_ok_and(|v| v == "0") {
            println!("realm spot shadow pass OFF (D2R_SPOT_SHADOW=0): the shadowCaster spots stay WITHHELD");
            return Ok(None);
        }
        let err = |e: crate::Error| e.to_string();
        let (device, queue, owner) = (&scene.dev.device, &scene.dev.queue, &*scene.dev.owner);
        if !device.features().contains(sh::ShadowTargets::required_features()) {
            return Err("the spot shadow receivers need the original clamp-to-border sampler".into());
        }
        let backend = match owner.backend() {
            wgpu::Backend::Dx12 => "dx12",
            wgpu::Backend::Vulkan => "vulkan",
            wgpu::Backend::Metal => "metal",
            b => return Err(format!("no original spot caster program for {b:?}")),
        };
        let depth = sh::depth_policy();
        let programs = sh::CasterPrograms::prepare_spot(root, backend).map_err(err)?;
        // The scene's caster gate holds the rules of the generated stage window.
        let casters = sh::CasterPipeline::new(owner, &programs, depth).map_err(err)?.with_views(device, scene.caster_pipe.gate.clone());
        let maps = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("realm spot shadow D16 array (t40)"),
            size: wgpu::Extent3d { width: sh::SPOT_RESOLUTION, height: sh::SPOT_RESOLUTION, depth_or_array_layers: SPOT_SLOTS as u32 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: sh::SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let spot_view = maps.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            aspect: wgpu::TextureAspect::DepthOnly,
            ..Default::default()
        });
        let layers: Vec<wgpu::TextureView> = (0..SPOT_SLOTS as u32)
            .map(|layer| {
                maps.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let spot_matrices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("realm spot shadow receiver CB6"),
            size: CB6_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let program = crate::standard_translate::shadow_receiver_program()?;
        let mut pipeline = crate::map_standard::StandardPipeline::new(device, &program).map_err(err)?;
        pipeline.use_samplers(scene.standard_pipeline.source_samplers());
        let (point_clamp, comparison) = sh::ShadowTargets::samplers(device, depth.compare);
        use wgpu::util::DeviceExt as _;
        let rigid = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("realm rigid spot deformation VS CB2"),
            contents: bytemuck::cast_slice(&RIGID_SPOT_ROWS),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        // Every layer starts empty (0 = far in reverse depth: lit).
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("realm spot shadow clear") });
        for layer in &layers {
            drop(depth_pass(&mut encoder, layer, depth.clear));
        }
        queue.submit([encoder.finish()]);
        let skin_spots_enabled = std::env::var("D2R_ACT1_SELECT_SKIN_SPOTS").as_deref() != Ok("0")
            && std::env::var("D2R_FE_SKIN_SPOTS").as_deref() != Ok("0");
        let act1_skin = if enable_skin_spots && skin_spots_enabled {
            match crate::spot_shadow::prepare_act1_skin(root, &device.limits()) {
                Ok(program) => Some(program),
                Err(error) => {
                    eprintln!("realm front-end skin spot receiver WITHHELD ({error})");
                    None
                }
            }
        } else {
            None
        };
        let receiver = Arc::new(Receiver {
            pipeline: Arc::new(pipeline),
            spot_view,
            point_clamp,
            comparison,
            spot_matrices,
            shared_lights: scene.standard_pipeline.lights.clone(),
            act1_skin,
            act1_skin_active: false.into(),
        });
        install(Some(receiver.clone()));
        println!("realm spot shadow pass ready: D16 {0}x{0}x{SPOT_SLOTS}, original rigid spot casters ({backend}), Standard shadow receiver at quality 0", sh::SPOT_RESOLUTION);
        Ok(Some(Self {
            receiver,
            casters,
            rigid,
            layers,
            windows: BTreeMap::new(),
            window_key: None,
            bound_frame: None,
            received: None,
            frame: 0,
            last: None,
            drawn: vec![],
            errors: vec![],
        }))
    }

    /// Renders the spot maps, publishes the receiver matrices and writes the private grid for `f` (before the scene
    /// frame that stages the receivers). `key`: the stage window.
    pub fn frame(&mut self, scene: &Scene, f: &AuthoredFrame, key: &str) -> Result<(), String> {
        let err = |e: crate::Error| e.to_string();
        let (device, queue) = (&scene.dev.device, &scene.dev.queue);
        self.frame += 1;
        let spots = scene.light_sources.active_spots();
        let casters: Vec<&WorldSpotLight> = spots.iter().filter(|s| s.slot.is_some()).collect();
        if self.window_key.as_deref() != Some(key) {
            self.window_key = Some(key.to_owned());
            self.windows.clear();
            self.bound_frame = None;
        }
        // The caster windows bind once the stage window's models and caster bounds are resident.
        let masks: Vec<u32> = casters.iter().map(|s| s.light_mask | 4).filter(|m| !self.windows.contains_key(m)).collect();
        if !masks.is_empty()
            && let (Some(models), Some(bounds)) = (scene.bound_models.get(key), scene.caster_bounds.get(key))
        {
            let input = Arc::new(CasterBindInput::from_standard(models.bind_input()));
            for mask in masks {
                if self.windows.contains_key(&mask) {
                    continue;
                }
                let w = sh::CasterWindow::bind_masked(device, queue, &self.casters, input.clone(), models.facts(), bounds, mask, Some(&self.rigid)).map_err(err)?;
                println!("realm spot shadow casters of {key} (mask {mask}): {}", caster_receipt(&w, models.facts().models.len()));
                self.windows.insert(mask, w);
            }
            self.bound_frame.get_or_insert(self.frame);
        }
        // Depth passes (slots of the view ring: 3) and the receiver matrices.
        let clear = sh::depth_policy().clear;
        let mut matrices = [[0f32; 16]; SPOT_SLOTS];
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("realm spot shadow casters") });
        // A stage may use fewer slots than the previous one. Retire its abandoned layers.
        for (slot, _, _) in self.drawn.drain(..) {
            if !casters.iter().any(|spot| spot.slot == Some(slot)) {
                drop(depth_pass(&mut encoder, &self.layers[slot as usize], clear));
            }
        }
        for s in &casters {
            let slot = s.slot.unwrap_or(0);
            if slot >= 3 {
                self.note(format!("{} WITHHELD (shadow slot {slot} beyond the caster view ring of 3)", s.label));
                continue;
            }
            let clip = s.shadow_clip().map_err(err)?;
            self.casters.write_view(queue, slot, &clip);
            let mut n = [0usize; 2];
            {
                let mut pass = depth_pass(&mut encoder, &self.layers[slot as usize], clear);
                if let Some(w) = self.windows.get(&(s.light_mask | 4)) {
                    let (a, b) = w.record(&mut pass, slot, &clip);
                    n = [a, b];
                }
            }
            let published = self.bound_frame.is_some_and(|b| self.frame > b + u64::from(slot));
            if published {
                matrices[slot as usize] = receiver_matrix(&f.view, &clip)?;
            }
            self.drawn.push((slot, n, published));
        }
        queue.write_buffer(&self.receiver.spot_matrices, 0, bytemuck::cast_slice(&matrices));
        queue.submit([encoder.finish()]);
        // The private grid: the shared pack (non-casting spots by the map_lights hook) plus the casting spots.
        let mut grid = scene.light_sources.pack(&f.view).map_err(err)?;
        crate::spot_lights::insert_casters(&mut grid, spots, &f.view).map_err(err)?;
        let lights = &self.receiver.pipeline.lights;
        if crate::map_lights::tiles() {
            let tiled = crate::map_lights::tile_lights(&grid, &scene.light_sources.points, &f.view, &f.projection, [f.width, f.height], false).map_err(err)?;
            let (old, data) = match &self.last {
                Some((g, Some(t))) => (Some(t), (*g != grid).then_some(grid.data.as_slice())),
                _ => (None, Some(grid.data.as_slice())),
            };
            if data.is_some() || old != Some(&tiled) {
                crate::map_lights::write_tiled(queue, lights.each_ref(), &tiled, old, data).map_err(err)?;
            }
            self.last = Some((grid, Some(tiled)));
        } else {
            if self.last.as_ref().is_none_or(|(g, _)| *g != grid) {
                crate::map_terrain::write_light_buffers(queue, lights, &grid.count, &grid.grid, &grid.data).map_err(err)?;
            }
            self.last = Some((grid, None));
        }
        Ok(())
    }

    /// Rebinds the stage window's Standard draws through the receiver pipeline once it is bound (again after a
    /// rebind of the window). Call before [`Self::frame`]. `D2R_FE_STAGE_RECEIVERS=0`: off.
    pub fn receive(&mut self, scene: &mut Scene, key: &str) {
        if std::env::var("D2R_FE_STAGE_RECEIVERS").is_ok_and(|v| v == "0") {
            return;
        }
        let device = scene.dev.device.clone();
        let Some(window) = scene.bound_models.get_mut(key) else { return };
        let id = Arc::as_ptr(window.bind_input()) as usize;
        if self.received.as_ref().is_some_and(|(k, i)| k == key && *i == id) {
            return;
        }
        self.received = Some((key.to_string(), id));
        let r = self.receiver.clone();
        match window.rebind_receiver(&device, &r.pipeline, r.shadows()) {
            Ok(n) => {
                crate::spot_shadow::receiver_window(key);
                println!("realm stage receivers {key}: {n} Standard draws rebound to the spot shadow receiver pipeline (private grid with the casting spots, CB10[48].zw spot texel offsets in the window's banks; AlphaThreshold draws keep the shared grid)")
            }
            Err(e) => self.note(format!("stage receivers {key} REFUSED ({e}): the window keeps the shared grid")),
        }
    }

    fn note(&mut self, line: String) {
        if !self.errors.contains(&line) {
            println!("realm spot shadow {line}");
            self.errors.push(line);
        }
    }

    /// Diagnostics: per slot [drawn, culled] caster sections and whether the receivers read it.
    pub fn state(&self) -> String {
        format!("spot shadow slots {:?} (slot, [caster sections drawn, culled], published), caster windows {}", self.drawn, self.windows.len())
    }

}

fn depth_pass<'a>(encoder: &'a mut wgpu::CommandEncoder, view: &wgpu::TextureView, clear: f32) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("realm spot shadow caster depth"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store }),
            stencil_ops: None,
        }),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Supply the binder's counters directly so these host receipts need no GPU window.
    #[test]
    fn two_rows_share_one_proxy_draw() {
        assert_eq!(caster_counts(2, 1, 0), "1 emitted draws from 2 input model rows, 0 out of the mask");
    }

    #[test]
    fn one_row_emits_two_proxy_draws() {
        assert_eq!(caster_counts(1, 2, 0), "2 emitted draws from 1 input model rows, 0 out of the mask");
    }

    #[test]
    fn mask_miss_counts_a_gated_row() {
        assert_eq!(caster_counts(1, 0, 1), "0 emitted draws from 1 input model rows, 1 out of the mask");
    }

    #[test]
    fn non_proxied_alpha_row_is_not_gated() {
        assert_eq!(caster_counts(1, 0, 0), "0 emitted draws from 1 input model rows, 0 out of the mask");
    }

    #[test]
    fn receiver_matrix_maps_a_lit_point_into_its_texel() {
        // Camera = identity; a point on a spot's axis lands at the map centre with depth 1 / d.
        let ident: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let clip: sh::M4 = [-1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0., 1., 0., 0., 1., 0.]; // view [-x, y, -z] then the cone (cot 1)
        let m = receiver_matrix(&ident, &clip).unwrap();
        // The grid view space flips z: the world point (0, 0, 2) is (0, 0, -2) there.
        let p = [0f32, 0., -2., 1.];
        let h: [f32; 4] = std::array::from_fn(|c| (0..4).map(|r| p[r] * m[r * 4 + c]).sum());
        assert!((h[0] / h[3] - 0.5).abs() < 1e-6 && (h[1] / h[3] - 0.5).abs() < 1e-6, "{h:?}");
        let mut bank = vec![0u8; crate::map_terrain::BANK_BYTES];
        write_spot_offsets(&mut bank);
        let at = 24 * 1536 + 48 * 16 + 8;
        assert_eq!(bytemuck::cast_slice::<u8, f32>(&bank[at..at + 8]), &[1.5 / 512., 0.5 / 512.]);
    }
}
