//! The GlassMaterial groups of the placed map models (Act II town street
//! lanterns and building props, Act I town potions, Baal's lair crystals, ice cave columns and walls, Act IV damage
//! floors, Worldstone Keep globes: the 105 `data/hd/env` models of the glass scan), drawn by the glass pass
//! (`map_glass`) with the object and item glass.
//!
//! The map Standard path never draws them (window admission keeps the Standard and Foliage families only), so before
//! this port they were not drawn at all. This loader follows the lava pass (`map_lava`), the map forward surface
//! with the same inputs:
//! * placements: `forward_places(GLASS)` of the plan (the catalogue record names GlassMaterial);
//! * geometry, b4 block, keys and maps: the placed original `.model` (`d2r_map` `glass::read_glass_env_model`,
//!   static raw20 rows; the constructor's block, keys and slot order, STATIC as for the item glass);
//! * frame / camera / light roots: the canonical bank setter over the donor window's bank (`map_actor` donor
//!   rule of the placement's position, HOST POLICY as the lava and water passes); PS b2 = steady-state root 16 of
//!   the first staged bank, b6 = root 20 of the placement's source bank; t4 / t5 / t8 the Standard light grid;
//!   t34 / t37 the donor window's images;
//! * raster: the placement's mirror selector picks the mirrored variant (cull FRONT) of the glass pipeline, as every
//!   model pass does (`map_standard::mirrored_primitive`).
//!
//! Memory: one vertex / index buffer per mesh and one b4 buffer per group (shared by every placement of the model),
//! one view per map path; per bound placement one source bank and one root-16 buffer. Off: `D2R_GLASS_ENV=0`.
use crate::forward_view as fv;
use crate::map_actor::glass::{GlassDraw, GlassMaterialGpu, GlassSource};
use crate::map_actor::{TERRAIN_DONOR, TerrainWindows, actor_source_bank, donor_inputs, upload_textures_at};
use crate::map_lava::{box_culled, lava_cull_extent_on, water_lava_fast_on, xz_culled};
use crate::map_standard::{StandardPipeline, StandardWindow, mirror_selector, steady_state_root16};
use crate::map_terrain::{BANK_BYTES, BankRing};
use crate::map_water::f32_world;
use crate::{Error, Result, need};
use d2r_assets::texture::{TextureQuality, read_texture};
use d2r_map::generation::window_packets::glass as gl;
use d2r_map::generation::window_packets::water_materials::ForwardPlace;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use wgpu::util::DeviceExt;

fn bad(e: impl ToString) -> Error {
    Error::Invalid(format!("glass env: {}", e.to_string()))
}
type Read<'a> = dyn FnMut(&str) -> Result<Vec<u8>> + 'a;

#[cfg(test)]
mod texture_tests;

// Environment glass uses the same individual material maps and sampler bias as item
// glass. The donor cubemap and lighting LUT are separate resources.
fn upload_map(
    device: &wgpu::Device, queue: &wgpu::Queue, read: &mut Read<'_>, path: &str, quality: TextureQuality,
) -> Result<wgpu::TextureView> {
    let texture = read_texture(&read(path)?)?;
    let mut views = upload_textures_at(device, queue, &[(path.to_owned(), texture)], quality)?;
    views.pop().map(|(_, view)| view).ok_or_else(|| bad(format!("missing view for {path}")))
}

/// Whether the map environment glass loads (`D2R_GLASS_ENV=0`: not loaded; the object and item glass stays).
pub fn glass_env_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::map_actor::glass::glass_on() && std::env::var("D2R_GLASS_ENV").map_or(true, |v| v.trim() != "0"))
}

struct Mesh {
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
}
struct Group {
    mesh: usize,
    first: u32,
    count: u32,
    layer: u32,
    material: Arc<GlassMaterialGpu>,
    section_box: Option<fv::Box3>,
}
struct Model {
    meshes: Vec<Mesh>,
    groups: Vec<Group>,
    /// Model-space position box of every raw20 row (the drawn-window cull, as the lava pass).
    aabb: Option<([f32; 3], [f32; 3])>,
}
struct Bound {
    donor: String,
    source_bank: Vec<u8>,
    source: Arc<GlassSource>,
}
struct Placement {
    model: String,
    world: [f32; 16],
    visible: u32,
    entity: String,
    mirrored: bool,
    xz: Option<[f32; 4]>,
    boxes: Vec<Option<fv::Box3>>,
    bound: Option<Bound>,
}

/// The map's glass placements and their staged draws of this frame.
pub struct GlassEnv {
    models: BTreeMap<String, Model>,
    places: Vec<Placement>,
    ring: BankRing,
    shared_frame: crate::shared_bank::Frame,
    staged: Vec<GlassDraw>,
    withheld: Vec<String>,
    logged: bool,
    pub receipt: Value,
}

fn cb4_bytes(rows: &[[f32; 4]; 4]) -> Vec<u8> {
    let mut b = vec![0u8; 1536];
    for (i, v) in rows.iter().flatten().enumerate() {
        b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    b
}

impl GlassEnv {
    /// `read`: installed original files (models, textures); `places`: the GlassMaterial placements of the plan.
    pub fn load(device: &wgpu::Device, queue: &wgpu::Queue, read: &mut Read<'_>, places: &[ForwardPlace]) -> Result<Self> {
        let t0 = std::time::Instant::now();
        let mut withheld = vec![];
        let mut paths: Vec<String> = places.iter().map(|p| p.model.clone()).collect();
        paths.sort();
        paths.dedup();
        let mut views: BTreeMap<String, Option<wgpu::TextureView>> = BTreeMap::new();
        let mut models = BTreeMap::new();
        let mut model_rows = vec![];
        for path in &paths {
            let parsed = read(path).map_err(|e| e.to_string()).and_then(|b| gl::read_glass_env_model(path, &b).map_err(|e| e.0));
            let m = match parsed {
                Ok(m) => m,
                Err(e) => {
                    withheld.push(format!("{path}: {e}"));
                    continue;
                }
            };
            withheld.extend(m.withheld.iter().cloned());
            let mut meshes = vec![];
            let mut groups = vec![];
            let mut aabb: Option<([f32; 3], [f32; 3])> = None;
            for mesh in &m.meshes {
                let mut points = Vec::with_capacity(mesh.raw.len() / 20);
                for row in mesh.raw.chunks_exact(20) {
                    let q = crate::map_shadows::decode_position(row);
                    points.push(q);
                    let (lo, hi) = aabb.get_or_insert((q, q));
                    for k in 0..3 {
                        lo[k] = lo[k].min(q[k]);
                        hi[k] = hi[k].max(q[k]);
                    }
                }
                let mi = meshes.len();
                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1211 env glass raw20"), contents: &mesh.raw, usage: wgpu::BufferUsages::VERTEX });
                let ib_bytes: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
                let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1211 env glass indices"), contents: &ib_bytes, usage: wgpu::BufferUsages::INDEX });
                meshes.push(Mesh { vb, ib });
                'group: for (g, maps) in &mesh.groups {
                    let mut images = vec![];
                    for (slot, p) in maps {
                        let v = views.entry(p.clone()).or_insert_with(|| match upload_map(device, queue, read, p, TextureQuality::startup()) {
                            Ok(v) => Some(v),
                            Err(e) => {
                                withheld.push(format!("texture {p}: {e}"));
                                None
                            }
                        });
                        match v {
                            Some(v) => images.push((*slot, v.clone())),
                            None => {
                                withheld.push(format!("{path} {} group {}: map {p} not uploaded", mesh.name, g.group));
                                continue 'group;
                            }
                        }
                    }
                    let rows = g.cb4_rows();
                    let cb4 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1211 env glass b4"), contents: &cb4_bytes(&rows), usage: wgpu::BufferUsages::UNIFORM });
                    model_rows.push(json!({"model": path, "mesh": mesh.name, "group": g.group, "first": g.first_index, "count": g.index_count, "vs_key": g.vs_key(), "ps_key": g.ps_key(), "maps": maps, "b4": rows}));
                    let material = Arc::new(GlassMaterialGpu { vs_key: g.vs_key(), ps_key: g.ps_key(), cb4, images, label: format!("{path} {} @{}", mesh.name, g.first_index) });
                    let section_box = mesh.indices.get(g.first_index as usize..(g.first_index + g.index_count) as usize).and_then(|i| fv::section_box(&points, i));
                    groups.push(Group { mesh: mi, first: g.first_index, count: g.index_count, layer: mesh.render_layer, material, section_box });
                }
            }
            if !groups.is_empty() {
                models.insert(path.clone(), Model { meshes, groups, aabb });
            }
        }
        let mut list = vec![];
        for p in places {
            let Some(m) = models.get(&p.model) else { continue };
            if !m.groups.iter().any(|g| p.visible & g.layer != 0) {
                withheld.push(format!("{} at {:?}: no visible glass group", p.model, [p.world[3][0], p.world[3][2]]));
                continue;
            }
            let world = f32_world(&p.world);
            let xz = m.aabb.map(|b| crate::map_water::world_xz_box(&world, b));
            let boxes = m.groups.iter().map(|g| g.section_box.as_ref().map(|b| fv::placed_box(&world, b, 0.))).collect();
            list.push(Placement { model: p.model.clone(), world, visible: p.visible, entity: p.entity.clone(), mirrored: mirror_selector(&world), xz, boxes, bound: None });
        }
        let ring = BankRing::new(device, 3, list.len().max(1) as u32)?;
        for w in &withheld {
            println!("1211 env glass WITHHELD: {w}");
        }
        let mirrored = list.iter().filter(|p| p.mirrored).count();
        let receipt = json!({
            "placements": list.len(), "mirrored_placements": mirrored, "models": models.len(), "maps": views.values().filter(|v| v.is_some()).count(),
            "groups": model_rows, "withheld": withheld,
            "static": ["geometry, b4 block, keys and maps from the placed original .model (constructor layout)", "raster: cull BACK, the mirrored placements cull FRONT"],
            "host_policy": ["donor window bank (frame / camera / light roots) = map_actor donor rule of the placement's position, as the lava pass",
                "PS b2 = steady-state root 16 of the first staged bank, b6 = root 20 of the placement's source bank"],
            "load_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        println!("1211 env glass: {} placements ({mirrored} mirrored), {} models, {} maps, {} WITHHELD, load {:.0} ms",
            list.len(), models.len(), views.values().filter(|v| v.is_some()).count(), withheld.len(), t0.elapsed().as_secs_f64() * 1e3);
        Ok(Self { models, places: list, ring, shared_frame: Default::default(), staged: vec![], withheld, logged: false, receipt })
    }

    fn bind(&self, device: &wgpu::Device, standard: &StandardPipeline, donor: String, source_bank: Vec<u8>, first_bank: &[u8], images: &[(u32, wgpu::TextureView)]) -> Result<Bound> {
        need(first_bank.len() == BANK_BYTES && source_bank.len() == BANK_BYTES, "whole28 banks")?;
        let source = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1211 env glass donor source bank (root 20)"), contents: &source_bank, usage: wgpu::BufferUsages::UNIFORM });
        let r16 = steady_state_root16(&first_bank[16 * 1536..17 * 1536]);
        let root16 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1211 env glass root16"), contents: &r16, usage: wgpu::BufferUsages::UNIFORM });
        let source = Arc::new(GlassSource { ring: self.ring.buffer.clone(), source, root16, lights: standard.lights.clone(), donor_images: images.to_vec() });
        Ok(Bound { donor, source_bank, source })
    }

    /// Stage this frame's glass placements within `cull_xz` (the padded drawn-window envelope of the lava pass) and
    /// keep their draws for [`Self::take_draws`].
    #[allow(clippy::too_many_arguments)]
    pub fn stage_culled(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        frame_ordinal: u64,
        cull_xz: Option<[f32; 4]>,
    ) -> Result<()> {
        self.stage_culled_clip(device, queue, standard, bank, windows, terrain, frame_ordinal, cull_xz, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stage_culled_clip(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        frame_ordinal: u64,
        cull_xz: Option<[f32; 4]>,
        clip: Option<&crate::map_viewer::M4>,
    ) -> Result<()> {
        let fast = water_lava_fast_on();
        let cull = cull_xz.filter(|_| fast);
        let extent = lava_cull_extent_on();
        self.ring.begin_frame(frame_ordinal);
        self.staged.clear();
        self.shared_frame.clear_keep_cap();
        let mut r0_buf = [0u8; 1536];
        let mut staged_places = 0usize;
        let mut donors = fv::Donors::default();
        for i in 0..self.places.len() {
            let world = self.places[i].world;
            let origin_out = xz_culled(&world, cull);
            let out = if extent {
                match (self.places[i].xz, cull) {
                    (Some(b), Some(c)) => box_culled(b, c),
                    _ => origin_out,
                }
            } else {
                origin_out
            };
            if out {
                continue;
            }
            let cur_donor = self.places[i].bound.as_ref().map(|b| b.donor.as_str());
            let Some(key) = donors.of([world[12], 0., world[14]], cur_donor, windows, terrain) else { continue };
            if cur_donor != Some(key) {
                let key = key.to_owned();
                let (donor, images) = donor_inputs(&key, windows, terrain)?;
                if key.starts_with(TERRAIN_DONOR) && !self.logged {
                    println!("1211 env glass donor HOST POLICY: {key} for {} (no bound Standard window with a draw)", self.places[i].model);
                    self.logged = true;
                }
                let sb = actor_source_bank(&donor, &world)?;
                let first = bank(&sb)?;
                let b = self.bind(device, standard, key, sb, &first, &images)?;
                self.places[i].bound = Some(b);
            }
            if !self.places[i].boxes.iter().any(|b| fv::seen(b, clip)) {
                continue;
            }
            let b = self.places[i].bound.as_ref().ok_or_else(|| bad("bound placement"))?;
            let (r0, frame) = match fast.then(|| self.shared_frame.get(&b.donor, &b.source_bank, || Err(bad("first"))).ok().flatten()).flatten() {
                Some((sb, frame_off)) => {
                    crate::shared_bank::unit_root0_into(&b.source_bank, &world, &sb, &mut r0_buf)?;
                    (self.ring.stage_root(&r0_buf)?, frame_off)
                }
                None => {
                    let cur = bank(&b.source_bank)?;
                    let off = self.ring.stage(&cur)?;
                    if fast {
                        let _ = self.shared_frame.get(&b.donor, &b.source_bank, || Ok((cur, off)));
                    }
                    (off, off)
                }
            };
            staged_places += 1;
            let p = &self.places[i];
            let Some(m) = self.models.get(&p.model) else { continue };
            for (g, _) in m.groups.iter().zip(&p.boxes).filter(|(g, b)| p.visible & g.layer != 0 && fv::seen(b, clip)) {
                let mesh = &m.meshes[g.mesh];
                self.staged.push(GlassDraw {
                    vb: mesh.vb.clone(),
                    ib: mesh.ib.clone(),
                    first: g.first,
                    count: g.count,
                    material: g.material.clone(),
                    source: b.source.clone(),
                    root0: r0,
                    frame,
                    mirrored: p.mirrored,
                });
            }
        }
        if !fast || staged_places > 0 {
            self.ring.flush(queue);
        }
        Ok(())
    }

    /// This frame's staged draws (taken once by the glass pass).
    pub fn take_draws(&mut self) -> Vec<GlassDraw> {
        std::mem::take(&mut self.staged)
    }
    pub fn placements(&self) -> usize {
        self.places.len()
    }
    /// Check aid: each placement's model and world position (x, z of the placement matrix).
    pub fn centres(&self) -> impl Iterator<Item = (&str, [f32; 2])> + '_ {
        self.places.iter().map(|p| (p.model.as_str(), [p.world[12], p.world[14]]))
    }
    pub fn withheld(&self) -> &[String] {
        &self.withheld
    }
    /// Receipt with the bound placements.
    pub fn report(&self) -> Value {
        let mut r = self.receipt.clone();
        r["bound"] = self
            .places
            .iter()
            .filter(|p| p.bound.is_some())
            .map(|p| json!({"model": p.model, "entity": p.entity, "at": [p.world[12], p.world[13], p.world[14]], "mirrored": p.mirrored, "donor": p.bound.as_ref().map(|b| b.donor.clone())}))
            .collect::<Vec<_>>()
            .into();
        r
    }
}
