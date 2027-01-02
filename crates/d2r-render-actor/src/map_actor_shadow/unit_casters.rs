//! The slice-1 character-shadow casters of the units drawn by the monster
//! renderer (`map_cows::Cows`: monsters, town NPCs, companions and external units), on the player's RF6
//! slice-1 path (`secondary_shadow`).
//!
//! Source (see the wiki page "Pandemonium Fortress lighting and character shadow pf"):
//! - unit instance init writes shadowMask 4 for the player and replaces the model mask with shadowMask 8 for
//!   category-1 units (monsters and NPCs, `data/hd/character/enemy` and `npc`); the slice-1 view mask is 0xC, so
//!   both cast into slice 1 (the character shadow) and neither into slice 0 (the key light, 0x1);
//! - the slice-1 casters use `ActorDepthVertex4` + `ps_models_shadows_dither_p` (ALPHA_THRESHOLD 0) for the body and
//!   `ps_hair_shadows_dither_p` for StandardHair (t10 = the part's AlbedoTexture, s0 = the original sampler table
//!   s0), the fragment CB2 = the 320-byte item bank (opacity at b2[19].z), the VS cb0 = the unit's object rows (bank
//!   root 0), CB2 = the mesh palette (current pose, previous pose at entry 256), cb3 rows 5 / 21 / 29 = the slice-1
//!   fit's view and clip. One fit per frame (one slice-1 texture): the player's RF6 frame fit, or the same six-ray
//!   fit of the same focus when no player RF6 frame exists (`secondary_shadow::unit_fit`).
//!
//! Host scheduling (AUTHORED, no source values): the programs, pipelines, sampler, item bank, draw word and cb3 are
//! made once per device on a worker thread ([`Shared`]); each kind keeps one copy of its caster geometry
//! ([`Kind`]); each unit keeps its own cb0 and palettes ([`Unit`]) written from the bank and the pose the
//! body is staged with. A palette or cb0 whose bytes did not change since the last write is not written again.
//!
//! UNRESOLVED (labelled in the receipt): a fading unit's per-part Component44 (opacity 1 here, as the player's fresh
//! item); whether retail admits corpses, ghostly-material units and invisible-state units (this caster follows the
//! body: a unit whose body draws casts); the held items of monsters (their attachments do not cast here).
//!
//! Off: `D2R_UNIT_CASTERS=0` (or `D2R_UNIT_SLICE1=0`, which also restores the old player policy).
use super::CasterMesh;
use super::secondary_shadow as secondary_shadows;
use crate::map_hair::{HAIR_MAPS, HairMesh, PREVIOUS_ENTRY, RAW28};
use crate::map_shadows as sh;
use crate::palette_ahead::{Packed, Plan, Set, Skin};
use crate::palette_pack::BufferPlan;
use crate::precise_stage as ps;
use crate::upload::Write as _;
use crate::{Result, need};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

fn bad(s: impl ToString) -> crate::Error {
    super::bad(s)
}

/// Unit slice-1 casters on (default) unless `D2R_UNIT_CASTERS=0` or `D2R_UNIT_SLICE1=0`.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_UNIT_CASTERS").map_or(true, |v| v.trim() != "0")) && secondary_shadows::unit_slice1_on()
}

/// The device part every unit caster shares.
pub struct Shared {
    bvs: ps::StagePayload,
    hvs: ps::StagePayload,
    hps: ps::StagePayload,
    bo: ps::PreciseLayoutObjects,
    ho: ps::PreciseLayoutObjects,
    pipelines: [wgpu::RenderPipeline; 3],
    sampler: wgpu::Sampler,
    _item_bank: wgpu::Buffer,
    body_ps: wgpu::BindGroup,
    draw_word: wgpu::Buffer,
    cb3: wgpu::Buffer,
    last_cb3: Mutex<Option<[u8; 1536]>>,
    pub receipt: Value,
}

impl Shared {
    fn new(owner: &ps::PreciseOwner, root: &Path) -> Result<Self> {
        use wgpu::util::DeviceExt;
        let device = owner.device();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let programs = secondary_shadows::programs_cached(owner)?;
        let pair = |p: &d2r_shader_iridia::PreparedGraphics| -> Result<(ps::StagePayload, ps::StagePayload)> {
            Ok((ps::StagePayload::from_shader_payload(p.vertex.payload())?, ps::StagePayload::from_shader_payload(p.fragment.payload())?))
        };
        let (bvs, bps) = pair(&programs.body)?;
        let (hvs, hps) = pair(&programs.hair)?;
        let bm = ps::create_pair(owner, &bvs, &bps)?;
        let hm = ps::create_pair(owner, &hvs, &hps)?;
        let bo = bm.layout.create(device, "1208 unit slice-1 caster body");
        let ho = hm.layout.create(device, "1208 unit slice-1 caster hair");
        let formats = [
            wgpu::VertexFormat::Snorm16x4,
            wgpu::VertexFormat::Unorm8x4,
            wgpu::VertexFormat::Uint8x4,
            wgpu::VertexFormat::Snorm8x4,
            wgpu::VertexFormat::Snorm8x4,
            wgpu::VertexFormat::Float16x2,
        ];
        let attrs: Vec<_> = RAW28
            .iter()
            .zip(formats)
            .enumerate()
            .map(|(i, ((offset, ..), format))| wgpu::VertexAttribute { format, offset: *offset as u64, shader_location: i as u32 })
            .collect();
        let depth = sh::depth_policy();
        let create = |label: &str, mods: &ps::PrecisePipelineModules, layout: &wgpu::PipelineLayout, cull: sh::CasterCull| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &mods.vertex.module,
                    entry_point: Some(&mods.vertex.entry),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 28, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
                },
                primitive: sh::caster_primitive(cull),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: sh::SHADOW_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(depth.compare),
                    stencil: Default::default(),
                    bias: depth.bias,
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState { module: &mods.fragment.module, entry_point: Some(&mods.fragment.entry), compilation_options: Default::default(), targets: &[] }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipelines = [
            create("1208 unit slice-1 ActorDepthVertex4 + ps_models_shadows_dither_p (cull back)", &bm, &bo.pipeline_layout, sh::CasterCull::Back),
            create("1208 unit slice-1 ActorDepthVertex4 + ps_models_shadows_dither_p (cull none, IsDoubleSided)", &bm, &bo.pipeline_layout, sh::CasterCull::None),
            create("1208 unit slice-1 ActorDepthVertex4 + ps_hair_shadows_dither_p (cull none)", &hm, &ho.pipeline_layout, sh::CasterCull::None),
        ];
        let table = crate::map_environment::original_sampler_table(root)?;
        let (sampler, s0) = crate::map_hair::table_sampler(device, table.first().ok_or_else(|| bad("unit caster s0"))?, false)?;
        let bank = secondary_shadows::unit_item_bank(true)?.ok_or_else(|| bad("unit caster item admitted"))?;
        let uniform = |label: &str, bytes: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: bytes, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST })
        };
        let item_bank = uniform("1208 unit caster item bank (shadowMask 8, opacity 1)", &bank);
        let draw_word = uniform("1208 unit caster draw base 0", &d2r_shader::draw::uniform_bytes(0));
        let cb3 = uniform("1208 unit caster VS CB3 (slice-1 view row 5, clip rows 21 and 29)", &[0u8; 1536]);
        let mut entries = vec![];
        for b in bps.bindings() {
            need(b.group == 1, "unit caster body PS group 1")?;
            match b.binding {
                2 => entries.push(wgpu::BindGroupEntry { binding: 2, resource: item_bank.as_entire_binding() }),
                n => return Err(bad(format!("unbound unit caster body PS binding {n}"))),
            }
        }
        let body_ps = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1208 unit caster body PS (item bank)"), layout: &bo.bind_group_layouts[1], entries: &entries });
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("unit caster pipeline validation: {e}")));
        }
        let receipt = json!({
            "programs": programs.receipt,
            "slice": "1 (character shadow): category-1 unit shadowMask 8 & 0xC",
            "s0": s0,
            "depth": format!("{depth:?}"),
            "item": "shadowMask 8, Component44 (1, 1), descriptor 0: opacity 1 at b2[19].z",
            "cb3": "rows 5 (fit view), 21 and 29 (slice-1 clip) of the player's slice-1 frame",
            "unresolved": [
                "a fading unit's per-part Component44 (opacity 1 here)",
                "retail admission of corpses, ghostly-material and invisible-state units (casts whenever the body draws)",
                "monster held items (attachments) do not cast"
            ],
        });
        Ok(Self { bvs, hvs, hps, bo, ho, pipelines, sampler, _item_bank: item_bank, body_ps, draw_word, cb3, last_cb3: Mutex::new(None), receipt })
    }

    /// Writes the frame's cb3 rows (once per changed value).
    fn write_frame(&self, queue: &wgpu::Queue, fit: &secondary_shadows::Fit) {
        let mut cb = [0u8; 1536];
        for (row, matrix) in [(5usize, &fit.view), (21, &fit.slice.clip), (29, &fit.slice.clip)] {
            for (i, v) in matrix.iter().enumerate() {
                cb[row * 16 + i * 4..row * 16 + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        let mut last = self.last_cb3.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref() != Some(&cb) {
            queue.write_buffer(&self.cb3, 0, &cb);
            *last = Some(cb);
        }
    }
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Making(std::thread::JoinHandle<Result<Shared>>, std::time::Instant),
    Ready(Arc<Shared>),
    Failed(String),
}
#[derive(Default)]
struct Store(Mutex<State>);

/// Starts building the shared slice-1 unit-caster pipelines on a worker thread ahead of the first
/// staged NPC or monster so units cast shadows without a cold-start delay.
pub fn prewarm(owner: &ps::PreciseOwner, root: &Path) {
    if on() {
        let _ = shared(owner, root);
    }
}

/// The device part, made on a worker thread at the first call. `Ok(None)` while it is being made.
fn shared(owner: &ps::PreciseOwner, root: &Path) -> std::result::Result<Option<Arc<Shared>>, String> {
    let store = owner.caches().get::<Store>();
    let mut st = store.0.lock().unwrap_or_else(|e| e.into_inner());
    match std::mem::take(&mut *st) {
        State::Idle => {
            let (o, r) = (owner.clone(), root.to_path_buf());
            match std::thread::Builder::new().name("1208 unit casters".into()).spawn(move || Shared::new(&o, &r)) {
                Ok(h) => *st = State::Making(h, std::time::Instant::now()),
                Err(e) => *st = State::Failed(format!("worker not started: {e}")),
            }
            Ok(None)
        }
        State::Making(h, t) if h.is_finished() => match h.join() {
            Ok(Ok(s)) => {
                println!("906 unit casters pf: slice-1 programs, pipelines and shared buffers made in {:.1} ms on the worker", t.elapsed().as_secs_f64() * 1e3);
                let a = Arc::new(s);
                *st = State::Ready(a.clone());
                Ok(Some(a))
            }
            Ok(Err(e)) => {
                let e = format!("{e}");
                *st = State::Failed(e.clone());
                Err(e)
            }
            Err(_) => {
                *st = State::Failed("worker panicked".into());
                Err("worker panicked".into())
            }
        },
        State::Making(h, t) => {
            *st = State::Making(h, t);
            Ok(None)
        }
        State::Ready(a) => {
            *st = State::Ready(a.clone());
            Ok(Some(a))
        }
        State::Failed(e) => {
            *st = State::Failed(e.clone());
            Err(e)
        }
    }
}

struct Draw {
    first: u32,
    count: u32,
    pipeline: usize,
    ps: Option<wgpu::BindGroup>,
}
struct Mesh {
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    bones: Vec<u32>,
    bone_count: usize,
    hair: bool,
    draws: Vec<Draw>,
}
/// Deduplicated and packed CB2 palette layout across a kind's caster and hair meshes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PalettePlan {
    buffers: Arc<Vec<BufferPlan>>,
    /// For each mesh in `KindGpu::meshes`: `(buffer_index, window_offset)`.
    mesh_slots: Vec<(usize, usize)>,
}
struct KindGpu {
    /// `casters` meshes, then `hair` meshes (the player caster's order).
    meshes: Vec<Mesh>,
    body_meshes: usize,
    palette_plan: PalettePlan,
    hair_palette_plan: PalettePlan,
}

/// One kind's caster geometry (one copy for every unit of the kind) and its state.
#[derive(Default)]
pub struct Kind {
    shared: Option<Arc<Shared>>,
    gpu: Option<KindGpu>,
    /// Why this kind casts nothing (told once); empty = casting.
    note: String,
    pub drawn_last: usize,
    pub units_last: usize,
    /// The kind's admission inputs and the last stage's refusals.
    admit: KindAdmit,
}

/// The pose of the last palette write and whether that write had previous == current.
#[derive(Default)]
struct PaletteState {
    last_skin: Option<Skin>,
    settled: bool,
    /// The packed bytes of `last_skin` per plan buffer (what its current write put at offset 0); see `packed_for`.
    packed: Vec<Vec<u8>>,
}

impl PaletteState {
    /// The cached packed bytes when they hold every buffer of `plan` at its extent.
    fn packed_for(&self, plan: &PalettePlan) -> Option<&[Vec<u8>]> {
        (self.last_skin.is_some()
            && self.packed.len() == plan.buffers.len()
            && plan.buffers.iter().zip(&self.packed).all(|(buf, bytes)| bytes.len() == buf.extent))
        .then_some(&self.packed[..])
    }
}

/// One unit's caster inputs: its object rows and its mesh palettes.
pub struct Unit {
    cb0: wgpu::Buffer,
    palettes: Vec<wgpu::Buffer>,
    body: Option<wgpu::Buffer>,
    shared_body_pose: bool,
    vs: Vec<wgpu::BindGroup>,
    last_cb0: Box<[u8; 1536]>,
    palette_state: PaletteState,
    staged: u64,
    bundle: Option<(wgpu::RenderBundle, usize, Vec<bool>)>,
}

fn merge_draws(draws: Vec<Draw>) -> Vec<Draw> {
    let mut out: Vec<Draw> = Vec::with_capacity(draws.len());
    for d in draws {
        match out.last_mut() {
            Some(l) if l.ps.is_none() && d.ps.is_none() && l.pipeline == d.pipeline && l.first + l.count == d.first => l.count += d.count,
            _ => out.push(d),
        }
    }
    out
}

impl PalettePlan {
    /// Deduplicates identical mesh bone palettes across a kind and packs eligible non-empty
    /// palettes (every vertex joint within the palette length) using [`crate::palette_pack`].
    fn build(meshes: &[(&[u8], &[u32])], pack_enabled: bool, multipack_enabled: bool) -> Result<Self> {
        struct Unique<'a> {
            bones: &'a [u32],
            joints_ok: bool,
        }
        let mut unique: Vec<Unique<'_>> = Vec::new();
        let mut mesh_to_unique = Vec::with_capacity(meshes.len());
        for &(raw28, bones) in meshes {
            need(bones.len() <= PREVIOUS_ENTRY, "unit caster palette fits 256 entries")?;
            let ok = !bones.is_empty() && crate::palette_pack::joints_within(raw28, bones.len());
            if let Some(ui) = unique.iter().position(|u| u.bones == bones) {
                unique[ui].joints_ok &= ok;
                mesh_to_unique.push(ui);
            } else {
                let ui = unique.len();
                unique.push(Unique { bones, joints_ok: ok });
                mesh_to_unique.push(ui);
            }
        }
        let mut buffers = Vec::new();
        let mut unique_slot = vec![(0usize, 0usize); unique.len()];
        let mut packed = vec![false; unique.len()];
        let packable: Vec<usize> = (0..unique.len()).filter(|&ui| unique[ui].joints_ok).collect();
        if pack_enabled && packable.len() >= 2 {
            let lens: Vec<usize> = packable.iter().map(|&ui| unique[ui].bones.len()).collect();
            if let Some(pack) = crate::palette_pack::layout(&lens) {
                let bi = buffers.len();
                let mut entries = Vec::with_capacity(packable.len());
                for (&ui, &base) in packable.iter().zip(&pack.bases) {
                    entries.push((unique[ui].bones.to_vec(), base));
                    unique_slot[ui] = (bi, base);
                    packed[ui] = true;
                }
                buffers.push(BufferPlan { entries, extent: pack.extent, size: pack.size });
            } else if multipack_enabled
                && let Some(mp) = crate::palette_pack::layout_multi(&lens)
            {
                for bucket in &mp.buckets {
                    let bi = buffers.len();
                    let mut entries = Vec::with_capacity(bucket.meshes.len());
                    for &(pi, base) in &bucket.meshes {
                        let ui = packable[pi];
                        entries.push((unique[ui].bones.to_vec(), base));
                        unique_slot[ui] = (bi, base);
                        packed[ui] = true;
                    }
                    buffers.push(BufferPlan { entries, extent: bucket.extent, size: bucket.size });
                }
            }
        }
        for (ui, u) in unique.iter().enumerate() {
            if packed[ui] {
                continue;
            }
            let bi = buffers.len();
            buffers.push(BufferPlan::single(u.bones));
            unique_slot[ui] = (bi, 0);
        }
        let mesh_slots = mesh_to_unique.into_iter().map(|ui| unique_slot[ui]).collect();
        Ok(Self { buffers: Arc::new(buffers), mesh_slots })
    }
}

impl Kind {
    fn withhold(&mut self, label: &str, why: String) {
        self.note = why;
        println!("906 unit casters pf {label}: slice-1 caster WITHHELD ({}); the body still draws", self.note);
    }

    fn bind_kind(shared: &Shared, device: &wgpu::Device, casters: &[CasterMesh], hair: &[HairMesh], views: &[(String, wgpu::TextureView)]) -> Result<KindGpu> {
        use wgpu::util::DeviceExt;
        let palette_inputs: Vec<(&[u8], &[u32])> = casters
            .iter()
            .map(|m| (m.raw28.as_slice(), m.palette.as_slice()))
            .chain(hair.iter().map(|m| (m.raw28.as_slice(), m.palette.as_slice())))
            .collect();
        let pack_ok = crate::palette_pack::on()
            && crate::palette_pack::ALIGN % device.limits().min_uniform_buffer_offset_alignment as usize == 0;
        let palette_plan = PalettePlan::build(&palette_inputs, pack_ok, crate::palette_pack::multipack_on())?;
        let hair_inputs: Vec<(&[u8], &[u32])> = hair.iter().map(|m| (m.raw28.as_slice(), m.palette.as_slice())).collect();
        let hair_palette_plan = PalettePlan::build(&hair_inputs, pack_ok, crate::palette_pack::multipack_on())?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let geometry = |raw28: &[u8], indices: &[u32]| {
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1208 unit caster raw28"), contents: raw28, usage: wgpu::BufferUsages::VERTEX });
            let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("1208 unit caster indices"),
                contents: &indices.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>(),
                usage: wgpu::BufferUsages::INDEX,
            });
            (vb, ib)
        };
        let mut meshes = vec![];
        let cut = |mesh: &str, path: &str| -> Result<wgpu::BindGroup> {
            let view = views.iter().find(|(p, _)| p == path).map(|(_, v)| v).ok_or_else(|| bad(format!("{mesh}: uploaded {path}")))?;
            let mut entries = vec![];
            for b in shared.hps.bindings() {
                need(b.group == 1, "unit caster hair PS group 1")?;
                let resource = match b.binding {
                    2 => shared._item_bank.as_entire_binding(),
                    42 => wgpu::BindingResource::TextureView(view),
                    128 => wgpu::BindingResource::Sampler(&shared.sampler),
                    n => return Err(bad(format!("unbound unit caster hair PS binding {n}"))),
                };
                entries.push(wgpu::BindGroupEntry { binding: b.binding, resource });
            }
            Ok(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1208 unit caster hair PS"), layout: &shared.ho.bind_group_layouts[1], entries: &entries }))
        };
        for m in casters {
            let (vb, ib) = geometry(&m.raw28, &m.indices);
            let cutouts: Option<Vec<_>> = m.cutout_albedos().and_then(|a| a.into_iter().map(|path| cut(&m.name, path).ok()).collect());
            let hair = cutouts.is_some();
            let mut cutouts = cutouts.into_iter().flatten();
            let draws = m
                .groups
                .iter()
                .map(|(first, count, double)| match cutouts.next() {
                    Some(ps) => Draw { first: *first, count: *count, pipeline: 2, ps: Some(ps) },
                    None => Draw { first: *first, count: *count, pipeline: if *double { 1 } else { 0 }, ps: None },
                })
                .collect();
            meshes.push(Mesh { vb, ib, bones: m.palette.clone(), bone_count: m.palette.len(), hair, draws: merge_draws(draws) });
        }
        let albedo = HAIR_MAPS.iter().find(|(s, _)| *s == 10).map(|(_, n)| *n).ok_or_else(|| bad("hair t10 map name"))?;
        for m in hair {
            let (vb, ib) = geometry(&m.raw28, &m.indices);
            let mut draws = vec![];
            for g in &m.groups {
                let path = g.maps.get(albedo).ok_or_else(|| bad(format!("{}: hair {albedo}", m.name)))?;
                draws.push(Draw { first: g.first_index, count: g.index_count, pipeline: 2, ps: Some(cut(&m.name, path)?) });
            }
            meshes.push(Mesh { vb, ib, bones: m.palette.clone(), bone_count: m.palette.len(), hair: true, draws });
        }
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("unit caster geometry validation: {e}")));
        }
        Ok(KindGpu { meshes, body_meshes: casters.len(), palette_plan, hair_palette_plan })
    }

    fn bind_unit(shared: &Shared, gpu: &KindGpu, device: &wgpu::Device, set: &crate::map_actor::ActorSet, body: &crate::map_actor::ActorGpu) -> Result<Unit> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let uniform = |label: &str, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let cb0 = uniform("unit caster VS CB0 (unit object rows)", 1536);
        let windows = body.pose_windows(set).filter(|w| w.len() == gpu.body_meshes && w.iter().zip(&gpu.meshes).all(|(w, m)| w.2 == m.bones.as_slice()));
        let shared_body_pose = windows.is_some();
        let active_plan = if shared_body_pose { &gpu.hair_palette_plan } else { &gpu.palette_plan };
        let palettes: Vec<wgpu::Buffer> = active_plan
            .buffers
            .iter()
            .map(|b| uniform("unit caster CB2 palette", b.size))
            .collect();
        let mut vs = Vec::with_capacity(gpu.meshes.len());
        let mut vs_cache: Vec<((usize, u64, bool), wgpu::BindGroup)> = Vec::new();
        for (mi, m) in gpu.meshes.iter().enumerate() {
            let (buffer, offset, cache_key) = match windows.as_ref().and_then(|w| w.get(mi)) {
                Some(&(buf, off, _)) => (buf, off, (usize::MAX, off, m.hair)),
                None => {
                    let slot_idx = if shared_body_pose { mi - gpu.body_meshes } else { mi };
                    let (bi, base) = active_plan.mesh_slots[slot_idx];
                    (&palettes[bi], base as u64, (bi, base as u64, m.hair))
                }
            };
            if cache_key.0 != usize::MAX
                && let Some((_, existing)) = vs_cache.iter().find(|(k, _)| *k == cache_key)
            {
                vs.push(existing.clone());
                continue;
            }
            let (layouts, payload) = if m.hair { (&shared.ho.bind_group_layouts, &shared.hvs) } else { (&shared.bo.bind_group_layouts, &shared.bvs) };
            let palette_window = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset,
                size: wgpu::BufferSize::new(crate::palette_pack::WINDOW as u64),
            });
            let mut entries = vec![];
            for b in payload.bindings() {
                need(b.group == 0, "unit caster VS group 0")?;
                let resource = match b.binding {
                    0 => cb0.as_entire_binding(),
                    2 => palette_window.clone(),
                    3 => shared.cb3.as_entire_binding(),
                    127 => shared.draw_word.as_entire_binding(),
                    n => return Err(bad(format!("unbound unit caster VS binding {n}"))),
                };
                entries.push(wgpu::BindGroupEntry { binding: b.binding, resource });
            }
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("unit caster VS"), layout: &layouts[0], entries: &entries });
            if cache_key.0 != usize::MAX {
                vs_cache.push((cache_key, group.clone()));
            }
            vs.push(group);
        }
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("unit caster bind validation: {e}")));
        }
        Ok(Unit {
            cb0,
            palettes,
            body: body.pose_buffer().cloned(),
            shared_body_pose,
            vs,
            last_cb0: Box::new([0u8; 1536]),
            palette_state: PaletteState::default(),
            staged: 0,
            bundle: None,
        })
    }

    /// Stages one unit's caster from the bank root 0 and the pose its body is staged with (`ahead` = that pose's
    /// palettes when a worker packed them, `frame` = the renderer's
    /// stage number, compared at record). Not ready (device part still being made, no textures): nothing staged.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_unit(
        &mut self,
        owner: &ps::PreciseOwner,
        root: &Path,
        label: &str,
        set: &crate::map_actor::ActorSet,
        body: &crate::map_actor::ActorGpu,
        views: Option<&[(String, wgpu::TextureView)]>,
        unit: &mut Option<Unit>,
        root0: &[u8],
        skin: &Skin,
        ahead: Option<&Packed>,
        up: &mut crate::upload::Writer<'_>,
        frame: u64,
    ) {
        if !self.note.is_empty() {
            return;
        }
        if self.shared.is_none() {
            match shared(owner, root) {
                Ok(Some(s)) => self.shared = Some(s),
                Ok(None) => return,
                Err(e) => return self.withhold(label, format!("device part: {e}")),
            }
        }
        let Some(shared) = self.shared.clone() else { return };
        if self.gpu.is_none() {
            let Some(views) = views else { return };
            if set.casters.is_empty() && set.hair.is_empty() {
                return self.withhold(label, "the set has no caster meshes".into());
            }
            match Self::bind_kind(&shared, owner.device(), &set.casters, &set.hair, views) {
                Ok(g) => self.gpu = Some(g),
                Err(e) => return self.withhold(label, format!("kind bind: {e}")),
            }
        }
        if unit.as_ref().is_none_or(|u| u.body.as_ref() != body.pose_buffer()) {
            let Some(gpu) = self.gpu.as_ref() else { return };
            match Self::bind_unit(&shared, gpu, owner.device(), set, body) {
                Ok(u) => *unit = Some(u),
                Err(e) => return self.withhold(label, format!("unit bind: {e}")),
            }
        }
        let (Some(gpu), Some(u)) = (self.gpu.as_ref(), unit.as_mut()) else { return };
        if let Err(e) = write_unit(gpu, u, root0, skin, ahead, up) {
            return self.withhold(label, format!("stage: {e}"));
        }
        u.staged = frame;
    }

    /// Adds the unit's palette set to `plan` (its next pose is packed off the frame thread, [`crate::palette_ahead`]).
    pub fn plan_palettes(&self, unit: &Unit, plan: &mut Plan) {
        if let (true, Some(gpu), Some(last)) = (self.note.is_empty(), &self.gpu, &unit.palette_state.last_skin) {
            let active = if unit.shared_body_pose { &gpu.hair_palette_plan } else { &gpu.palette_plan };
            if !active.buffers.is_empty() {
                plan.add(Set::Caster, &active.buffers, Some(last));
            }
        }
    }

    /// Records one staged unit into the open slice-1 pass. `hidden(mesh)`: the unit's body does not show that caster
    /// mesh (selectable bodies). Writes the frame's cb3 (once per changed fit).
    pub fn record_unit(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>, fit: &secondary_shadows::Fit, unit: &mut Unit, hidden: &dyn Fn(usize) -> bool) -> usize {
        let (Some(shared), Some(gpu)) = (self.shared.as_ref(), self.gpu.as_ref()) else { return 0 };
        shared.write_frame(queue, fit);
        let mask: Vec<bool> = (0..gpu.meshes.len()).map(hidden).collect();
        if unit.bundle.as_ref().is_none_or(|(_, _, prev)| *prev != mask) {
            let mut enc = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
                label: Some("unit caster slice-1 bundle"),
                color_formats: &[],
                depth_stencil: Some(wgpu::RenderBundleDepthStencil {
                    format: crate::map_shadows::SHADOW_FORMAT,
                    depth_read_only: false,
                    stencil_read_only: true,
                }),
                sample_count: 1,
                multiview: None,
            });
            let mut n = 0;
            let mut last_pipe = usize::MAX;
            for (mi, m) in gpu.meshes.iter().enumerate() {
                if mask[mi] {
                    continue;
                }
                enc.set_bind_group(0, &unit.vs[mi], &[]);
                enc.set_vertex_buffer(0, m.vb.slice(..));
                enc.set_index_buffer(m.ib.slice(..), wgpu::IndexFormat::Uint32);
                for d in &m.draws {
                    if d.pipeline != last_pipe {
                        enc.set_pipeline(&shared.pipelines[d.pipeline]);
                        last_pipe = d.pipeline;
                    }
                    enc.set_bind_group(1, d.ps.as_ref().unwrap_or(&shared.body_ps), &[]);
                    enc.draw_indexed(d.first..d.first + d.count, 0, 0..1);
                    n += 1;
                }
            }
            let bundle = enc.finish(&wgpu::RenderBundleDescriptor { label: Some("unit caster slice-1 bundle") });
            unit.bundle = Some((bundle, n, mask));
        }
        let Some((bundle, n, _)) = unit.bundle.as_ref() else { return 0 };
        if *n > 0 {
            pass.execute_bundles(std::iter::once(bundle));
        }
        self.drawn_last += *n;
        self.units_last += 1;
        *n
    }

    /// Body caster meshes of the kind (the hair meshes follow them); None before the kind is bound.
    pub fn body_meshes(&self) -> Option<usize> {
        self.gpu.as_ref().map(|g| g.body_meshes)
    }

    pub fn begin_record(&mut self) {
        self.drawn_last = 0;
        self.units_last = 0;
    }

    /// The kind's table inputs of the admission rules ([`admit`]): the monstats2 `Shadow` cell (None: no
    /// row or no column) and the model's keep-shadow bit (`ghostShadows` of its ModelDefinitionComponents).
    pub fn set_admission(&mut self, shadow_flag: Option<bool>, keep_shadow: bool) {
        self.admit.shadow_flag = shadow_flag;
        self.admit.keep_shadow = keep_shadow;
    }

    /// Whether this unit's slice-1 caster is staged this frame. `corpse`: the unit is a corpse (classic dead
    /// mode); `opacity`: the unit's instance visibility (the minimum of its fade channels, 1 = opaque). A refusal is
    /// counted for the stage `frame` and told once per kind and reason. `D2R_UNIT_ADMIT=0`: always admitted.
    pub fn admit_unit(&mut self, label: &str, frame: u64, corpse: bool, opacity: f32) -> bool {
        if !admit_on() {
            return true;
        }
        let a = &mut self.admit;
        if a.frame != frame {
            a.frame = frame;
            a.refused = [0; REFUSALS];
        }
        let inputs = Admit { shadow_flag: a.shadow_flag, corpse, opacity, keep_shadow: a.keep_shadow };
        match admit(inputs, corpse_rule_on()) {
            Ok(()) => true,
            Err(r) => {
                a.refused[r as usize] += 1;
                STAGE_REFUSED[r as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if a.told & (1 << r as u8) == 0 {
                    a.told |= 1 << r as u8;
                    println!("906 unit casters pf {label}: slice-1 caster not staged: {} ({})", r.why(), r.source());
                }
                false
            }
        }
    }

    /// Refusals of the last stage, by [`Refusal`] order.
    pub fn refused(&self, frame: u64) -> [usize; REFUSALS] {
        if self.admit.frame == frame { self.admit.refused } else { [0; REFUSALS] }
    }

    pub fn receipt(&self) -> Value {
        json!({
            "admission": {"on": admit_on(), "corpse_rule": corpse_rule_on(), "shadow_flag": self.admit.shadow_flag,
                "keep_shadow": self.admit.keep_shadow, "refused_last_stage": self.admit.refused},
            "note": self.note,
            "shared": self.shared.as_ref().map(|s| s.receipt.clone()),
            "meshes": self.gpu.as_ref().map(|g| g.meshes.iter().map(|m| json!({"hair": m.hair, "draws": m.draws.len(), "bones": m.bone_count})).collect::<Vec<_>>()),
            "units_last": self.units_last,
            "draws_last": self.drawn_last,
        })
    }
}

/// Packs all palette entries of one buffer plan for `pose` into `scratch[..plan.extent]`.
fn pack_buffer_pose<'a>(plan: &BufferPlan, pose: &[[f32; 16]], scratch: &'a mut [u8; crate::palette_pack::PREV]) -> Result<&'a [u8]> {
    let slice = &mut scratch[..plan.extent];
    plan.pack(pose, slice)?;
    Ok(slice)
}

/// Writes a unit's deduplicated and packed palette buffers (current pose at offset 0, previous
/// pose at `palette_pack::PREV`), skipping writes whose bytes did not change:
/// - settled pose (`skin == last_skin && settled`): 0 writes;
/// - settling frame (`skin == last_skin && !settled`): previous pose only (offset 0 already holds `skin`);
/// - first write (`last_skin == None`): pack once, write to both offset 0 and `PREV`;
/// - pose change: write current at 0 and previous at `PREV` (the last write's packed current from `state.packed`, repacked only when absent).
fn write_palettes(
    plan: &PalettePlan,
    state: &mut PaletteState,
    skin: &Skin,
    mut write_buf: impl FnMut(usize, u64, &[u8]),
) -> Result<()> {
    let same = state.last_skin.as_ref().is_some_and(|last| Arc::ptr_eq(last, skin) || last == skin);
    if same && state.settled {
        return Ok(());
    }
    let prev_offset = crate::palette_pack::PREV as u64;
    let mut scratch = [0u8; crate::palette_pack::PREV];
    if same {
        let cached = state.packed_for(plan);
        for (bi, buf) in plan.buffers.iter().enumerate() {
            if buf.extent == 0 {
                continue;
            }
            match cached {
                Some(packed) => write_buf(bi, prev_offset, &packed[bi]),
                None => write_buf(bi, prev_offset, pack_buffer_pose(buf, skin, &mut scratch)?),
            }
        }
        state.settled = true;
        return Ok(());
    }
    let previous = state.last_skin.take();
    let mut packed = std::mem::take(&mut state.packed);
    state.settled = false;
    if let Some(previous) = previous {
        let cached = packed.len() == plan.buffers.len() && plan.buffers.iter().zip(&packed).all(|(buf, bytes)| bytes.len() == buf.extent);
        packed.resize_with(plan.buffers.len(), Vec::new);
        for (bi, buf) in plan.buffers.iter().enumerate() {
            if buf.extent == 0 {
                packed[bi].clear();
                continue;
            }
            let cur = pack_buffer_pose(buf, skin, &mut scratch)?;
            write_buf(bi, 0, cur);
            if cached {
                write_buf(bi, prev_offset, &packed[bi]);
                packed[bi].clear();
                packed[bi].extend_from_slice(cur);
            } else {
                packed[bi].clear();
                packed[bi].extend_from_slice(cur);
                let prev = pack_buffer_pose(buf, &previous, &mut scratch)?;
                write_buf(bi, prev_offset, prev);
            }
        }
        state.last_skin = Some(skin.clone());
    } else {
        packed.resize_with(plan.buffers.len(), Vec::new);
        for (bi, buf) in plan.buffers.iter().enumerate() {
            packed[bi].clear();
            if buf.extent == 0 {
                continue;
            }
            let cur = pack_buffer_pose(buf, skin, &mut scratch)?;
            write_buf(bi, 0, cur);
            write_buf(bi, prev_offset, cur);
            packed[bi].extend_from_slice(cur);
        }
        state.settled = true;
        state.last_skin = Some(skin.clone());
    }
    state.packed = packed;
    Ok(())
}

/// The unit's cb0 (bank root 0) and palettes (current pose, previous pose at entry 256), skipping writes whose
/// bytes did not change: cb0 equal to the last written rows; palettes when the pose equals the last written pose
/// and that write already had previous == current.
fn write_unit(gpu: &KindGpu, u: &mut Unit, root0: &[u8], skin: &Skin, ahead: Option<&Packed>, up: &mut crate::upload::Writer<'_>) -> Result<()> {
    need(root0.len() >= 1536, "bank root 0 of 1536 bytes")?;
    let plan = if u.shared_body_pose { &gpu.hair_palette_plan } else { &gpu.palette_plan };
    need(u.palettes.len() == plan.buffers.len(), "unit caster palette buffers match plan")?;
    if u.staged == 0 || u.last_cb0[..] != root0[..1536] {
        up.write(&u.cb0, 0, &root0[..1536]);
        u.last_cb0.copy_from_slice(&root0[..1536]);
    }
    if plan.buffers.is_empty() {
        return Ok(());
    }
    let buffers = &plan.buffers;
    if ahead.is_some_and(|p| p.copy(up, Set::Caster, buffers, u.palette_state.last_skin.as_ref(), |bi| &u.palettes[bi])) {
        u.palette_state = PaletteState { last_skin: Some(skin.clone()), settled: false, packed: Vec::new() };
        return Ok(());
    }
    write_palettes(plan, &mut u.palette_state, skin, |bi, offset, bytes| {
        up.write(&u.palettes[bi], offset, bytes);
    })
}

impl Unit {
    /// The renderer stage number of the last stage of this unit's caster.
    pub fn staged(&self) -> u64 {
        self.staged
    }
}

static LAST_DRAWS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static PRINTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The host's count of unit slice-1 caster draws of the frame (monsters, NPCs, companions, other players): kept for
/// [`last_draws`]; a console line at the first nonzero frame and then every 600 frames with draws.
pub fn note_frame(draws: usize) {
    use std::sync::atomic::Ordering;
    LAST_DRAWS.store(draws, Ordering::Relaxed);
    // The refusals of this frame's stage (the stage runs before the shadow pass).
    for (last, stage) in LAST_REFUSED.iter().zip(&STAGE_REFUSED) {
        last.store(stage.swap(0, Ordering::Relaxed), Ordering::Relaxed);
    }
    if draws > 0 {
        let k = PRINTED.fetch_add(1, Ordering::Relaxed);
        if k % 600 == 0 {
            println!("906 unit casters pf: {draws} slice-1 unit caster draws this frame (frame #{k} with draws)");
        }
    }
}
#[allow(clippy::declare_interior_mutable_const)]
const ZERO: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static STAGE_REFUSED: [std::sync::atomic::AtomicUsize; REFUSALS] = [ZERO; REFUSALS];
static LAST_REFUSED: [std::sync::atomic::AtomicUsize; REFUSALS] = [ZERO; REFUSALS];
/// The last frame's slice-1 caster refusals by [`Refusal`] order (no Shadow flag, corpse, invisible,
/// fading, keep-shadow dither).
pub fn last_refused() -> [usize; REFUSALS] {
    std::array::from_fn(|i| LAST_REFUSED[i].load(std::sync::atomic::Ordering::Relaxed))
}
static LAST_HELD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// The other players' held item slice-0 caster draws of the frame (receipt only).
pub fn note_held(draws: usize) {
    LAST_HELD.store(draws, std::sync::atomic::Ordering::Relaxed);
}
/// The last frame's other-player held item slice-0 caster draws.
pub fn last_held() -> usize {
    LAST_HELD.load(std::sync::atomic::Ordering::Relaxed)
}
static LAST_MONSTER_HELD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Records the last frame's monster-held item slice-0 caster draws.
pub fn note_monster_held(draws: usize) {
    LAST_MONSTER_HELD.store(draws, std::sync::atomic::Ordering::Relaxed);
}
/// The last frame's monster-held item slice-0 caster draws.
pub fn last_monster_held() -> usize {
    LAST_MONSTER_HELD.load(std::sync::atomic::Ordering::Relaxed)
}
/// The last frame's unit slice-1 caster draw count.
pub fn last_draws() -> usize {
    LAST_DRAWS.load(std::sync::atomic::Ordering::Relaxed)
}

// ---------------------------------------------------------------------------------------------------------------
// Which units cast a slice-1 shadow.
//
// - Fading (SOURCE, STATIC): a fading instance (opacity below 1) keeps its shadow passes only with its keep-shadow
//   bit (loaded from the model's `ghostShadows`); without it every shadow pass is removed while
//   it fades. With it the slice-1 dither caster (`ps_models_shadows_dither_p`) rejects by the opacity. Every installed
//   character model has `ghostShadows` false (724 of 724 entries), so a fading unit (a Ghostly champion at visibility
//   0.5, a see-through Fade unit) casts nothing. The source admission threshold (opacity >= 2^-23) refuses an
//   invisible unit.
// - No Shadow flag (PUBLIC legacy code reconstruction, redivivus c0c26ad `D2Client/Unit/Monster.cpp` init and
//   revive, `D2Client/Engine/Gfx.cpp` `DrawUnitShadows` / `GFX_DrawUnitShadow`; D2MOO `MONSTATS2FLAG_SHADOW`): a
//   monster whose monstats2 `Shadow` is 0 gets unit flag 0x20 and draws no shadow. Installed: wraith1..5,
//   willowisp1..4, invisopet, catapultspotter1..4 and others (22 rows). D2R parity: HYPOTHESIS.
// - Corpse (same reconstruction, `Monster.cpp` message 9 and the death-cycle end): the monster becomes a corpse
//   (dead mode) at the end of its death cycle and gets flag 0x20, so a corpse draws no shadow; the dying unit still
//   does. D2R parity: HYPOTHESIS (`D2R_UNIT_ADMIT_CORPSE=0` keeps corpses casting).
// - Invisible state (same reconstruction, `Gfx.cpp` STATE_invis, `Wall2.cpp` cull): an invisible unit draws neither
//   its body nor its shadow. The renderer feed carries no state list; this caster follows the body (a unit whose body
//   is not staged casts nothing).

/// The admission rules on (default) unless `D2R_UNIT_ADMIT=0`.
pub fn admit_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_UNIT_ADMIT").map_or(true, |v| v.trim() != "0"))
}

/// The corpse rule on (default) unless `D2R_UNIT_ADMIT_CORPSE=0`.
pub fn corpse_rule_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_UNIT_ADMIT_CORPSE").map_or(true, |v| v.trim() != "0"))
}

pub const REFUSALS: usize = 5;

/// Why a unit's slice-1 caster is not staged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoShadowFlag = 0,
    Corpse = 1,
    Invisible = 2,
    Fading = 3,
    /// A fading unit whose model keeps its shadow: the per-unit dither opacity is not built (no installed character
    /// model sets `ghostShadows`).
    KeepShadowDither = 4,
}
impl Refusal {
    pub fn why(self) -> &'static str {
        match self {
            Self::NoShadowFlag => "monstats2 Shadow is 0",
            Self::Corpse => "a corpse",
            Self::Invisible => "opacity below 2^-23 (or the server state invis)",
            Self::Fading => "fading without keep-shadow (ghostShadows false)",
            Self::KeepShadowDither => "fading with keep-shadow: per-unit dither opacity not built",
        }
    }
    pub fn source(self) -> &'static str {
        match self {
            Self::NoShadowFlag | Self::Corpse => "PUBLIC classic reconstruction, D2R parity HYPOTHESIS",
            Self::Invisible => "SOURCE, STATIC (threshold); the invis state: PUBLIC classic reconstruction, D2R parity HYPOTHESIS",
            Self::Fading => "SOURCE, STATIC",
            Self::KeepShadowDither => "UNRESOLVED, not reached by installed data",
        }
    }
}

/// One unit's admission inputs.
#[derive(Clone, Copy, Debug)]
pub struct Admit {
    pub shadow_flag: Option<bool>,
    pub corpse: bool,
    pub opacity: f32,
    pub keep_shadow: bool,
}

#[derive(Default)]
struct KindAdmit {
    shadow_flag: Option<bool>,
    keep_shadow: bool,
    frame: u64,
    refused: [usize; REFUSALS],
    told: u8,
}

/// The admission of one unit (module notes). `corpse_rule`: the corpse rule is applied.
pub fn admit(a: Admit, corpse_rule: bool) -> std::result::Result<(), Refusal> {
    if a.shadow_flag == Some(false) {
        return Err(Refusal::NoShadowFlag);
    }
    if corpse_rule && a.corpse {
        return Err(Refusal::Corpse);
    }
    if !(a.opacity >= f32::from_bits(0x34000000)) {
        return Err(Refusal::Invisible);
    }
    if a.opacity < 1. {
        return Err(if a.keep_shadow { Refusal::KeepShadowDither } else { Refusal::Fading });
    }
    Ok(())
}

/// The monstats2 row of a monstats id: the row named by its monstats `MonStatsEx` (as the classic loader
/// links them), else the id itself.
pub fn monstats2_row(monstats_txt: &str, id: &str) -> String {
    let mut lines = monstats_txt.lines();
    let Some(head) = lines.next() else { return id.to_owned() };
    let head: Vec<&str> = head.split('\t').collect();
    let (Some(id_c), Some(ex_c)) = (head.iter().position(|h| h.trim() == "Id"), head.iter().position(|h| h.trim() == "MonStatsEx")) else {
        return id.to_owned();
    };
    lines
        .map(|l| l.split('\t').collect::<Vec<_>>())
        .find(|r| r.get(id_c).is_some_and(|v| v.trim().eq_ignore_ascii_case(id)))
        .and_then(|r| r.get(ex_c).map(|v| v.trim().to_owned()))
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| id.to_owned())
}

/// The monstats2 `Shadow` flag of a row (`1` = casts; empty or `0` = no shadow); None without the row or
/// the column.
pub fn shadow_cell(monstats2_txt: &str, row: &str) -> Option<bool> {
    let mut lines = monstats2_txt.lines();
    let head: Vec<&str> = lines.next()?.split('\t').collect();
    let at = head.iter().position(|h| h.trim().eq_ignore_ascii_case("Shadow"))?;
    let cells: Vec<&str> = lines.map(|l| l.split('\t').collect::<Vec<_>>()).find(|r| r.first().is_some_and(|v| v.trim().eq_ignore_ascii_case(row)))?;
    Some(cells.get(at).is_some_and(|v| v.trim().parse::<i64>().is_ok_and(|n| n != 0)))
}

/// The installed monstats2 `Shadow` flag of a monstats id (tables read through `read`).
pub fn installed_shadow_flag(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, id: &str) -> Option<bool> {
    let row = match read("data/global/excel/monstats.txt") {
        Ok(b) => monstats2_row(&String::from_utf8_lossy(&b), id),
        Err(_) => id.to_owned(),
    };
    shadow_cell(&String::from_utf8_lossy(&read("data/global/excel/monstats2.txt").ok()?), &row)
}

/// The keep-shadow bit of a model entity: any ModelDefinitionComponent `ghostShadows` true (the loader reads
/// the literal boolean; missing = false).
pub fn keep_shadow(entity_json: &[u8]) -> bool {
    let text = String::from_utf8_lossy(entity_json);
    let mut rest = &text[..];
    while let Some(i) = rest.find("\"ghostShadows\"") {
        rest = &rest[i + 14..];
        let v = rest.trim_start().trim_start_matches(':').trim_start();
        if v.starts_with("true") {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn tables_synthetic() {
        let ms = "Id\tx\tMonStatsEx\nzombie1\t1\tzombie1\nuberdiablo\t2\tdiablo\nplain\t3\t\n";
        assert_eq!(monstats2_row(ms, "uberdiablo"), "diablo");
        assert_eq!(monstats2_row(ms, "plain"), "plain");
        assert_eq!(monstats2_row(ms, "missing"), "missing");
        let ms2 = "Id\tShadow\tLight\nzombie1\t1\t0\nwraith1\t\t1\nwisp\t0\t1\n";
        assert_eq!(shadow_cell(ms2, "zombie1"), Some(true));
        assert_eq!(shadow_cell(ms2, "wraith1"), Some(false));
        assert_eq!(shadow_cell(ms2, "wisp"), Some(false));
        assert_eq!(shadow_cell(ms2, "nobody"), None);
        assert!(!keep_shadow(br#"{"a":{"ghostShadows":false},"b":{"ghostShadows" : false}}"#));
        assert!(keep_shadow(br#"{"a":{"ghostShadows":false},"b":{"ghostShadows": true}}"#));
        assert!(!keep_shadow(br#"{"shadowMask":3}"#));
    }

    fn raw28_with_joints(joints: &[[u8; 4]]) -> Vec<u8> {
        let mut raw = vec![0u8; joints.len() * 28];
        for (i, j) in joints.iter().enumerate() {
            raw[i * 28 + 12..i * 28 + 16].copy_from_slice(j);
        }
        raw
    }

    fn make_pose(bones: usize, tag: f32) -> Skin {
        Arc::new((0..bones).map(|b| std::array::from_fn(|k| tag * 100.0 + (b as f32) * 16.0 + (k as f32) * 0.25)).collect())
    }

    fn assert_windows_match(
        plan: &PalettePlan,
        bufs: &[Vec<u8>],
        mesh_bones: &[&[u32]],
        cur: &[[f32; 16]],
        prev: &[[f32; 16]],
    ) {
        let mut expected_cur = Vec::new();
        let mut expected_prev = Vec::new();
        for (mi, bones) in mesh_bones.iter().enumerate() {
            let (bi, base) = plan.mesh_slots[mi];
            assert_eq!(base % crate::palette_pack::ALIGN, 0, "mesh {mi} alignment");
            let window = &bufs[bi][base..base + crate::palette_pack::WINDOW];
            if bones.is_empty() {
                assert!(window.iter().all(|&b| b == 0), "empty-bones mesh {mi} stays zero");
                continue;
            }
            crate::map_hair::palette_rows(cur, bones, &mut expected_cur).unwrap();
            crate::map_hair::palette_rows(prev, bones, &mut expected_prev).unwrap();
            assert_eq!(&window[..expected_cur.len()], &expected_cur[..], "mesh {mi} current");
            let p = crate::palette_pack::PREV;
            assert_eq!(&window[p..p + expected_prev.len()], &expected_prev[..], "mesh {mi} previous");
        }
    }

    fn run_write(plan: &PalettePlan, state: &mut PaletteState, bufs: &mut [Vec<u8>], pose: &Skin) -> Vec<(usize, u64, usize)> {
        let mut writes = Vec::new();
        write_palettes(plan, state, pose, |bi, offset, bytes| {
            let off = offset as usize;
            bufs[bi][off..off + bytes.len()].copy_from_slice(bytes);
            writes.push((bi, offset, bytes.len()));
        })
        .unwrap();
        writes
    }

    #[test]
    fn palette_plan_dedup_pack_and_write_lifecycle() {
        let raw3 = raw28_with_joints(&[[0, 1, 2, 0]]);
        let raw1 = raw28_with_joints(&[[0, 0, 0, 0]]);
        let b0 = [0u32, 3, 7];
        let b1 = [2u32];
        let b3 = [1u32, 4, 5];
        let inputs: [(&[u8], &[u32]); 5] = [
            (&raw3, &b0),
            (&raw1, &b1),
            (&raw3, &b0),
            (&raw3, &b3),
            (&raw1, &b1),
        ];
        let mesh_bones: [&[u32]; 5] = [&b0, &b1, &b0, &b3, &b1];

        let unpacked = PalettePlan::build(&inputs, false, false).unwrap();
        assert_eq!(unpacked.buffers.len(), 3, "5 meshes with 2 duplicates dedup to 3 buffers");
        assert_eq!(unpacked.mesh_slots[0], unpacked.mesh_slots[2]);
        assert_eq!(unpacked.mesh_slots[1], unpacked.mesh_slots[4]);

        let packed = PalettePlan::build(&inputs, true, true).unwrap();
        assert_eq!(packed.buffers.len(), 1, "3 unique small palettes pack into 1 buffer");
        assert_eq!(packed.mesh_slots[0], packed.mesh_slots[2]);
        assert_eq!(packed.mesh_slots[1], packed.mesh_slots[4]);
        assert!(packed.buffers[0].extent <= crate::palette_pack::PREV);

        let mut bufs: Vec<Vec<u8>> = packed.buffers.iter().map(|b| vec![0u8; b.size]).collect();
        let mut state = PaletteState::default();
        let p0 = make_pose(8, 1.0);
        let p1 = make_pose(8, 2.0);
        let p2 = make_pose(8, 3.0);

        // Initial write: current and previous both equal P0 (2 writes total, not 10).
        let w = run_write(&packed, &mut state, &mut bufs, &p0);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].1, 0);
        assert_eq!(w[1].1, crate::palette_pack::PREV as u64);
        assert_windows_match(&packed, &bufs, &mesh_bones, &p0, &p0);

        // Repeated pose while already settled: 0 writes.
        assert!(run_write(&packed, &mut state, &mut bufs, &p0).is_empty());

        // Moving pose P1: current = P1, previous = P0.
        let w = run_write(&packed, &mut state, &mut bufs, &p1);
        assert_eq!(w.len(), 2);
        assert_windows_match(&packed, &bufs, &mesh_bones, &p1, &p0);

        // Next moving pose P2: current = P2, previous = P1.
        let w = run_write(&packed, &mut state, &mut bufs, &p2);
        assert_eq!(w.len(), 2);
        assert_windows_match(&packed, &bufs, &mesh_bones, &p2, &p1);

        // Settling frame (same pose P2): writes only previous at PREV (1 write).
        let w = run_write(&packed, &mut state, &mut bufs, &p2);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].1, crate::palette_pack::PREV as u64);
        assert_windows_match(&packed, &bufs, &mesh_bones, &p2, &p2);

        // Settled frame: 0 writes.
        assert!(run_write(&packed, &mut state, &mut bufs, &p2).is_empty());
    }

    #[test]
    fn palette_plan_multipack_and_fallbacks() {
        // Dedup reduces repeated palettes before packing so 8 meshes fit in 1 bucket.
        let b_a: Vec<u32> = (0..82).collect();
        let b_b: Vec<u32> = (0..9).collect();
        let b_c: Vec<u32> = (0..30).collect();
        let b_d: Vec<u32> = (0..44).collect();
        let r_a = raw28_with_joints(&[[0, 1, 80, 81]]);
        let r_b = raw28_with_joints(&[[0, 2, 7, 8]]);
        let r_c = raw28_with_joints(&[[0, 10, 20, 29]]);
        let r_d = raw28_with_joints(&[[0, 15, 30, 43]]);
        let repeated: [(&[u8], &[u32]); 8] = [
            (&r_a, &b_a), (&r_b, &b_b), (&r_c, &b_c), (&r_d, &b_d),
            (&r_a, &b_a), (&r_b, &b_b), (&r_c, &b_c), (&r_d, &b_d),
        ];
        let dedup_packed = PalettePlan::build(&repeated, true, true).unwrap();
        assert_eq!(dedup_packed.buffers.len(), 1);

        // Distinct palettes exceeding PREV (340 bones total) pack into 2 multi-pack buckets.
        let m0: Vec<u32> = (0..100).collect();
        let m1: Vec<u32> = (1..101).collect();
        let m2: Vec<u32> = (2..82).collect();
        let m3: Vec<u32> = (3..63).collect();
        let r100 = raw28_with_joints(&[[0, 50, 99, 1]]);
        let r80 = raw28_with_joints(&[[0, 40, 79, 2]]);
        let r60 = raw28_with_joints(&[[0, 30, 59, 3]]);
        let big_inputs: [(&[u8], &[u32]); 4] = [(&r100, &m0), (&r100, &m1), (&r80, &m2), (&r60, &m3)];
        let big_bones: [&[u32]; 4] = [&m0, &m1, &m2, &m3];
        let mp = PalettePlan::build(&big_inputs, true, true).unwrap();
        assert_eq!(mp.buffers.len(), 2);
        let no_mp = PalettePlan::build(&big_inputs, true, false).unwrap();
        assert_eq!(no_mp.buffers.len(), 4);

        let mut bufs: Vec<Vec<u8>> = mp.buffers.iter().map(|b| vec![0u8; b.size]).collect();
        let mut state = PaletteState::default();
        let p0 = make_pose(105, 1.0);
        let p1 = make_pose(105, 2.0);
        assert_eq!(run_write(&mp, &mut state, &mut bufs, &p0).len(), 4);
        assert_windows_match(&mp, &bufs, &big_bones, &p0, &p0);
        assert_eq!(run_write(&mp, &mut state, &mut bufs, &p1).len(), 4);
        assert_windows_match(&mp, &bufs, &big_bones, &p1, &p0);

        // Out-of-range joint keeps its palette standalone (still deduped) and empty-bones mesh
        // gets a zeroed buffer with 0 writes, while valid non-empty meshes still pack together.
        let ok2 = raw28_with_joints(&[[0, 1, 0, 1]]);
        let bad2 = raw28_with_joints(&[[0, 1, 2, 0]]);
        let ok3 = raw28_with_joints(&[[0, 1, 2, 0]]);
        let shared_bad = [0u32, 1];
        let empty: [u32; 0] = [];
        let good_a = [2u32, 3];
        let good_b = [4u32, 5, 6];
        let mixed: [(&[u8], &[u32]); 5] = [
            (&ok2, &shared_bad),
            (&bad2, &shared_bad),
            (&ok2, &empty),
            (&ok2, &good_a),
            (&ok3, &good_b),
        ];
        let mixed_bones: [&[u32]; 5] = [&shared_bad, &shared_bad, &empty, &good_a, &good_b];
        let plan = PalettePlan::build(&mixed, true, true).unwrap();
        assert_eq!(plan.buffers.len(), 3, "1 packed (meshes 3+4) + 1 standalone deduped (0+1) + 1 empty (2)");
        assert_eq!(plan.mesh_slots[0], plan.mesh_slots[1]);
        assert_eq!(plan.mesh_slots[0].1, 0);
        assert_eq!(plan.buffers[plan.mesh_slots[2].0].extent, 0);
        assert_eq!(plan.mesh_slots[3].0, plan.mesh_slots[4].0);

        let mut bufs: Vec<Vec<u8>> = plan.buffers.iter().map(|b| vec![0u8; b.size]).collect();
        let mut state = PaletteState::default();
        let q0 = make_pose(8, 1.0);
        let q1 = make_pose(8, 2.0);
        let w = run_write(&plan, &mut state, &mut bufs, &q0);
        assert_eq!(w.len(), 4, "2 non-empty buffers x 2 (current + previous); empty buffer skipped");
        assert_windows_match(&plan, &bufs, &mixed_bones, &q0, &q0);
        // Out-of-range joint entry 2 in the standalone buffer remains zero.
        let (bad_bi, _) = plan.mesh_slots[1];
        assert!(bufs[bad_bi][2 * 48..3 * 48].iter().all(|&b| b == 0));
        let _ = run_write(&plan, &mut state, &mut bufs, &q1);
        assert_windows_match(&plan, &bufs, &mixed_bones, &q1, &q0);

        // Validation errors: >256 palette entries, out-of-bounds bone, non-finite matrix.
        let too_many: Vec<u32> = (0..=PREVIOUS_ENTRY as u32).collect();
        assert!(PalettePlan::build(&[(&ok2, &too_many)], true, true).is_err());
        let short_pose = make_pose(2, 1.0);
        assert!(write_palettes(&plan, &mut state, &short_pose, |_, _, _| {}).is_err());
        assert!(state.last_skin.is_none() && !state.settled);
        let mut nan_pose = make_pose(8, 1.0);
        Arc::make_mut(&mut nan_pose)[2][0] = f32::NAN;
        assert!(write_palettes(&plan, &mut state, &nan_pose, |_, _, _| {}).is_err());
        assert!(state.last_skin.is_none() && !state.settled);
    }

    /// The writer before the packed previous palette was kept: both poses packed from scratch.
    fn reference_write_palettes(
        plan: &PalettePlan,
        last_skin: &mut Option<Vec<[f32; 16]>>,
        settled: &mut bool,
        skin: &[[f32; 16]],
        mut write_buf: impl FnMut(usize, u64, &[u8]),
    ) -> Result<()> {
        let same = last_skin.as_deref() == Some(skin);
        if same && *settled {
            return Ok(());
        }
        let prev_offset = crate::palette_pack::PREV as u64;
        let mut scratch = [0u8; crate::palette_pack::PREV];
        if same {
            for (bi, buf) in plan.buffers.iter().enumerate() {
                if buf.extent == 0 {
                    continue;
                }
                write_buf(bi, prev_offset, pack_buffer_pose(buf, skin, &mut scratch)?);
            }
            *settled = true;
            return Ok(());
        }
        let previous = last_skin.take();
        *settled = false;
        if let Some(mut previous) = previous {
            for (bi, buf) in plan.buffers.iter().enumerate() {
                if buf.extent == 0 {
                    continue;
                }
                write_buf(bi, 0, pack_buffer_pose(buf, skin, &mut scratch)?);
                write_buf(bi, prev_offset, pack_buffer_pose(buf, &previous, &mut scratch)?);
            }
            previous.clear();
            previous.extend_from_slice(skin);
            *last_skin = Some(previous);
        } else {
            for (bi, buf) in plan.buffers.iter().enumerate() {
                if buf.extent == 0 {
                    continue;
                }
                let cur = pack_buffer_pose(buf, skin, &mut scratch)?;
                write_buf(bi, 0, cur);
                write_buf(bi, prev_offset, cur);
            }
            *settled = true;
            *last_skin = Some(skin.to_vec());
        }
        Ok(())
    }

    /// Every write of `write_palettes`, in order, with its bytes.
    fn collect_writes(run: impl FnOnce(&mut dyn FnMut(usize, u64, &[u8])) -> Result<()>) -> Result<Vec<(usize, u64, Vec<u8>)>> {
        let mut writes = Vec::new();
        run(&mut |bi, offset, bytes| writes.push((bi, offset, bytes.to_vec())))?;
        Ok(writes)
    }

    fn plans() -> Vec<(PalettePlan, usize)> {
        let raw = raw28_with_joints(&[[0, 1, 2, 0]]);
        let (a, b, c) = ([0u32, 3, 7], [2u32], [1u32, 4, 5]);
        let small: [(&[u8], &[u32]); 4] = [(&raw, &a), (&raw, &b), (&raw, &a), (&raw, &c)];
        let empty: [u32; 0] = [];
        let with_empty: [(&[u8], &[u32]); 3] = [(&raw, &a), (&raw, &empty), (&raw, &c)];
        let (m0, m1, m2): (Vec<u32>, Vec<u32>, Vec<u32>) = ((0..100).collect(), (1..101).collect(), (2..82).collect());
        let r100 = raw28_with_joints(&[[0, 50, 99, 1]]);
        let r80 = raw28_with_joints(&[[0, 40, 79, 2]]);
        let big: [(&[u8], &[u32]); 3] = [(&r100, &m0), (&r100, &m1), (&r80, &m2)];
        vec![
            (PalettePlan::build(&small, false, false).unwrap(), 8),
            (PalettePlan::build(&small, true, true).unwrap(), 8),
            (PalettePlan::build(&with_empty, true, true).unwrap(), 8),
            (PalettePlan::build(&big, true, true).unwrap(), 105),
            (PalettePlan::build(&big, true, false).unwrap(), 105),
        ]
    }

    /// The pose sequence of a moving, settling, repeating and reversing unit.
    fn sequence(bones: usize) -> Vec<Skin> {
        let tags = [1.0, 1.0, 2.0, 3.0, 3.0, 3.0, 4.0, 3.0, 5.0, 5.0, 1.0];
        tags.iter().map(|&t| make_pose(bones, t)).collect()
    }

    #[test]
    fn packed_previous_palette_writes_the_bytes_of_the_scratch_packing() {
        for (plan, bones) in plans() {
            let mut state = PaletteState::default();
            let (mut last_skin, mut settled) = (None, false);
            for (frame, pose) in sequence(bones).iter().enumerate() {
                let got = collect_writes(|w| write_palettes(&plan, &mut state, pose, w)).unwrap();
                let want = collect_writes(|w| reference_write_palettes(&plan, &mut last_skin, &mut settled, pose, w)).unwrap();
                assert_eq!(got, want, "frame {frame}");
                assert_eq!((state.last_skin.as_deref(), state.settled), (last_skin.as_ref(), settled), "state frame {frame}");
                if let Some(packed) = state.packed_for(&plan) {
                    let mut scratch = [0u8; crate::palette_pack::PREV];
                    for (bi, buf) in plan.buffers.iter().enumerate() {
                        let expect: &[u8] = if buf.extent == 0 { &[] } else { pack_buffer_pose(buf, pose, &mut scratch).unwrap() };
                        assert_eq!(packed[bi], expect, "packed cache of buffer {bi} frame {frame}");
                    }
                } else {
                    panic!("frame {frame}: a successful write keeps the packed cache");
                }
            }
        }
    }

    /// A moved pose packed ahead gives the writes of `write_palettes` in the same order; a held one is left to it.
    #[test]
    fn palettes_packed_ahead_are_the_writes_of_the_stage() {
        for (plan, bones) in plans() {
            let mut state = PaletteState::default();
            let (mut bytes, mut moved) = (Vec::new(), 0);
            for (frame, pose) in sequence(bones).iter().enumerate() {
                let last = state.last_skin.clone();
                let ahead = last.as_ref().map(|last| {
                    let mut p = Plan::default();
                    p.add(Set::Caster, &plan.buffers, Some(last));
                    p.pack(pose, &mut bytes)
                });
                let got = ahead.as_ref().and_then(|p| p.writes(Set::Caster, &plan.buffers, last.as_ref())).map(|w| w.map(|(bi, at, r)| (bi, at, bytes[r].to_vec())).collect::<Vec<_>>());
                let want = collect_writes(|w| write_palettes(&plan, &mut state, pose, w)).unwrap();
                assert_eq!(got.is_some(), last.is_some_and(|l| l != *pose), "frame {frame}");
                if let Some(got) = got {
                    assert_eq!(got, want, "frame {frame}");
                    assert!(!state.settled);
                    state.packed.clear();
                    moved += 1;
                }
            }
            assert_eq!(moved, 6);
        }
    }

    #[test]
    fn missing_or_mismatched_packed_cache_falls_back_to_packing_the_previous_pose() {
        for (plan, bones) in plans() {
            let mut state = PaletteState::default();
            let (mut last_skin, mut settled) = (None, false);
            for (frame, pose) in sequence(bones).iter().enumerate() {
                match frame % 3 {
                    0 => state.packed.clear(),
                    1 => state.packed.push(vec![1, 2, 3]),
                    _ => {
                        if let Some(first) = state.packed.iter_mut().find(|b| !b.is_empty()) {
                            first.pop();
                        }
                    }
                }
                let got = collect_writes(|w| write_palettes(&plan, &mut state, pose, w)).unwrap();
                let want = collect_writes(|w| reference_write_palettes(&plan, &mut last_skin, &mut settled, pose, w)).unwrap();
                assert_eq!(got, want, "frame {frame}");
            }
            let last = make_pose(bones, 9.0);
            let got = collect_writes(|w| write_palettes(&plan, &mut state, &last, w)).unwrap();
            let want = collect_writes(|w| reference_write_palettes(&plan, &mut last_skin, &mut settled, &last, w)).unwrap();
            assert_eq!(got, want);
            assert!(state.packed_for(&plan).is_some(), "a pose change rebuilds the cache");
        }
    }

    #[test]
    fn a_failed_write_drops_the_packed_cache_with_the_last_pose() {
        let (plan, bones) = plans().remove(1);
        let mut state = PaletteState::default();
        write_palettes(&plan, &mut state, &make_pose(bones, 1.0), |_, _, _| {}).unwrap();
        write_palettes(&plan, &mut state, &make_pose(bones, 2.0), |_, _, _| {}).unwrap();
        assert!(state.packed_for(&plan).is_some());
        assert!(write_palettes(&plan, &mut state, &make_pose(2, 3.0), |_, _, _| {}).is_err());
        assert!(state.last_skin.is_none() && !state.settled && state.packed.is_empty());
        // The next write is a first write again: current and previous both the new pose.
        let writes = collect_writes(|w| write_palettes(&plan, &mut state, &make_pose(bones, 4.0), w)).unwrap();
        assert_eq!(writes.len(), 2 * plan.buffers.iter().filter(|b| b.extent != 0).count());
        assert!(writes.chunks(2).all(|pair| pair[0].2 == pair[1].2 && pair[0].1 == 0 && pair[1].1 == crate::palette_pack::PREV as u64));
    }

    #[test]
    fn merge_draws_coalesces_contiguous_matching_runs() {
        let draws = vec![
            Draw { first: 0, count: 6, pipeline: 0, ps: None },
            Draw { first: 6, count: 12, pipeline: 0, ps: None },
            Draw { first: 18, count: 6, pipeline: 1, ps: None },
            Draw { first: 24, count: 6, pipeline: 1, ps: None },
            Draw { first: 40, count: 6, pipeline: 1, ps: None },
        ];
        let merged: Vec<(u32, u32, usize)> = merge_draws(draws).into_iter().map(|d| (d.first, d.count, d.pipeline)).collect();
        assert_eq!(merged, vec![(0, 18, 0), (18, 12, 1), (40, 6, 1)]);
    }

}
