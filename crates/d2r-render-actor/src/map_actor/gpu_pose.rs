//! GPU-posed variants of ModelInstances with joint-derived bounds and on-demand CPU posing.
use super::*;
use crate::gpu_pose::{poser, Poser, Target, MIN_VERTICES};
use d2r_map::generation::object_pose::{gr2_skin_scale, skin_meshes, SkinMesh, SkinScratch};
use d2r_map::generation::skin_source::{Box3, SkinSource};
use std::sync::Arc;

pub(super) struct GpuPose {
    meshes: Vec<GpuMesh>,
    sent: Option<u64>,
    others: u64,
}

struct GpuMesh {
    mesh: usize,
    source: Arc<SkinSource>,
    skins: Vec<[f32; 16]>,
    target: Option<Target>,
}

#[derive(Default)]
pub(super) struct Sources(Vec<(Arc<SkinSource>, wgpu::Buffer)>);

impl Sources {
    fn buffer(&mut self, poser: &Poser, source: &Arc<SkinSource>) -> Option<wgpu::Buffer> {
        if let Some((_, b)) = self.0.iter().find(|(s, _)| Arc::ptr_eq(s, source)) {
            return Some(b.clone());
        }
        let b = poser.source(&source.card_words())?;
        self.0.push((source.clone(), b.clone()));
        Some(b)
    }
}

pub fn pose_rows(meshes: &[SkinMesh<'_>], scratch: &mut SkinScratch) -> std::result::Result<Vec<Vec<u8>>, String> {
    let run = |n: usize, work: &(dyn Fn() + Sync)| {
        let r = crate::workers::steal_stage(n.min(crate::workers::stage_capacity() + 1), work);
        assert!(!r.panicked, "object pose worker panicked");
    };
    skin_meshes(meshes, gr2_skin_scale(1.0), scratch, &run)
}

impl GpuPose {
    fn vertices(&self) -> usize {
        self.meshes.iter().map(|m| m.source.verts.len()).sum()
    }

    fn rows(&self) -> std::result::Result<Vec<Vec<u8>>, String> {
        let meshes: Vec<_> = self
            .meshes
            .iter()
            .map(|m| SkinMesh {
                name: "",
                verts: &m.source.verts,
                weights: &m.source.weights,
                skins: m.skins.clone(),
                source: None,
            })
            .collect();
        pose_rows(&meshes, &mut Default::default())
    }
}

impl InstancedModel {
    pub(super) fn release_gpu_pose(&mut self) {
        if std::mem::take(&mut self.gpu_rows) {
            self.shared = None;
        }
        if let Some(card) = &mut self.gpu_pose {
            card.sent = None;
            card.meshes.iter_mut().for_each(|m| m.target = None);
        }
    }

    pub(super) fn leave_gpu_pose(&mut self) {
        self.gpu_pose = None;
        if self.gpu.is_none() {
            self.release_gpu_pose();
        }
    }

    fn gpu_buffers(&mut self, poser: &Poser) {
        if self.gpu_rows {
            return;
        }
        use wgpu::util::DeviceExt;
        let (Some(card), device) = (&self.gpu_pose, poser.device()) else { return };
        let bound = self.gpu.as_ref().map(|g| &g.vbs);
        let buffers: Vec<_> = self
            .pose
            .meshes
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let held = bound.and_then(|b| b.get(i));
                let vb = if card.meshes.iter().any(|c| c.mesh == i) {
                    poser.rows(m.raw20.len() as u64)
                } else {
                    held.map_or_else(
                        || {
                            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("actor raw20"),
                                contents: &m.raw20,
                                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                            })
                        },
                        |h| h.0.clone(),
                    )
                };
                let ib = held.map_or_else(
                    || {
                        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("actor u32 indices"),
                            contents: bytemuck_u32(&m.indices),
                            usage: wgpu::BufferUsages::INDEX,
                        })
                    },
                    |h| h.1.clone(),
                );
                (vb, ib)
            })
            .collect();
        if let Some(g) = &mut self.gpu {
            g.vbs = buffers.clone();
        }
        self.shared = Some(buffers);
        self.gpu_rows = true;
    }

    fn send(&mut self, sources: &mut Sources, poser: &Poser) -> bool {
        self.gpu_buffers(poser);
        let (Some(card), Some(buffers)) = (&mut self.gpu_pose, &self.shared) else { return false };
        let mut words = Vec::new();
        for m in &mut card.meshes {
            words.clear();
            if m.source.pose_words(&m.skins, &mut words).is_none() {
                return false;
            }
            if m.target.is_none() {
                let Some(rest) = sources.buffer(poser, &m.source) else { return false };
                m.target = Some(poser.target(&rest, &buffers[m.mesh].0, m.source.pose_len()));
            }
            let Some(target) = &m.target else { return false };
            if !poser.pose(target, m.source.verts.len(), &words) {
                return false;
            }
        }
        true
    }
}

pub(super) fn settle(m: &mut InstancedModel, sources: &mut Sources, device: &wgpu::Device, queue: &wgpu::Queue) {
    let era = crate::frame_upload::era();
    let Some(card) = &m.gpu_pose else { return };
    if card.sent == Some(era) {
        return;
    }
    let vertices = card.vertices();
    if poser(device).is_some_and(|p| m.send(sources, &p)) {
        if let Some(card) = &mut m.gpu_pose {
            card.sent = Some(era);
        }
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            println!("gpu_pose: GPU compute posing active for animated objects >= {MIN_VERTICES} vertices (first: {}, {vertices} vertices)", m.path)
        });
        return;
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        println!("gpu_pose: {} fell back to CPU posing (no active frame upload belt)", m.path)
    });
    let Some(card) = m.gpu_pose.take() else { return };
    let Ok(rows) = card.rows() else { return };
    for (c, bytes) in card.meshes.iter().zip(rows) {
        if let Some((vb, _)) = m.gpu.as_ref().and_then(|g| g.vbs.get(c.mesh)) {
            crate::frame_upload::write(queue, vb, 0, &bytes);
        }
        m.pose.meshes[c.mesh].raw20 = bytes;
    }
    m.leave_gpu_pose();
}

impl ModelInstances {
    pub fn pose_on_gpu(&mut self, index: usize, meshes: &[SkinMesh<'_>]) -> bool {
        if meshes.iter().map(|m| m.verts.len()).sum::<usize>() < MIN_VERTICES {
            return false;
        }
        let Some(poser) = self.device.as_ref().and_then(poser) else { return false };
        let Some(m) = self.models.get_mut(index) else { return false };
        match m.gpu_meshes(&poser, meshes) {
            Ok(next) => {
                m.raw20_gen = m.raw20_gen.wrapping_add(1);
                let others = m.gpu_pose.as_ref().map_or(m.raw20_gen | (1 << 63), |before| before.others);
                m.gpu_pose = Some(GpuPose { meshes: next, sent: None, others });
                true
            }
            Err(why) => {
                if !std::mem::replace(&mut m.gpu_refused, true) {
                    println!("gpu_pose: {} stays on CPU ({why})", m.path);
                }
                false
            }
        }
    }

    pub fn posed_by_gpu(&self, index: usize) -> bool {
        self.models.get(index).is_some_and(|m| m.gpu_pose.is_some())
    }

    pub fn gpu_box(&self, index: usize, world: &[f32; 16]) -> Option<(Box3, Option<u64>)> {
        let m = self.models.get(index)?;
        let card = m.gpu_pose.as_ref()?;
        let mut out = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
        for c in card.meshes.iter().filter(|c| !m.pose.meshes[c.mesh].groups.is_empty()) {
            let b = c.source.drawn_box(&c.skins, world)?;
            for a in 0..3 {
                out[0][a] = out[0][a].min(b[0][a]);
                out[1][a] = out[1][a].max(b[1][a]);
            }
        }
        Some((out, self.unposed_rows(index).next().is_some().then_some(card.others)))
    }

    pub fn unposed_rows(&self, index: usize) -> impl Iterator<Item = &[u8]> {
        let m = &self.models[index];
        m.pose
            .meshes
            .iter()
            .enumerate()
            .filter(|(i, x)| !x.groups.is_empty() && !m.gpu_pose.as_ref().is_some_and(|c| c.meshes.iter().any(|c| c.mesh == *i)))
            .map(|(_, x)| x.raw20.as_slice())
    }

    pub fn posed_meshes(&self, index: usize) -> Option<Vec<ActorMesh>> {
        let m = self.models.get(index)?;
        let card = m.gpu_pose.as_ref()?;
        let mut rows: Vec<Option<Vec<u8>>> = m.pose.meshes.iter().map(|_| None).collect();
        for (c, r) in card.meshes.iter().zip(card.rows().ok()?) {
            rows[c.mesh] = Some(r);
        }
        Some(
            m.pose
                .meshes
                .iter()
                .zip(rows)
                .map(|(x, r)| ActorMesh {
                    name: x.name.clone(),
                    raw20: r.unwrap_or_else(|| x.raw20.clone()),
                    indices: x.indices.clone(),
                    groups: x.groups.clone(),
                })
                .collect(),
        )
    }
}

impl InstancedModel {
    fn gpu_meshes(&mut self, poser: &Poser, meshes: &[SkinMesh<'_>]) -> std::result::Result<Vec<GpuMesh>, &'static str> {
        let mut out: Vec<GpuMesh> = Vec::with_capacity(meshes.len());
        for s in meshes {
            let source = s.source.ok_or("mesh without rest vertices")?;
            if let Some(why) = source.unfit() {
                return Err(why);
            }
            if self.glass.mesh_index(s.name).is_some() {
                return Err("mesh has glass");
            }
            let mesh = self.pose.meshes.iter().position(|x| x.name == s.name).ok_or("mesh not drawn")?;
            if out.iter().any(|c| c.mesh == mesh) {
                return Err("duplicate mesh name");
            }
            if self.pose.meshes[mesh].raw20.len() != source.verts.len() * 20 {
                return Err("vertex count mismatch");
            }
            if !poser.fits(source.verts.len(), source.card_len()) {
                return Err("mesh exceeds device compute limits");
            }
            source.scale(&s.skins).ok_or("non-finite joint matrix")?;
            out.push(GpuMesh { mesh, source: source.clone(), skins: s.skins.clone(), target: None });
        }
        match self.gpu_pose.as_mut() {
            Some(before)
                if self.gpu_rows
                    && before.meshes.len() == out.len()
                    && before.meshes.iter().zip(&out).all(|(a, b)| a.mesh == b.mesh && Arc::ptr_eq(&a.source, &b.source)) =>
            {
                for (a, b) in before.meshes.iter_mut().zip(&mut out) {
                    b.target = a.target.take();
                }
            }
            _ => {
                self.gpu_pose = None;
                let written = |c: &GpuMesh| {
                    self.shared
                        .as_ref()
                        .and_then(|b| b.get(c.mesh))
                        .is_some_and(|(vb, _)| vb.usage().contains(wgpu::BufferUsages::STORAGE))
                };
                if !out.iter().all(written) {
                    self.release_gpu_pose();
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
#[path = "gpu_pose_tests.rs"]
mod tests;
