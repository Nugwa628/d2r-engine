//! Smooth roof-fade rows (layer depth, weighted colour, ghost depth dither) for AlphaThreshold roof/wall parts.
use crate::alpha_threshold as at;
use crate::map_alpha_threshold::{
    AlphaThresholdWindow, DrawGpu, PassGpu, PassKind, Source, pass_gpu, prepare_colour_variant,
};
use crate::map_terrain::BANK_BYTES;
use crate::precise_stage as ps;
use crate::Result;
use d2r_shader_iridia::resource_contract::CallerContract;
use d2r_shader_iridia::{PreparedGraphics, Stage, TargetContract};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub struct GhostPrograms {
    pub weighted: at::ColourPair,
    pub dither: PreparedGraphics,
}

const DITHER_PS_BIN: &str = "data/hd/shaders/ps_ghost_depth_dither_p.bin";
const DITHER_PROFILE: &str = "map-alpha-threshold-ghost-dither-v1";

fn pixel(
    rel: &'static str,
    defines: &[(&str, &str)],
) -> std::result::Result<d2r_shader_iridia::SourceShader, String> {
    let game = d2r_assets::gamefiles::active().ok_or("GameFiles inactive")?;
    let raw = game.read(rel).map_err(|e| e.0)?;
    let key = d2r_assets::shader_container::ShaderResource::parse(&raw)
        .and_then(|r| r.key(defines))
        .map_err(|e| format!("{rel}: {}", e.0))?;
    at::source(rel, &raw, key, Stage::Fragment)
}

pub fn prepare_dither(
    vs: &d2r_shader_iridia::SourceShader,
    target: &TargetContract,
) -> std::result::Result<(PreparedGraphics, CallerContract), String> {
    let ps = pixel(DITHER_PS_BIN, &[("ALPHA_THRESHOLD", "1")])?;
    let contract = at::contract(&ps, 1)?;
    let pair = d2r_shader_iridia::prepare_controlled_graphics(
        DITHER_PROFILE,
        vs,
        &ps,
        &at::contract(vs, 0)?,
        &contract,
        &at::triangle_list(),
        target,
        None,
    )
    .map_err(|e| format!("alpha-tested ghost dither: {e}"))?;
    pair.validate_artifact().map_err(|e| e.to_string())?;
    Ok((pair, contract))
}

impl GhostPrograms {
    pub(crate) fn prepare(
        shadows_vs: &d2r_shader_iridia::SourceShader,
        models_vs: &d2r_shader_iridia::SourceShader,
        target: &TargetContract,
    ) -> std::result::Result<Self, String> {
        let ps = pixel(at::COLOUR_PS_BIN, &[("ALPHA_THRESHOLD", "1"), ("ALPHA_BLEND", "1")])?;
        let (weighted, notes) = prepare_colour_variant(
            models_vs,
            &ps,
            target,
            at::ColourVariant { decals: true, shadows: true },
            "AlphaThreshold fade colour",
        )?;
        notes.iter().for_each(|n| println!("906 {n}"));
        weighted.pair.validate_artifact().map_err(|e| e.to_string())?;
        Ok(Self { weighted, dither: prepare_dither(shadows_vs, target)?.0 })
    }
}

pub(crate) struct GhostPipes {
    pub depth: PassGpu,
    pub weighted: PassGpu,
    pub dither: Option<PassGpu>,
}

impl GhostPipes {
    pub fn new(
        owner: &ps::PreciseOwner,
        prepass: &PreparedGraphics,
        p: &GhostPrograms,
    ) -> Result<Self> {
        Ok(Self {
            depth: pass_gpu(
                owner,
                prepass,
                &[],
                PassKind::GhostDepth,
                "AlphaThreshold layer depth (fade row 0x800000)",
            )?,
            weighted: pass_gpu(
                owner,
                &p.weighted.pair,
                &p.weighted.null_images,
                PassKind::GhostWeighted,
                "AlphaThreshold weighted colour (fade row 0x1000000)",
            )?,
            dither: owner
                .device()
                .features()
                .contains(wgpu::Features::FLOAT32_BLENDABLE)
                .then(|| {
                    pass_gpu(
                        owner,
                        &p.dither,
                        &[],
                        PassKind::GhostDither,
                        "AlphaThreshold ghost depth dither (fade row 0x20000000)",
                    )
                })
                .transpose()?,
        })
    }

    pub fn passes(&self) -> impl Iterator<Item = &PassGpu> {
        [&self.depth, &self.weighted].into_iter().chain(&self.dither)
    }
}

struct Row {
    pipelines: [wgpu::RenderPipeline; 3],
    dyn_g0: Vec<Source>,
}

impl Row {
    fn of(p: &PassGpu) -> Self {
        Self { pipelines: p.pipelines.clone(), dyn_g0: p.dyn_g0.clone() }
    }
}

pub(crate) struct Slot {
    pub model: usize,
    pub settling: Vec<Arc<wgpu::BindGroup>>,
    pub weighted: Vec<Arc<wgpu::BindGroup>>,
    pub dither: Option<Vec<Arc<wgpu::BindGroup>>>,
}

pub(crate) struct GhostWindow {
    depth: Row,
    weighted: Row,
    dither: Option<Row>,
    pub roots16: wgpu::Buffer,
    pub dither_banks: wgpu::Buffer,
    pub slots: BTreeMap<usize, Slot>,
    values: BTreeMap<usize, (f32, f32, u32)>,
    written: Vec<u8>,
}

impl GhostWindow {
    pub fn new(device: &wgpu::Device, pipes: &GhostPipes, draws: usize, groups: usize) -> Self {
        let buffer = |label, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size.max(1) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            depth: Row::of(&pipes.depth),
            weighted: Row::of(&pipes.weighted),
            dither: pipes.dither.as_ref().map(Row::of),
            roots16: buffer("AlphaThreshold fading draws root 16 copies", draws * 1536),
            dither_banks: buffer(
                "AlphaThreshold ghost dither frame roots",
                if pipes.dither.is_some() { groups * BANK_BYTES } else { 0 },
            ),
            slots: BTreeMap::new(),
            values: BTreeMap::new(),
            written: vec![],
        }
    }
}

fn active(
    values: &BTreeMap<usize, (f32, f32, u32)>,
    has_slot: impl Fn(usize) -> bool,
) -> BTreeMap<usize, (f32, f32, u32)> {
    values
        .iter()
        .filter(|(m, v)| (v.0 < 1. || v.1 < 1.) && has_slot(**m))
        .map(|(m, v)| (*m, *v))
        .collect()
}

impl AlphaThresholdWindow {
    pub fn set_ghost(&mut self, values: &BTreeMap<usize, (f32, f32, u32)>) {
        if let Some(g) = &mut self.ghost {
            g.values = active(values, |m| g.slots.contains_key(&m));
        }
    }

    pub fn write_ghost(&mut self, queue: &wgpu::Queue, root16_row: impl Fn(usize) -> Vec<u8>) {
        let Some(g) = self.ghost.as_mut().filter(|g| !g.values.is_empty()) else { return };
        let mut rows = Vec::with_capacity(g.slots.len() * 1536);
        for (mesh, slot) in &g.slots {
            let (fade, settle, _) = g.values.get(mesh).copied().unwrap_or((1., 1., 0));
            let mut row = root16_row(slot.model);
            crate::map_standard::ghost_root16(&mut row, fade, settle);
            rows.extend_from_slice(&row);
        }
        if rows != g.written {
            queue.write_buffer(&g.roots16, 0, &rows);
            g.written = rows;
        }
    }

    pub fn ghost_groups(&self) -> BTreeSet<u32> {
        self.ghost
            .iter()
            .flat_map(|g| g.values.values())
            .filter(|v| v.0 < 1.)
            .map(|v| v.2)
            .collect()
    }

    pub fn has_ghost(&self) -> bool {
        self.ghost.as_ref().is_some_and(|g| g.values.values().any(|v| v.0 < 1.))
    }

    pub(crate) fn settling(&self) -> bool {
        self.ghost.as_ref().is_some_and(|g| g.values.values().any(|v| v.0 >= 1.))
    }

    pub(crate) fn settling_groups(&self, mesh: usize) -> Option<&[Arc<wgpu::BindGroup>]> {
        let g = self.ghost.as_ref()?;
        g.values.get(&mesh).filter(|v| v.0 >= 1.)?;
        g.slots.get(&mesh).map(|s| s.settling.as_slice())
    }

    fn fading<'a>(&'a self, g: &'a GhostWindow, group: Option<u32>) -> impl Fn(&DrawGpu) -> bool + 'a {
        move |d| {
            g.values
                .get(&d.mesh)
                .is_some_and(|v| v.0 < 1. && group.is_none_or(|x| x == v.2))
        }
    }

    pub fn record_ghost(&self, pass: &mut wgpu::RenderPass<'_>, group: u32, layer: bool) -> usize {
        let Some(g) = &self.ghost else { return 0 };
        let keep = self.fading(g, Some(group));
        if layer {
            self.record_with(
                pass,
                &g.depth.pipelines,
                &g.depth.dyn_g0,
                None,
                |d| Some((&d.prepass, d.prepass_g1_id)),
                keep,
            )
        } else {
            self.record_with(
                pass,
                &g.weighted.pipelines,
                &g.weighted.dyn_g0,
                None,
                |d| g.slots.get(&d.mesh).map(|s| (s.weighted.as_slice(), 0)),
                keep,
            )
        }
    }

    pub fn stage_ghost_dither(
        &self,
        write_banks: impl FnOnce(&wgpu::Buffer, &[u8], [f32; 4]) -> bool,
        camera_row: &[u8],
        range_row: [f32; 4],
    ) -> bool {
        self.has_ghost()
            && self
                .ghost
                .as_ref()
                .is_some_and(|g| g.dither.is_some() && write_banks(&g.dither_banks, camera_row, range_row))
    }

    pub fn record_ghost_dither(&self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        let Some((g, row)) = self.ghost.as_ref().and_then(|g| Some((g, g.dither.as_ref()?))) else {
            return 0;
        };
        let keep = self.fading(g, None);
        self.record_with(
            pass,
            &row.pipelines,
            &row.dyn_g0,
            None,
            |d| g.slots.get(&d.mesh).and_then(|s| s.dither.as_deref()).map(|gs| (gs, 0)),
            keep,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_draws_that_fade_or_settle_are_active() {
        let v = BTreeMap::from([(1, (0.5, 1., 0)), (2, (1., 0.5, 0)), (3, (1., 1., 1)), (4, (0.2, 1., 1))]);
        assert_eq!(active(&v, |m| m != 4).into_keys().collect::<Vec<_>>(), [1, 2]);
    }
}
