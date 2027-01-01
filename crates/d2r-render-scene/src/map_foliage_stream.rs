//! Streamed-traversal glue for the original Foliage23 domain (880 modules).
//!
//! The Foliage23 candidate, caller contracts, bank worker, pipeline, window
//! binding, OIT pass and original resolve are owned by `map_foliage` and
//! `map_foliage_gpu` (880); precise stage modules by `precise_stage` (882).
//! This module adapts them to the 878 traversal host, following the 880 scene
//! recipe: the original pair is prepared from the first prepared window's
//! candidate (off the frame thread) and later windows must reproduce the same
//! payload identities; each bound window gets its window binding and bank
//! worker; per frame one OIT pass records every drawn window, then one
//! original resolve composites into HDR.
//!
//! Boundaries (unresolved, labelled): foliage frame roots come from the
//! retained Bank45 setter rows (the 886 environment hook feeds terrain and
//! Standard banks; the environment crossfade is not applied to foliage yet).
//! Current roots come from the grouped producer below instead of the 880
//! per-draw bank worker (same canonical setter, same FrameBanks layout, audited).
use crate::map_draw::{OriginalPrograms, SourceRecipe};
use crate::map_foliage::{self as f, Candidate, OriginalStages, ResolveStages, SetterRows};
use crate::map_foliage_gpu as g;
use crate::precise_stage::{self as ps, PreciseOwner};
use crate::standard_rock_component::AuthoredFrame;
use crate::{Error, Result};
use d2r_map::renderer_prep::RendererPrepared;
use d2r_shader_iridia as shader;
use std::path::Path;
use std::sync::Arc;

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map foliage: {}", s.to_string()))
}
pub const QUERIES: u32 = 4;
/// Foliage receives the player unit light (894c): every placed foliage model component has
/// original lightMask 19, and the Foliage23 profile
/// admits outdoor unit records (`seal_unit_lights`). The grid is the shared per-frame
/// `map_lights` grid the terrain and Standard passes read.
pub const FOLIAGE_UNIT_LIGHT: bool = true;
/// The shared one-cell grid layout with only the player unit light (no point light): what the
/// host's `map_lights` pack yields for the streamed windows. Record words other than the slot
/// word are per-frame values (written by the host each frame).
pub fn unit_light_grid() -> Result<f::HostGridBytes> {
    let identity = std::array::from_fn(|i| if i % 5 == 0 { 1. } else { 0. });
    let g = crate::map_lights::pack(&[], Some(&crate::map_lights::player_unit_light([0.; 3])), &identity)?;
    Ok(f::HostGridBytes { count: g.count, indices: g.grid, records: g.data, padded_empty_records: false })
}

/// CPU facts of one window's Foliage23 domain.
pub struct FoliageFacts {
    pub candidate: Arc<Candidate>,
    pub grid: f::HostGridBytes,
    pub draws: usize,
    pub check_ms: f64,
    /// Grouped roots admitted on the facts worker (878c), taken by the bind.
    admitted: std::sync::Mutex<Option<GroupedRoots>>,
}
impl FoliageFacts {
    /// Runs [`GroupedRoots::admit`] (2 full setter runs per draw) off the frame thread.
    pub fn preadmit(&self, rows: &SetterRows, frames: [&AuthoredFrame; 2]) -> Result<f64> {
        let t0 = std::time::Instant::now();
        let r = GroupedRoots::admit(&self.candidate, rows, frames)?;
        *self.admitted.lock().map_err(|_| bad("admitted poisoned"))? = Some(r);
        Ok(t0.elapsed().as_secs_f64() * 1e3)
    }
}
pub fn foliage_facts(root: &Path, source: &RendererPrepared, programs: &Arc<OriginalPrograms>) -> Result<FoliageFacts> {
    let t0 = std::time::Instant::now();
    let recipe = SourceRecipe::build(source.clone(), programs.clone()).map_err(bad)?;
    let stages = OriginalStages::from_programs(root, programs).map_err(bad)?;
    let candidate = Candidate::from_recipe(&recipe, stages).map_err(bad)?;
    let grid = if FOLIAGE_UNIT_LIGHT { unit_light_grid()? } else { candidate.grid().host_bytes().map_err(bad)? };
    Ok(FoliageFacts { draws: candidate.draws().len(), candidate, grid, check_ms: t0.elapsed().as_secs_f64() * 1e3, admitted: Default::default() })
}

/// The prepared original pair and its effective contracts (CPU only).
pub struct FoliagePair {
    vs_stage: ps::StagePayload,
    fs_stage: ps::StagePayload,
    vs_contract: shader::resource_contract::CallerContract,
    effective_ps: shader::resource_contract::CallerContract,
    vs_inputs: Vec<u32>,
    draw: Option<(u32, u32, u32, u32)>,
    pub sampled_textures: u32,
    pub vertex_payload: String,
    pub fragment_payload: String,
    pub receipt: serde_json::Value,
    /// Sealed light-grid layout: t4 count, t5 row, t8 bytes.
    light: ([u8; 4], Vec<u8>, usize),
    /// foliage20 1124: true for the stride-20 pair (VS key 0 over raw20 rows).
    pub foliage20: bool,
}
impl FoliagePair {
    /// Sealed light-grid layout (t4 count, t5 row, t8 bytes) of this pair.
    pub fn light(&self) -> &([u8; 4], Vec<u8>, usize) {
        &self.light
    }
}
/// The raw24 pair (VS key 1) of a window, from its first draw. A window whose
/// first Foliage draw is stride-20 has no raw24 draw: use [`prepare_pair_of`].
pub fn prepare_pair(facts: &FoliageFacts, route: &str) -> Result<FoliagePair> {
    prepare_pair_of(facts, route, false)?.ok_or_else(|| bad("window has no raw24 Foliage draw (stride-20 only)"))
}
/// foliage20 1124: the pair of one mesh kind, prepared from that kind's first draw
/// (raw24: draw 0; raw20: `Candidate::foliage20_first`). None when the window has no
/// draw of that kind. Both pairs share the PS and the sealed light layout.
pub fn prepare_pair_of(facts: &FoliageFacts, route: &str, foliage20: bool) -> Result<Option<FoliagePair>> {
    let first = match (foliage20, facts.candidate.foliage20_first()) {
        (false, Some(0)) => return Ok(None),
        (false, _) if facts.candidate.draws().is_empty() => return Ok(None),
        (false, _) => 0,
        (true, Some(f)) => f,
        (true, None) => return Ok(None),
    };
    prepare_pair_at(facts, route, first).map(Some)
}
/// Same procedure as the 880 scene (`foliage-scene`): 883 linked pair,
/// effective PS contract over the module's declared bindings.
fn prepare_pair_at(facts: &FoliageFacts, route: &str, first: usize) -> Result<FoliagePair> {
    use shader::resource_contract::{CallerContract, ResourceContractKind as K};
    let t0 = std::time::Instant::now();
    let foliage20 = facts.candidate.draws()[first].foliage20;
    let attempt = facts.candidate.prepare_pair(first, &facts.grid, route).map_err(bad)?;
    let pair = attempt.prepared.map_err(|e| bad(format!("Foliage23 pair: {e}")))?;
    let vs_contract = pair.vertex.resource_contract().map_err(bad)?;
    let ps_projected = pair.fragment.resource_contract().map_err(bad)?;
    let draw = pair.vertex.draw_transport().map_err(bad)?.map(|d| (d.group, d.binding, d.uniform_bytes, d.first_instance_offset));
    let vs_words: Arc<[u32]> = match pair.vertex.payload() {
        shader::shader_payload::ShaderPayload::ControlledSpirv { words, .. } => words.clone(),
        other => return Err(bad(format!("Foliage VS payload kind {}", other.kind()))),
    };
    let ps_module = pair.fragment.payload().module().map_err(bad)?;
    let module_bindings = ps::bindings_from_module(&ps_module).map_err(bad)?;
    let declared: std::collections::BTreeSet<(u32, u32)> = module_bindings.iter().map(|b| (b.group, b.binding)).collect();
    let unread: std::collections::BTreeSet<(u32, u32)> =
        ps_projected.resources.iter().filter(|r| matches!(r.resource, K::UnreadDeclaration { .. })).map(|r| (r.group, r.binding)).collect();
    let effective_ps = CallerContract {
        revision: ps_projected.revision.clone(),
        resources: attempt
            .pixel_contract
            .contract
            .resources
            .iter()
            .filter(|r| declared.contains(&(r.group, r.binding)))
            .map(|r| {
                let mut r = r.clone();
                if let K::Sampler { comparison } = &mut r.resource {
                    if unread.contains(&(r.group, r.binding)) {
                        if let Some(ps::BindingKind::Sampler { comparison: c }) = module_bindings.iter().find(|m| (m.group, m.binding) == (r.group, r.binding)).map(|m| m.kind) {
                            *comparison = c;
                        }
                    }
                }
                r
            })
            .collect(),
    };
    let ps_bindings = ps::ReceiptBinding::from_contract(&effective_ps).map_err(bad)?;
    for m in &module_bindings {
        match ps_bindings.iter().find(|b| (b.group, b.binding) == (m.group, m.binding)) {
            Some(b) if b.kind == m.kind => {}
            _ => return Err(bad(format!("PS module/contract binding ({},{}) differs", m.group, m.binding))),
        }
    }
    let vs_inputs = ps::SpirvInterface::scan(&vs_words).map_err(bad)?.inputs.iter().map(|v| v.location).collect();
    let sampled_textures = effective_ps.resources.iter().filter(|r| matches!(r.resource, K::Texture { .. })).count() as u32;
    let (vertex_payload, fragment_payload) = (pair.vertex.identity().payload_sha256.clone(), pair.fragment.identity().payload_sha256.clone());
    let receipt = serde_json::json!({"profile":f::FOLIAGE_PROFILE,"route":route,"vertex_payload":vertex_payload,"fragment_payload":fragment_payload,
        "linked_varyings":pair.linkage.consumed.len(),"sampled_textures":sampled_textures,"prepare_s":t0.elapsed().as_secs_f64(),
        "foliage20":foliage20,"vertex_dxbc_sha256":if foliage20 { f::VS20_SHA } else { f::VS_SHA },"first_draw":first});
    Ok(FoliagePair {
        vs_stage: ps::StagePayload::from_shader_payload(pair.vertex.payload()).map_err(bad)?,
        fs_stage: ps::StagePayload::from_shader_payload(pair.fragment.payload()).map_err(bad)?,
        vs_contract,
        effective_ps,
        vs_inputs,
        draw,
        sampled_textures,
        vertex_payload,
        fragment_payload,
        receipt,
        light: sealed_light(&facts.grid),
        foliage20,
    })
}

/// The sealed light-grid layout (t4 count, t5 row, t8 bytes) a pair keeps: the window's
/// facts grid. foliage20 1124: one function for both pairs (same PS, same light layout).
pub(crate) fn sealed_light(grid: &f::HostGridBytes) -> ([u8; 4], Vec<u8>, usize) {
    (grid.count, grid.indices.clone(), grid.records.len())
}
/// See [`FoliageShared::check_light_grid`].
pub(crate) fn check_light_layout(light: &([u8; 4], Vec<u8>, usize), count: &[u8; 4], grid: &[u8], data: &[u8]) -> Result<()> {
    // The point count (t4 bits 6..15), the t5 offsets and the t8 length follow the frame's
    // map_lights pack (point records are 48 B with no cube read); the unit bit/lanes and the sealed
    // minimum t8 length stay, and every unit record keeps its nonzero shadow-slot word below.
    let (c, _t5, n) = light;
    let points_mask = 1023u32 << 6 | 255 << 16; // Spot lanes follow the pack too (front-end stages only)
    let (want, got) = (u32::from_le_bytes(*c), u32::from_le_bytes(*count));
    if want & !points_mask != got & !points_mask || grid.len() != 1024 || data.len() < *n || data.len() as u64 > crate::map_lights::T8_BYTES {
        return Err(bad("frame light grid left the sealed Foliage23 layout"));
    }
    let points = (got >> 6) & 1023;
    for i in 0..got >> 24 {
        let at = 4 * (points + ((got >> 16) & 255) + i) as usize; // The unit follows the spots
        let base = u32::from_le_bytes(grid[at..at + 4].try_into().unwrap()) as usize;
        let w = (base + 2) * 16 + 12;
        if data.get(w..w + 4).is_none_or(|s| u32::from_le_bytes(s.try_into().unwrap()) & 0x7f80_0000 == 0) {
            return Err(bad("frame unit light record would read the NULL t33 cube"));
        }
    }
    Ok(())
}
/// Device-wide foliage state: modules, pipeline, zero resources, samplers,
/// original resolve, OIT targets and the resolve base copy.
pub struct FoliageShared {
    pub pipeline: g::FoliagePipeline,
    pub zero: g::ZeroResources,
    pub samplers: g::HostSamplers,
    resolver: g::ResolveGpu,
    /// OIT targets, resolve base and resolve group behind a lock (a live DLSS SR switch makes
    /// them again at the new render size, [`Self::resize`]).
    oit: std::sync::Mutex<FoliageOit>,
    pub rows: Arc<SetterRows>,
    pub vertex_payload: String,
    pub fragment_payload: String,
    pub receipt: serde_json::Value,
    light: ([u8; 4], Vec<u8>, usize),
    /// foliage20 1124: receipt of the attached pair of the other mesh kind.
    other_receipt: std::sync::OnceLock<serde_json::Value>,
}
impl FoliageShared {
    /// foliage20 1124: attaches the pipeline of the other mesh kind from a window's pair of
    /// that kind (`prepare_pair_of`), through `&self` (the state is shared before every kind
    /// has arrived). The sealed light layout must equal this state's, so the shared t4/t5/t8
    /// contract and the per-frame check cover both; the projected PS contract must be equal
    /// (`FoliagePipeline::attach_other`).
    pub fn attach_other(&self, owner: &PreciseOwner, device: &wgpu::Device, pair: &FoliagePair) -> Result<()> {
        self.attach_with(pair, || Self::pipeline_of(owner, device, pair, pair.foliage20))
    }
    /// [`Self::attach_other`] with the other kind's pipeline created beforehand
    /// by [`Self::pipeline_of`] from the same pair (on its pair thread).
    pub fn attach_built(&self, pair: &FoliagePair, pipeline: g::FoliagePipeline) -> Result<()> {
        self.attach_with(pair, || Ok(pipeline))
    }
    fn attach_with(&self, pair: &FoliagePair, pipeline: impl FnOnce() -> Result<g::FoliagePipeline>) -> Result<()> { // Attach_other split
        if pair.foliage20 == self.pipeline.foliage20() {
            return Err(bad("foliage20: the pair is of this state's own mesh kind"));
        }
        if pair.light != self.light {
            return Err(bad("foliage20: the other kind's sealed light layout differs"));
        }
        self.pipeline.attach_other(pipeline()?).map_err(bad)?;
        let _ = self.other_receipt.set(serde_json::json!({"pair":pair.receipt,"vertex_payload":pair.vertex_payload,"fragment_payload":pair.fragment_payload}));
        Ok(())
    }
    /// True when draws of this mesh kind have a pipeline.
    pub fn has_kind(&self, foliage20: bool) -> bool {
        self.pipeline.has_kind(foliage20)
    }
    /// True when every draw kind of the window has a pipeline (bind only then).
    pub fn ready_for(&self, facts: &FoliageFacts) -> bool {
        facts.candidate.draws().iter().all(|d| self.has_kind(d.foliage20))
    }
    /// Receipt of the other kind's pair (None until attached).
    pub fn other_receipt(&self) -> Option<&serde_json::Value> {
        self.other_receipt.get()
    }
    pub(crate) fn pipeline_of(owner: &PreciseOwner, device: &wgpu::Device, pair: &FoliagePair, foliage20: bool) -> Result<g::FoliagePipeline> { // Pub(crate) for foliage_pipes
        let label = if foliage20 { "foliage20 1124" } else { "foliage" };
        let vs = pair.vs_stage.for_depth_pair(owner, true).map_err(bad)?;
        let mods = crate::dynoff::create_pair(owner, &vs, &pair.fs_stage, (&pair.vs_contract, &pair.effective_ps), label).map_err(bad)?;
        let objects = mods.layout.create(device, label);
        crate::dynoff::register(mods.layout.dynamic(), &objects.bind_group_layouts);
        let modules = g::StageModules {
            vertex: mods.vertex.module.clone(),
            vertex_entry: mods.vertex.entry.clone(),
            fragment: mods.fragment.module.clone(),
            fragment_entry: mods.fragment.entry.clone(),
            vertex_locations: pair.vs_inputs.iter().map(|l| (*l, *l)).collect(),
            draw: pair.draw,
        };
        g::FoliagePipeline::new_kind(device, &modules, g::LayoutParts { bind_group_layouts: objects.bind_group_layouts, pipeline_layout: objects.pipeline_layout }, &pair.vs_contract, &pair.effective_ps, foliage20).map_err(bad)
    }
    /// The frame's shared light grid must keep the sealed layout: same t4 count and t5 row,
    /// same t8 extent, and (unit lights) each unit record's nonzero shadow-slot word.
    pub fn check_light_grid(&self, count: &[u8; 4], grid: &[u8], data: &[u8]) -> Result<()> {
        check_light_layout(&self.light, count, grid, data)
    }
    pub fn new(owner: &PreciseOwner, device: &wgpu::Device, queue: &wgpu::Queue, root: &Path, pair: &FoliagePair, route: &str, extent: [u32; 2]) -> Result<Self> {
        Self::new_with_rows(owner, device, queue, root, pair, route, extent, Arc::new(SetterRows::load(root).map_err(bad)?))
    }
    /// `new` with caller-supplied admission rows (map-viewer: the environment's
    /// produced rows instead of the captured setter-row files).
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_rows(owner: &PreciseOwner, device: &wgpu::Device, queue: &wgpu::Queue, root: &Path, pair: &FoliagePair, route: &str, extent: [u32; 2], rows: Arc<SetterRows>) -> Result<Self> {
        let t0 = std::time::Instant::now();
        let label = if pair.foliage20 { "foliage20 1124" } else { "foliage" };
        let vs = pair.vs_stage.for_depth_pair(owner, true).map_err(bad)?;
        let mods = crate::dynoff::create_pair(owner, &vs, &pair.fs_stage, (&pair.vs_contract, &pair.effective_ps), label).map_err(bad)?;
        let objects = mods.layout.create(device, "foliage");
        crate::dynoff::register(mods.layout.dynamic(), &objects.bind_group_layouts);
        let modules = g::StageModules {
            vertex: mods.vertex.module.clone(),
            vertex_entry: mods.vertex.entry.clone(),
            fragment: mods.fragment.module.clone(),
            fragment_entry: mods.fragment.entry.clone(),
            vertex_locations: pair.vs_inputs.iter().map(|l| (*l, *l)).collect(),
            draw: pair.draw,
        };
        // foliage20 1124: the state's own kind is the first pair's; the other attaches later.
        let pipeline = g::FoliagePipeline::new_kind(device, &modules, g::LayoutParts { bind_group_layouts: objects.bind_group_layouts, pipeline_layout: objects.pipeline_layout }, &pair.vs_contract, &pair.effective_ps, pair.foliage20).map_err(bad)?;
        let zero = g::ZeroResources::new(device, queue);
        // 922: non-comparison registers s0..s5 from the original global sampler table (s0 WRAP[q],
        // s1 CLAMP[q] at the original Texture Anisotropy quality; s2..s5 fixed) instead of the
        // source host's diagnostic trilinear samplers; comparison s6/s7 unchanged (NULL users).
        let table = crate::map_environment::original_sampler_table(root).map_err(bad)?;
        let overrides = (0..6u32).map(|r| Ok((r, crate::map_environment::wgpu_sampler(&table[r as usize]).map_err(bad)?))).collect::<Result<Vec<_>>>()?;
        let samplers = g::HostSamplers::with_overrides(device, &overrides).map_err(bad)?;
        let resolve = ResolveStages::load(root).map_err(bad)?.prepare(route).map_err(bad)?;
        let resolver = g::ResolveGpu::new(device, &resolve).map_err(bad)?;
        let oit = std::sync::Mutex::new(FoliageOit::new(device, &resolver, &zero, extent)?);
        let plan = |m: &ps::PreciseStageModule| m.summary();
        let receipt = serde_json::json!({"pair":pair.receipt,"modules":{"vertex":plan(&mods.vertex),"fragment":plan(&mods.fragment)},"create_ms":t0.elapsed().as_secs_f64()*1e3,
            "boundaries":["foliage frame roots from retained Bank45 setter rows (env day bank equal byte-for-byte)","grouped canonical setter per source-root group + admitted root 0, 4 draws audited per frame (replaces the per-draw bank worker)"]});
        Ok(Self {
            pipeline,
            zero,
            samplers,
            resolver,
            oit,
            rows,
            vertex_payload: pair.vertex_payload.clone(),
            fragment_payload: pair.fragment_payload.clone(),
            receipt,
            light: pair.light.clone(),
            other_receipt: Default::default(),
        })
    }
    /// One OIT pass over every drawn window, then the original resolve into HDR.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder, windows: &[&FoliageWindow], hdr: &wgpu::Texture, hdr_v: &wgpu::TextureView, depth_v: &wgpu::TextureView, ts: Option<(&wgpu::QuerySet, u32)>) -> Result<usize> {
        self.encode_with(encoder, windows, hdr, hdr_v, depth_v, ts, &mut |_| Ok(0))
    }
    /// grass_clutter: [`Self::encode`] with `extra` draws recorded into the same OIT pass after the
    /// windows' draws (same targets, same weighted blend, same resolve).
    #[allow(clippy::too_many_arguments)]
    pub fn encode_with(&self, encoder: &mut wgpu::CommandEncoder, windows: &[&FoliageWindow], hdr: &wgpu::Texture, hdr_v: &wgpu::TextureView, depth_v: &wgpu::TextureView, ts: Option<(&wgpu::QuerySet, u32)>, extra: &mut dyn FnMut(&mut wgpu::RenderPass<'_>) -> Result<usize>) -> Result<usize> {
        let oit = self.oit.lock().unwrap_or_else(|e| e.into_inner());
        self.encode_to(&oit, encoder, windows, hdr, hdr_v, depth_v, ts, extra, true)
    }
    /// Draw into an independent preview extent using the same original passes and bindings.
    pub fn encode_preview(&self, targets: &PreparedFoliageResize, encoder: &mut wgpu::CommandEncoder, windows: &[&FoliageWindow], hdr: &wgpu::Texture, hdr_v: &wgpu::TextureView, depth_v: &wgpu::TextureView) -> Result<usize> {
        self.encode_to(&targets.0, encoder, windows, hdr, hdr_v, depth_v, None, &mut |_| Ok(0), false)
    }
    #[allow(clippy::too_many_arguments)]
    fn encode_to(&self, oit: &FoliageOit, encoder: &mut wgpu::CommandEncoder, windows: &[&FoliageWindow], hdr: &wgpu::Texture, hdr_v: &wgpu::TextureView, depth_v: &wgpu::TextureView, ts: Option<(&wgpu::QuerySet, u32)>, extra: &mut dyn FnMut(&mut wgpu::RenderPass<'_>) -> Result<usize>, scene: bool) -> Result<usize> {
        let mut recorded = 0;
        let joined = if scene { crate::weighted_frame::join(encoder, &oit.acc_v, &oit.rev_v, hdr) } else { None };
        {
            let tsw = ts.map(|(q, b)| wgpu::RenderPassTimestampWrites { query_set: q, beginning_of_pass_write_index: Some(b), end_of_pass_write_index: Some(b + 1) });
            let loads = joined.unwrap_or([wgpu::LoadOp::Clear(g::ACCUMULATION_CLEAR), wgpu::LoadOp::Clear(g::REVEALAGE_CLEAR)]);
            let mut pass = g::begin_oit_pass_with_loads(encoder, &oit.acc_v, &oit.rev_v, depth_v, tsw, loads);
            for w in windows {
                recorded += w.gpu.record_solid(&mut pass, &self.pipeline, scene).map_err(bad)?;
            }
            recorded += extra(&mut pass)?;
        }
        if joined.is_some() {
            crate::weighted_frame::drawn(recorded);
            return Ok(recorded);
        }
        if recorded == 0 {
            return Ok(0);
        }
        let tsw = ts.map(|(q, b)| wgpu::RenderPassTimestampWrites { query_set: q, beginning_of_pass_write_index: Some(b + 2), end_of_pass_write_index: Some(b + 3) });
        // `hdr` is an HDR pair target: the resolve reads it (t42) and writes the other
        // target in full, then flips (the grunge / particle pattern); no copy into the resolve base.
        if let (Some((groups, generation)), Some(i)) = (oit.pair.as_ref().filter(|_| foliage_pair()), crate::hdr_pair::index_of(hdr))
            && *generation == crate::hdr_pair::generation()
            && [hdr.width(), hdr.height()] == [oit.base.width(), oit.base.height()]
            && let Some((_, dst)) = crate::hdr_pair::get(i ^ 1)
        {
            self.resolver.encode_pass(encoder, &dst, &groups[i], tsw);
            crate::hdr_pair::flip();
            return Ok(recorded);
        }
        self.resolver.encode(encoder, hdr, hdr_v, &oit.base, &oit.resolve_group, tsw);
        Ok(recorded)
    }
    /// The OIT targets, resolve base and group at a new render extent.
    pub fn resize(&self, device: &wgpu::Device, extent: [u32; 2]) -> Result<()> {
        let prepared = self.prepare_resize(device, extent)?;
        self.commit_resize(prepared);
        Ok(())
    }

    /// Stage the foliage OIT targets and resolve group for the new render extent.
    /// The caller checks its device error scopes before committing the token.
    pub fn prepare_resize(&self, device: &wgpu::Device, extent: [u32; 2]) -> Result<PreparedFoliageResize> {
        FoliageOit::new(device, &self.resolver, &self.zero, extent).map(PreparedFoliageResize)
    }

    /// Install a candidate prepared by this shared state at the scene resize boundary.
    pub fn commit_resize(&self, prepared: PreparedFoliageResize) {
        *self.oit.lock().unwrap_or_else(|e| e.into_inner()) = prepared.0;
    }
}

/// An unpublished foliage resize candidate. Dropping it leaves the active OIT targets in place.
pub struct PreparedFoliageResize(FoliageOit);

/// The extent-bound part of [`FoliageShared`] (one constructor for the start and a live
/// resize).
struct FoliageOit {
    resolve_group: wgpu::BindGroup,
    /// The resolve group with t42 = each HDR pair target, and the pair generation.
    pair: Option<([wgpu::BindGroup; 2], u64)>,
    base: wgpu::Texture,
    acc_v: wgpu::TextureView,
    rev_v: wgpu::TextureView,
    _targets: [wgpu::Texture; 2],
}
impl FoliageOit {
    fn new(device: &wgpu::Device, resolver: &g::ResolveGpu, zero: &g::ZeroResources, extent: [u32; 2]) -> Result<Self> {
        let tex = |label, usage, class: crate::rt_pool::Class| {
            crate::rt_pool::texture(device, &wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: class.format(), // The resolve base (HdrCopy) in the scene colour format, OIT Rgba16Float
                usage,
                texture_binding_view_dimension: None,
                view_formats: &[],
            }, class)
        };
        let rt = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let (acc, rev) = (tex("878 foliage OIT accumulation", rt, crate::rt_pool::Class::OitSum), tex("878 foliage OIT revealage", rt, crate::rt_pool::Class::OitReveal));
        let base = tex("878 foliage resolve base", wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, crate::rt_pool::Class::HdrCopy);
        let (acc_v, rev_v, base_v) = (acc.create_view(&Default::default()), rev.create_view(&Default::default()), base.create_view(&Default::default()));
        let resolve_group = resolver.bind(device, &base_v, &acc_v, &rev_v, zero).map_err(bad)?;
        // Built over the registered pair; another generation uses the copy path.
        let pair = match crate::hdr_pair::views_gen() {
            Some((pv, generation)) => Some(([resolver.bind(device, &pv[0], &acc_v, &rev_v, zero).map_err(bad)?, resolver.bind(device, &pv[1], &acc_v, &rev_v, zero).map_err(bad)?], generation)),
            None => None,
        };
        Ok(Self { resolve_group, pair, base, acc_v, rev_v, _targets: [acc, rev] })
    }
}

/// The foliage resolve reads the current HDR pair target and writes the other one (as
/// the grunge, particle and PPR resolves do, hdr_pair), so the full-screen copy of the scene colour into the
/// resolve base goes away. The resolve writes every pixel (full-screen quad, blend None), so the image is the same.
/// On unless `D2R_FOLIAGE_PAIR=0`; the in-run A/B name `fpair` turns it off ([`set_ab`]).
pub fn foliage_pair() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_FOLIAGE_PAIR").map_or(true, |v| v.trim() != "0")) && !AB_PAIR.load(std::sync::atomic::Ordering::Relaxed)
}
static AB_PAIR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The in-run A/B off block of `fpair` (timing only).
pub fn set_ab(off: bool) {
    AB_PAIR.store(off, std::sync::atomic::Ordering::Relaxed);
}

/// Grouped current-root producer (878b): the canonical setter writes roots
/// 3/10/14/15/17/24 from frame values only, so draws whose source roots are
/// equal share one setter result per frame; root 0 (world/normal rows) does
/// not change under camera translation. Both facts are checked per draw when
/// the window is admitted (two camera translations, full canonical setter);
/// four draws are re-audited against a full setter run every frame. Output is
/// the exact 880 `FrameBanks` layout (draw-major, `SETTER_ROOTS` order).
pub struct GroupedRoots {
    groups: Vec<Arc<[u8]>>,
    of_draw: Vec<usize>,
    root0: Vec<[u8; 1536]>,
    orig_root0: Vec<[u8; 1536]>,
    audit: usize,
    /// 906 (opt-in free camera): view rotation the per-draw root 0 rows belong to.
    /// Root 0 = normal rows (inverse-transpose world x view rotation): rotation only.
    rotation: [u32; 9],
    free: bool,
    /// The environment's world key direction for this frame's CB1[3]
    /// (None: the setter's fixed vector). Group roots and audits use it alike.
    key: Option<[f32; 3]>,
    /// The environment's blended weather wind row for this frame's CB10[55]
    /// (None: keep the bank template's wind row). Group roots and audits use it alike.
    wind: Option<[f32; 4]>,
    /// Reusable output buffer for `grouped_frame_audited` (zero per-frame alloc).
    out_scratch: Vec<u8>,
    /// Reusable 43 KiB bank buffer for per-frame audit reconstruction.
    audit_bank: Vec<u8>,
}

/// Rotate foliage root audit to 1 draw of 1 drawn foliage window per frame
/// (matching `map_standard`'s `D2R_ROOT0_AUDIT` policy) instead of 4 full 43 KiB setter runs
/// per window every frame. Off: `D2R_FOLIAGE_AUDIT_ROTATE=0` or `D2R_ROOT0_AUDIT=all`.
pub fn foliage_audit_rotate() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_FOLIAGE_AUDIT_ROTATE").map_or(true, |v| v.trim() != "0"))
        && !crate::map_standard::root0_audit_all()
}
const GROUP_ROOTS: [usize; 6] = [3, 10, 14, 15, 17, 24];
/// The canonical setter, then (1124, with `key` Some) the key-light direction
/// CB1[3] from the environment's blended key direction, exactly as terrain's
/// `MapEnvironment::bank_unit`/`stage` patch it after the same setter.
/// Evidence (STATIC): the foliage VS writes normals through the setter's CB0
/// root-0 normal rows (transpose x view.reflect) and the view vector through
/// CB3; the foliage PS lights with dp3(N, -CB1[3]) and -v5 - CB1[3], so CB1[3]
/// is a view.reflect direction, the space of `view_direction`. With `key` None
/// the setter's own fixed world vector stays (878 host behaviour).
fn setter_keyed(bank: &[u8], frame: &AuthoredFrame, rows: &SetterRows, key: Option<[f32; 3]>, wind: Option<[f32; 4]>) -> Result<Vec<u8>> {
    let mut b = crate::standard_rock_component::patch_map_bank45(bank, frame, &rows.sh, &rows.day, &rows.exposure, false).map_err(bad)?;
    if let Some(k) = key {
        crate::map_environment::patch_direction(&mut b, crate::map_environment::view_direction(k, frame)).map_err(bad)?;
    }
    if let Some(w) = wind {
        crate::map_environment::patch_wind(&mut b, w).map_err(bad)?;
    }
    Ok(b)
}
fn setter(bank: &[u8], frame: &AuthoredFrame, rows: &SetterRows) -> Result<Vec<u8>> {
    setter_keyed(bank, frame, rows, None, None)
}
fn root(b: &[u8], r: usize) -> &[u8] {
    &b[r * 1536..(r + 1) * 1536]
}
impl GroupedRoots {
    pub fn admit(candidate: &Candidate, rows: &SetterRows, frames: [&AuthoredFrame; 2]) -> Result<Self> {
        d2r_map::bank_template::with_frozen_previous_vp(|| Self::admit_frozen(candidate, rows, frames))
    }
    fn admit_frozen(candidate: &Candidate, rows: &SetterRows, frames: [&AuthoredFrame; 2]) -> Result<Self> {
        let mut keys: std::collections::BTreeMap<Vec<u8>, usize> = Default::default();
        let draw_count = candidate.draws().len();
        let mut groups = Vec::new();
        let mut of_draw = Vec::with_capacity(draw_count);
        let mut root0: Vec<[u8; 1536]> = Vec::with_capacity(draw_count);
        let mut orig_root0: Vec<[u8; 1536]> = Vec::with_capacity(draw_count);
        let mut group_out: Vec<Vec<u8>> = Vec::new();
        let mut bank = vec![0u8; 43008];
        for d in candidate.draws() {
            d.bank.read_exact_at(0, &mut bank).map_err(bad)?;
            let (a, b) = (setter(&bank, frames[0], rows)?, setter(&bank, frames[1], rows)?);
            for r in 0..28 {
                if !f::SETTER_ROOTS.contains(&r) && root(&a, r) != root(&bank, r) {
                    return Err(bad(format!("setter changed root {r} outside SETTER_ROOTS")));
                }
            }
            if root(&a, 0) != root(&b, 0) {
                return Err(bad("foliage root 0 not invariant under camera translation"));
            }
            let key: Vec<u8> = GROUP_ROOTS.iter().flat_map(|r| root(&bank, *r).to_vec()).collect();
            let out: Vec<u8> = GROUP_ROOTS.iter().flat_map(|r| root(&a, *r).to_vec()).collect();
            let g = *keys.entry(key).or_insert_with(|| {
                groups.push(Arc::<[u8]>::from(bank.as_slice()));
                group_out.push(out.clone());
                groups.len() - 1
            });
            if group_out[g] != out {
                return Err(bad("foliage frame roots differ inside a source-root group"));
            }
            of_draw.push(g);
            root0.push(root(&a, 0).try_into().unwrap());
            orig_root0.push(root(&bank, 0).try_into().unwrap());
        }
        groups.shrink_to_fit();
        Ok(Self {
            groups,
            of_draw,
            root0,
            orig_root0,
            audit: 0,
            rotation: crate::map_standard::view_rotation_key(&frames[0].view),
            free: false,
            key: None,
            wind: None,
            out_scratch: Vec::new(),
            audit_bank: Vec::new(),
        })
    }
    fn fill_audit_bank(&mut self, draw: usize) {
        let group = &self.groups[self.of_draw[draw]];
        self.audit_bank.clear();
        self.audit_bank.extend_from_slice(group);
        self.audit_bank[..1536].copy_from_slice(&self.orig_root0[draw]);
    }
    pub fn group_count(&self) -> usize {
        self.groups.len()
    }
    /// Grouped GPU layout of this producer (878c).
    pub fn layout(&self) -> g::RootLayout {
        g::RootLayout::Grouped { of_draw: self.of_draw.clone(), groups: self.groups.len() }
    }
    /// Admitted root 0 of every draw, draw order (written once at bind).
    pub fn root0_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.root0.len() * 1536);
        for r in &self.root0 {
            out.extend_from_slice(r);
        }
        out
    }
    /// This frame's group roots (group-major, `SETTER_ROOTS[1..]` order): one
    /// canonical setter run per group, plus four draws per frame re-audited
    /// against a full setter run of their own original bank (root 0 included).
    /// 906: recompute every draw's root 0 with the full canonical setter when the
    /// view rotation changed (free cameras only; see `FoliageWindow::set_free_camera`).
    pub fn refresh_root0(&mut self, frame: &AuthoredFrame, rows: &SetterRows) -> Result<bool> {
        let key = crate::map_standard::view_rotation_key(&frame.view);
        if !self.free || key == self.rotation {
            return Ok(false);
        }
        // Setter arithmetic for root 0 only (exact; grouped_frame audits 4 draws per frame).
        let _ = rows;
        for (i, o) in self.orig_root0.iter().enumerate() {
            let t = crate::standard_rock_component::source_bank_normal_transpose(o)?;
            let next = crate::standard_rock_component::source_bank_root0(o, &t, &frame.view)?;
            self.root0[i].copy_from_slice(&next);
        }
        self.rotation = key;
        Ok(true)
    }
    pub fn grouped_frame(&mut self, frame: &AuthoredFrame, rows: &SetterRows) -> Result<(Vec<u8>, std::time::Duration)> {
        let (bytes, dur) = self.grouped_frame_audited(frame, rows, 4)?;
        Ok((bytes.to_vec(), dur))
    }
    /// `grouped_frame` writing into `self.out_scratch` with caller-chosen audit count
    /// (rotating 1 draw of 1 drawn foliage window per frame by default; 4 per window when `D2R_FOLIAGE_AUDIT_ROTATE=0`).
    pub fn grouped_frame_audited(&mut self, frame: &AuthoredFrame, rows: &SetterRows, audit_draws: usize) -> Result<(&mut [u8], std::time::Duration)> {
        d2r_map::bank_template::with_frozen_previous_vp(|| self.grouped_frame_frozen(frame, rows, audit_draws))
    }
    fn grouped_frame_frozen(&mut self, frame: &AuthoredFrame, rows: &SetterRows, audit_draws: usize) -> Result<(&mut [u8], std::time::Duration)> {
        let t0 = std::time::Instant::now();
        let k = f::SETTER_ROOTS.len() - 1;
        let need = self.groups.len() * k * 1536;
        if self.out_scratch.len() != need {
            self.out_scratch.resize(need, 0);
        }
        for (g, dst) in self.groups.iter().zip(self.out_scratch.chunks_mut(k * 1536)) {
            let b = setter_keyed(g, frame, rows, self.key, self.wind)?;
            for (j, r) in f::SETTER_ROOTS[1..].iter().enumerate() {
                dst[j * 1536..(j + 1) * 1536].copy_from_slice(root(&b, *r));
            }
        }
        let n = self.of_draw.len();
        for _ in 0..audit_draws.min(n) {
            let i = self.audit % n;
            self.audit += 1;
            self.fill_audit_bank(i);
            let full = setter_keyed(&self.audit_bank, frame, rows, self.key, self.wind)?;
            if self.root0[i].as_slice() != root(&full, 0) {
                return Err(bad(format!("foliage root audit: draw {i} root 0 differs from the full canonical setter")));
            }
            let at = self.of_draw[i] * k * 1536;
            for (j, r) in f::SETTER_ROOTS[1..].iter().enumerate() {
                if self.out_scratch[at + j * 1536..at + (j + 1) * 1536] != *root(&full, *r) {
                    return Err(bad(format!("foliage root audit: draw {i} root {r} differs from the full canonical setter")));
                }
            }
        }
        Ok((self.out_scratch.as_mut_slice(), t0.elapsed()))
    }
    pub fn frame(&mut self, ordinal: u64, frame: &AuthoredFrame, rows: &SetterRows) -> Result<f::FrameBanks> {
        d2r_map::bank_template::with_frozen_previous_vp(|| self.frame_frozen(ordinal, frame, rows))
    }
    fn frame_frozen(&mut self, ordinal: u64, frame: &AuthoredFrame, rows: &SetterRows) -> Result<f::FrameBanks> {
        let t0 = std::time::Instant::now();
        let per_group: Vec<Vec<u8>> = self.groups.iter().map(|b| setter_keyed(b, frame, rows, self.key, self.wind)).collect::<Result<_>>()?;
        let n = self.of_draw.len();
        let mut roots = vec![0u8; n * f::FRAME_ROOT_BYTES];
        for (i, dst) in roots.chunks_mut(f::FRAME_ROOT_BYTES).enumerate() {
            let g = &per_group[self.of_draw[i]];
            for (k, r) in f::SETTER_ROOTS.iter().enumerate() {
                let src = if *r == 0 { self.root0[i].as_slice() } else { root(g, *r) };
                dst[k * 1536..(k + 1) * 1536].copy_from_slice(src);
            }
        }
        for _ in 0..4.min(n) {
            let i = self.audit % n;
            self.audit += 1;
            self.fill_audit_bank(i);
            let full = setter_keyed(&self.audit_bank, frame, rows, self.key, self.wind)?;
            for (k, r) in f::SETTER_ROOTS.iter().enumerate() {
                let at = i * f::FRAME_ROOT_BYTES + k * 1536;
                if roots[at..at + 1536] != *root(&full, *r) {
                    return Err(bad(format!("foliage root audit: draw {i} root {r} differs from the full canonical setter")));
                }
            }
        }
        Ok(f::FrameBanks { ordinal, roots, draws: n, compute: t0.elapsed() })
    }
}

/// One window's Foliage23 binding and its grouped current-root producer.
pub struct FoliageWindow {
    pub gpu: g::FoliageWindowGpu,
    roots: GroupedRoots,
    pub draws: usize,
    pub groups: usize,
    pub last_ordinal: u64,
    /// This frame's shadow receiver rows (`map_shadows::ReceiverRows`),
    /// written into PS b10 of every group root by [`Self::stage`] while t39 is the shadow array.
    receiver: Option<Vec<(usize, [f32; 4])>>,
}
impl FoliageWindow {
    /// `lights`: the host's shared per-frame t4/t5/t8 light buffers (`FOLIAGE_UNIT_LIGHT`).
    pub fn bind(device: &wgpu::Device, queue: &wgpu::Queue, shared: &FoliageShared, facts: &FoliageFacts, uploaded: &crate::map_streaming_gpu::UploadedWindow, frames: [&AuthoredFrame; 2], lights: Option<&[wgpu::Buffer; 3]>) -> Result<Self> {
        Self::bind_with_caster_view(device, queue, shared, facts, uploaded, frames, lights, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bind_with_caster_view(device: &wgpu::Device, queue: &wgpu::Queue, shared: &FoliageShared, facts: &FoliageFacts,
        uploaded: &crate::map_streaming_gpu::UploadedWindow, frames: [&AuthoredFrame; 2], lights: Option<&[wgpu::Buffer; 3]>,
        caster_view: Option<&wgpu::Buffer>) -> Result<Self> {
        Self::bind_with_faces(device, queue, shared, facts, uploaded, frames, lights, caster_view, &[], None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind_with_faces(device: &wgpu::Device, queue: &wgpu::Queue, shared: &FoliageShared, facts: &FoliageFacts,
        uploaded: &crate::map_streaming_gpu::UploadedWindow, frames: [&AuthoredFrame; 2], lights: Option<&[wgpu::Buffer; 3]>,
        caster_view: Option<&wgpu::Buffer>, faces: &[Option<wgpu::Face>], fades: Option<&[bool]>) -> Result<Self> {
        let pre = facts.admitted.lock().map_err(|_| bad("admitted poisoned"))?.take();
        let roots = match pre {
            Some(r) => r,
            None => GroupedRoots::admit(&facts.candidate, &shared.rows, frames)?,
        };
        let input = Arc::new(crate::map_bind_input_foliage::FoliageBindInput::from_packet(uploaded, facts.candidate.clone()).map_err(bad)?);
        let mut gpu = g::FoliageWindowGpu::bind_input_with_fades(device, &shared.pipeline, &shared.zero, &shared.samplers,
            input, &facts.grid, roots.layout(), lights.filter(|_| FOLIAGE_UNIT_LIGHT), FOLIAGE_UNIT_LIGHT, caster_view, fades).map_err(bad)?;
        // 900: every draw binding is static (frame roots, unit-light roots and the
        // shared light buffers are rewritten in place), so the window's draws are recorded once.
        gpu.set_region_faces(faces).map_err(bad)?;
        gpu.build_bundles(device, &shared.pipeline).map_err(bad)?;
        gpu.write_grouped_root0(queue, &roots.root0_bytes()).map_err(bad)?;
        Ok(Self { draws: gpu.draw_count(), groups: roots.group_count(), gpu, roots, last_ordinal: 0, receiver: None })
    }
    /// This frame's current roots: one canonical setter run per source-root
    /// group, written with one queue write of the group roots only (878c; root 0
    /// was written at bind). Always current (no lag). Returns compute time and
    /// bytes written.
    /// 906: free cameras (any rotation) refresh the per-draw root 0 rows when the
    /// view rotation changes; off by default (878 host behaviour unchanged).
    pub fn set_free_camera(&mut self, on: bool) {
        self.roots.free = on;
    }
    /// `stage` with the environment's world key direction (`MapEnvironment::key_world`)
    /// written into CB1[3] after the setter, as terrain does.
    pub fn stage_keyed(&mut self, queue: &wgpu::Queue, rows: &SetterRows, key_world: [f32; 3], ordinal: u64, current: &AuthoredFrame) -> Result<(std::time::Duration, usize)> {
        self.stage_keyed_audited(queue, rows, key_world, ordinal, current, 4)
    }
    /// `stage_keyed` with caller-chosen per-frame audit draw count (0 or 1 under
    /// rotating audit; 4 when `D2R_FOLIAGE_AUDIT_ROTATE=0`), reusing the internal root buffer.
    pub fn stage_keyed_audited(&mut self, queue: &wgpu::Queue, rows: &SetterRows, key_world: [f32; 3], ordinal: u64, current: &AuthoredFrame, audit_draws: usize) -> Result<(std::time::Duration, usize)> {
        self.roots.key = Some(key_world);
        self.stage_audited(queue, rows, ordinal, current, audit_draws)
    }
    /// The receiver rows for the next [`Self::stage`] (None: none,
    /// the PS shadow branches stay skipped).
    pub fn set_receiver(&mut self, rows: Option<&[(usize, [f32; 4])]>) {
        self.receiver = rows.filter(|_| self.gpu.receives_shadow).map(<[_]>::to_vec);
    }
    /// Sets the blended weather wind row (`CB10[55]`) applied by the next [`Self::stage`].
    pub fn set_wind(&mut self, wind: Option<[f32; 4]>) {
        self.roots.wind = wind;
    }
    /// This frame's roots with the direction set by the last `stage_keyed` (None: the setter's fixed vector).
    pub fn stage(&mut self, queue: &wgpu::Queue, rows: &SetterRows, ordinal: u64, current: &AuthoredFrame) -> Result<(std::time::Duration, usize)> {
        self.stage_audited(queue, rows, ordinal, current, 4)
    }
    fn stage_audited(&mut self, queue: &wgpu::Queue, rows: &SetterRows, ordinal: u64, current: &AuthoredFrame, audit_draws: usize) -> Result<(std::time::Duration, usize)> {
        if self.roots.refresh_root0(current, rows)? {
            self.gpu.write_grouped_root0(queue, &self.roots.root0_bytes()).map_err(bad)?; // 906
        }
        let (bytes, compute) = self.roots.grouped_frame_audited(current, rows, audit_draws)?;
        // After the setter audit, the frame's receiver rows into PS b10.
        if let Some(r) = &self.receiver {
            crate::map_foliage_receiver::patch_grouped_frame(bytes, &f::SETTER_ROOTS, r).map_err(bad)?;
        }
        let nbytes = bytes.len();
        self.gpu.write_grouped_frame(queue, bytes).map_err(bad)?;
        self.last_ordinal = ordinal;
        Ok((compute, nbytes))
    }
}

#[cfg(test)]
mod unit_light_grid_tests {
    use super::*;
    use d2r_shader_iridia::caller_projection::foliage_policy as fp;
    #[test]
    fn unit_light_grid_is_the_sealed_shared_layout() {
        let g = unit_light_grid().unwrap();
        let (_, u) = fp::consumed_units(&g.count, &g.indices, &g.records).unwrap();
        assert_eq!((u.records.len(), u.records[0].shadow_slot_bits, u.t8_elements), (1, u32::MAX, 10));
        // exactly the extents of the host's shared light buffers (map_terrain: 4, 1024, 160)
        assert_eq!([g.count.len(), g.indices.len(), g.records.len()], [4, 1024, 160]);
        // a frame grid with the player light elsewhere keeps the sealed layout
        let light = (g.count, g.indices.clone(), g.records.len());
        let view = std::array::from_fn(|i| if i % 5 == 0 { 1. } else if i == 14 { -900. } else { 0. });
        let f = crate::map_lights::pack(&[], Some(&crate::map_lights::player_unit_light([2454.5, 0., 421.])), &view).unwrap();
        check_light_layout(&light, &f.count, &f.grid, &f.data).unwrap();
        // a point light, a missing unit or an indoor slot leaves it
        let none = crate::map_lights::pack(&[], None, &view).unwrap();
        assert!(check_light_layout(&light, &none.count, &none.grid, &none.data).is_err());
        // Point records next to the unit light keep the layout (unit word read at its new base).
        let mut rec = [0u8; crate::map_lights::POINT_RECORD];
        rec[28..32].copy_from_slice(&10f32.to_le_bytes());
        let pt = crate::map_lights::WorldPointLight { owner: crate::map_lights::LightOwner::Object, label: "t".into(), record: rec };
        let pf = crate::map_lights::pack(&[pt.clone(), pt], Some(&crate::map_lights::player_unit_light([2454.5, 0., 421.])), &view).unwrap();
        check_light_layout(&light, &pf.count, &pf.grid, &pf.data).unwrap();
        let mut indoor = crate::map_lights::player_unit_light([0.; 3]);
        indoor[44..48].copy_from_slice(&0u32.to_le_bytes());
        let i = crate::map_lights::pack(&[], Some(&indoor), &view).unwrap();
        assert!(check_light_layout(&light, &i.count, &i.grid, &i.data).is_err());
    }
    #[test]
    fn foliage_light_counts_and_indices_must_cover_the_same_cells() {
        use crate::map_lights as ml;
        let grid = unit_light_grid().unwrap();
        let count = grid.count.len() as u64;
        let indices = grid.indices.len() as u64;
        let records = grid.records.len() as u64;
        let sealed = [count, indices, records];
        for size in [records, ml::T8_ALLOC_BYTES] {
            assert!(g::shared_light_extents_ok([count, indices, size], sealed));
            assert!(g::shared_light_extents_ok([ml::TILED_T4_BYTES, ml::TILED_T5_BYTES, size], sealed));
            assert!(!g::shared_light_extents_ok([count, ml::TILED_T5_BYTES, size], sealed));
            assert!(!g::shared_light_extents_ok([ml::TILED_T4_BYTES, indices, size], sealed));
        }
        for size in [records - 1, ml::T8_ALLOC_BYTES + 1] {
            assert!(!g::shared_light_extents_ok([count, indices, size], sealed));
            assert!(!g::shared_light_extents_ok([ml::TILED_T4_BYTES, ml::TILED_T5_BYTES, size], sealed));
        }
    }

    /// Every consumer of the shared light buffers agrees on the t8 size, so a size change
    /// that one consumer does not accept fails here instead of on the GPU (c1fd6055 regression:
    /// terrain allocated T8_BYTES while the foliage bind still required the sealed 160 B).
    #[test]
    fn every_shared_light_consumer_accepts_the_same_t8() {
        use crate::map_lights as ml;
        let g = unit_light_grid().unwrap();
        let sealed = [g.count.len() as u64, g.indices.len() as u64, g.records.len() as u64];
        // foliage20 1124: the raw24 and the raw20 pair both keep `sealed_light` of the facts grid
        // (`prepare_pair_at`), so this one bind check and per-frame check cover both pipelines;
        // `both_foliage_vertex_programs_seal_the_shared_unit_light_grid` seals each VS over it.
        let light = sealed_light(&g);
        assert_eq!([light.0.len() as u64, light.1.len() as u64, light.2 as u64], sealed);
        let terrain = crate::map_terrain::LIGHT_BUFFER_BYTES;
        let standard = crate::map_standard::LIGHT_BUFFER_BYTES;
        let grass = crate::map_grass::LIGHT_GRID_BYTES.map(|(_, n)| n);
        // Foliage GPU bind: terrain's buffers (the ones foliage binds) and the other allocations.
        for (name, c) in [("terrain", terrain), ("standard", standard), ("grass", grass)] {
            assert!(g::shared_light_extents_ok(c, sealed), "foliage bind refuses {name} light buffers {c:?} (sealed {sealed:?})");
        }
        // The fullest frame the admission allows (MAX_POINTS points + unit) fits every allocation
        // and passes the foliage per-frame check; one more point is withheld at terrain's size.
        let view = std::array::from_fn(|i| if i % 5 == 0 { 1. } else if i == 14 { -900. } else { 0. });
        let mut s = ml::MapLightSources::streamed_blood_moor();
        for i in 0..=ml::MAX_POINTS {
            let mut rec = [0u8; ml::POINT_RECORD];
            rec[28..32].copy_from_slice(&10f32.to_le_bytes());
            let l = ml::WorldPointLight { owner: ml::LightOwner::Object, label: format!("p{i}"), record: rec };
            assert_eq!(s.admit_point(l, terrain[2]), i < ml::MAX_POINTS, "point {i}");
        }
        s.unit = Some(ml::player_unit_light([2454.5, 0., 421.]));
        let f = s.pack(&view).unwrap();
        let full = [f.count.len() as u64, f.grid.len() as u64, f.data.len() as u64];
        for (name, c) in [("terrain", terrain), ("standard", standard), ("grass", grass)] {
            // perf light tiles (map_lights::TILED_*, d2rvs 8056e7fe0, split 117f3e4c6): t4 / t5 hold the one-cell
            // frame or the 640-tile grid, the same rule the foliage bind applies (`shared_light_extents_ok`), and t8 holds every admitted record.
            assert!(g::shared_light_extents_ok(c, full), "{name} light buffers {c:?} cannot hold the full frame grid {full:?}");
        }
        check_light_layout(&light, &f.count, &f.grid, &f.data).unwrap();
        // The lit particle PS binds 1024 float4 of the shared t8 (particle_gpu::T8_ELEMENTS).
        for (name, c) in [("terrain", terrain), ("standard", standard), ("grass", grass)] {
            assert!(c[2] >= 1024 * 16, "{name} t8 {} B cannot back the lit particle binding", c[2]);
        }
        assert_eq!(full[2], (ml::UNIT_RECORD + ml::POINT_RECORD * ml::MAX_POINTS) as u64);
        assert_eq!(full[2] + (64 * ml::MAX_SPOTS) as u64, ml::T8_BYTES);
        // A larger t8 than the admission can fill is refused by the bind (one source of truth).
        assert!(!g::shared_light_extents_ok([4, 1024, ml::T8_ALLOC_BYTES + 16], sealed));
    }
    #[test]
    fn grouped_roots_audit_bank_reconstructs_root0_and_group_roots() {
        let mut group0 = vec![0x11u8; 43008];
        for r in GROUP_ROOTS {
            group0[r * 1536..(r + 1) * 1536].fill(0x20 + r as u8);
        }
        let mut orig0 = [0xAAu8; 1536];
        orig0[0..4].copy_from_slice(&1.0f32.to_le_bytes());
        let mut orig1 = [0xBBu8; 1536];
        orig1[0..4].copy_from_slice(&2.0f32.to_le_bytes());
        let mut gr = GroupedRoots {
            groups: vec![Arc::from(group0.as_slice())],
            of_draw: vec![0, 0],
            root0: vec![orig0, orig1],
            orig_root0: vec![orig0, orig1],
            audit: 0,
            rotation: [0; 9],
            free: false,
            key: None,
            wind: None,
            out_scratch: Vec::new(),
            audit_bank: Vec::new(),
        };
        assert_eq!(gr.root0_bytes().len(), 3072);
        assert_eq!(&gr.root0_bytes()[..1536], &orig0);
        assert_eq!(&gr.root0_bytes()[1536..], &orig1);
        gr.fill_audit_bank(1);
        assert_eq!(gr.audit_bank.len(), 43008);
        assert_eq!(&gr.audit_bank[..1536], &orig1);
        for r in GROUP_ROOTS {
            assert_eq!(root(&gr.audit_bank, r), root(&group0, r));
        }
    }
    /// foliage20 1124: the stride-20 pair (VS key 0, VS20) and the raw24 pair (VS key 1) seal
    /// over the same shared unit-light grid with the same PS, and refuse the same broken grid,
    /// so the t4/t5/t8 contract checked above is the contract of both pipelines.
    #[test]
    #[cfg(feature = "iridia-adapter")]
    #[ignore = "requires the installed game (D2R_GAME_FILES, D2R_CASCLIB); CPU only"]
    fn both_foliage_vertex_programs_seal_the_shared_unit_light_grid() {
        use crate::alpha_threshold as a;
        d2r_assets::gamefiles::require();
        let files = d2r_assets::gamefiles::active().unwrap();
        let installed = |path: &str, key: u32, stage| a::source(path, &files.read(path).unwrap(), key, stage).unwrap();
        let ps = installed("data/hd/shaders/ps_foliage_p.bin", 1, shader::Stage::Fragment);
        assert_eq!(ps.identity().dxbc_sha256, f::PS_SHA);
        let vs20 = f::installed_vertex20().unwrap();
        let vs24 = installed(a::MODELS_VS_BIN, 1, shader::Stage::Vertex);
        assert_eq!((vs20.identity().dxbc_sha256.as_str(), vs24.identity().dxbc_sha256.as_str()), (f::VS20_SHA, f::VS_SHA));
        let g = unit_light_grid().unwrap();
        let mut broken = g.records.clone();
        broken[2 * 16 + 12..2 * 16 + 16].copy_from_slice(&0u32.to_le_bytes()); // indoor slot: reads t33
        for (name, vs) in [("raw20 VS key 0", &vs20), ("raw24 VS key 1", &vs24)] {
            fp::FoliageCapability::seal_unit_lights(vs, &ps, fp::fixtures(), &g.count, &g.indices, &g.records)
                .unwrap_or_else(|e| panic!("{name}: shared unit-light grid does not seal: {e}"));
            assert!(fp::FoliageCapability::seal_unit_lights(vs, &ps, fp::fixtures(), &g.count, &g.indices, &broken).is_err(), "{name}: indoor unit slot sealed");
        }
    }
}
