//! Slice-0 shadow casters of the items held by the other players and
//! by monsters.
//!
//! SOURCE (STATIC): the held-item constructor (the only caller loop of
//! the attachment constructor that builds new held items) runs for player owners only and passes the equipped ITEM
//! unit (classic unit type 4) as the category source. The instance init gives category 4 no shadowMask write, so the
//! attachment keeps its model definition's `shadowMask` (3 on every item preset: slices 0 and 1 of the key-light
//! cascade, not the slice-1 character mask 4/8). A player's held item therefore casts into the key-light slice 0
//! exactly as the local hero's held items (`weaponcast::record_shadow`), with the same original caster
//! programs, culling and mirroring. HYPOTHESIS: the rebuild path (the second caller) passes the same item unit.
//! Monster-held items (STATIC): a monster's UnitAttachmentComponent item is loaded
//! with category 4 hard-coded, for every owner type, so it also keeps the item preset `shadowMask` 3 and casts into
//! slice 0 (`map_cows` `record_held_slice0`); the monster's own part models (its resource, category 1) cast with
//! its slice-1 body. HYPOTHESIS: an attachment instance reads its own resource's category, not the owner's. HYPOTHESIS:
//! the held item follows its owner's admission (no `Shadow` flag, corpse, invisible, fading).
//!
//! An ethereal (fading) item has no caster row (as the hero's): the fade removes every shadow pass of an instance
//! without the keep-shadow bit, and no installed item keeps shadows.
//!
//! `D2R_HELD_SLICE0=0`: the pf state (the hero's held items leave slice 0 with the slice-1 caster bound,
//! the other players' held items cast nothing).

use std::collections::BTreeMap;

use d2r_assets::source::AssetSource;

use crate::map_actor::ModelInstances;

/// Whether held items cast into slice 0 (`D2R_HELD_SLICE0`, default on).
pub fn held_slice0_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_HELD_SLICE0").map_or(true, |v| v != "0"))
}

/// The caster inputs of one held item unit: `shadowMask` per resolved model path and `IsDoubleSided` per
/// (path, mesh, first index), read from the installed unit and models (as `weaponcast`).
#[derive(Clone, Debug, Default)]
pub struct HeldInputs {
    pub masks: BTreeMap<String, u32>,
    pub double_sided: BTreeMap<(String, String, u32), bool>,
}

/// Reads the caster inputs of the item unit `unit` with the model paths `paths` (loader thread).
pub fn read_inputs(src: &mut dyn AssetSource, unit: &str, paths: &[String]) -> Result<HeldInputs, String> {
    let bytes = src.read(unit).map_err(|e| format!("{unit}: {e}"))?;
    let masks = crate::weaponcast::item_shadow_masks_for(bytes.bytes(), paths)?;
    let mut double_sided = BTreeMap::new();
    for p in paths {
        let asset = src.read(p).map_err(|e| format!("{p}: {e}"))?;
        let model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(asset.bytes()).map_err(|e| format!("{p}: {e}"))?).map_err(|e| format!("{p}: {e}"))?;
        for m in &model.meshes {
            for g in &m.groups {
                let d = crate::map_actor_shadow::material_double_sided(asset.bytes(), &m.name, None, g.material).map_err(|e| format!("{p} {}: {e:?}", m.name))?;
                double_sided.insert((p.clone(), m.name.clone(), g.first_index), d);
            }
        }
    }
    Ok(HeldInputs { masks, double_sided })
}

struct Caster {
    roots0: wgpu::Buffer,
    groups: [wgpu::BindGroup; 3],
}

/// Per draw key: the staged instance roots of this frame and the caster buffers (one per instance).
#[derive(Default)]
pub struct HeldCasters {
    casters: BTreeMap<String, Vec<Caster>>,
    logged: std::collections::BTreeSet<String>,
    /// Slice-0 caster draws of the last frame (receipt).
    pub last_frame: usize,
}

impl HeldCasters {
    /// Records the slice-0 casters of the staged item draw `key` (`models`, its instances' staged root-0 rows
    /// `roots`, the unit's `inputs`) into the open slice-0 pass. Returns the draw count.
    #[cfg(feature = "map-shadow")]
    #[allow(clippy::too_many_arguments)]
    pub fn record(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>,
        pipe: &crate::map_shadows::CasterPipeline, slot: u32, key: &str, models: &ModelInstances,
        roots: &[Vec<u8>], inputs: &HeldInputs) -> usize {
        let pipelines = [&pipe.pipeline, &pipe.pipeline_cull_none, &pipe.pipeline_mirrored];
        let casters = self.casters.entry(key.to_string()).or_default();
        let mut variant = 0;
        let mut n = 0;
        for (instance, root0) in roots.iter().enumerate() {
            if root0.len() < 1536 {
                continue;
            }
            if casters.len() == instance {
                let roots0 = device.create_buffer(&wgpu::BufferDescriptor { label: Some("1209 held item caster root0"), size: 1536, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
                let groups = std::array::from_fn(|s| {
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("1209 held item caster"),
                        layout: &pipe.layouts[0],
                        entries: &[
                            wgpu::BindGroupEntry { binding: 0, resource: roots0.as_entire_binding() },
                            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &pipe.view_cb, offset: s as u64 * 1536, size: wgpu::BufferSize::new(1536) }) },
                        ],
                    })
                });
                casters.push(Caster { roots0, groups });
            }
            let c = &casters[instance];
            queue.write_buffer(&c.roots0, 0, &root0[..1536]);
            let mirrored = crate::map_standard::mirror_selector(&crate::map_standard::root0_world(root0));
            for (path, mesh, vb, ib, first, count) in models.caster_draws() {
                if !inputs.masks.get(path).is_some_and(|m| crate::map_shadows::casts_into_slice(0, *m)) {
                    continue;
                }
                let two = inputs.double_sided.get(&(path.to_string(), mesh.to_string(), first)).copied().unwrap_or(false);
                let v = crate::map_shadows::caster_pipeline_index(if two { crate::map_shadows::CasterCull::None } else { crate::map_shadows::CasterCull::Back }, mirrored);
                if v != variant {
                    variant = v;
                    pass.set_pipeline(pipelines[v]);
                }
                pass.set_bind_group(0, &c.groups[slot as usize % 3], &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(first..first + count, 0, 0..1);
                n += 1;
            }
        }
        if variant != 0 {
            pass.set_pipeline(&pipe.pipeline);
        }
        if self.logged.insert(key.to_string()) {
            println!("906 pf held item shadow {key}: {n} slice-0 caster draws over {} instances (shadowMask {:?}; original caster programs, root0 = the staged item bank)", roots.len(), inputs.masks.values().collect::<Vec<_>>());
        }
        n
    }

    /// Drops the caster buffers of draw keys no longer loaded.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.casters.retain(|k, _| keep(k));
    }
}
