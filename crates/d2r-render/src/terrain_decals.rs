//! A receiver for resident world terrain. Each owner submits the live VM's original
//! renderer inputs in the space of the terrain camera. Material arrays are shared
//! by every instance that draws through this receiver.
use crate::{decal_arrays::DecalArrays, map_decal_receiver as dr, map_lights as ml,
    map_particle_decals as pd, map_shadows::ShadowTargets, map_terrain::TerrainPipeline};
use d2r_particles::{decal::DecalSlots, decal_slots::{DecalNamespace, DecalTextures}};
use d2r_particles::decal_ecs::{DecalDefinition, EcsDecal};
use d2r_map::generation::piece_decals::PieceDecal;
use crate::world_host::{preset_decals as pdx, preset_table::{DecalList, Def, PresetTable, Row}};
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}, sync::{Arc, OnceLock}};

/// decal-receiver 1211 DIAGNOSTIC (not a render path, off by default): `D2R_DECAL_DIAG` is a comma list of
/// rewrites of every particle decal record as it is appended, for GPU A/B runs that split the record geometry from
/// its material and flags:
/// `noangle` clears flag 0x01 and +31 / +32; `nothr` clears flag 0x40; `huge` scales rows 0..2 by 0.05 (the box 20x
/// larger about its centre); `tall` scales row 1 by 0.01 (100x taller); `mask=HH` ands the flags with hex HH;
/// `alpha=g` puts the ORM G layer (slot 5) into the alpha slot 1; `presetslots` (world host) gives every particle
/// record the material bytes of the first preset record.
pub fn diag() -> &'static [String] {
    static ON: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    ON.get_or_init(|| std::env::var("D2R_DECAL_DIAG").map(|v| v.split(',').map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty()).collect()).unwrap_or_default())
}

fn apply_diag(rec: &mut [u8; 112]) {
    let scale = |rec: &mut [u8; 112], from: usize, to: usize, k: f32| {
        for at in (from..to).step_by(4) {
            let v = f32::from_le_bytes(rec[at..at + 4].try_into().unwrap()) * k;
            rec[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
    };
    for token in diag() {
        match token.as_str() {
            "noangle" => { rec[0x31] = 0; rec[0x32] = 0; rec[0x3e] &= !1; }
            "nothr" => rec[0x3e] &= !0x40,
            "huge" => scale(&mut *rec, 0, 0x30, 0.05),
            "tall" => scale(&mut *rec, 0x10, 0x20, 0.01),
            "all" => scale(&mut *rec, 0, 0x30, 0.0),
            "flipz" => for at in [0x08, 0x18, 0x28] { scale(&mut *rec, at, at + 4, -1.0) },
            "alpha=g" => { let g = [rec[0x6a], rec[0x6b]]; if g != [0xff, 0xff] { rec[0x62] = g[0]; rec[0x63] = g[1]; } }
            t => if let Some(mask) = t.strip_prefix("mask=").and_then(|h| u8::from_str_radix(h, 16).ok()) { rec[0x3e] &= mask; },
        }
    }
}

/// decal-receiver 1211 DIAGNOSTIC (off by default): `D2R_DECAL_DUMP=<dir>` writes the records, the material
/// requests, the uploaded layers and the upload log of every 30th receiver prepare to `<dir>/decals-<pid>-<n>.json`.
fn dump_dir() -> Option<&'static PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| std::env::var_os("D2R_DECAL_DUMP").map(PathBuf::from)).as_ref()
}

#[derive(Debug, serde::Serialize)]
pub struct AcceptedDecal {
    pub record: usize,
    pub layer: usize,
    pub renderer: usize,
    pub particle: usize,
    pub uid: i32,
    pub slot: i32,
    pub texture_indices: [u32; 8],
}

#[derive(Default, Debug, serde::Serialize)]
pub struct ProjectionReceipt {
    pub projected_records: usize,
    pub withheld: usize,
    pub accepted: Vec<AcceptedDecal>,
}

#[derive(Default)]
pub struct FrameDecals {
    slots: BTreeMap<String, Vec<DecalSlots>>,
    materials: DecalTextures,
    records: Vec<[u8; 112]>,
    pub withheld: usize,
    presets: PresetTable,
    preset_ids: BTreeMap<pdx::MaterialKey, [u32; 8]>,
    /// decal-receiver 1211 diagnostics: particle records of this frame (before the presets) and the last view.
    particles: usize,
    view: Option<pd::M4>,
}

impl FrameDecals {
    pub fn begin(&mut self) {
        self.records.clear();
        self.withheld = 0;
        self.particles = 0;
    }

    /// decal-receiver 1211 DIAGNOSTIC (`presetslots` in [`diag`]): every particle record takes the material bytes
    /// (+30..+3F, +60..+6F) of the first preset record after them and keeps its own transform.
    pub fn diag_preset_slots(&mut self) {
        // presetslots: bytes +30..+3F and slots +60..+6F; presetbytes: bytes only; presettex: slots only;
        // presetalpha: the alpha slot (+62) only.
        let ranges: &[std::ops::Range<usize>] = match diag().iter().find_map(|t| match t.as_str() {
            "presetslots" => Some(0), "presetbytes" => Some(1), "presettex" => Some(2), "presetalpha" => Some(3), _ => None }) {
            Some(0) => &[0x30..0x40, 0x60..0x70],
            Some(1) => &[0x30..0x40],
            Some(2) => &[0x60..0x70],
            Some(3) => &[0x62..0x64],
            _ => return,
        };
        let n = self.particles;
        let Some(preset) = self.records.get(n).copied() else { return };
        for r in &mut self.records[..n] {
            for range in ranges { r[range.clone()].copy_from_slice(&preset[range.clone()]); }
        }
    }

    /// The renderer list is immutable per original program path. Samples come from
    /// decal_samples on that same bound renderer list and live VM instance.
    pub fn add(&mut self, key: &str, renderers: &[pd::DecalRenderer], samples: &[pd::DecalSample],
        world: &pd::M4, view: &pd::M4) -> usize {
        self.append(key, renderers, samples, world, view, |_, _, _| {})
    }

    pub fn add_traced(&mut self, key: &str, renderers: &[pd::DecalRenderer], samples: &[pd::DecalSample],
        world: &pd::M4, view: &pd::M4) -> ProjectionReceipt {
        let mut receipt = ProjectionReceipt::default();
        receipt.projected_records = self.append(key, renderers, samples, world, view, |record, sample, slots| {
            receipt.accepted.push(AcceptedDecal { record, layer: sample.layer, renderer: sample.renderer,
                particle: sample.particle, uid: sample.handle.0, slot: sample.handle.1, texture_indices: slots.indices });
        });
        receipt.withheld = samples.len() - receipt.projected_records;
        receipt
    }

    fn append(&mut self, key: &str, renderers: &[pd::DecalRenderer], samples: &[pd::DecalSample],
        world: &pd::M4, view: &pd::M4, accepted: impl FnMut(usize, &pd::DecalSample, &DecalSlots)) -> usize {
        if samples.is_empty() { return 0; }
        let slots = self.slots.entry(key.to_owned()).or_insert_with(|| pd::bind_slots(renderers, &mut self.materials));
        let start = self.records.len();
        let held = pd::append_records(&mut self.records, samples, renderers, slots, &pd::attachment(world, view), accepted);
        if !diag().is_empty() {
            self.records[start..].iter_mut().for_each(apply_diag);
        }
        self.particles = self.records.len();
        self.view = Some(*view);
        self.withheld += held;
        samples.len() - held
    }

    /// Appends in-view preset decals using cached piece tables and camera-reused records.
    pub fn add_preset_lists(&mut self, lists: &[&DecalList], view: &[f32; 16], projection: &[f32; 16], trace: bool)
        -> (pdx::PresetFrame, Vec<(DecalNamespace, u32)>)
    {
        let freed = if self.presets.follow(lists) { self.release_presets() } else { Vec::new() };
        let (table, ids, materials, records) = (&mut self.presets, &mut self.preset_ids, &mut self.materials, &mut self.records);
        let start = records.len();
        let room = ml::MAX_DECALS.saturating_sub(start);
        if !trace && let Some(frame) = table.reuse(view, projection, room, records) {
            self.withheld += frame.withheld;
            return (frame, freed);
        }
        let (rows, defs) = (&table.rows, &mut table.defs);
        let frame = pdx::pack_frame(
            lists.iter().flat_map(|l| l.iter()).zip(rows),
            view,
            projection,
            |d, def| {
                let Def { def, key, ids: slots, .. } = &mut defs[def];
                let ids = *slots.get_or_insert_with(|| {
                    *ids.entry(key.clone()).or_insert_with(|| {
                        let (paths, flags) = def.request();
                        materials.request(&paths, flags)
                    })
                });
                EcsDecal::construct(def, ids, d.visibility_tier)
            },
            |r| (records.len() < ml::MAX_DECALS).then(|| { records.push(r); records.len() - 1 }),
            trace,
        );
        if !trace {
            table.keep(view, projection, room, &records[start..], &frame);
        }
        self.withheld += frame.withheld;
        (frame, freed)
    }

    fn release_presets(&mut self) -> Vec<(DecalNamespace, u32)> {
        let live: BTreeSet<&pdx::MaterialKey> = self.presets.defs.iter().map(|d| &d.key).collect();
        let before = self.materials.requested.clone();
        let stale: Vec<pdx::MaterialKey> = self.preset_ids.keys().filter(|k| !live.contains(k)).cloned().collect();
        for k in stale {
            if let Some(ids) = self.preset_ids.remove(&k) {
                if let Err(e) = self.materials.release(&ids) {
                    eprintln!("906 preset decal material release: {}", e.0);
                }
            }
        }
        before
            .iter()
            .filter(|(n, s, _)| !self.materials.requested.iter().any(|(n2, s2, _)| n2 == n && s2 == s))
            .map(|(n, s, _)| (*n, *s))
            .collect()
    }

    /// Wave 1 compatibility wrapper until scene.rs switches to [`Self::add_preset_lists`].
    pub fn add_presets(&mut self, decals: &[&PieceDecal], view: &[f32; 16], projection: &[f32; 16], trace: bool)
        -> (pdx::PresetFrame, Vec<(DecalNamespace, u32)>)
    {
        let mut defs: Vec<(DecalDefinition, pdx::MaterialKey)> = Vec::new();
        let mut index = std::collections::HashMap::new();
        let mut rows = Vec::with_capacity(decals.len());
        for d in decals {
            let at = std::sync::Arc::as_ptr(&d.definition) as usize;
            let def = *index.entry(at).or_insert_with(|| {
                let def = DecalDefinition::from_json(&d.definition);
                let key = pdx::material_key(&def);
                defs.push((def, key));
                defs.len() as u32 - 1
            });
            rows.push(Row { corners: pdx::corners(&pdx::world_f32(&d.world)), def });
        }
        let live: BTreeSet<&pdx::MaterialKey> = defs.iter().map(|(_, k)| k).collect();
        let before = self.materials.requested.clone();
        let stale: Vec<pdx::MaterialKey> = self.preset_ids.keys().filter(|k| !live.contains(k)).cloned().collect();
        for k in stale {
            if let Some(ids) = self.preset_ids.remove(&k) {
                if let Err(e) = self.materials.release(&ids) { eprintln!("906 preset decal material release: {}", e.0); }
            }
        }
        let freed = before.iter().filter(|(n, s, _)| !self.materials.requested.iter().any(|(n2, s2, _)| n2 == n && s2 == s))
            .map(|(n, s, _)| (*n, *s)).collect();
        let (ids, materials, records) = (&mut self.preset_ids, &mut self.materials, &mut self.records);
        let frame = pdx::pack_frame(decals.iter().copied().zip(&rows), view, projection, |d, def| {
            let (def, key) = &defs[def];
            let ids = *ids.entry(key.clone()).or_insert_with(|| { let (paths, flags) = def.request(); materials.request(&paths, flags) });
            EcsDecal::construct(def, ids, d.visibility_tier)
        }, |r| (records.len() < ml::MAX_DECALS).then(|| { records.push(r); records.len() - 1 }), trace);
        self.withheld += frame.withheld;
        (frame, freed)
    }

    pub fn slots(&self, key: &str) -> Option<&[DecalSlots]> {
        self.slots.get(key).map(Vec::as_slice)
    }

    pub fn records(&self) -> &[[u8; 112]] { &self.records }
}

/// Prepend decal rows into `out` reusing its backing buffers.
pub fn prepend_into(base: &ml::LightGrid, decals: &[[u8; 112]], out: &mut ml::LightGrid) -> crate::Result<()> {
    let word = u32::from_le_bytes(base.count);
    let entries = ((word >> 6) & 0x3ff) + ((word >> 16) & 255) + (word >> 24);
    let n = decals.len();
    crate::need(word & 63 == 0 && n <= 63 && n + entries as usize <= 256 && base.grid.len() == ml::GRID_BYTES,
        "terrain decal prefix fits the source light grid")?;
    out.count = (word | n as u32).to_le_bytes();
    if out.grid.len() != ml::GRID_BYTES {
        out.grid.resize(ml::GRID_BYTES, 0);
    }
    if n == 0 {
        out.grid.copy_from_slice(&base.grid);
        out.data.clear();
        out.data.extend_from_slice(&base.data);
        return Ok(());
    }
    out.grid.fill(0);
    for (i, chunk) in out.grid.chunks_exact_mut(4).take(n).enumerate() {
        chunk.copy_from_slice(&(7 * i as u32).to_le_bytes());
    }
    for (dst, src) in out.grid[n * 4..].chunks_exact_mut(4).zip(base.grid.chunks_exact(4)).take(entries as usize) {
        let index = u32::from_le_bytes(src.try_into().unwrap());
        crate::need((index as u64) * 16 < base.data.len() as u64, "light index outside source records")?;
        dst.copy_from_slice(&(index + 7 * n as u32).to_le_bytes());
    }
    out.data.clear();
    out.data.reserve(n * 112 + base.data.len());
    for r in decals { out.data.extend_from_slice(r); }
    out.data.extend_from_slice(&base.data);
    Ok(())
}

/// Prepend decal rows to an existing one-cell grid (including cinematic spotlights).
/// Model and foliage consumers keep the original grid. Caller chooses one-cell or
/// replicated/tiled publication to match its CB10 tile dimensions.
pub fn prepend(base: &ml::LightGrid, decals: &[[u8; 112]]) -> crate::Result<ml::LightGrid> {
    let mut out = ml::LightGrid { count: [0; 4], grid: Vec::new(), data: Vec::new() };
    prepend_into(base, decals, &mut out)?;
    Ok(out)
}

/// A pipeline made at its first use, or before that on a worker; whoever comes second waits for the first.
type PipelineSlot = Arc<OnceLock<Result<dr::TerrainDecalPipeline, String>>>;

fn build_pipeline(root: &Path, device: &wgpu::Device, terrain: &TerrainPipeline, shadow: Option<&ShadowTargets>, arrays: &DecalArrays, grid: [wgpu::Buffer; 3],
    rewrite: impl FnOnce(String) -> Result<String, String>) -> Result<dr::TerrainDecalPipeline, String> {
    let _span = d2r_assets::hitch::span("terrain decal pipeline");
    let mut ps = dr::TerrainDecalProgram::prepare(root, shadow.is_some()).map_err(|e| e.to_string())?;
    ps.pixel_wgsl = rewrite(ps.pixel_wgsl)?;
    dr::TerrainDecalPipeline::new_order_with_grid(device, terrain, &ps, shadow, arrays, grid).map_err(|e| e.to_string())
}

pub struct TerrainReceiver {
    root: PathBuf,
    pub frame: FrameDecals,
    arrays: Option<DecalArrays>,
    grid: Option<[wgpu::Buffer; 3]>,
    uploaded: BTreeSet<(u8,u32)>,
    pipelines: [PipelineSlot; 2],
    /// decal-receiver 1211 diagnostics (`D2R_DECAL_DUMP`): prepare calls and the upload log.
    prepares: u64,
    uploads: Vec<serde_json::Value>,
}

impl TerrainReceiver {
    pub fn new(root: &Path) -> Self {
        Self { root: root.into(), frame: Default::default(), arrays: None, grid: None, uploaded: Default::default(), pipelines: Default::default(),
            prepares: 0, uploads: Vec::new() }
    }

    fn dump(&mut self, shared: bool) {
        let Some(dir) = dump_dir() else { return };
        let n = self.prepares;
        self.prepares += 1;
        if n % 30 != 0 { return; }
        let hex = |r: &[u8; 112]| r.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let json = serde_json::json!({
            "prepare": n, "pid": std::process::id(), "shared_arrays": shared, "view": self.frame.view,
            "particle_records": self.frame.particles, "diag": diag(),
            "records": self.frame.records.iter().map(hex).collect::<Vec<_>>(),
            "requested": self.frame.materials.requested.iter().map(|(ns, s, p)| (*ns as u8, *s, p.clone())).collect::<Vec<_>>(),
            "uploaded": self.uploaded.iter().copied().collect::<Vec<_>>(), "uploads": self.uploads,
        });
        let _ = std::fs::create_dir_all(dir);
        if let Err(e) = std::fs::write(dir.join(format!("decals-{}-{n}.json", std::process::id())), json.to_string()) {
            eprintln!("decal-receiver 1211 dump: {e}");
        }
    }

    /// Call only with a live terrain window and nonempty frame. The two variants
    /// use the same material arrays and the terrain pass's actual depth convention.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, terrain: &TerrainPipeline,
        shadow: Option<&ShadowTargets>) -> Result<&dr::TerrainDecalPipeline, String> {
        self.prepare_rewritten(device, queue, terrain, shadow, Ok)
    }

    /// As [`Self::prepare`], allowing a caller whose terrain pipeline specializes the ring period
    /// (such as the Bestiary Stone floor) to rewrite the decal pixel WGSL before pipeline creation.
    pub fn prepare_rewritten(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        terrain: &TerrainPipeline,
        shadow: Option<&ShadowTargets>,
        rewrite: impl FnOnce(String) -> Result<String, String>,
    ) -> Result<&dr::TerrainDecalPipeline, String> {
        let shared = self.arrays.is_some();
        let arrays = self.arrays.get_or_insert_with(|| DecalArrays::new(device));
        for (ns, slot, path) in &self.frame.materials.requested {
            let key = (*ns as u8, *slot);
            if self.uploaded.contains(&key) { continue; }
            // The permanent default-alpha reservation is never read by owners with original alphas.
            let used = d2r_particles::decal_slots::SLOT_RECIPES.iter().filter(|r| r.namespace == *ns).any(|r| {
                let offset = 0x60 + 2 * r.slot;
                self.frame.records.iter().any(|record| u16::from_le_bytes([record[offset], record[offset+1]]) as u32 == *slot)
            });
            if !used { continue; }
            let rel = d2r_assets::gamefiles::normal(path).ok_or_else(|| format!("invalid decal texture {path}"))?;
            let bytes = d2r_assets::gamefiles::read_under(&self.root.join(".local/extracted"), &rel).map_err(|e| format!("{path}: {e}"))?;
            let texture = d2r_assets::texture::read_texture(&bytes).map_err(|e| format!("{path}: {e}"))?;
            let result = arrays.upload(queue, *ns, *slot, &texture);
            if dump_dir().is_some() {
                let mip0 = texture.mips.first().map_or(0, |m| m.bytes.iter().filter(|b| **b != 0).count());
                self.uploads.push(serde_json::json!({"ns": *ns as u8, "slot": slot, "path": path, "file": rel,
                    "tag": texture.source_format, "w": texture.width, "h": texture.height, "mips": texture.mips.len(),
                    "mip0_nonzero_bytes": mip0, "ok": result.as_ref().err().map(|e| e.to_string())}));
            }
            result.map_err(|e| format!("{path}: {e}"))?;
            self.uploaded.insert(key);
        }
        self.dump(shared);
        let arrays = self.arrays.as_ref().expect("decal arrays created above");
        let grid = self.grid.get_or_insert_with(|| dr::create_decal_grid(device)).clone();
        let made = self.pipelines[usize::from(shadow.is_some())].get_or_init(|| build_pipeline(&self.root, device, terrain, shadow, arrays, grid, rewrite));
        made.as_ref().map_err(Clone::clone)
    }

    /// The work that makes the shadowed pipeline before its first decal, for a worker; `None` without shared arrays.
    pub fn pipeline_ahead(&self, device: &wgpu::Device, terrain: &TerrainPipeline, shadow: &ShadowTargets) -> Option<impl FnOnce() + Send + 'static> {
        let arrays = self.arrays.clone()?;
        let grid = self.grid.clone()?;
        let (slot, root, device, terrain, shadow) = (self.pipelines[1].clone(), self.root.clone(), device.clone(), terrain.clone(), shadow.clone());
        Some(move || {
            let _ = slot.get_or_init(|| build_pipeline(&root, &device, &terrain, Some(&shadow), &arrays, grid, Ok));
        })
    }

    pub fn add_preset_lists(&mut self, lists: &[&DecalList], view: &[f32; 16], projection: &[f32; 16], trace: bool) -> pdx::PresetFrame {
        let (frame, freed) = self.frame.add_preset_lists(lists, view, projection, trace);
        for (ns, slot) in freed {
            self.uploaded.remove(&(ns as u8, slot));
        }
        frame
    }

    pub fn add_presets(&mut self, decals: &[&PieceDecal], view: &[f32; 16], projection: &[f32; 16], trace: bool) -> pdx::PresetFrame {
        let (frame, freed) = self.frame.add_presets(decals, view, projection, trace);
        for (ns, slot) in freed {
            self.uploaded.remove(&(ns as u8, slot));
        }
        frame
    }

    /// receives_decals: the model decal receiver's arrays (`crate::model_decals`) become this receiver's, so
    /// both read the same uploaded slots. Only before the first [`Self::prepare`].
    pub fn share_arrays(&mut self, arrays: crate::decal_arrays::DecalArrays) {
        if self.arrays.is_none() {
            self.arrays = Some(arrays);
        }
    }

    /// Shares a pre-allocated decal light grid across all pipelines built by this receiver.
    pub fn share_grid(&mut self, grid: [wgpu::Buffer; 3]) {
        if self.grid.is_none() && self.pipelines.iter().all(|slot| slot.get().is_none()) {
            self.grid = Some(grid);
        }
    }

    pub fn pipeline(&self, shadows: bool) -> Option<&dr::TerrainDecalPipeline> {
        self.pipelines[usize::from(shadows)].get()?.as_ref().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decal_prefix_preserves_point_spot_and_unit_records() {
        let mut base = ml::LightGrid {
            count: ((1_u32 << 6) | (1 << 16) | (1 << 24)).to_le_bytes(),
            grid: vec![0; ml::GRID_BYTES], data: (0..176).map(|i| i as u8).collect(),
        };
        for (chunk, index) in base.grid.chunks_exact_mut(4).zip([0u32,3,7]) {
            chunk.copy_from_slice(&index.to_le_bytes());
        }
        assert_eq!(prepend(&base, &[]).unwrap(), base);
        let rows = [[13;112],[42;112]];
        let packed = prepend(&base, &rows).unwrap();
        assert_eq!(u32::from_le_bytes(packed.count), u32::from_le_bytes(base.count) | 2);
        let offsets: Vec<_> = packed.grid[..20].chunks_exact(4).map(|r| u32::from_le_bytes(r.try_into().unwrap())).collect();
        assert_eq!(offsets, [0,7,14,17,21]);
        assert_eq!(packed.data[..224], rows.concat());
        assert_eq!(packed.data[224..], base.data);
        assert!(prepend(&base, &[[0;112];64]).is_err());
        assert!(prepend(&packed, &rows).is_err());
    }

    #[test]
    fn preset_table_reuses_two_cameras_and_drops_released_pieces() {
        let ident: [f32; 16] = std::array::from_fn(|i| if i % 5 == 0 { 1.0 } else { 0.0 });
        let mut alt = ident;
        alt[12] = 0.001;
        let def = Arc::new(serde_json::json!({
            "diffuseMap": "a/m0_ALB.texture", "ormMap": "a/m0_ORM.texture", "normalMap": "a/m0_NRM.texture",
            "applyToAlbedo": true, "applyToNormal": true, "applyToOcclusion": true,
            "applyToRoughness": true, "applyToMetalness": true, "heightFade": 0.1
        }));
        let make_piece = |x: f64| -> DecalList {
            Arc::new(vec![PieceDecal {
                preset: true, window: (0, 0), entity: "d0".into(), id: 0, source: "test".into(),
                definition: def.clone(), visibility_tier: None,
                world: [[0.2, 0., 0., 0.], [0., 0.2, 0., 0.], [0., 0., 0.2, 0.], [x, 0., 0.5, 1.]],
            }])
        };
        let a = make_piece(0.0);
        let gone = Arc::downgrade(&a);
        let mut frame = FrameDecals::default();
        frame.begin();
        let (f0, _) = frame.add_preset_lists(&[&a], &ident, &ident, false);
        assert!(!f0.reused && f0.appended == 1);
        let expected = frame.records().to_vec();
        frame.begin();
        let (f1, _) = frame.add_preset_lists(&[&a], &ident, &alt, false);
        assert!(!f1.reused);
        frame.begin();
        let (f2, _) = frame.add_preset_lists(&[&a], &ident, &ident, false);
        assert!(f2.reused && frame.records() == expected.as_slice());
        frame.begin();
        let (f3, _) = frame.add_preset_lists(&[&a], &ident, &alt, false);
        assert!(f3.reused);
        drop(a);
        assert!(gone.upgrade().is_none());
        let b = make_piece(0.1);
        frame.begin();
        let (f4, _) = frame.add_preset_lists(&[&b], &ident, &ident, false);
        assert!(!f4.reused);
        assert_eq!(std::mem::size_of::<Row>(), 132);
    }
}
