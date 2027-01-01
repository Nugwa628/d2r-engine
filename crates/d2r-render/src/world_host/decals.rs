//! Corpse Explosion on resident world terrain.
use crate::world_host::decal_blood::Blood;
use crate::{map_decal_receiver as dr, map_lights as ml, map_shadows::ShadowTargets,
    map_terrain::TerrainPipeline, standard_rock_component::AuthoredFrame, terrain_decals::{TerrainReceiver, prepend_into}};
use std::{path::{Path, PathBuf}};

#[path = "decal_contact_trace.rs"]
pub(super) mod contact;

struct DecalGridCache {
    scratch: ml::TileScratch,
    corners: Vec<[[f32; 3]; 8]>,
    one: ml::LightGrid,
    tiled_next: Option<ml::TiledLights>,
    tiled_uploaded: Option<ml::TiledLights>,
    one_cell_uploaded: Option<([u8; 4], Vec<u8>)>,
    data_uploaded: Option<Vec<u8>>,
}

impl Default for DecalGridCache {
    fn default() -> Self {
        Self {
            scratch: ml::TileScratch::default(),
            corners: Vec::new(),
            one: ml::LightGrid { count: [0; 4], grid: Vec::new(), data: Vec::new() },
            tiled_next: None,
            tiled_uploaded: None,
            one_cell_uploaded: None,
            data_uploaded: None,
        }
    }
}

impl DecalGridCache {
    fn invalidate(&mut self) {
        if let Some(prev) = self.tiled_uploaded.take()
            && self.tiled_next.is_none()
        {
            self.tiled_next = Some(prev);
        }
        self.one_cell_uploaded = None;
        self.data_uploaded = None;
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_tiled(
        &mut self,
        base: &ml::LightGrid,
        records: &[[u8; ml::DECAL_RECORD]],
        points: &[ml::WorldPointLight],
        view: &[f32; 16],
        projection: &[f32; 16],
        extent: [u32; 2],
        planes: bool,
    ) -> Result<Option<(ml::TileDiff, bool)>, String> {
        prepend_into(base, records, &mut self.one).map_err(|e| e.to_string())?;
        self.corners.clear();
        for record in records {
            self.corners.push(ml::decal_corners(record).map_err(|e| e.to_string())?);
        }
        let mut next = self.tiled_next.take().unwrap_or_else(ml::TiledLights::empty);
        let tiled = ml::tile_decals_into(&self.one, &self.corners, points, view, projection, extent, planes, &mut self.scratch, &mut next);
        if let Err(e) = tiled {
            self.tiled_next = Some(next);
            return Err(e.to_string());
        }
        let diff = ml::diff_tiled(&next, self.tiled_uploaded.as_ref());
        let data_changed = self.data_uploaded.as_deref() != Some(self.one.data.as_slice());
        self.tiled_next = Some(next);
        if diff.is_empty() && !data_changed {
            Ok(None)
        } else {
            Ok(Some((diff, data_changed)))
        }
    }

    fn commit_tiled(&mut self, data_changed: bool) {
        let next = self.tiled_next.take().expect("prepared tiled decal grid");
        let prev = self.tiled_uploaded.replace(next);
        self.tiled_next = prev;
        self.one_cell_uploaded = None;
        if data_changed {
            let buf = self.data_uploaded.get_or_insert_with(Vec::new);
            buf.clear();
            buf.extend_from_slice(&self.one.data);
        }
    }

    fn prepare_one_cell(&mut self, base: &ml::LightGrid, records: &[[u8; ml::DECAL_RECORD]]) -> Result<bool, String> {
        prepend_into(base, records, &mut self.one).map_err(|e| e.to_string())?;
        let grid_changed = self.one_cell_uploaded.as_ref().is_none_or(|(c, g)| *c != self.one.count || *g != self.one.grid);
        let data_changed = self.data_uploaded.as_deref() != Some(self.one.data.as_slice());
        Ok(grid_changed || data_changed)
    }

    fn commit_one_cell(&mut self) {
        if let Some(prev) = self.tiled_uploaded.take()
            && self.tiled_next.is_none()
        {
            self.tiled_next = Some(prev);
        }
        let (c, g) = self.one_cell_uploaded.get_or_insert_with(|| ([0; 4], Vec::new()));
        *c = self.one.count;
        g.clear();
        g.extend_from_slice(&self.one.grid);
        let d = self.data_uploaded.get_or_insert_with(Vec::new);
        d.clear();
        d.extend_from_slice(&self.one.data);
    }
}

pub struct Decals {
    extracted: PathBuf,
    terrain: TerrainPipeline,
    pub blood: Blood,
    receiver: TerrainReceiver,
    active: Option<bool>,
    failed: bool,
    trace: Option<Vec<serde_json::Value>>,
    contact_dir: Option<PathBuf>,
    /// receives_decals: the model decal receiver's grid, written with the same decal-carrying grid.
    model_grid: Option<[wgpu::Buffer; 3]>,
    cache: DecalGridCache,
    /// This frame's accepted preset decals
    /// (entity, id, world AABB of the unit box).
    pub preset_boxes: Vec<(String, u64, [[f32; 3]; 2])>,
    /// render-followups 1210 (trace): the entity world of each `preset_boxes` decal.
    pub preset_worlds: Vec<d2r_particles::decal::Mat4>,
}

impl Decals {
    pub fn new(root: &Path, terrain: TerrainPipeline) -> Option<Self> {
        dr::decals_enabled().then(|| Self {
            extracted: root.join(".local/extracted"), terrain, blood: Blood::new(),
            receiver: TerrainReceiver::new(root), active: None, failed: false,
            trace: std::env::var_os("D2R_DECAL_TRACE").is_some().then(Vec::new),
            contact_dir: contact::open(),
            model_grid: None,
            cache: DecalGridCache::default(),
            preset_boxes: Vec::new(),
            preset_worlds: Vec::new(),
        })
    }

    /// The model decal receiver (`crate::model_decals`) shares the arrays and takes
    /// each frame's decal-carrying grid as well.
    pub fn share_model(&mut self, model: &crate::model_decals::ModelDecals) {
        self.receiver.share_arrays(model.arrays.clone());
        self.receiver.share_grid(model.grid.clone());
        self.model_grid = Some(model.grid.clone());
    }

    /// The work that makes the shadowed decal pipeline before the first decal, for a worker.
    pub fn pipeline_ahead(&self, device: &wgpu::Device, shadow: &ShadowTargets) -> Option<impl FnOnce() + Send + 'static> {
        self.receiver.pipeline_ahead(device, &self.terrain, shadow)
    }

    pub fn has_pending_records(&self) -> bool {
        !self.failed && !self.receiver.frame.records().is_empty()
    }

    pub fn invalidate_grid_cache(&mut self) {
        self.cache.invalidate();
    }

    pub fn collect(&mut self, now: f64, camera: &AuthoredFrame, projection: &[f32; 16]) {
        let view = &camera.view;
        self.active = None;
        let frame = &mut self.receiver.frame;
        frame.begin();
        if let Some(trace) = &mut self.trace { trace.clear(); }
        if self.failed { self.blood.clear(); return; }
        self.blood.sample(&self.extracted, now, view, projection, camera.height, |death, serial, tick, key, renderers, samples, world| {
            if let Some(trace) = &mut self.trace {
                let receipt = frame.add_traced(key, renderers, samples, &world, view);
                trace.push(serde_json::json!({"corpse_id":death.id, "death":death.death, "instance":serial,
                    "program":key, "vm_tick":tick, "projection":receipt}));
            } else { frame.add(key, renderers, samples, &world, view); }
        });
        // Decal layers of native map programs (fire pools), set of the last select (D2R_NATIVE_DECALS=0 off).
        #[cfg(feature = "map-particles")]
        for d in crate::map_particles::native_decals::latest_set() {
            if let Some(trace) = &mut self.trace {
                let receipt = frame.add_traced(&d.key, &d.renderers, &d.samples, &d.world, view);
                trace.push(serde_json::json!({"native_serial":d.serial, "program":d.key, "vm_tick":d.tick, "projection":receipt}));
            } else { frame.add(&d.key, &d.renderers, &d.samples, &d.world, view); }
        }
        // Decal layers of the shown cast programs (Corpse Explosion blood), set of the last select.
        #[cfg(feature = "map-particles")]
        for d in crate::map_particles::cast_decals::latest_set() {
            if let Some(trace) = &mut self.trace {
                let receipt = frame.add_traced(&d.key, &d.renderers, &d.samples, &d.world, view);
                trace.push(serde_json::json!({"cast_serial":d.serial, "program":d.key, "vm_tick":d.tick, "projection":receipt}));
            } else { frame.add(&d.key, &d.renderers, &d.samples, &d.world, view); }
        }
    }

    /// Preset decals of the resident pieces using cached piece tables.
    pub fn collect_preset_lists(&mut self, lists: &[&super::preset_table::DecalList], camera: &AuthoredFrame, projection: &[f32; 16]) {
        if self.failed || lists.is_empty() { return; }
        let boxes = crate::model_decals::trace();
        let frame = self.receiver.add_preset_lists(lists, &camera.view, projection, self.trace.is_some() || boxes);
        self.receiver.frame.diag_preset_slots();
        if boxes {
            self.preset_boxes = frame.accepted.iter().zip(&frame.boxes).map(|(a, b)| (a.0.clone(), a.1, *b)).collect();
            self.preset_worlds = frame.worlds.clone();
        }
        if let Some(trace) = &mut self.trace {
            trace.push(serde_json::json!({"preset_decals": frame}));
        }
    }

    /// Wave 1 compatibility wrapper until scene.rs switches to [`Self::collect_preset_lists`].
    pub fn collect_presets(&mut self, decals: &[&d2r_map::generation::piece_decals::PieceDecal], camera: &AuthoredFrame, projection: &[f32; 16]) {
        if self.failed || decals.is_empty() { return; }
        let boxes = crate::model_decals::trace(); // lightmask (trace)
        let frame = self.receiver.add_presets(decals, &camera.view, projection, self.trace.is_some() || boxes);
        self.receiver.frame.diag_preset_slots(); // decal-receiver 1211 DIAGNOSTIC (off by default)
        if boxes {
            self.preset_boxes = frame.accepted.iter().zip(&frame.boxes).map(|(a, b)| (a.0.clone(), a.1, *b)).collect();
            self.preset_worlds = frame.worlds.clone();
        }
        if let Some(trace) = &mut self.trace {
            trace.push(serde_json::json!({"preset_decals": frame}));
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stage(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, shadow: Option<&ShadowTargets>,
        base: &ml::LightGrid, sources: &ml::MapLightSources, frame: &AuthoredFrame, projection: &[f32; 16], ordinal: u64) -> bool {
        if self.failed || self.receiver.frame.records().is_empty() { return false; }
        let result = (|| -> Result<(), String> {
            let pipeline_grid = self.receiver.prepare(device, queue, &self.terrain, shadow)?.grid.clone();
            let mut targets = Vec::with_capacity(2);
            ml::push_unique_light_set(&mut targets, pipeline_grid.each_ref(), false);
            if let Some(model) = &self.model_grid {
                ml::push_unique_light_set(&mut targets, model.each_ref(), false);
            }
            let records = self.receiver.frame.records();
            if ml::tiles() {
                let planes = crate::world_host::submit::tile_planes() && !crate::world_host::submit::ab_off("planes", ordinal);
                if let Some((diff, data_changed)) = self.cache.prepare_tiled(
                    base, records, &sources.points, &frame.view, projection, [frame.width, frame.height], planes,
                )? {
                    let next = self.cache.tiled_next.as_ref().expect("prepared tiled decal grid");
                    let data = data_changed.then_some(self.cache.one.data.as_slice());
                    for (bufs, _) in &targets {
                        ml::write_tiled_with_diff(queue, *bufs, next, &diff, data).map_err(|e| e.to_string())?;
                    }
                    self.cache.commit_tiled(data_changed);
                }
            } else if self.cache.prepare_one_cell(base, records)? {
                crate::map_terrain::write_light_buffers(queue, &pipeline_grid, &self.cache.one.count, &self.cache.one.grid, &self.cache.one.data)
                    .map_err(|e| e.to_string())?;
                if let Some(model) = &self.model_grid
                    && *model != pipeline_grid
                {
                    crate::map_terrain::write_light_buffers(queue, model, &self.cache.one.count, &self.cache.one.grid, &self.cache.one.data)
                        .map_err(|e| e.to_string())?;
                }
                self.cache.commit_one_cell();
            }
            Ok(())
        })();
        match result {
            Ok(()) => { self.active = Some(shadow.is_some()); true }
            Err(e) => { self.failed = true; self.cache.invalidate(); eprintln!("906 terrain decal receiver withheld: {e}"); false }
        }
    }

    pub(super) fn contact_pending(&self) -> bool {
        self.contact_dir.is_some()
    }

    pub fn report_draws(&self, frame: u64, windows_encoded: usize) {
        if let Some(events) = &self.trace {
            let active = self.active.is_some();
            println!("906 World terrain decal receiver {}", serde_json::json!({"frame":frame,"events":events,
                "projected_records":self.receiver.frame.records().len(), "packed_records":if active {self.receiver.frame.records().len()} else {0}, "bank_bit16":active && dr::bank_bit(),
                "terrain_draws_encoded":windows_encoded, "receiver_draws_encoded":if active {windows_encoded} else {0}}));
        }
    }

    /// receives_decals: records packed this frame (particle and preset decals).
    pub fn records(&self) -> usize {
        self.receiver.frame.records().len()
    }

    pub fn pipeline(&self) -> Option<&dr::TerrainDecalPipeline> {
        self.active.and_then(|shadow| self.receiver.pipeline(shadow))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ident() -> [f32; 16] {
        std::array::from_fn(|i| if i % 5 == 0 { 1.0 } else { 0.0 })
    }

    fn decal_record_at(tx: f32, ty: f32) -> [u8; ml::DECAL_RECORD] {
        let mut rec = [0u8; ml::DECAL_RECORD];
        let put = |rec: &mut [u8; ml::DECAL_RECORD], r: usize, c: usize, v: f32| {
            rec[(c * 4 + r) * 4..(c * 4 + r) * 4 + 4].copy_from_slice(&v.to_le_bytes());
        };
        for c in 0..3 {
            put(&mut rec, c, c, 5.0);
        }
        put(&mut rec, 3, 0, -5.0 * tx);
        put(&mut rec, 3, 1, -5.0 * ty);
        rec
    }

    fn point_light(pos: [f32; 3], range: f32, tag: u8) -> ml::WorldPointLight {
        let mut record = [tag; ml::POINT_RECORD];
        for (c, v) in pos.iter().enumerate() {
            record[c * 4..c * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        record[28..32].copy_from_slice(&range.to_le_bytes());
        ml::WorldPointLight { owner: ml::LightOwner::Object, label: format!("p{tag}"), record }
    }

    #[test]
    fn decal_grid_cache_converges_reuses_buffers_and_tracks_moves_resizes_and_toggles() {
        let id = ident();
        let unit = [7u8; ml::UNIT_RECORD];
        let pts = [point_light([-0.5, 0.5, 0.0], 0.12, 1)];
        let base = ml::pack(&pts, Some(&unit), &id).unwrap();
        let dec_a = [decal_record_at(0.4, -0.4)];
        let mut cache = DecalGridCache::default();

        let (diff1, data1) = cache.prepare_tiled(&base, &dec_a, &pts, &id, &id, [1600, 900], true).unwrap().unwrap();
        assert!(data1 && diff1.count_changed && diff1.changed_rows == ml::TILE_COUNT as u32);
        let ptr_first = cache.tiled_next.as_ref().unwrap().rows.as_ptr();
        cache.commit_tiled(data1);

        assert!(cache.prepare_tiled(&base, &dec_a, &pts, &id, &id, [1600, 900], true).unwrap().is_none());
        let ptr_second = cache.tiled_next.as_ref().unwrap().rows.as_ptr();
        assert!(cache.prepare_tiled(&base, &dec_a, &pts, &id, &id, [1600, 900], true).unwrap().is_none());
        assert_eq!(cache.tiled_next.as_ref().unwrap().rows.as_ptr(), ptr_second, "steady frames reuse tiled allocation");

        let dec_b = [decal_record_at(-0.4, 0.4)];
        let (diff_move, data_move) = cache.prepare_tiled(&base, &dec_b, &pts, &id, &id, [1600, 900], true).unwrap().unwrap();
        assert!(data_move && diff_move.count_changed && diff_move.changed_rows > 0 && diff_move.changed_rows < ml::TILE_COUNT as u32);
        cache.commit_tiled(data_move);
        assert_eq!(cache.tiled_next.as_ref().unwrap().rows.as_ptr(), ptr_first, "double-buffer swaps without realloc");
        assert!(cache.prepare_tiled(&base, &dec_b, &pts, &id, &id, [1600, 900], true).unwrap().is_none());

        let pts_moved = [point_light([0.25, -0.25, 0.0], 0.12, 1)];
        let base_moved = ml::pack(&pts_moved, Some(&unit), &id).unwrap();
        let (diff_pt, data_pt) = cache.prepare_tiled(&base_moved, &dec_b, &pts_moved, &id, &id, [1600, 900], true).unwrap().unwrap();
        assert!(data_pt && !diff_pt.is_empty());
        cache.commit_tiled(data_pt);

        let (diff_resize, data_resize) = cache.prepare_tiled(&base_moved, &dec_b, &pts_moved, &id, &id, [1920, 1080], true).unwrap().unwrap();
        assert!(!data_resize && !diff_resize.is_empty());
        cache.commit_tiled(data_resize);

        cache.invalidate();
        let (diff_after_toggle, data_after_toggle) = cache.prepare_tiled(&base_moved, &dec_b, &pts_moved, &id, &id, [1920, 1080], true).unwrap().unwrap();
        assert!(data_after_toggle && diff_after_toggle.changed_rows == ml::TILE_COUNT as u32);
        cache.commit_tiled(data_after_toggle);
        assert!(cache.prepare_tiled(&base_moved, &dec_b, &pts_moved, &id, &id, [1920, 1080], true).unwrap().is_none());
    }
}
