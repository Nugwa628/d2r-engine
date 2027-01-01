//! Secondary alpha-threshold material passes for `ModelInstances` objects driven by
//! `AnimateMaterialProperty` timelines (such as Arreat Summit Ancients statues' `stoneShape`
//! and `goldShape` cloud-threshold dissolves).
//!
//! Each group with `SecondaryAlphaThresholdEnabled != 0` binds the original `ps_models_p`
//! `ALPHA_THRESHOLD` permutation (`2` = secondary only, `3` = primary + secondary) with
//! `ThresholdTexture` at `t14` and a per-instance dynamic PS `CB4` slice so simultaneous
//! instances with independent mode clocks never share or overwrite each other's threshold.

use super::ActorMesh;
#[cfg(feature = "iridia-adapter")]
use super::{ACTOR_MAPS, bad};
use crate::Result;
#[cfg(feature = "iridia-adapter")]
use crate::map_standard::BindingKind;
use crate::map_standard::StandardPipeline;
use crate::map_terrain::BankRing;
use crate::object_pick::highlight::MaterialOverride;
use d2r_assets::gr2::Reader;
use d2r_assets::model::TextureMaps;

/// Original material texture helper fallback when a material has no `ThresholdTexture` entry.
pub const FALLBACK_THRESHOLD_TEXTURE: &str = "data/hd/global/textures/black4x4_alb.texture";

/// Per-group threshold metadata extracted from a GR2 material's `ExtendedData`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThresholdSpec {
    /// Original `ALPHA_THRESHOLD` permutation (`primary + 2 * secondary`; `2` or `3`).
    pub alpha_threshold: u8,
    /// Installed texture path bound to `t14` (`ThresholdTexture`, else [`FALLBACK_THRESHOLD_TEXTURE`]).
    pub threshold_map: String,
    /// Pre-filter group ordinal on the source mesh.
    pub source_group: u32,
}

/// Default `AlphaThresholdMaterial` cutoff when `ExtendedData.AlphaThreshold` is absent.
pub const DEFAULT_ALPHA_THRESHOLD: f32 = 0.5;

/// Reads an `AlphaThresholdMaterial` group's `AlphaThreshold` float (default `0.5` when absent)
/// and returns `(cutoff, ThresholdSpec { alpha_threshold: 1, .. })`. Returns `Ok(None)` for other
/// techniques.
pub(super) fn read_primary_alpha_threshold(
    reader: &mut Reader,
    mesh: usize,
    material_index: u32,
    source_group: u32,
) -> Result<Option<(f32, ThresholdSpec)>> {
    let root = reader.root();
    let field = reader.find(root, "Meshes")?;
    let Some(&node) = reader.array(field)?.get(mesh) else {
        return Ok(None);
    };
    let field = reader.find(node, "MaterialBindings")?;
    let Some(&binding) = reader.array(field)?.get(material_index as usize) else {
        return Ok(None);
    };
    let field = reader.find(binding, "Material")?;
    let material = reader.object(field)?;
    if !material.data.valid() || !material.type_ref.valid() || !reader.has(material, "ExtendedData")? {
        return Ok(None);
    }
    let field = reader.find(material, "ExtendedData")?;
    let ext = reader.object(field)?;
    if !ext.data.valid() || !ext.type_ref.valid() || !reader.has(ext, "technique")? {
        return Ok(None);
    }
    let field = reader.find(ext, "technique")?;
    if reader.string(field)?.as_str() != "AlphaThresholdMaterial" {
        return Ok(None);
    }
    let cutoff = if reader.has(ext, "AlphaThreshold")? {
        let field = reader.find(ext, "AlphaThreshold")?;
        let raw = reader.bytes(field.data, 4)?;
        let value = f32::from_le_bytes(raw.try_into().unwrap());
        if value.is_finite() { value } else { DEFAULT_ALPHA_THRESHOLD }
    } else {
        DEFAULT_ALPHA_THRESHOLD
    };
    Ok(Some((
        cutoff,
        ThresholdSpec {
            alpha_threshold: 1,
            threshold_map: String::new(),
            source_group,
        },
    )))
}

/// Reads the original scalar block (`PrimaryAlphaThreshold`, `SecondaryAlphaThreshold`,
/// `MaterialThreshold`, `EmissiveIntensity`) and optional secondary-threshold spec for one
/// GR2 mesh group. Returns `([0; 4], None)` when secondary alpha threshold is disabled.
pub(super) fn read_group_threshold(
    reader: &mut Reader,
    mesh: usize,
    material_index: u32,
    source_group: u32,
    maps: &TextureMaps,
) -> Result<([u32; 4], Option<ThresholdSpec>)> {
    let root = reader.root();
    let field = reader.find(root, "Meshes")?;
    let Some(&node) = reader.array(field)?.get(mesh) else {
        return Ok(([0; 4], None));
    };
    let field = reader.find(node, "MaterialBindings")?;
    let Some(&binding) = reader.array(field)?.get(material_index as usize) else {
        return Ok(([0; 4], None));
    };
    let field = reader.find(binding, "Material")?;
    let material = reader.object(field)?;
    if !material.data.valid() || !material.type_ref.valid() || !reader.has(material, "ExtendedData")? {
        return Ok(([0; 4], None));
    }
    let field = reader.find(material, "ExtendedData")?;
    let ext = reader.object(field)?;
    if !ext.data.valid() || !ext.type_ref.valid() || !reader.has(ext, "technique")? {
        return Ok(([0; 4], None));
    }
    let field = reader.find(ext, "technique")?;
    if !matches!(reader.string(field)?.as_str(), "VariantMaterial" | "StandardMaterial") {
        return Ok(([0; 4], None));
    }
    let mut byte = |name: &str| -> Result<u8> {
        if !reader.has(ext, name)? {
            return Ok(0);
        }
        let field = reader.find(ext, name)?;
        Ok(reader.bytes(field.data, 1)?[0])
    };
    let primary_en = byte("PrimaryAlphaThresholdEnabled")?;
    let secondary_en = byte("SecondaryAlphaThresholdEnabled")?;
    let material_en = byte("MaterialThresholdEnabled")?;
    let alpha_threshold = primary_en.saturating_add(secondary_en.saturating_mul(2));
    if secondary_en == 0 || !matches!(alpha_threshold, 2 | 3) {
        return Ok(([0; 4], None));
    }
    let mut scalar_bits = |name: &str| -> Result<Option<u32>> {
        if !reader.has(ext, name)? {
            return Ok(None);
        }
        let field = reader.find(ext, name)?;
        let raw = reader.bytes(field.data, 4)?;
        Ok(Some(u32::from_le_bytes(raw.try_into().unwrap())))
    };
    let mut block = [0u32; 4];
    if primary_en != 0 && let Some(v) = scalar_bits("PrimaryAlphaThreshold")? {
        block[0] = v;
    }
    if secondary_en != 0 && let Some(v) = scalar_bits("SecondaryAlphaThreshold")? {
        block[1] = v;
    }
    if material_en != 0 && let Some(v) = scalar_bits("MaterialThreshold")? {
        block[2] = v;
    }
    if let Some(v) = scalar_bits("EmissiveIntensity")? {
        block[3] = v;
    }
    let threshold_map = maps
        .get("ThresholdTexture")
        .filter(|p| !p.is_empty())
        .cloned()
        .unwrap_or_else(|| FALLBACK_THRESHOLD_TEXTURE.to_owned());
    Ok((
        block,
        Some(ThresholdSpec {
            alpha_threshold,
            threshold_map,
            source_group,
        }),
    ))
}

/// Applies matching `AnimateMaterialProperty` overrides onto a draw's baseline `CB4` block.
///
/// Property `0` updates `SecondaryAlphaThreshold` (`CB4[0].y`); property `2` updates
/// `EmissiveIntensity` (`CB4[0].w`). Baseline `CB4[0].x` (`PrimaryAlphaThreshold`) and
/// `CB4[0].z` (`MaterialThreshold`) are preserved intact.
pub fn apply_overrides(
    base_block: [u32; 4],
    mesh_name: &str,
    source_group: u32,
    overrides: &[MaterialOverride],
) -> [u32; 4] {
    let mut block = base_block;
    for ov in overrides {
        if ov.sub_mesh != mesh_name {
            continue;
        }
        // D2R timelines author `materialGroupIndex: 0` for MaterialSet 0 of `subMeshName`,
        // applying the fade across every threshold-enabled material group on that mesh.
        if ov.group_index != 0 && ov.group_index != source_group {
            continue;
        }
        match ov.property {
            0 => block[1] = ov.value.to_bits(),
            2 => block[3] = ov.value.to_bits(),
            _ => {}
        }
    }
    block
}

const CB4_RING_FRAMES: u32 = 3;
const CB4_SLOTS_PER_FRAME: u32 = 128;
/// Translated `ps_models_p` constant buffers declare 96 vec4 registers (1536 bytes, already 256-byte aligned).
const CB4_MIN_BINDING_BYTES: u32 = 1536;
const CB4_SLOT_STRIDE: u32 = cb4_slot_stride(CB4_MIN_BINDING_BYTES as u64, 256);

const fn cb4_slot_stride(min_binding_size: u64, min_align: u32) -> u32 {
    let align = if min_align > 256 { min_align } else { 256 } as u64;
    let min_bytes = if min_binding_size > CB4_MIN_BINDING_BYTES as u64 {
        min_binding_size
    } else {
        CB4_MIN_BINDING_BYTES as u64
    };
    (min_bytes.div_ceil(align) * align) as u32
}

#[cfg(feature = "iridia-adapter")]
struct ThresholdDrawGpu {
    pipeline: wgpu::RenderPipeline,
    group0: wgpu::BindGroup,
    group1: wgpu::BindGroup,
    cb4_dynamic_slot: usize,
    fragment_dynamic_count: usize,
    mesh_name: String,
    source_group: u32,
    base_block: [u32; 4],
}

/// Per-bound-model GPU resources for secondary alpha-threshold draws (`CB4` dynamic ring + bound
/// `ps_models_p` `ALPHA_THRESHOLD` 2/3 pipelines and bind groups).
pub(super) struct ThresholdGpu {
    #[cfg(feature = "iridia-adapter")]
    cb4_ring: wgpu::Buffer,
    #[cfg(feature = "iridia-adapter")]
    slot_stride: u32,
    #[cfg(feature = "iridia-adapter")]
    frame_idx: u32,
    #[cfg(feature = "iridia-adapter")]
    next_slot: u32,
    #[cfg(feature = "iridia-adapter")]
    draws: Vec<Option<ThresholdDrawGpu>>,
}

impl ThresholdGpu {
    #[cfg(not(feature = "iridia-adapter"))]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn bind(
        _device: &wgpu::Device,
        _pipeline: &StandardPipeline,
        _ring: &BankRing,
        _meshes: &[ActorMesh],
        _source_buffer: &wgpu::Buffer,
        _root16: &wgpu::Buffer,
        _donor_images: &[(u32, wgpu::TextureView)],
        _views: &[(String, wgpu::TextureView)],
        _lights: &[wgpu::Buffer; 3],
        _shadows: Option<crate::map_standard::StandardShadows<'_>>,
    ) -> Option<Self> {
        None
    }

    #[cfg(feature = "iridia-adapter")]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn bind(
        device: &wgpu::Device,
        pipeline: &StandardPipeline,
        ring: &BankRing,
        meshes: &[ActorMesh],
        source_buffer: &wgpu::Buffer,
        root16: &wgpu::Buffer,
        donor_images: &[(u32, wgpu::TextureView)],
        views: &[(String, wgpu::TextureView)],
        lights: &[wgpu::Buffer; 3],
        shadows: Option<crate::map_standard::StandardShadows<'_>>,
    ) -> Option<Self> {
        if !crate::object_pick::object_material_fade_on() {
            return None;
        }
        let has_threshold = meshes
            .iter()
            .any(|m| m.groups.iter().any(|g| g.threshold.as_ref().is_some_and(|t| t.alpha_threshold >= 2)));
        if !has_threshold {
            return None;
        }
        let slot_stride = cb4_slot_stride(
            u64::from(CB4_MIN_BINDING_BYTES),
            device.limits().min_uniform_buffer_offset_alignment,
        );
        let total_bytes = u64::from(CB4_RING_FRAMES) * u64::from(CB4_SLOTS_PER_FRAME) * u64::from(slot_stride);
        let cb4_ring = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Standard threshold dynamic CB4 ring"),
            size: total_bytes,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ring_root = |r: u64| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &ring.buffer,
                offset: r * 1536,
                size: wgpu::BufferSize::new(1536),
            })
        };
        let bank_root = |r: u64| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: source_buffer,
                offset: r * 1536,
                size: wgpu::BufferSize::new(1536),
            })
        };
        let view = |path: &str| -> Result<&wgpu::TextureView> {
            views
                .iter()
                .find(|(p, _)| p == path)
                .map(|(_, v)| v)
                .ok_or_else(|| bad(format!("uploaded threshold texture {path}")))
        };
        let mut draws = Vec::new();
        let mut any_bound = false;
        for m in meshes {
            for g in m.groups.iter() {
                let Some(spec) = g.threshold.as_ref().filter(|t| t.alpha_threshold >= 2) else {
                    draws.push(None);
                    continue;
                };
                let built = (|| -> Result<ThresholdDrawGpu> {
                    let tp = crate::map_standard::threshold_pipeline(device, pipeline, spec.alpha_threshold)?;
                    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                    let mut e0 = Vec::new();
                    for r in &tp.vertex_bindings {
                        let resource = match r.binding {
                            0 => ring_root(0),
                            3 => ring_root(3),
                            127 => pipeline.draw_word().as_entire_binding(),
                            _ => return Err(bad(format!("unbound threshold VS binding {r:?}"))),
                        };
                        e0.push(wgpu::BindGroupEntry { binding: r.binding, resource });
                    }
                    let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Standard threshold VS"),
                        layout: &tp.layouts[0],
                        entries: &e0,
                    });
                    let mut e1 = Vec::new();
                    for r in &tp.fragment_bindings {
                        let resource = match (r.binding, &r.kind) {
                            (0 | 1 | 3 | 10, BindingKind::Uniform { .. }) => ring_root(14 + r.binding as u64),
                            (2, BindingKind::Uniform { .. }) => root16.as_entire_binding(),
                            (4, BindingKind::Uniform { size }) => {
                                if u64::from(slot_stride) < *size {
                                    return Err(bad(format!(
                                        "threshold CB4 slot stride {slot_stride} < shader minimum {size}"
                                    )));
                                }
                                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: &cb4_ring,
                                    offset: 0,
                                    size: wgpu::BufferSize::new(u64::from(slot_stride)),
                                })
                            }
                            (6, BindingKind::Uniform { .. }) if shadows.is_some() => shadows.unwrap().spot_matrices.as_entire_binding(),
                            (6, BindingKind::Uniform { .. }) => bank_root(20),
                            (71 | 72, BindingKind::DepthArray) => {
                                let shadow = shadows.ok_or_else(|| bad("threshold shadow array"))?;
                                wgpu::BindingResource::TextureView(if r.binding == 71 { shadow.directional } else { shadow.spots })
                            }
                            (62..=64, BindingKind::TextureArray) => {
                                let arrays = pipeline.decal_arrays.as_ref().ok_or_else(|| bad("threshold decal array"))?;
                                wgpu::BindingResource::TextureView(&arrays[(r.binding - 62) as usize])
                            }
                            (99, BindingKind::Sampler) => wgpu::BindingResource::Sampler(shadows.ok_or_else(|| bad("threshold shadow sampler"))?.point_clamp),
                            (102, BindingKind::ComparisonSampler) => wgpu::BindingResource::Sampler(shadows.ok_or_else(|| bad("threshold shadow comparison"))?.comparison),
                            (36, _) => lights[0].as_entire_binding(),
                            (37, _) => lights[1].as_entire_binding(),
                            (40, _) => lights[2].as_entire_binding(),
                            (96, _) => wgpu::BindingResource::Sampler(pipeline.sampler(0)),
                            (97, _) => wgpu::BindingResource::Sampler(pipeline.sampler(1)),
                            (46, BindingKind::Texture { cube: false }) => wgpu::BindingResource::TextureView(view(&spec.threshold_map)?),
                            (b, BindingKind::Texture { .. }) if (32..96).contains(&b) => {
                                let slot = b - 32;
                                if let Some((_, name)) = ACTOR_MAPS.iter().find(|(s, _)| *s == slot) {
                                    wgpu::BindingResource::TextureView(view(&g.maps[*name])?)
                                } else {
                                    let v = donor_images
                                        .iter()
                                        .find(|(s, _)| *s == slot)
                                        .ok_or_else(|| bad(format!("threshold donor image t{slot}")))?;
                                    wgpu::BindingResource::TextureView(&v.1)
                                }
                            }
                            _ => return Err(bad(format!("unbound threshold PS binding {r:?}"))),
                        };
                        e1.push(wgpu::BindGroupEntry { binding: r.binding, resource });
                    }
                    let group1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Standard threshold PS"),
                        layout: &tp.layouts[1],
                        entries: &e1,
                    });
                    if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
                        return Err(bad(format!("threshold bind group validation: {e}")));
                    }
                    Ok(ThresholdDrawGpu {
                        pipeline: tp.pipeline.clone(),
                        group0,
                        group1,
                        cb4_dynamic_slot: tp.cb4_dynamic_slot,
                        fragment_dynamic_count: tp.fragment_dynamic_count,
                        mesh_name: m.name.clone(),
                        source_group: spec.source_group,
                        base_block: g.block,
                    })
                })();
                match built {
                    Ok(td) => {
                        draws.push(Some(td));
                        any_bound = true;
                    }
                    Err(e) => {
                        println!("object threshold fade WITHHELD for {} group {} ({e})", m.name, spec.source_group);
                        draws.push(None);
                    }
                }
            }
        }
        any_bound.then_some(Self {
            cb4_ring,
            slot_stride,
            frame_idx: 0,
            next_slot: 0,
            draws,
        })
    }

    /// Advances the 3-frame `CB4` ring partition at the start of a staging pass.
    pub(super) fn begin_frame(&mut self) {
        #[cfg(feature = "iridia-adapter")]
        {
            self.frame_idx = (self.frame_idx + 1) % CB4_RING_FRAMES;
            self.next_slot = 0;
        }
    }

    /// Allocates and uploads per-draw `CB4` uniform slots for one staged instance.
    pub(super) fn stage_instance(&mut self, queue: &wgpu::Queue, overrides: &[MaterialOverride]) -> Vec<u32> {
        #[cfg(not(feature = "iridia-adapter"))]
        {
            let _ = (queue, overrides);
            Vec::new()
        }
        #[cfg(feature = "iridia-adapter")]
        {
            let frame_base = self.frame_idx * CB4_SLOTS_PER_FRAME * self.slot_stride;
            let mut offsets = Vec::with_capacity(self.draws.len());
            for draw in &self.draws {
                let Some(td) = draw else {
                    offsets.push(u32::MAX);
                    continue;
                };
                if self.next_slot >= CB4_SLOTS_PER_FRAME {
                    offsets.push(u32::MAX);
                    continue;
                }
                let block = apply_overrides(td.base_block, &td.mesh_name, td.source_group, overrides);
                let mut bytes = [0u8; 16];
                for (i, w) in block.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
                }
                let off = frame_base + self.next_slot * self.slot_stride;
                self.next_slot += 1;
                crate::frame_upload::write(queue, &self.cb4_ring, u64::from(off), &bytes);
                offsets.push(off);
            }
            offsets
        }
    }

    /// Records draw `draw_index` through its threshold pipeline if bound and staged.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        draw_index: usize,
        root0: u32,
        offset: u32,
        cb4_offsets: &[u32],
        vb: &wgpu::Buffer,
        ib: &wgpu::Buffer,
        first: u32,
        count: u32,
    ) -> bool {
        #[cfg(not(feature = "iridia-adapter"))]
        {
            let _ = (pass, draw_index, root0, offset, cb4_offsets, vb, ib, first, count);
            false
        }
        #[cfg(feature = "iridia-adapter")]
        {
            let Some(td) = self.draws.get(draw_index).and_then(Option::as_ref) else {
                return false;
            };
            let Some(&cb4_off) = cb4_offsets.get(draw_index).filter(|&&o| o != u32::MAX) else {
                return false;
            };
            if td.fragment_dynamic_count > 8 || td.cb4_dynamic_slot >= td.fragment_dynamic_count {
                return false;
            }
            let mut dyn_offsets = [offset; 8];
            dyn_offsets[td.cb4_dynamic_slot] = cb4_off;
            pass.set_pipeline(&td.pipeline);
            pass.set_bind_group(0, &td.group0, &[root0, offset]);
            pass.set_bind_group(1, &td.group1, &dyn_offsets[..td.fragment_dynamic_count]);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(first..first + count, 0, 0..1);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_update_secondary_threshold_and_preserve_primary_cutoff() {
        let snow_base = [0.5_f32.to_bits(), 0.0_f32.to_bits(), 0, 0];
        let ovs = vec![MaterialOverride {
            sub_mesh: "Korlic_statue_stoneShape".into(),
            group_index: 0,
            property: 0,
            value: 0.75,
        }];
        let out_snow = apply_overrides(snow_base, "Korlic_statue_stoneShape", 0, &ovs);
        assert_eq!(out_snow[0], 0.5_f32.to_bits(), "primary snow cutoff preserved");
        assert_eq!(out_snow[1], 0.75_f32.to_bits(), "secondary threshold animated");
        assert_eq!(out_snow[2], 0);
        assert_eq!(out_snow[3], 0);

        let stone_base = [0, 0, 0, 0];
        let out_stone = apply_overrides(stone_base, "Korlic_statue_stoneShape", 1, &ovs);
        assert_eq!(out_stone[0], 0);
        assert_eq!(out_stone[1], 0.75_f32.to_bits(), "group_index 0 reaches all groups of subMeshName");

        let unrelated = apply_overrides(stone_base, "Korlic_fleshShape", 0, &ovs);
        assert_eq!(unrelated, stone_base, "non-matching subMeshName untouched");
    }

    #[test]
    fn cb4_ring_slot_stride_covers_shader_uniform_block_and_alignment() {
        assert!(CB4_SLOT_STRIDE >= 1536, "CB4 binding size must satisfy 1536-byte uniform layout");
        assert_eq!(CB4_SLOT_STRIDE % 256, 0, "CB4 slot stride must align to 256-byte dynamic offset alignment");
        assert_eq!(cb4_slot_stride(256, 256), 1536);
        assert_eq!(cb4_slot_stride(1536, 256), 1536);
        assert_eq!(cb4_slot_stride(1536, 512), 1536);
        assert_eq!(cb4_slot_stride(1600, 256), 1792);

        let total_bytes =
            u64::from(CB4_RING_FRAMES) * u64::from(CB4_SLOTS_PER_FRAME) * u64::from(CB4_SLOT_STRIDE);
        let last_offset = u64::from(CB4_RING_FRAMES - 1)
            * u64::from(CB4_SLOTS_PER_FRAME)
            * u64::from(CB4_SLOT_STRIDE)
            + u64::from(CB4_SLOTS_PER_FRAME - 1) * u64::from(CB4_SLOT_STRIDE);
        assert_eq!(last_offset % 256, 0);
        assert_eq!(last_offset + u64::from(CB4_SLOT_STRIDE), total_bytes);
    }
}
