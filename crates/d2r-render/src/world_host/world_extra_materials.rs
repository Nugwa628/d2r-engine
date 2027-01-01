//! Gameplay world passes for original opaque `DetailNormalMaterial`
//! (Act I cliffs/Stony Field mountain walls, Act III stairs/riverbanks, Act V mountains) and
//! `StandardBlend` (Lut Gholein adobe mud-brick house walls and other two-layer vertex-blended walls).
//!
//! Loads on a background worker thread right alongside first-world streaming; binds to the first
//! resident Standard donor window; stages only instances belonging to currently drawn windows;
//! records inside the main Standard opaque pass right after `frontend_detail`.
//! Off switches: `D2R_WORLD_DETAIL_NORMAL=0`, `D2R_WORLD_STANDARD_BLEND=0`.
use crate::map_detail_normal::{PreparedDetailNormal, WorldDetailNormalPass};
use crate::map_standard::{StandardPipeline, StandardWindow};
use crate::map_standard_blend::{ExtraStep, PreparedStandardBlend, WorldStandardBlendPass};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct LoadedExtra {
    detail: Option<PreparedDetailNormal>,
    blend: Option<PreparedStandardBlend>,
    elapsed: Duration,
}

type Job = std::thread::JoinHandle<Result<LoadedExtra, String>>;

pub struct WorldExtraMaterialsHost {
    detail_pending: Option<PreparedDetailNormal>,
    blend_pending: Option<PreparedStandardBlend>,
    pub detail: Option<WorldDetailNormalPass>,
    pub blend: Option<WorldStandardBlendPass>,
    deferred: Option<(PathBuf, bool, bool)>,
    job: Option<Job>,
    failures: crate::map_binder::WorkerFailures,
    /// L18map: merged world XZ extent of the bound passes' placements per owner window key.
    owner_bounds: BTreeMap<String, [f32; 4]>,
}

impl WorldExtraMaterialsHost {
    pub(super) fn with_workers(root: PathBuf, failures: crate::map_binder::WorkerFailures) -> Self {
        let has_plan = crate::world_host::generated::plan_area().is_some();
        let detail_on = has_plan && std::env::var("D2R_WORLD_DETAIL_NORMAL").map_or(true, |v| v.trim() != "0");
        let blend_on = has_plan && std::env::var("D2R_WORLD_STANDARD_BLEND").map_or(true, |v| v.trim() != "0");
        Self {
            detail_pending: None,
            blend_pending: None,
            detail: None,
            blend: None,
            deferred: (detail_on || blend_on).then_some((root, detail_on, blend_on)),
            job: None,
            failures,
            owner_bounds: BTreeMap::new(),
        }
    }

    pub fn start(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if let Some((root, detail_on, blend_on)) = self.deferred.take() {
            let (device, queue) = (device.clone(), queue.clone());
            let job = std::thread::Builder::new()
                .name("906 extra load".into())
                .spawn(move || -> Result<LoadedExtra, String> {
                    let t0 = Instant::now();
                    let detail = if detail_on {
                        match crate::world_host::generated::forward_places(crate::map_detail_normal::TECHNIQUE) {
                            Ok(places) if !places.is_empty() => {
                                match PreparedDetailNormal::load(&root, &device, &queue, places) {
                                    Ok(p) => p,
                                    Err(e) => {
                                        println!("906 world DetailNormal WITHHELD ({e})");
                                        None
                                    }
                                }
                            }
                            Ok(_) => None,
                            Err(e) => {
                                println!("906 world DetailNormal WITHHELD (places: {e})");
                                None
                            }
                        }
                    } else {
                        None
                    };
                    let blend = if blend_on {
                        match crate::world_host::generated::forward_places(crate::map_standard_blend::TECHNIQUE) {
                            Ok(places) if !places.is_empty() => {
                                match PreparedStandardBlend::load(&root, &device, &queue, places) {
                                    Ok(p) => p,
                                    Err(e) => {
                                        println!("906 world StandardBlend WITHHELD ({e})");
                                        None
                                    }
                                }
                            }
                            Ok(_) => None,
                            Err(e) => {
                                println!("906 world StandardBlend WITHHELD (places: {e})");
                                None
                            }
                        }
                    } else {
                        None
                    };
                    Ok(LoadedExtra {
                        detail,
                        blend,
                        elapsed: t0.elapsed(),
                    })
                });
            match job {
                Ok(h) => self.job = Some(h),
                Err(e) => println!("906 world extra materials WITHHELD (load thread: {e})"),
            }
        }
    }

    pub fn poll(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        standard: &StandardPipeline,
        bound_models: &BTreeMap<String, StandardWindow>,
    ) {
        if self.deferred.is_some() {
            self.start(device, queue);
        }
        if self.job.as_ref().is_some_and(|j| j.is_finished()) {
            self.join(true);
        }
        if (self.detail_pending.is_some() || self.blend_pending.is_some())
            && let Some(donor) = bound_models.values().next()
        {
            if let Some(prep) = self.detail_pending.take() {
                match prep.bind_world(device, standard, donor) {
                    Ok(pass) => self.detail = Some(pass),
                    Err(e) => println!("906 world DetailNormal WITHHELD (bind: {e})"),
                }
            }
            if let Some(prep) = self.blend_pending.take() {
                match prep.bind_world(device, standard, donor) {
                    Ok(pass) => self.blend = Some(pass),
                    Err(e) => println!("906 world StandardBlend WITHHELD (bind: {e})"),
                }
            }
            self.owner_bounds.clear();
            if let Some(detail) = &self.detail {
                crate::forward_bounds::merge(&mut self.owner_bounds, detail.owner_bounds());
            }
            if let Some(blend) = &self.blend {
                crate::forward_bounds::merge(&mut self.owner_bounds, blend.owner_bounds());
            }
            println!("L18map forward owner bounds: {} owner windows (D2R_FORWARD_OWNER_BOUNDS={})",
                self.owner_bounds.len(), if crate::forward_bounds::on() { "on" } else { "0, unused" });
        }
    }

    /// L18map (stony-field-mountain-walls): the world XZ extent of the DetailNormal and StandardBlend
    /// placements per owner window key, for the window draw test. Empty while the passes are unbound.
    pub fn owner_bounds(&self) -> &BTreeMap<String, [f32; 4]> {
        &self.owner_bounds
    }

    pub(super) fn seal(&mut self) {
        self.deferred.take();
    }

    pub(super) fn finish(&mut self) {
        self.seal();
        self.join(false);
    }

    fn join(&mut self, adopt: bool) {
        let Some(job) = self.job.take() else { return };
        match job.join() {
            Ok(Ok(loaded)) if adopt => {
                if loaded.detail.is_some() || loaded.blend.is_some() {
                    println!(
                        "906 world extra materials prepared in {:.0} ms (DetailNormal={}, StandardBlend={})",
                        loaded.elapsed.as_secs_f64() * 1e3,
                        loaded.detail.is_some(),
                        loaded.blend.is_some()
                    );
                }
                self.detail_pending = loaded.detail;
                self.blend_pending = loaded.blend;
            }
            Ok(Ok(_)) => {}
            Ok(Err(e)) => println!("906 world extra materials WITHHELD ({e})"),
            Err(_) => {
                self.failures.record("906 extra load panicked".into());
                println!("906 world extra materials WITHHELD (load thread panicked)");
            }
        }
    }

    /// Headless/script proofs: wait for the background load to finish before capturing.
    pub fn wait(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.deferred.is_some() {
            self.start(device, queue);
        }
        while self.job.is_some() {
            if self.job.as_ref().is_some_and(|j| j.is_finished()) {
                self.join(true);
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    pub fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        ordinal: u64,
        drawn_keys: &BTreeSet<String>,
        bank: &dyn Fn(&[u8]) -> crate::Result<Vec<u8>>,
        directional_count: u32,
    ) {
        if let Some(detail) = self.detail.as_mut() {
            if let Err(e) = detail.prepare(queue, ordinal, drawn_keys, bank, directional_count) {
                println!("906 world DetailNormal WITHHELD (prepare: {e})");
                self.detail = None;
            }
        }
        if let Some(blend) = self.blend.as_mut() {
            if let Err(e) = blend.prepare(queue, ordinal, drawn_keys, bank, directional_count) {
                println!("906 world StandardBlend WITHHELD (prepare: {e})");
                self.blend = None;
            }
        }
    }

    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(detail) = &self.detail {
            detail.record(pass);
        }
        if let Some(blend) = &self.blend {
            blend.record(pass);
        }
    }

    pub fn record_depth(&self, pass: &mut wgpu::RenderPass<'_>, clip: &[f32; 16]) -> bool {
        let first = self.detail.as_ref().is_none_or(|d| d.depth_first())
            && self.blend.as_ref().is_none_or(|b| b.depth_first());
        if first {
            self.record_step(pass, clip, ExtraStep::Depth);
        }
        first
    }

    pub fn record_with_depth(&self, pass: &mut wgpu::RenderPass<'_>, clip: &[f32; 16], depth_drawn: bool) {
        self.record_step(pass, clip, if depth_drawn { ExtraStep::Equal } else { ExtraStep::Both });
    }

    fn record_step(&self, pass: &mut wgpu::RenderPass<'_>, clip: &[f32; 16], step: ExtraStep) {
        if let Some(detail) = &self.detail {
            detail.record_step(pass, clip, step);
        }
        if let Some(blend) = &self.blend {
            blend.record_step(pass, step);
        }
    }
}

impl Drop for WorldExtraMaterialsHost {
    fn drop(&mut self) {
        self.finish();
    }
}
