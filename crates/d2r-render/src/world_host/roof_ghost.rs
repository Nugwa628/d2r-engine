//! The passes of the original roof fade rows ([`crate::map_standard::GhostRows`]).
//!
//! - Fade rows 0x800000 (layer depth) and 0x1000000 (weighted colour) in one pass over the fading Standard draws, the
//!   weighted targets cleared (RT0 0, RT1 1), the layer depth a private copy of the scene depth; then the original
//!   transparent resolve (`vs/ps_transparent_resolve`, `WeightedResolve`) into the HDR target.
//! - Fade row 0x20000000 (ghost depth dither) inside the host ASSAO's linear-depth hook, MIN into the R32Float linear
//!   depth against the scene depth (read only).
//!
//! HOST POLICY (labelled, as the hair / ghostly / ethereal weighted families): own accumulation targets and an own
//! resolve right after the actors' weighted passes, before the stand-in pass; whether the original shares one OIT
//! target set with the other weighted families and where the resolve sits in its frame is UNRESOLVED.
use crate::map_standard::StandardWindow;

struct Targets {
    weighted: crate::map_hair_weighted::WeightedTargets,
    depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
}

#[derive(Default)]
pub struct RoofGhost {
    targets: Option<Targets>,
    said: bool,
}

impl RoofGhost {
    fn targets(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, extent: [u32; 2]) -> Result<&Targets, String> {
        if self.targets.as_ref().is_none_or(|t| t.weighted.extent != extent) {
            let (vs, fs, source) = crate::map_hair_weighted::resolve_wgsl()?;
            let weighted = crate::map_hair_weighted::WeightedTargets::new(device, queue, extent, (&vs, &fs, &source)).map_err(|e| format!("{e:?}"))?;
            let depth = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("roof-ghost layer depth (private copy of the scene depth)"),
                size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: crate::map_terrain::scene_depth_format(),
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
                texture_binding_view_dimension: None,
                view_formats: &[],
            });
            let depth_view = depth.create_view(&Default::default());
            if !self.said {
                self.said = true;
                println!("1211 roof ghost targets {}x{}: weighted RT0/RT1 + layer depth, resolve {source}", extent[0], extent[1]);
            }
            self.targets = Some(Targets { weighted, depth, depth_view });
        }
        Ok(self.targets.as_ref().unwrap())
    }

    /// Fade rows 0x800000 + 0x1000000 of every window with fading draws, then the resolve into `hdr`. Returns the
    /// recorded draws (0: nothing to do, no pass).
    #[allow(clippy::too_many_arguments)]
    pub fn encode(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, windows: &[(&StandardWindow, &[u32])],
        scene_depth: &wgpu::Texture, hdr: &wgpu::Texture, hdr_view: &wgpu::TextureView) -> Result<usize, String> {
        if !windows.iter().any(|(w, _)| w.has_ghost()) {
            return Ok(0);
        }
        let size = scene_depth.size();
        let t = self.targets(device, queue, [size.width, size.height])?;
        encoder.copy_texture_to_texture(scene_depth.as_image_copy(), t.depth.as_image_copy(), t.depth.size());
        let mut n = 0;
        {
            let colour = |view, clear| Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store } });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("roof-ghost layer depth + weighted colour (fade rows 0x800000, 0x1000000)"),
                color_attachments: &[colour(&t.weighted.sum_view, wgpu::Color::TRANSPARENT), colour(&t.weighted.reveal_view, wgpu::Color::WHITE)],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth_view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for (w, offs) in windows {
                n += w.record_ghost(&mut pass, offs);
            }
        }
        t.weighted.resolve.encode(encoder, hdr, hdr_view).map_err(|e| format!("{e:?}"))?;
        Ok(n)
    }

    /// Fade row 0x20000000 of every own-bank window with fading draws into the ASSAO linear depth.
    pub fn dither<'a>(encoder: &mut wgpu::CommandEncoder, windows: impl Iterator<Item = &'a StandardWindow>, linear: &crate::map_assao::LinearDepthTarget<'_>,
        scene_depth: &wgpu::TextureView) -> usize {
        let live: Vec<&StandardWindow> = windows.filter(|w| w.stage_ghost_dither(linear.camera_row, linear.range_row)).collect();
        if live.is_empty() {
            return 0;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("roof-ghost ghost depth dither (fade row 0x20000000)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: linear.view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: scene_depth, depth_ops: None, stencil_ops: None }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        live.iter().map(|w| w.record_ghost_dither(&mut pass)).sum()
    }
}
