//! Smooth roof-fade rows (layer depth, weighted colour, ghost depth dither) for foliage parts of fading roofs.
use crate::map_foliage::{ROOT_BYTES, SETTER_ROOTS};
use crate::map_foliage_gpu::{DEPTH_PASS, DrawGpu, FoliagePipeline, FoliageWindowGpu, GroupOff, RootLayout};
use std::collections::{BTreeMap, BTreeSet};

pub type FacesPipes = [wgpu::RenderPipeline; 3];

// CB2[19].z (fade) and CB2[21].z (settling AO weight) inside root 16.
const FADE_AT: usize = 19 * 16 + 8;
const SETTLE_AT: usize = 21 * 16 + 8;

fn floats(root: &[u8]) -> [f32; 2] {
    [FADE_AT, SETTLE_AT].map(|at| f32::from_le_bytes(root[at..at + 4].try_into().unwrap()))
}

pub(crate) struct DitherRoots {
    pub roots: wgpu::Buffer,
    rows: wgpu::Buffer,
}

impl DitherRoots {
    pub fn new(device: &wgpu::Device, size: u64) -> Self {
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            roots: buffer("foliage ghost dither frame roots", size, wgpu::BufferUsages::UNIFORM),
            rows: buffer("foliage ghost dither linear depth rows", 32, wgpu::BufferUsages::COPY_SRC),
        }
    }
}

pub(crate) struct GhostWindow {
    pub roots16: wgpu::Buffer,
    pub own: BTreeMap<usize, [f32; 2]>,
    pub dither: Option<DitherRoots>,
    values: BTreeMap<usize, (f32, f32, u32)>,
}

impl GhostWindow {
    pub fn new(roots16: wgpu::Buffer, bytes: &[u8], fades: &[bool], dither: Option<DitherRoots>) -> Self {
        let own = bytes
            .chunks(ROOT_BYTES as usize)
            .zip(fades)
            .enumerate()
            .filter(|(_, (_, f))| **f)
            .map(|(i, (root, _))| (i, floats(root)))
            .collect();
        Self { roots16, own, dither, values: BTreeMap::new() }
    }
}

fn changes(
    own: &BTreeMap<usize, [f32; 2]>,
    before: &BTreeMap<usize, (f32, f32, u32)>,
    now: &BTreeMap<usize, (f32, f32, u32)>,
) -> Vec<(usize, [f32; 2])> {
    let of = |values: &BTreeMap<usize, (f32, f32, u32)>, i: usize| {
        values.get(&i).map_or(own[&i], |v| [v.0, v.1])
    };
    own.keys().map(|&i| (i, of(now, i))).filter(|(i, v)| *v != of(before, *i)).collect()
}

fn face_index(face: Option<wgpu::Face>) -> usize {
    match face {
        Some(wgpu::Face::Back) => 0,
        None => 1,
        Some(wgpu::Face::Front) => 2,
    }
}

impl FoliageWindowGpu {
    pub fn set_ghost(&mut self, queue: &wgpu::Queue, mut values: BTreeMap<usize, (f32, f32, u32)>) {
        let Some(g) = &mut self.ghost else { return };
        values.retain(|i, v| (v.0 < 1. || v.1 < 1.) && g.own.contains_key(i));
        for (i, [fade, settle]) in changes(&g.own, &g.values, &values) {
            for (at, v) in [(FADE_AT, fade), (SETTLE_AT, settle)] {
                queue.write_buffer(&g.roots16, i as u64 * ROOT_BYTES + at as u64, &v.to_le_bytes());
            }
        }
        g.values = values;
    }

    pub fn has_ghost(&self) -> bool {
        self.ghost.as_ref().is_some_and(|g| g.values.values().any(|v| v.0 < 1.))
    }

    pub fn ghost_groups(&self) -> BTreeSet<u32> {
        self.ghost
            .iter()
            .flat_map(|g| g.values.values())
            .filter(|v| v.0 < 1.)
            .map(|v| v.2)
            .collect()
    }

    fn fading(&self, group: Option<u32>) -> impl Iterator<Item = &DrawGpu> {
        let fading = self
            .ghost
            .iter()
            .flat_map(|g| &g.values)
            .filter(move |(_, v)| v.0 < 1. && group.is_none_or(|x| x == v.2));
        fading.map(|(i, _)| &self.draws[*i])
    }

    fn record_row<'a>(
        pass: &mut wgpu::RenderPass<'_>,
        draws: impl Iterator<Item = &'a DrawGpu>,
        row: impl Fn(&'a DrawGpu) -> Option<(&'a wgpu::RenderPipeline, &'a [GroupOff])>,
    ) -> usize {
        let mut n = 0;
        for d in draws {
            let Some((pipeline, groups)) = row(d) else { continue };
            pass.set_pipeline(pipeline);
            for (g, (group, offs)) in groups.iter().enumerate() {
                pass.set_bind_group(g as u32, group, offs);
            }
            pass.set_vertex_buffer(0, d.vertices.slice(..));
            pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..d.index_count, 0, 0..1);
            n += 1;
        }
        n
    }

    pub fn record_ghost(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: &FoliagePipeline,
        group: u32,
        layer: bool,
    ) -> usize {
        Self::record_row(pass, self.fading(Some(group)), |d| {
            let p = pipeline.for_draw(d.foliage20).ok()?;
            let idx = face_index(d.face);
            if layer {
                let depth = p.extra().get(DEPTH_PASS)?.layer.as_ref()?;
                Some((&depth[idx], d.extra.get(DEPTH_PASS)?.as_slice()))
            } else {
                let weighted = p.weighted_ghost.as_ref()?;
                Some((&weighted[idx], d.groups.as_slice()))
            }
        })
    }

    pub fn stage_ghost_dither(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        camera_row: &[u8],
        range_row: [f32; 4],
    ) -> bool {
        let Some(d) = self.ghost.as_ref().filter(|_| self.has_ghost()).and_then(|g| g.dither.as_ref()) else {
            return false;
        };
        let RootLayout::Grouped { groups, .. } = &self.layout else { return false };
        if camera_row.len() < 16 {
            return false;
        }
        let mut rows = camera_row[..16].to_vec();
        rows.extend(range_row.iter().flat_map(|v| v.to_le_bytes()));
        queue.write_buffer(&d.rows, 0, &rows);
        encoder.copy_buffer_to_buffer(&self.frame_roots, 0, &d.roots, 0, self.frame_roots.size());
        for (from, at) in dither_rows(self.draws.len(), *groups) {
            encoder.copy_buffer_to_buffer(&d.rows, from, &d.roots, at, 16);
        }
        true
    }

    pub fn record_ghost_dither(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &FoliagePipeline) -> usize {
        Self::record_row(pass, self.fading(None), |d| {
            let p = pipeline.for_draw(d.foliage20).ok()?.dither()?;
            let pipe = match d.face {
                None => &p.pipeline,
                Some(face) => &p.region.as_ref()?[usize::from(face == wgpu::Face::Front)],
            };
            Some((pipe, d.dither.as_deref()?))
        })
    }
}

fn dither_rows(draws: usize, groups: usize) -> Vec<(u64, u64)> {
    let layout = |g| RootLayout::Grouped { of_draw: vec![g], groups };
    let at = |g, root: usize, row: u64| {
        let i = SETTER_ROOTS.iter().position(|r| *r == root).expect("a setter root");
        layout(g).offset(draws, 0, i) + row * 16
    };
    (0..groups).flat_map(|g| [(0, at(g, 17, 37)), (16, at(g, 24, 53))]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_restores_own_values_when_whole_again() {
        let own = BTreeMap::from([(1, [1., 1.]), (4, [1., 0.9])]);
        let (none, fading) = (BTreeMap::new(), BTreeMap::from([(4, (0.5, 1., 0))]));
        assert_eq!(changes(&own, &none, &fading), [(4, [0.5, 1.])]);
        assert!(changes(&own, &fading, &fading).is_empty());
        assert_eq!(changes(&own, &fading, &none), [(4, [1., 0.9])]);
    }

    #[test]
    fn dither_rows_target_every_group_of_frame_roots() {
        let r = |group: u64, root: u64, row: u64| (2 + group * 6 + root) * 1536 + row * 16;
        assert_eq!(
            dither_rows(2, 2),
            [(0, r(0, 4, 37)), (16, r(0, 5, 53)), (0, r(1, 4, 37)), (16, r(1, 5, 53))]
        );
    }
}
