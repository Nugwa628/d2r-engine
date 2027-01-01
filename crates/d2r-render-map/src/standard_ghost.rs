//! Roof fade passes for Standard parts.
//! While the fade is below 1 the part leaves the opaque rows (keys 1, 2, 4, done by `set_hidden`) and draws
//!
//! - row 0x800000, the layer depth: test + write into the layer depth target, no colour;
//! - row 0x1000000, the weighted colour: `ps_models_p` with ALPHA_BLEND = 1 (o0 = (colour * CB2[19].z, CB2[19].z) * w,
//!   o1 = (1, 1, 1, CB2[19].z)), depth EQUAL without write, the weighted blend (RT0 ONE+ONE, RT1 ZERO+SRC_COLOR /
//!   ZERO+INV_SRC_ALPHA), resolved by the original transparent resolve;
//! - row 0x20000000, the ghost depth dither (`vs_models_shadows_v` + `ps_ghost_depth_dither_p`, MIN into the linear
//!   depth of the ASSAO extra list).
//!
//! The layered pass groups consecutive items with the same sort word: per group the layer depth of every item, then
//! the weighted colour of every item ([`StandardWindow::record_ghost`]). After the fade-in the part is opaque
//! again with CB2[21].z (the AO weight) settling from 0 to 1 over 0.4 s: those draws keep the opaque rows with a
//! private root 16 copy.
//!
//! Labelled host choices (never presented as native):
//! - the layer depth row draws the Standard VS (invariant position, the perf prepass precedent) with the weighted
//!   PS and no colour writes instead of `vs_models_shadows_v` + `ps_models_shadows_p` (empty fragment): wgpu cannot
//!   mix a colourless pipeline into the weighted pass, and the depth equals the Standard VS depth bit for bit;
//! - the layer depth target is a private copy of the scene depth (the ghostly precedent), compare as the host
//!   depth convention (reversed: GREATER);
//! - one sort-word group per fading entity (HYPOTHESIS: the sort word of every part of one entity is the same);
//! - the dither only on own-bank windows (the private frame-root copies follow the window's own banks).
use super::*;

/// The fade rows of one Standard pipeline (its layouts, its variant's typed-NULL set).
pub struct GhostRows {
    g1_layout: wgpu::BindGroupLayout,
    g1_bindings: Vec<Reflected>,
    g1_dynamic: usize,
    depth: [wgpu::RenderPipeline; 2],
    weighted: [wgpu::RenderPipeline; 2],
    dither: Option<Dither>,
    samplers: [wgpu::Sampler; 2],
    draw_word: wgpu::Buffer,
    /// The weighted `ps_models_p` request (ALPHA_BLEND = 1 of request 0).
    pub key: u32,
    pub receipt: serde_json::Value,
}

struct Dither {
    layouts: [wgpu::BindGroupLayout; 2],
    vertex: Vec<Reflected>,
    fragment: Vec<Reflected>,
    pipelines: [wgpu::RenderPipeline; 2],
    null_view: wgpu::TextureView,
    zero: wgpu::Buffer,
}

/// CB2[19].z, the instance fade (`FadeRecord::instance_fade`), in a root 16 copy.
pub const FADE_AT: usize = 19 * 16 + 8;
/// CB2[21].z, the AO weight settle (`FadeRecord::ao_weight`), in a root 16 copy.
pub const SETTLE_AT: usize = AO_WEIGHT_AT - 16 * 1536;

/// One root 16 copy with the fade and the settle words.
pub fn ghost_root16(cb: &mut [u8], fade: f32, settle: f32) {
    cb[FADE_AT..FADE_AT + 4].copy_from_slice(&fade.clamp(0.0, 1.0).to_le_bytes());
    cb[SETTLE_AT..SETTLE_AT + 4].copy_from_slice(&settle.clamp(0.0, 1.0).to_le_bytes());
}

/// RAW20 vertex attributes (the Standard vertex layout), optionally only the locations a stage reads.
pub(super) fn raw20_attrs(locations: Option<&[u32]>) -> Vec<wgpu::VertexAttribute> {
    RAW20
        .iter()
        .enumerate()
        .map(|(i, (f, o))| wgpu::VertexAttribute {
            format: match f {
                src::VertexFormat::Snorm16x4 => wgpu::VertexFormat::Snorm16x4,
                src::VertexFormat::Snorm8x4 => wgpu::VertexFormat::Snorm8x4,
                _ => wgpu::VertexFormat::Float16x2,
            },
            offset: *o as u64,
            shader_location: i as u32,
        })
        .filter(|a| locations.is_none_or(|l| l.contains(&a.shader_location)))
        .collect()
}

fn dynamic_count(entries: &[wgpu::BindGroupLayoutEntry]) -> usize {
    entries.iter().filter(|e| matches!(e.ty, wgpu::BindingType::Buffer { has_dynamic_offset: true, .. })).count()
}

impl StandardPipeline {
    /// Builds the fade rows on this pipeline: `weighted` = the weighted program of the same variant
    /// (`standard_translate::weighted_program`), `oit` = the weighted targets (RT0 / RT1),
    /// `dither` = the ghost depth dither pair (`dither_pair`), skipped without FLOAT32_BLENDABLE.
    pub fn install_ghost(&mut self, device: &wgpu::Device, weighted: &StandardProgram, key: u32,
        oit: &[Option<wgpu::ColorTargetState>; 2], dither: Option<&(StandardStage, StandardStage, serde_json::Value)>) -> Result<()> {
        let (vs, vs_entry) = self.ghost_vertex_shader.clone().ok_or_else(|| bad("roof ghost rows need the naga Standard VS (not the Vulkan passthrough route)"))?;
        need(weighted.vertex.bindings == self.vertex_bindings, "weighted vs_models_v binds the Standard VS bindings")?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = |ir: &naga::Module, label| crate::shader_checks::game_module(device, wgpu::ShaderModuleDescriptor {
            label: Some(label), source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(ir.clone())),
        });
        let ps = module(&weighted.fragment.module, "roof-ghost ps_models_p weighted (fade row 0x1000000)");
        let e1: Vec<_> = weighted.fragment.bindings.iter().map(|r| entry(r, wgpu::ShaderStages::FRAGMENT)).collect();
        let g1_dynamic = dynamic_count(&e1);
        let g1_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("roof-ghost weighted group 1"), entries: &e1 });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("roof-ghost weighted layout"),
            bind_group_layouts: &[Some(&self.layouts[0]), Some(&g1_layout)],
            immediate_size: 0,
        });
        let attrs = raw20_attrs(None);
        let silent = oit.clone().map(|t| t.map(|t| wgpu::ColorTargetState { blend: None, write_mask: wgpu::ColorWrites::empty(), ..t }));
        let row = |mirrored: bool, layer: bool| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(match (layer, mirrored) {
                (true, false) => "roof-ghost layer depth (fade row 0x800000)",
                (true, true) => "roof-ghost layer depth (fade row 0x800000, mirrored)",
                (false, false) => "roof-ghost weighted colour (fade row 0x1000000)",
                (false, true) => "roof-ghost weighted colour (fade row 0x1000000, mirrored)",
            }),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &vs,
                entry_point: Some(&vs_entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
            },
            primitive: standard_primitive(mirrored),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::depth_copy::PRIVATE_DEPTH,
                depth_write_enabled: Some(layer),
                depth_compare: Some(if layer { crate::map_terrain::HOST_DEPTH.compare() } else { wgpu::CompareFunction::Equal }),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &ps,
                entry_point: Some(&weighted.fragment.entry),
                compilation_options: Default::default(),
                targets: if layer { &silent } else { oit },
            }),
            multiview_mask: None,
            cache: None,
        });
        let depth = [row(false, true), row(true, true)];
        let weighted_rows = [row(false, false), row(true, false)];
        let mut notes = vec![];
        let dither = match dither {
            Some(_) if !device.features().contains(wgpu::Features::FLOAT32_BLENDABLE) => {
                notes.push("dither row withheld: no FLOAT32_BLENDABLE (MIN into the R32Float linear depth)".to_string());
                None
            }
            None => {
                notes.push("dither row withheld: no dither pair".to_string());
                None
            }
            Some((dv, dp, _)) => {
                let e0: Vec<_> = dv.bindings.iter().map(|r| entry(r, wgpu::ShaderStages::VERTEX)).collect();
                let e1: Vec<_> = dp.bindings.iter().map(|r| entry(r, wgpu::ShaderStages::FRAGMENT)).collect();
                let layouts = [&e0, &e1].map(|e| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("roof-ghost dither group"), entries: e }));
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("roof-ghost dither layout"),
                    bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1])],
                    immediate_size: 0,
                });
                let dvs = module(&dv.module, "roof-ghost vs_models_shadows_v (fade row 0x20000000)");
                let dps = module(&dp.module, "roof-ghost ps_ghost_depth_dither_p (fade row 0x20000000)");
                let attrs = raw20_attrs(Some(dv.locations.as_slice()));
                let min = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Min };
                let targets = [Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::R32Float, blend: Some(wgpu::BlendState { color: min, alpha: min }), write_mask: wgpu::ColorWrites::ALL })];
                let pipe = |mirrored: bool| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(if mirrored { "roof-ghost ghost depth dither (mirrored)" } else { "roof-ghost ghost depth dither" }),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &dvs,
                        entry_point: Some(&dv.entry),
                        compilation_options: Default::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
                    },
                    primitive: standard_primitive(mirrored),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: crate::scene_marks::scene_depth_format(device),
                        depth_write_enabled: Some(false),
                        depth_compare: Some(crate::map_terrain::HOST_DEPTH.compare()),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState { module: &dps, entry_point: Some(&dp.entry), compilation_options: Default::default(), targets: &targets }),
                    multiview_mask: None,
                    cache: None,
                });
                let pipelines = [pipe(false), pipe(true)];
                let null = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("roof-ghost dither null image"),
                    size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                });
                let zero = device.create_buffer(&wgpu::BufferDescriptor { label: Some("roof-ghost dither zero root"), size: 1536, usage: wgpu::BufferUsages::UNIFORM, mapped_at_creation: false });
                // wgpu orders dynamic offsets by binding number.
                let mut vertex = dv.bindings.clone();
                vertex.sort_by_key(|r| r.binding);
                Some(Dither { layouts, vertex, fragment: dp.bindings.clone(), pipelines, null_view: null.create_view(&Default::default()), zero })
            }
        };
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("roof ghost rows validation: {e}")));
        }
        let receipt = serde_json::json!({
            "weighted_key": key,
            "weighted": weighted.receipt,
            "weighted_ps_bindings": weighted.fragment.bindings.iter().map(|r| format!("{}:{:?}", r.binding, r.kind)).collect::<Vec<_>>(),
            "dither": dither.as_ref().map(|d| serde_json::json!({
                "vs_bindings": d.vertex.iter().map(|r| format!("{}:{:?}", r.binding, r.kind)).collect::<Vec<_>>(),
                "ps_bindings": d.fragment.iter().map(|r| format!("{}:{:?}", r.binding, r.kind)).collect::<Vec<_>>(),
            })),
            "notes": notes,
        });
        self.ghost = Some(Arc::new(GhostRows {
            g1_layout,
            g1_bindings: weighted.fragment.bindings.clone(),
            g1_dynamic,
            depth,
            weighted: weighted_rows,
            dither,
            samplers: self.samplers.clone(),
            draw_word: self.draw_word.clone(),
            key,
            receipt,
        }));
        Ok(())
    }
    /// The installed fade rows (None: the stand-in constant-alpha pass remains).
    pub fn ghost(&self) -> Option<&Arc<GhostRows>> {
        self.ghost.as_ref()
    }
}

/// Per draw (slot) state of a window's ghost draws. A draw keeps its slot once it has faded, so walls that start or
/// stop fading later only add their own bind groups.
pub(super) struct GhostState {
    rows: Arc<GhostRows>,
    /// `mesh -> (fade, settle, sort group)` of the draws fading or settling now.
    values: BTreeMap<usize, (f32, f32, u32)>,
    /// Draw indices with a private root 16 copy, in slot order (the order they first faded in).
    slots: Vec<usize>,
    slot_of: BTreeMap<usize, usize>,
    /// Room for every draw of the window that has a group 1 recipe.
    buffer: wgpu::Buffer,
    /// Standard layout group 1 per slot (the opaque rows of a settling draw).
    std_g1: Vec<Arc<wgpu::BindGroup>>,
    /// Weighted layout group 1 per slot.
    w_g1: Vec<wgpu::BindGroup>,
    dither: Option<DitherState>,
}

/// The draws (`(mesh, has a group 1 recipe)`, draw order) that need a slot for `values`. `None`: a fading draw has no
/// recipe, so the fade rows cannot draw it and the window must keep the stand-in.
fn draws_needing_slots(draws: impl Iterator<Item = (usize, bool)>, values: &BTreeMap<usize, (f32, f32, u32)>) -> Option<Vec<usize>> {
    let mut need = vec![];
    for (di, (mesh, recipe)) in draws.enumerate() {
        match values.get(&mesh) {
            Some(_) if recipe => need.push(di),
            Some(v) if v.0 < 1.0 => return None,
            _ => {}
        }
    }
    Some(need)
}

/// Runs of neighbouring active slots as `first..end`, each one buffer write.
fn active_runs(active: impl Iterator<Item = bool>) -> Vec<std::ops::Range<usize>> {
    let mut runs: Vec<std::ops::Range<usize>> = vec![];
    for (k, _) in active.enumerate().filter(|(_, a)| *a) {
        match runs.last_mut() {
            Some(r) if r.end == k => r.end = k + 1,
            _ => runs.push(k..k + 1),
        }
    }
    runs
}

struct DitherState {
    bank: wgpu::Buffer,
    g0: wgpu::BindGroup,
    g1: Vec<wgpu::BindGroup>,
    staged: std::sync::Mutex<Vec<u8>>,
}

/// A group 1 over `bindings` from a draw's owned group 1 entries: binding 2 = the slot's root 16 copy, 0 | 1 | 3 | 10 =
/// `frame` (when given: the private frame-root copies at the bank layout), samplers / images / roots missing from
/// the recipe = the null fallbacks (when given).
#[allow(clippy::too_many_arguments)]
fn group1_from_recipe(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, bindings: &[Reflected], recipe: &[(u32, G1Res)],
    root16: (&wgpu::Buffer, u64), frame: Option<&wgpu::Buffer>, samplers: &[wgpu::Sampler; 2], null: Option<(&wgpu::TextureView, &wgpu::Buffer)>, label: &str) -> Option<wgpu::BindGroup> {
    let mut entries = Vec::with_capacity(bindings.len());
    for r in bindings {
        let found = recipe.iter().find(|(b, _)| *b == r.binding).map(|(_, x)| x);
        let resource = match (r.binding, &r.kind, found) {
            (2, BindingKind::Uniform { .. }, _) => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: root16.0, offset: root16.1, size: wgpu::BufferSize::new(1536) }),
            (b @ (0 | 1 | 3 | 10), BindingKind::Uniform { .. }, _) if frame.is_some() => {
                wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: frame.unwrap(), offset: (14 + b as u64) * 1536, size: wgpu::BufferSize::new(1536) })
            }
            (_, _, Some(G1Res::Buf(buf, offset, size))) => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: buf, offset: *offset, size: *size }),
            (_, _, Some(G1Res::View(v))) => wgpu::BindingResource::TextureView(v),
            (_, _, Some(G1Res::Sampler(s))) => wgpu::BindingResource::Sampler(s),
            (b @ 96..=97, BindingKind::Sampler, None) => wgpu::BindingResource::Sampler(&samplers[(b - 96) as usize]),
            (_, BindingKind::Texture { cube: false }, None) if null.is_some() => wgpu::BindingResource::TextureView(null.unwrap().0),
            (_, BindingKind::Uniform { .. }, None) if null.is_some() => null.unwrap().1.as_entire_binding(),
            _ => return None,
        };
        entries.push(wgpu::BindGroupEntry { binding: r.binding, resource });
    }
    Some(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout, entries: &entries }))
}

impl StandardWindow {
    /// The fade rows are bound on this window's pipeline.
    pub fn ghost_ready(&self) -> bool {
        self.ghost_rows.is_some()
    }
    /// The window's fading (`fade < 1`) and settling (`settle < 1`) draws: `mesh -> (fade, settle, sort group)`.
    /// Returns whether anything changed. Other meshes keep the window's shared root 16 copies.
    pub fn set_ghost(&mut self, values: &BTreeMap<usize, (f32, f32, u32)>) -> bool {
        let Some(rows) = self.ghost_rows.clone() else { return false };
        let own: BTreeMap<usize, (f32, f32, u32)> = self
            .draws
            .iter()
            .filter_map(|d| values.get(&d.mesh).map(|v| (d.mesh, *v)))
            .filter(|(_, (f, s, _))| *f < 1.0 || *s < 1.0)
            .collect();
        if own.is_empty() {
            return self.ghost.as_mut().is_some_and(|g| !std::mem::take(&mut g.values).is_empty());
        }
        if self.ghost.as_ref().is_some_and(|g| g.values == own) {
            return false;
        }
        let Some(need) = draws_needing_slots(self.draws.iter().map(|d| (d.mesh, d.recipe.is_some())), &own) else {
            eprintln!("906 ROOF_GHOST: fading draws without group 1 recipes; this window keeps the stand-in");
            return self.withdraw_ghost();
        };
        let mut g = match self.ghost.take() {
            Some(g) => g,
            None => self.new_ghost(rows),
        };
        for di in need {
            if !g.slot_of.contains_key(&di) && !self.add_ghost_slot(&mut g, di) {
                eprintln!("906 ROOF_GHOST window draw {di}: the weighted PS binds a resource outside the draw's group 1; this window keeps the stand-in");
                return self.withdraw_ghost();
            }
        }
        g.values = own;
        self.ghost = Some(g);
        self.write_ghost();
        true
    }
    /// The window leaves the fade rows for good (the stand-in draws its fades from the next frame on).
    fn withdraw_ghost(&mut self) -> bool {
        self.ghost = None;
        self.ghost_rows = None;
        true
    }
    /// The window's ghost state without any slot.
    fn new_ghost(&self, rows: Arc<GhostRows>) -> GhostState {
        let device = &self.gpu.0;
        let room = self.draws.iter().filter(|d| d.recipe.is_some()).count().max(1);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("roof-ghost root 16 copies (CB2[19].z fade, CB2[21].z settle)"),
            size: (room * 1536) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let dither = rows.dither.as_ref().zip(self.own.as_ref()).and_then(|(d, own)| {
            let bank = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("roof-ghost dither frame roots (CB3[37] camera, CB10[53] range)"),
                size: (self.facts.group_sources.len().max(1) * BANK_BYTES) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut e0 = vec![];
            for r in &d.vertex {
                let resource = match r.binding {
                    0 => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.roots0, offset: 0, size: wgpu::BufferSize::new(1536) }),
                    3 => wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &own.buffer, offset: 3 * 1536, size: wgpu::BufferSize::new(1536) }),
                    127 => rows.draw_word.as_entire_binding(),
                    _ => return None,
                };
                e0.push(wgpu::BindGroupEntry { binding: r.binding, resource });
            }
            let g0 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("roof-ghost dither window"), layout: &d.layouts[0], entries: &e0 });
            Some(DitherState { bank, g0, g1: vec![], staged: Default::default() })
        });
        GhostState { rows, values: BTreeMap::new(), slots: vec![], slot_of: BTreeMap::new(), buffer, std_g1: vec![], w_g1: vec![], dither }
    }
    /// Gives draw `di` (with a recipe) the next slot. False: the weighted PS binds a resource outside its group 1.
    fn add_ghost_slot(&self, g: &mut GhostState, di: usize) -> bool {
        let (device, _, std_layout) = &self.gpu;
        let Some(recipe) = self.draws[di].recipe.as_ref() else { return false };
        let k = g.slots.len();
        let at = (&g.buffer, (k * 1536) as u64);
        let rows = &g.rows;
        let std_bindings: Vec<Reflected> = recipe.iter().map(|(b, r)| Reflected { group: 1, binding: *b, kind: match r {
            G1Res::Buf(..) => BindingKind::Uniform { size: 0 },
            G1Res::View(_) => BindingKind::Texture { cube: false },
            G1Res::Sampler(_) => BindingKind::Sampler,
        } }).collect();
        let s = group1_from_recipe(device, std_layout, &std_bindings, recipe, at, None, &rows.samplers, None, "roof-ghost settling draw (opaque rows)");
        let w = group1_from_recipe(device, &rows.g1_layout, &rows.g1_bindings, recipe, at, None, &rows.samplers, None, "roof-ghost weighted draw");
        let (Some(s), Some(w)) = (s, w) else { return false };
        let dither = g.dither.as_ref().zip(rows.dither.as_ref()).and_then(|(st, d)| {
            group1_from_recipe(device, &d.layouts[1], &d.fragment, recipe, at, Some(&st.bank), &rows.samplers, Some((&d.null_view, &d.zero)), "roof-ghost dither draw")
        });
        match (dither, g.dither.as_mut()) {
            (Some(x), Some(st)) => st.g1.push(x),
            // One draw the dither cannot bind withholds the window's dither row.
            _ => g.dither = None,
        }
        g.std_g1.push(Arc::new(s));
        g.w_g1.push(w);
        g.slots.push(di);
        g.slot_of.insert(di, k);
        true
    }
    /// The ghost copies of the draws in use follow the current per-draw root 16 words (decal bit, light masks).
    pub(super) fn write_ghost(&self) {
        let Some(g) = &self.ghost else { return };
        let per = self.light_masks.as_deref().filter(|_| self.masks_bound);
        for run in active_runs(g.slots.iter().map(|&di| g.values.contains_key(&self.draws[di].mesh))) {
            let mut staged = Vec::with_capacity(run.len() * 1536);
            for &di in &g.slots[run.clone()] {
                let d = &self.draws[di];
                let (fade, settle, _) = g.values[&d.mesh];
                let mut slot = compose_roots16(std::iter::once((self.facts.models[d.model].root16.as_slice(), per.and_then(|p| p[d.model]))), self.decal_bit);
                ghost_root16(&mut slot, fade, settle);
                staged.extend_from_slice(&slot);
            }
            crate::frame_upload::write(&self.gpu.1, &g.buffer, (run.start * 1536) as u64, &staged);
        }
    }
    pub fn root16_row(&self, i: usize) -> Vec<u8> {
        let mask = self.light_masks.as_deref().filter(|_| self.masks_bound).and_then(|p| p[i]);
        compose_roots16(std::iter::once((self.facts.models[i].root16.as_slice(), mask)), self.decal_bit)
    }
    /// Draws in the layered fade pass (`fade < 1`).
    pub fn has_ghost(&self) -> bool {
        self.ghost.as_ref().is_some_and(|g| g.values.values().any(|v| v.0 < 1.0))
    }
    /// Opaque draws with a settling AO weight (`fade == 1`, `settle < 1`): the opaque rows take the direct path.
    pub(super) fn settling(&self) -> bool {
        self.ghost.as_ref().is_some_and(|g| g.values.values().any(|v| v.0 >= 1.0 && v.1 < 1.0))
    }
    /// The group 1 of an opaque draw (a settling draw's private root 16 copy).
    pub(super) fn ghost_g1(&self, di: usize) -> Option<&Arc<wgpu::BindGroup>> {
        let g = self.ghost.as_ref()?;
        let k = *g.slot_of.get(&di)?;
        let v = g.values.get(&self.draws[di].mesh)?;
        (v.0 >= 1.0).then(|| &g.std_g1[k])
    }
    fn ghost_draws(&self) -> Vec<(u32, usize, usize)> {
        let Some(g) = &self.ghost else { return vec![] };
        let mut out: Vec<(u32, usize, usize)> = g
            .slots
            .iter()
            .enumerate()
            .filter_map(|(k, &di)| g.values.get(&self.draws[di].mesh).filter(|v| v.0 < 1.0).map(|v| (v.2, k, di)))
            .collect();
        out.sort_unstable_by_key(|&(group, _, di)| (group, di)); // draw order, whatever order the slots were given in
        out
    }
    /// Fade rows 0x800000 and 0x1000000 in one pass (colour = the weighted targets, depth = the layer depth): per sort
    /// group the layer depth of every item, then the weighted colour of every item.
    pub fn record_ghost(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        offsets: &[u32],
        other_groups: &std::collections::BTreeSet<u32>,
        other: &dyn Fn(&mut wgpu::RenderPass<'_>, u32, bool) -> usize,
    ) -> usize {
        let items = self.ghost_draws();
        let groups: std::collections::BTreeSet<u32> = items.iter().map(|x| x.0).chain(other_groups.iter().copied()).collect();
        let (mut start, mut others) = (0, 0);
        for group in groups {
            let end = start + items[start..].iter().take_while(|x| x.0 == group).count();
            for layer in [true, false] {
                let mut mirrored = None;
                for &(_, k, di) in &items[start..end] {
                    let Some(g) = &self.ghost else { break };
                    let rows = if layer { &g.rows.depth } else { &g.rows.weighted };
                    let d = &self.draws[di];
                    if mirrored != Some(d.mirrored) {
                        mirrored = Some(d.mirrored);
                        pass.set_pipeline(&rows[d.mirrored as usize]);
                    }
                    let o = self.group_offset(d, offsets);
                    pass.set_bind_group(0, &self.group0, &[d.root0_offset, o]);
                    pass.set_bind_group(1, &g.w_g1[k], &vec![o; g.rows.g1_dynamic]);
                    pass.set_vertex_buffer(0, d.vertices.slice(..));
                    pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..d.count, 0, 0..1);
                }
                let n = other(pass, group, layer);
                others += if layer { 0 } else { n };
            }
            start = end;
        }
        items.len() + others
    }
    pub fn stage_ghost_dither(&self, camera_row: &[u8], range_row: [f32; 4]) -> bool {
        let Some(d) = self.ghost.as_ref().and_then(|g| g.dither.as_ref()) else { return false };
        self.has_ghost() && self.write_dither_rows(&d.bank, &mut d.staged.lock().unwrap(), camera_row, range_row)
    }
    pub fn write_dither_banks(&self, bank: &wgpu::Buffer, camera_row: &[u8], range_row: [f32; 4]) -> bool {
        self.write_dither_rows(bank, &mut vec![], camera_row, range_row)
    }
    fn write_dither_rows(&self, bank: &wgpu::Buffer, staged: &mut Vec<u8>, camera_row: &[u8], range_row: [f32; 4]) -> bool {
        let Some(own) = self.own.as_ref().filter(|o| !o.last_roots.is_empty() && o.last_roots.iter().all(Option::is_some)) else {
            return false;
        };
        let total = own.last_roots.len() * BANK_BYTES;
        if staged.len() != total {
            staged.resize(total, 0);
        }
        for (gi, roots) in own.last_roots.iter().enumerate() {
            let roots = roots.as_ref().unwrap();
            let base = gi * BANK_BYTES;
            for (ri, &root_idx) in FRAME_ROOTS.iter().enumerate() {
                let dst = base + root_idx * 1536;
                staged[dst..dst + 1536].copy_from_slice(&roots[ri]);
            }
            let cam = base + 17 * 1536 + 37 * 16;
            let n = camera_row.len().min(1536 - 37 * 16);
            staged[cam..cam + n].copy_from_slice(&camera_row[..n]);
            let range = base + 24 * 1536 + 53 * 16;
            for (j, v) in range_row.iter().enumerate() {
                staged[range + j * 4..range + j * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        crate::frame_upload::write(&self.gpu.1, bank, 0, staged);
        true
    }
    /// Fade row 0x20000000 (colour = the R32Float linear depth, MIN; depth = the scene depth, read only).
    pub fn record_ghost_dither(&self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        let Some(g) = &self.ghost else { return 0 };
        let (Some(d), Some(rows)) = (&g.dither, g.rows.dither.as_ref()) else { return 0 };
        let items = self.ghost_draws();
        let mut mirrored = None;
        for &(_, k, di) in &items {
            let dr = &self.draws[di];
            if mirrored != Some(dr.mirrored) {
                mirrored = Some(dr.mirrored);
                pass.set_pipeline(&rows.pipelines[dr.mirrored as usize]);
            }
            let o = (dr.group * BANK_BYTES) as u32;
            let mut o0: Vec<u32> = vec![];
            for r in &rows.vertex {
                match r.binding {
                    0 => o0.push(dr.root0_offset),
                    3 => o0.push(o),
                    _ => {}
                }
            }
            let n1 = rows.fragment.iter().filter(|r| r.group == 1 && matches!(r.binding, 0 | 1 | 3 | 10) && matches!(r.kind, BindingKind::Uniform { .. })).count();
            pass.set_bind_group(0, &d.g0, &o0);
            pass.set_bind_group(1, &d.g1[k], &vec![o; n1]);
            pass.set_vertex_buffer(0, dr.vertices.slice(..));
            pass.set_index_buffer(dr.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..dr.count, 0, 0..1);
        }
        items.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wall without a recipe must keep the stand-in even when no draw needs a slot; it would be invisible otherwise.
    #[test]
    fn a_fading_wall_without_a_recipe_keeps_the_stand_in() {
        let draws = [(1, true), (2, false), (3, true)];
        let need = |v: &[(usize, f32, f32)]| draws_needing_slots(draws.into_iter(), &v.iter().map(|&(m, f, s)| (m, (f, s, 0))).collect());
        assert_eq!(need(&[(2, 0.5, 1.0)]), None);
        assert_eq!(need(&[(1, 0.5, 1.0), (2, 0.5, 1.0)]), None);
        assert_eq!(need(&[(3, 0.5, 1.0), (1, 1.0, 0.5)]), Some(vec![0, 2]));
        // Settling draws are opaque: without a recipe they keep the window's shared root 16 copy.
        assert_eq!(need(&[(2, 1.0, 0.5)]), Some(vec![]));
    }

    #[test]
    fn neighbouring_active_slots_share_one_write() {
        assert_eq!(active_runs([true, true, false, true, false].into_iter()), vec![0..2, 3..4]);
        assert!(active_runs([false; 3].into_iter()).is_empty());
    }

    #[test]
    fn ghost_words_sit_at_cb2_19z_and_21z() {
        assert_eq!(FADE_AT, 312);
        assert_eq!(SETTLE_AT, 344);
        let mut cb = vec![0u8; 1536];
        ghost_root16(&mut cb, 0.25, 1.5);
        assert_eq!(f32::from_le_bytes(cb[312..316].try_into().unwrap()), 0.25);
        assert_eq!(f32::from_le_bytes(cb[344..348].try_into().unwrap()), 1.0);
    }
}
