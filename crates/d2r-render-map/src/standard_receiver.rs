//! In-place rebind of a front-end stage window's Standard draws through the spot shadow receiver
//! pipeline (child module of `map_standard`, `realm HOOK` there; it reads the window's private fields).
//!
//! SOURCE: the stage spots carry `lightMask 1` (`frontendact2.json`, the create preset's
//! `SpotLightDefinitionComponent`s) and the Standard receivers gate each light by `receiver mask & light mask`;
//! the stage window's models with bit 0 in their mask (the Act I mud path `terrain_act1_path01_01`, material
//! `terrain_act1_mud01`, lightMask 19) receive them in the original. Our casting spots (`shadowCaster`: the
//! character spot02 and the accent directional01_02) live only in the private grid of the spot shadow receiver
//! pipeline (`spot_lights`), so a window bound to the shared Standard pipeline never received them.
//!
//! Here the window keeps its root 0 / root 16 / current-bank buffers (its AlphaThreshold draws share them, parts
//! 2b) and rebuilds only its Standard bind groups, colour bundle and depth bundle against the receiver pipeline:
//! private grid (t36/t37/t40), PS CB6 = the receiver matrices, t71/t72 = the spot array, s3/s6 of the quality-0
//! table. The draws, meshes, materials and banks are the window's own.
//!
//! The receiver's spot texel offsets CB10[48].zw reach this window's frame banks through
//! `crate::spot_shadow::window_bank` (a realm HOOK in the scene's model-window bank writer, report 23).
//! PARTIAL (labelled): the AlphaThreshold draws, the height-map terrain, foliage and grass keep the shared grid.
use super::*;

/// Replace every bundle the draw path can select. Keep spatial membership,
/// bounds and hidden/floor flags. The caller rebuilds split depths with the
/// new pipeline after installing the new draws and group zero.
fn receiver_bundles<B>(
    count: usize,
    chunks: &mut [StandardChunk<B>],
    mut build: impl FnMut(&[usize]) -> (B, Option<B>),
) -> (Option<B>, Option<B>) {
    if chunks.is_empty() {
        let (colour, depth) = build(&(0..count).collect::<Vec<_>>());
        return (Some(colour), depth);
    }
    for chunk in chunks {
        (chunk.bundle, chunk.depth_bundle) = build(&chunk.members);
        chunk.non_floor_depth_bundle = None;
        chunk.floor_depth_bundle = None;
    }
    (None, None)
}

impl StandardWindow {
    /// Rebinds the window's Standard draws through `pipeline` (a shadow receiver program) with `shadows`. Own-bank
    /// windows only. Returns the rebound draw count.
    pub fn rebind_receiver(&mut self, device: &wgpu::Device, pipeline: &StandardPipeline, shadows: StandardShadows<'_>) -> Result<usize> {
        need(pipeline.fragment_bindings.iter().any(|r| r.binding == 71), "receiver program with the shadow arrays")?;
        need(pipeline.decal_arrays.is_none(), "spot receiver has no decal arrays")?;
        need(shadows.quality <= 4, "Standard shadow filter mode")?;
        let own = self.own.as_ref().ok_or_else(|| bad("the receiver rebind needs an own-bank Standard window"))?;
        let roots_buffer = &own.buffer;
        let (input, facts) = (self.input.clone(), self.facts.clone());
        let mut draws = Vec::with_capacity(self.draws.len());
        for (i, m) in facts.models.iter().enumerate() {
            let Some(d) = &input.draws[i] else { continue };
            let bank = &d.bank;
            let ring_root = |r: u32| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: roots_buffer, offset: r as u64 * 1536, size: wgpu::BufferSize::new(1536) });
            let bank_root = |r: u32| wgpu::BindingResource::Buffer(bank.binding(r as u64 * 1536, wgpu::BufferSize::new(1536)));
            let mut e1 = vec![];
            for r in &pipeline.fragment_bindings {
                let resource = match (r.binding, &r.kind) {
                    (0 | 1 | 3 | 10, BindingKind::Uniform { .. }) => ring_root(14 + r.binding),
                    (2, BindingKind::Uniform { .. }) if STANDARD_UNIT_LIGHT => {
                        wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self._roots16, offset: (i * 1536) as u64, size: wgpu::BufferSize::new(1536) })
                    }
                    (6, BindingKind::Uniform { .. }) => shadows.spot_matrices.as_entire_binding(),
                    (2 | 4, BindingKind::Uniform { .. }) => bank_root(14 + r.binding),
                    (36, _) => pipeline.lights[0].as_entire_binding(),
                    (37, _) => pipeline.lights[1].as_entire_binding(),
                    (40, _) => pipeline.lights[2].as_entire_binding(),
                    (96, _) => wgpu::BindingResource::Sampler(&pipeline.samplers[0]),
                    (97, _) => wgpu::BindingResource::Sampler(&pipeline.samplers[1]),
                    (71 | 72, BindingKind::DepthArray) => wgpu::BindingResource::TextureView(if r.binding == 71 { shadows.directional } else { shadows.spots }),
                    (99, BindingKind::Sampler) => wgpu::BindingResource::Sampler(shadows.point_clamp),
                    (102, BindingKind::ComparisonSampler) => wgpu::BindingResource::Sampler(shadows.comparison),
                    (b, BindingKind::Texture { .. }) => {
                        let v = d.images.iter().find(|(s, _)| *s + 32 == b).ok_or_else(|| bad("bound image slot"))?.1;
                        wgpu::BindingResource::TextureView(&input.views[v])
                    }
                    _ => return Err(bad(format!("unbound receiver PS binding {r:?}"))),
                };
                e1.push(wgpu::BindGroupEntry { binding: r.binding, resource });
            }
            let group1 = Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("realm Standard receiver draw"), layout: &pipeline.layouts[1], entries: &e1 }));
            draws.push(DrawGpu { group1, group1_id: draws.len() as u32, vertices: d.vertices.clone(), indices: d.indices.clone(), count: m.index_count, group: m.group, root0_offset: (i * 1536) as u32, mirrored: m.mirrored, mesh: m.mesh, model: i, recipe: None });
        }
        let mut e0 = vec![];
        for r in &pipeline.vertex_bindings {
            let resource = match r.binding {
                0 => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.roots0, offset: 0, size: wgpu::BufferSize::new(1536) }),
                3 => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: roots_buffer, offset: 3 * 1536, size: wgpu::BufferSize::new(1536) }),
                127 => pipeline.draw_word.as_entire_binding(),
                _ => return Err(bad("unbound receiver VS binding")),
            };
            e0.push(wgpu::BindGroupEntry { binding: r.binding, resource });
        }
        let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("realm Standard receiver window"), layout: &pipeline.layouts[0], entries: &e0 });
        // Spatial membership and hidden/floor sets refer to the original draw order.
        need(draws.len() == self.draws.len() && draws.iter().zip(&self.draws).all(|(a, b)| {
            a.model == b.model && a.mesh == b.mesh
        }), "receiver kept the bound draw order")?;
        let (bundle, depth_bundle) = receiver_bundles(draws.len(), &mut self.chunks, |indices| {
            let mut e = standard_bundle_encoder(device, "realm Standard receiver draws (bundle)");
            let mut mirrored = false;
            e.set_pipeline(colour(pipeline, mirrored));
            for &i in indices {
                let d = &draws[i];
                if d.mirrored != mirrored {
                    mirrored = d.mirrored;
                    e.set_pipeline(colour(pipeline, mirrored));
                }
                let o = (d.group * BANK_BYTES) as u32;
                e.set_bind_group(0, &group0, &[d.root0_offset, o]);
                e.set_bind_group(1, d.group1.as_ref(), &[o; 4]);
                e.set_vertex_buffer(0, d.vertices.slice(..));
                e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                e.draw_indexed(0..d.count, 0, 0..1);
            }
            let colour = e.finish(&wgpu::RenderBundleDescriptor { label: Some("realm Standard receiver draws (bundle)") });
            let depth = pipeline.prez.as_ref().map(|p| build_depth_bundle(device, &p.depth, &group0, &draws, indices));
            (colour, depth)
        });
        let n = draws.len();
        self.draws = draws;
        self.group0 = group0;
        self.bundle = bundle;
        self.depth_bundle = depth_bundle;
        self.pipeline = colour(pipeline, false).clone();
        self.pipeline_mirrored = colour(pipeline, true).clone();
        self.depth = pipeline.prez.as_ref().map(|p| p.depth.clone());
        self.inst = None;
        self.bundle_calls = n;
        self.chunk_calls = self.chunks.iter().map(|c| c.draws).collect();
        self.rebuild_floor_depth();
        self.transparent_pipeline = pipeline.transparent.clone();
        self.highlight_pipeline = pipeline.highlight.clone();
        self.gpu.2 = pipeline.layouts[1].clone();
        self.composer = None;
        self.shadow_quality = Some(shadows.quality);
        self.receives_decals = false;
        if self.decal_bit {
            let queue = self.gpu.1.clone();
            self.set_decal_bit(&queue, false);
        }
        // The receiver draws own no group 1 recipes: this window keeps the stand-in fade.
        self.ghost_rows = None;
        self.ghost = None;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receiver_refreshes_every_chunk_and_invalidates_old_floor_bundles() {
        let chunk = |members: Vec<usize>| StandardChunk {
            bounds: [[0.; 3]; 2],
            draws: members.len(),
            members,
            has_hidden: true,
            has_floor: true,
            bundle: 0,
            depth_bundle: Some(0),
            non_floor_depth_bundle: Some(0),
            floor_depth_bundle: Some(0),
            non_floor_draws: 1,
            floor_draws: 1,
        };
        let mut chunks = [chunk(vec![3, 0]), chunk(vec![1, 2])];
        let whole = receiver_bundles(4, &mut chunks, |members| match members {
            [3, 0] => (1, Some(11)),
            [1, 2] => (2, Some(12)),
            _ => panic!("changed spatial partition"),
        });
        assert_eq!(whole, (None, None));
        for (i, c) in chunks.iter().enumerate() {
            assert_eq!(c.bundle, i + 1);
            assert_eq!(c.depth_bundle, Some(i + 11));
            assert!(c.non_floor_depth_bundle.is_none() && c.floor_depth_bundle.is_none());
            assert!(c.has_hidden && c.has_floor);
            assert_eq!((c.non_floor_draws, c.floor_draws), (1, 1));
        }
    }

    #[test]
    fn receiver_without_chunks_replaces_the_whole_bundle_with_or_without_depth() {
        for depth in [None, Some(2)] {
            let whole = receiver_bundles(3, &mut [], |members| {
                assert_eq!(members, [0, 1, 2]);
                (1, depth)
            });
            assert_eq!(whole, (Some(1), depth));
        }
    }
}
