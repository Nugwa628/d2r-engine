//! Stock monster surfaces use a prepared actor set and a separate pose for every admitted unit.
use super::{ActorGpu, ActorSet, Cows, UnitId};
use crate::{map_ghostly::{self as ghost, Gpu, Plan, Prepared, Targets}, precise_stage::PreciseOwner, Result};
use std::{path::Path, sync::Arc, thread::JoinHandle};

pub struct Frame<'a> {
    pub owner: &'a Arc<PreciseOwner>,
    pub root: &'a Path,
    pub ao: &'a wgpu::TextureView,
    pub extent: [u32; 2],
}

#[derive(Default)]
pub(super) enum Kind {
    #[default]
    Idle,
    Loading(JoinHandle<Result<Option<(Plan, Prepared)>>>),
    Ready(Plan, Prepared),
    Unavailable,
}

impl Kind {
    pub(super) fn ready(&mut self, frame: &Frame<'_>, set: &Arc<ActorSet>) -> Option<(&Plan, &Prepared)> {
        if matches!(self, Self::Idle) {
            let owner = Arc::clone(frame.owner);
            let root = frame.root.to_owned();
            let set = Arc::clone(set);
            let job = std::thread::Builder::new().name("connected ghost materials".into()).spawn(move || {
                let Some(plan) = Plan::new(&owner, &root, &set)? else { return Ok(None) };
                let prepared = ghost::prepare(&owner, &plan)?;
                Ok(Some((plan, prepared)))
            });
            *self = match job {
                Ok(job) => Self::Loading(job),
                Err(error) => { eprintln!("Ghostly preparation: {error}"); Self::Unavailable }
            };
        }
        if matches!(self, Self::Loading(job) if job.is_finished()) {
            let Self::Loading(job) = std::mem::take(self) else { unreachable!() };
            *self = match job.join() {
                Ok(Ok(Some((plan, prepared)))) => Self::Ready(plan, prepared),
                Ok(Ok(None)) => Self::Unavailable,
                Ok(Err(error)) => { eprintln!("Ghostly material preparation: {error}"); Self::Unavailable }
                Err(_) => { eprintln!("Ghostly material preparation worker panicked"); Self::Unavailable }
            };
        }
        match self { Self::Ready(plan, prepared) => Some((plan, prepared)), _ => None }
    }
}

#[derive(Default)]
pub(super) struct Instance {
    gpu: Option<Gpu>,
    pub active: bool,
    pub hair_active: bool,
    failed_extent: Option<[u32; 2]>,
    pub hair_failed: bool,
}

impl Instance {
    pub(super) fn begin(&mut self) {
        self.active = false;
        self.hair_active = false;
    }

    pub(super) fn covers(&self) -> &[(usize, u32)] {
        self.gpu.as_ref().filter(|_| self.active).map_or(&[], |gpu| gpu.covers.as_slice())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn stage(&mut self, frame: &Frame<'_>, shared: &mut Option<Arc<Targets>>, plan: &Plan,
        prepared: &Prepared, opaque: &ActorGpu, views: &[(String, wgpu::TextureView)], lights: &[wgpu::Buffer; 3],
        bank: &[u8], donor_images: impl FnOnce() -> Result<Vec<(u32, wgpu::TextureView)>>,
        skin: &[[f32; 16]], set: &ActorSet, hair: Option<&mut crate::map_hair::HairGpu>) {
        if self.failed_extent == Some(frame.extent) { return; }
        let ready = (|| -> Result<()> {
            if self.gpu.as_ref().is_none_or(|gpu| gpu.extent() != frame.extent) {
                if shared.as_ref().is_none_or(|targets| targets.extent() != frame.extent) {
                    *shared = Some(Arc::new(Targets::new(frame.owner, frame.extent)?));
                }
                let targets = shared.as_ref().expect("initialized frame targets");
                self.gpu = Some(Gpu::bind_shared(frame.owner, plan, prepared, opaque, true,
                    views, lights, bank, &donor_images()?, Arc::clone(targets))?);
            }
            let gpu = self.gpu.as_mut().expect("bound Ghostly material passes");
            gpu.stage(frame.owner.queue(), bank, opaque.source_bank(), skin, false)?;
            if let Some(hair) = hair.filter(|_| !self.hair_failed) {
                let ready_hair = (|| -> Result<()> {
                    let shaders = set.shaders.as_ref().ok_or_else(|| crate::Error::Invalid("missing Ghostly hair shaders".into()))?;
                    hair.prepare_ghostly(frame.owner, frame.root, shaders, &set.hair)?;
                    hair.bind_ghost_ao(frame.owner.device(), frame.ao)
                })();
                match ready_hair {
                    Ok(()) => self.hair_active = true,
                    Err(error) => {
                        eprintln!("Connected Ghostly hair {}: {error}", set.entity);
                        self.hair_failed = true;
                    }
                }
            }
            self.active = self.hair_active || !gpu.covers.is_empty();
            Ok(())
        })();
        if let Err(error) = ready {
            eprintln!("Connected Ghostly {}: {error}", set.entity);
            self.failed_extent = Some(frame.extent);
        }
    }
}

pub(super) fn requested(mode: Option<u8>, colour_shift: Option<u32>) -> bool {
    mode == Some(1) && colour_shift.is_none()
}

pub(super) fn opaque_mask<'a>(appearance: &'a [(usize, u32)], covered: &[(usize, u32)]) -> std::borrow::Cow<'a, [(usize, u32)]> {
    if covered.is_empty() { return std::borrow::Cow::Borrowed(appearance); }
    std::borrow::Cow::Owned([appearance, covered].concat())
}

impl Cows {
    pub fn ghost_dither(&self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder,
        linear: crate::map_assao::LinearDepthTarget<'_>, depth: &wgpu::TextureView) {
        self.record_ghost_dither(queue, encoder, linear, depth);
    }

    /// Return whether a pass could have written the shared linear depth, including hair.
    pub fn record_ghost_dither(&self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder,
        linear: crate::map_assao::LinearDepthTarget<'_>, depth: &wgpu::TextureView) -> bool {
        let mut recorded = false;
        for kind in &self.kinds {
            for (id, unit) in &kind.cows {
                if unit.staged.is_none() || !unit.ghost.active { continue; }
                let gpu = unit.ghost.gpu.as_ref().expect("active Ghostly passes");
                let hair = unit.hair.as_ref().filter(|_| unit.ghost.hair_active);
                let skip = self.appearance.skip(&kind.monstats, *id);
                gpu.dither(hair, queue, encoder, crate::map_assao::LinearDepthTarget { ..linear }, depth, skip);
                recorded = true;
            }
        }
        recorded
    }

    pub fn ghosts_seen(&self) -> bool {
        self.kinds.iter().any(|k| k.cows.values().any(|u| u.staged.is_some() && u.ghost.active))
    }

    pub fn ghost_colour(&self, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::Texture,
        eye: [f32; 3], mut hdr: impl FnMut() -> (wgpu::Texture, wgpu::TextureView)) -> Result<()> {
        let mut draws: Vec<(f32, UnitId, usize)> = Vec::new();
        for (index, kind) in self.kinds.iter().enumerate() {
            for (&id, unit) in &kind.cows {
                if unit.staged.is_some() && unit.ghost.active {
                    let distance = (0..3).map(|i| (unit.pick_world[12 + i] - eye[i]).powi(2)).sum();
                    draws.push((distance, id, index));
                }
            }
        }
        // Separate source layers. Distance ties use the instance key for repeatable host ordering.
        draws.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        for (_, id, index) in draws {
            let kind = &self.kinds[index];
            let unit = &kind.cows[&id];
            let gpu = unit.ghost.gpu.as_ref().expect("active Ghostly passes");
            let hair = unit.hair.as_ref().filter(|_| unit.ghost.hair_active);
            let (target, view) = hdr();
            gpu.encode(hair, encoder, depth, &target, &view, self.appearance.skip(&kind.monstats, id))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires installed Zombie materials"]
    fn installed_stock_zombies_collect_body_and_hair_on_the_connected_loader() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|error| error.to_string());
        let directories: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&read(d2r_assets::monster_catalog::HD_MONSTERS).unwrap()).unwrap();
        for actor in ["zombie1", "zombie3"] {
            let model = directories.get(actor).unwrap_or_else(|| panic!("missing HD model for {actor}"));
            let path = format!("data/hd/character/enemy/{model}.json");
            let entity = read(&path).unwrap();
            let set = super::super::appearance::load_selectable_set(
                &read, &path, &entity, "lit", &["neutral"],
            ).unwrap();
            let groups = set.ghost_meshes().unwrap();
            assert!(groups.keys().any(|material| material.skin), "{actor} skin");
            assert!(groups.keys().any(|material| !material.skin), "{actor} cloth");
            assert!(!set.hair.is_empty(), "{actor} StandardHair");
        }
    }

    #[test]
    fn stock_mode_and_group_coverage_are_per_unit() {
        assert!(requested(Some(1), None));
        for mode in [None, Some(0), Some(2)] { assert!(!requested(mode, None)); }
        assert!(!requested(Some(1), Some(108)));
        let selected = [(1, 0), (2, 12)];
        let covered = [(0, 0), (1, 0)];
        let ghost = opaque_mask(&selected, &covered);
        let peer = opaque_mask(&selected, &[]);
        for group in [(0, 0), (1, 0), (2, 12), (3, 0)] {
            assert_eq!(ghost.contains(&group), selected.contains(&group) || covered.contains(&group));
            assert_eq!(peer.contains(&group), selected.contains(&group));
        }
    }
}
