//! The passes of the original roof fade rows ([`crate::map_standard::GhostRows`]).
//!
//! - Fade rows 0x800000 (layer depth) and 0x1000000 (weighted colour) in one pass over fading Standard and alpha draws, the
//!   weighted targets cleared (RT0 0, RT1 1), the layer depth a private copy of the scene depth; then the original
//!   transparent resolve (`vs/ps_transparent_resolve`, `WeightedResolve`) into the HDR target.
//! - Fade row 0x20000000 (ghost depth dither) inside the host ASSAO's linear-depth hook, MIN into the R32Float linear
//!   depth against the scene depth (read only).
//!
//! HOST POLICY (labelled, as the hair / ghostly / ethereal weighted families): own accumulation targets and an own
//! resolve right after the actors' weighted passes, before the stand-in pass; whether the original shares one OIT
//! target set with the other weighted families and where the resolve sits in its frame is UNRESOLVED.
use crate::map_alpha_threshold::AlphaThresholdWindow;
use crate::map_standard::StandardWindow;

#[derive(Clone, Copy)]
pub struct Fading<'a> {
    pub standard: &'a StandardWindow,
    pub alpha: Option<&'a AlphaThresholdWindow>,
    #[cfg(feature = "map-scene")]
    pub foliage: Option<(&'a crate::map_foliage_stream::FoliageWindow, &'a crate::map_foliage_stream::FoliageShared)>,
}

impl Fading<'_> {
    fn foliage_fades(&self) -> bool {
        #[cfg(feature = "map-scene")]
        return self.foliage.is_some_and(|(w, _)| w.gpu.has_ghost());
        #[cfg(not(feature = "map-scene"))]
        false
    }

    pub fn fades(&self) -> bool {
        self.standard.has_ghost() || self.alpha.is_some_and(|a| a.has_ghost()) || self.foliage_fades()
    }

    fn groups(&self) -> std::collections::BTreeSet<u32> {
        let mut groups = self.alpha.filter(|a| a.has_ghost()).map(|a| a.ghost_groups()).unwrap_or_default();
        #[cfg(feature = "map-scene")]
        groups.extend(self.foliage.iter().flat_map(|(w, _)| w.gpu.ghost_groups()));
        groups
    }

    fn record(&self, pass: &mut wgpu::RenderPass<'_>, group: u32, layer: bool) -> usize {
        let n = self.alpha.filter(|a| a.has_ghost()).map_or(0, |a| a.record_ghost(pass, group, layer));
        #[cfg(feature = "map-scene")]
        let n = n + self.foliage.map_or(0, |(w, s)| w.gpu.record_ghost(pass, &s.pipeline, group, layer));
        n
    }
}

struct Targets {
    weighted: crate::map_hair_weighted::WeightedTargets,
    depth: crate::depth_copy::PrivateDepth,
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
            let size = wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 };
            let depth = crate::depth_copy::PrivateDepth::new(device, size, "roof-ghost layer depth (private copy of the scene depth)");
            if !self.said {
                self.said = true;
                println!("roof ghost targets {}x{}: weighted RT0/RT1 + layer depth, resolve {source}", extent[0], extent[1]);
            }
            self.targets = Some(Targets { weighted, depth });
        }
        Ok(self.targets.as_ref().unwrap())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, windows: &[(Fading<'_>, &[u32])],
        scene_depth: &wgpu::Texture, hdr: &wgpu::Texture, hdr_view: &wgpu::TextureView) -> Result<usize, String> {
        if !windows.iter().any(|(w, _)| w.fades()) {
            return Ok(0);
        }
        let size = scene_depth.size();
        let t = self.targets(device, queue, [size.width, size.height])?;
        t.depth.fill(encoder, scene_depth, "roof-ghost layer depth: scene depth");
        let mut n = 0;
        {
            let colour = |view, clear| Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store } });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("roof-ghost layer depth + weighted colour (fade rows 0x800000, 0x1000000)"),
                color_attachments: &[colour(&t.weighted.sum_view, wgpu::Color::TRANSPARENT), colour(&t.weighted.reveal_view, wgpu::Color::WHITE)],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth.view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for (w, offs) in windows {
                let groups = w.groups();
                n += if groups.is_empty() {
                    w.standard.record_ghost(&mut pass, offs)
                } else {
                    w.standard.record_ghost_with(&mut pass, offs, groups, |pass, group, layer| w.record(pass, group, layer))
                };
            }
        }
        t.weighted.resolve.encode(encoder, hdr, hdr_view).map_err(|e| format!("{e:?}"))?;
        Ok(n)
    }

    pub fn dither<'a>(queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, windows: impl Iterator<Item = Fading<'a>>, linear: &crate::map_assao::LinearDepthTarget<'_>,
        scene_depth: &wgpu::TextureView) -> usize {
        let live: Vec<_> = windows
            .filter_map(|w| {
                let (camera, range) = (linear.camera_row, linear.range_row);
                let standard = w.standard.stage_ghost_dither(camera, range);
                let alpha = w.alpha.is_some_and(|a| a.stage_ghost_dither(w.standard, camera, range));
                #[cfg(feature = "map-scene")]
                let foliage = w.foliage.is_some_and(|(f, _)| f.gpu.stage_ghost_dither(queue, encoder, camera, range));
                #[cfg(not(feature = "map-scene"))]
                let foliage = false;
                (standard || alpha || foliage).then_some((w, standard, alpha, foliage))
            })
            .collect();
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
        let mut n = 0;
        for (w, standard, alpha, foliage) in live {
            if standard {
                n += w.standard.record_ghost_dither(&mut pass);
            }
            if let Some(a) = w.alpha.filter(|_| alpha) {
                n += a.record_ghost_dither(&mut pass);
            }
            #[cfg(feature = "map-scene")]
            if let Some((f, s)) = w.foliage.filter(|_| foliage) {
                n += f.gpu.record_ghost_dither(&mut pass, &s.pipeline);
            }
            #[cfg(not(feature = "map-scene"))]
            let _ = foliage;
        }
        n
    }
}
