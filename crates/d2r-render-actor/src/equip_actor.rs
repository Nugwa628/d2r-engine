//! equip round 3: child module of `map_actor` (private fields of the actor types).
//!
//! - [`ModelInstances::copy`]: a held item set's copy for one unit or one colour. The copy draws with its own
//!   root16 (its colour) and, for a skinned item, its own pose; the immutable resources stay shared: the uploaded
//!   textures (the per-device view cache) and the template's index buffers, and for a rigid item also its vertex
//!   buffers. A skinned copy owns only its vertex buffers (the pose written each frame).
//! - [`BodyTint`]: one colour on armor parts (UnitPart `torso`, `legs`, `rarm`, `larm`, `special1`,
//!   `special2`; D2MOO `INVENTORY_GetItemSaveGfxInfo` gives the body armor's colour to all six). A second
//!   [`ActorGpu`] over the actor's own geometry draws those groups with `ps_models_p` key 104 and the colour
//!   root16; the actor's key-0 draw skips them.
//! - [`BodyTints`]: one [`BodyTint`] per colour of the unit's parts (each part with the selector
//!   of the item that fills it, `tint::body_groups`); used by the other player units and the avatar.
//! - [`ActorSet::add_clips`]: the look's action clips, decoded after its locomotion was drawn, become the
//!   set's full clip list (one copy: the shared set, no rebind).
//! - [`ModelInstances::record_with`]: a copy's staged draws with another pipeline (the ethereal
//!   layer depth row).
use super::*;

impl ActorSet {
    /// The clip list the poses read: the full list once [`Self::add_clips`] ran, else the loaded clips.
    pub fn clips_now(&self) -> &std::sync::Arc<Vec<(String, d2r_animation::Animation)>> {
        self.full_clips.get().unwrap_or(&self.clips)
    }

    /// The bundle this set's clips came from (`<entity dir>/animation/combined.animations`).
    #[cfg_attr(not(test), allow(dead_code))] // The runtime takes clientmove's second-stage actor
    pub fn bundle_path(&self) -> &str {
        &self.bundle_path
    }

    /// Decodes `clips` from `bundle` (bytes of [`Self::bundle_path`]) and makes them part of the set's clip list
    /// (once per set). Returns the clips the install lacks with their errors. A clip already loaded is kept.
    #[cfg_attr(not(test), allow(dead_code))] // The runtime takes clientmove's second-stage actor
    pub fn add_clips(&self, bundle: &[u8], clips: &[&str]) -> Result<BTreeMap<String, String>> {
        let now = self.clips_now();
        let mut all: Vec<(String, d2r_animation::Animation)> = now.iter().map(|(n, a)| (n.clone(), a.clone())).collect();
        let mut missing = BTreeMap::new();
        for &clip in clips {
            if all.iter().any(|(n, _)| n == clip) {
                continue;
            }
            let decoded = d2r_animation::decode::read_animation(&mut Reader::new(bundle)?, clip)
                .map_err(Error::from)
                .and_then(|animation| {
                    need(animation.duration.is_finite() && animation.duration > 0., "original clip duration")?;
                    Ok(animation)
                });
            match decoded {
                Ok(animation) => all.push((clip.to_owned(), animation)),
                Err(error) => {
                    missing.insert(clip.to_owned(), error.to_string());
                }
            }
        }
        self.full_clips.set(std::sync::Arc::new(all)).map_err(|_| bad("the set's action clips were added already"))?;
        Ok(missing)
    }

    /// The UnitPart name of each drawn mesh (load order), when the residency tags cover every mesh.
    pub(crate) fn mesh_parts(&self) -> Option<Vec<&str>> {
        (self.preview_sources.meshes.len() == self.meshes.len()).then(|| self.preview_sources.meshes.iter().map(|(p, _)| p.as_str()).collect())
    }
}

impl PlayerActor {
    /// equip: the skin worker holds the clip list of its start; after [`ActorSet::add_clips`] the next
    /// per-frame skin starts a new one (the frame thread skins meanwhile).
    #[allow(dead_code)] // int merge: the runtime takes clientmove's second-stage actor instead
    pub(crate) fn clips_changed(&mut self) {
        self.skin_worker = None;
    }
}

fn clone_pose(pose: &ActorPose) -> ActorPose {
    ActorPose {
        meshes: pose.meshes.iter().map(|m| ActorMesh { name: m.name.clone(), raw20: m.raw20.clone(), indices: m.indices.clone(), groups: m.groups.clone() }).collect(),
        textures: pose.textures.clone(),
        root_rotation: pose.root_rotation,
        receipt: pose.receipt.clone(),
    }
}

fn geometry(device: &wgpu::Device, pose: &ActorPose) -> Vec<(wgpu::Buffer, wgpu::Buffer)> {
    use wgpu::util::DeviceExt;
    pose.meshes.iter().map(|m| {
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1300 shared item raw20"), contents: &m.raw20, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST });
        let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1300 shared item u32 indices"), contents: bytemuck_u32(&m.indices), usage: wgpu::BufferUsages::INDEX });
        (vb, ib)
    }).collect()
}

impl ModelInstances {
    /// An unbound copy of this set (same models, poses and texture payloads) for one unit or one colour. The template
    /// keeps (or makes) its geometry and shares it: `own_vertices` = false shares the vertex and index buffers (a
    /// rigid item), true gives the copy its own vertex buffers over the shared index buffers (a skinned item, whose
    /// pose is written into them each frame).
    pub fn copy(&mut self, device: &wgpu::Device, own_vertices: bool) -> Self {
        use wgpu::util::DeviceExt;
        if self.device.as_ref() != Some(device) {
            // The template binds on this device at its next stage (its stage resets on a new device).
            self.device = Some(device.clone());
            for m in &mut self.models {
                m.gpu = None;
                m.views = None;
                m.donor = None;
                m.shared = None;
            }
        }
        let mut models = Vec::with_capacity(self.models.len());
        for m in &mut self.models {
            let shared = match (&m.shared, &m.gpu) {
                (Some(s), _) => s.clone(),
                (None, Some(g)) => g.vbs.clone(),
                (None, None) => geometry(device, &m.pose),
            };
            m.shared = Some(shared.clone());
            let geometry = if own_vertices {
                shared.iter().zip(&m.pose.meshes).map(|((_, ib), mesh)| {
                    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1300 unit item raw20"), contents: &mesh.raw20, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST });
                    (vb, ib.clone())
                }).collect()
            } else {
                shared
            };
            models.push(InstancedModel { path: m.path.clone(), pose: clone_pose(&m.pose), mesh_layers: m.mesh_layers.clone(), views: None, gpu: None, donor: None, tail_id: None, staged: vec![], staged_cb4: vec![], shared: Some(geometry), raw20_gen: 0, gpu_pose: None, gpu_rows: false, gpu_refused: false, glass: m.glass.clone() });
        }
        Self { device: Some(device.clone()), models, gpu_sources: Default::default(), tails: Default::default(), instance_id: next_model_instance_id(), bind_epoch: 0, worn_masks_ready: self.worn_masks_ready, skipped_ring_full: 0, skipped_no_donor: 0, terrain_donor_binds: 0, drawn_last_frame: 0, entry_states: Vec::new() }
    }

    /// draws the staged instances (as [`Self::record`]) with `pipeline` in place of the bound one (None: the
    /// bound one). The ethereal layer depth row uses the bound copy's groups and buffers. Returns the draws recorded.
    pub fn record_with(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: Option<&wgpu::RenderPipeline>) -> usize {
        let mut n = 0;
        for m in &self.models {
            let Some(g) = &m.gpu else { continue };
            for &(off, root0, mask, _) in &m.staged {
                if mask == 0 {
                    continue;
                }
                let r0 = root0.unwrap_or(off);
                pass.set_pipeline(pipeline.unwrap_or(&g.pipeline));
                for d in &g.draws {
                    if mask != u32::MAX && m.mesh_layers.get(d.mesh).copied().unwrap_or(u32::MAX) & mask == 0 {
                        continue;
                    }
                    let (vb, ib) = &g.vbs[d.mesh];
                    pass.set_bind_group(0, g.palettes.get(d.mesh).map_or(&g.group0, |p| &p.1), &[r0, off]);
                    pass.set_bind_group(1, &d.group1, &[off; 4]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
                    n += 1;
                }
            }
        }
        n
    }

    /// Records staged visible meshes into a Warlock outline pass (Pass A emission or Pass C
    /// interior cutout) using the caller's `ps_models_outline_p` pipeline and group-1 bind group.
    pub fn record_outline(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: &wgpu::RenderPipeline,
        ps_group: &wgpu::BindGroup,
    ) -> usize {
        let mut n = 0;
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, ps_group, &[]);
        for m in &self.models {
            let Some(g) = &m.gpu else { continue };
            for &(off, root0, mask, _) in &m.staged {
                if mask == 0 {
                    continue;
                }
                let r0 = root0.unwrap_or(off);
                for d in &g.draws {
                    if mask != u32::MAX && m.mesh_layers.get(d.mesh).copied().unwrap_or(u32::MAX) & mask == 0 {
                        continue;
                    }
                    let (vb, ib) = &g.vbs[d.mesh];
                    pass.set_bind_group(0, g.palettes.get(d.mesh).map_or(&g.group0, |p| &p.1), &[r0, off]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
                    n += 1;
                }
            }
        }
        n
    }

    /// Batch evidence of the shared geometry: (meshes, vertex buffers shared, index buffers shared) between this
    /// copy and `other` (the same buffer objects, wgpu identity).
    pub fn shares_geometry(&self, other: &Self) -> (usize, usize, usize) {
        let mine: Vec<&(wgpu::Buffer, wgpu::Buffer)> = self.models.iter().flat_map(|m| m.shared.iter().flatten()).collect();
        let theirs: Vec<&(wgpu::Buffer, wgpu::Buffer)> = other.models.iter().flat_map(|m| m.shared.iter().flatten()).collect();
        let n = mine.len().min(theirs.len());
        let v = mine.iter().zip(&theirs).filter(|(a, b)| a.0 == b.0).count();
        let i = mine.iter().zip(&theirs).filter(|(a, b)| a.1 == b.1).count();
        (n, v, i)
    }
}

/// loadperf Report 83: zero-alloc steady-state `BodyTints::stage` + root16 dirty skip
/// and zero-alloc scratch reuse in `weaponcast::Held::stage`.
/// Off: `D2R_ACTOR_TINT_WEAPON_FAST=0`.
pub const ACTOR_TINT_WEAPON_FAST_ENV: &str = "D2R_ACTOR_TINT_WEAPON_FAST";

pub fn actor_tint_weapon_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| actor_tint_weapon_fast_for(std::env::var(ACTOR_TINT_WEAPON_FAST_ENV).ok().as_deref()))
}

pub fn actor_tint_weapon_fast_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

/// The armor parts' or status colour draw of one unit: a key-104 [`ActorGpu`] sharing the
/// actor's primary GPU-skinned bone palettes and raw28 geometry (or raw20 vertex buffers on
/// the CPU fallback) with its own 1,536-byte tinted `root16` uniform buffer.
pub struct BodyTint {
    gpu: ActorGpu,
    /// The actor's bind it was made over (`PlayerActor::rebinds`) and its set.
    rebinds: u64,
    set: usize,
    selector: (u32, u32),
    parts: Vec<&'static str>,
    /// (mesh, first index) of the tinted draws and of the other draws.
    pub tinted: Vec<(usize, u32)>,
    untinted: Vec<(usize, u32)>,
    /// When true, this unit-state tint (`cold` / `freeze` / `poison`) covers ALL actor meshes
    /// including `skin_skip` (suppressing the untinted `SkinGpu` pass).
    full_body: bool,
    /// Last written 1,536-byte tinted root16 slice (skip identical GPU writes).
    last_r16: Option<[u8; 1536]>,
    /// Whether this tinted draw bound the shared Warlock Fresnel textures on `t20..t24`.
    warlock_bound: bool,
    pub receipt: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TintSkinMode {
    SharedGpuSkin4,
    SharedCpuRaw20,
}

/// Selects the geometry sharing route for a tinted `PlayerActor` draw.
/// A GPU-skinned primary actor always shares its raw28 geometry and bone palettes via
/// `vs_models_v` key 4 + `ps_models_p` key 104 without CPU vertex skinning.
fn tint_skin_mode(primary_skin4: bool) -> TintSkinMode {
    if primary_skin4 {
        TintSkinMode::SharedGpuSkin4
    } else {
        TintSkinMode::SharedCpuRaw20
    }
}

impl BodyTint {
    /// Whether the draw was bound over `actor`'s present bind and set.
    pub fn bound_over(&self, actor: &PlayerActor) -> bool {
        self.rebinds == actor.rebinds && self.set == std::sync::Arc::as_ptr(&actor.set) as usize
    }
}

impl PlayerActor {
    /// Binds `ps_models_p` key 104 over `g`'s geometry: when `g.is_skin4()` is true, pairs
    /// `vs_models_v` key 4 with `pipeline.ps` and shares `g`'s raw28 VBs/IBs and per-mesh
    /// bone-palette bind groups; on the CPU raw20 fallback, shares `g`'s posed raw20 VBs/IBs.
    #[allow(clippy::too_many_arguments)]
    fn bind_tint_geometry(
        &self, g: &ActorGpu, device: &wgpu::Device, pipeline: &StandardPipeline,
        ring: &BankRing, bank: &[u8],
        views: &[(String, wgpu::TextureView)],
        warlock: Option<(&crate::warlock_gpu::WarlockEffectTextures, u32)>,
    ) -> Result<ActorGpu> {
        let label = match tint_skin_mode(g.is_skin4()) {
            TintSkinMode::SharedGpuSkin4 => "equip body tint key 4 (original vs_models_v-4 + ps_models_p-104)",
            TintSkinMode::SharedCpuRaw20 => "equip body tint raw20 (original vs_models_v-0 + ps_models_p-104)",
        };
        gpuskin::bind_variant_shared(
            device,
            pipeline,
            ring,
            &self.set,
            g,
            bank,
            &self.donor_images,
            views,
            &self.set.emissive.draws,
            warlock,
            label,
        )
    }

    /// Stages the armor parts' colour draw after [`Self::stage_owned_terrain`] of this frame: binds it on the first
    /// frame (and after the actor bound again, a set swap or a new colour), then writes its root16 from this frame's
    /// bank (`bank`, the actor's) with the colour rows (`tint`: `equip_tint::apply_tint_root16`). Returns
    /// whether the parts draw tinted this frame. `parts`: the UnitPart names the colour covers; `full_body`: a
    /// whole-unit state colour over every mesh instead (`parts` is empty).
    #[allow(clippy::too_many_arguments)]
    pub fn stage_body_tint(
        &self,
        slot: &mut Option<BodyTint>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        ring: &BankRing,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        tint: &dyn Fn(&mut [u8]) -> std::result::Result<(), String>,
        tint_root16: &dyn Fn(&mut [u8]) -> std::result::Result<(), String>,
        selector: (u32, u32),
        parts: &[&'static str],
        full_body: bool,
    ) -> Result<bool> {
        let (Some(g), Some(_)) = (&self.gpu, self.staged) else { return Ok(false) };
        let warlock_rarm = !full_body
            && parts.contains(&"rarm")
            && self.set.warlock_effects.is_some()
            && crate::warlock_gpu::fresnel_enabled();
        let warlock_tex = if warlock_rarm {
            self.warlock_textures.as_deref().map(|wt| (wt, 0x200u32))
        } else {
            None
        };
        let warlock_bound = warlock_tex.is_some();
        let fresh = slot.as_ref().is_some_and(|t| {
            t.bound_over(self)
                && t.selector == selector
                && t.parts == parts
                && t.full_body == full_body
                && t.warlock_bound == warlock_bound
                && t.gpu.is_skin4() == g.is_skin4()
        });
        let apply_warlock = |r16: &mut [u8]| -> Result<()> {
            if warlock_rarm {
                if let Some(def) = self.set.warlock_effects.as_ref() {
                    let role = d2r_assets::warlock_effects::ModelRole::Arm {
                        mask_channel: self.set.warlock_rarm_mask_channel,
                    };
                    d2r_assets::warlock_effects::write_cb2_slice(r16, Some(def), role, self.warlock_state())
                        .map_err(bad)?;
                }
            }
            Ok(())
        };
        if fresh && crate::map_actor::actor_fast_stage_on() {
            if let Some(cached) = self.cached_bank().filter(|c| c.len() >= 17 * 1536) {
                let mut r16 = [0u8; 1536];
                r16.copy_from_slice(&cached[16 * 1536..17 * 1536]);
                tint_root16(&mut r16).map_err(bad)?;
                apply_warlock(&mut r16)?;
                let t = slot.as_mut().ok_or_else(|| bad("bound body tint"))?;
                if !(actor_tint_weapon_fast_on() && t.last_r16.as_ref() == Some(&r16)) {
                    t.gpu.write_root16_slice(queue, &r16)?;
                    t.last_r16 = Some(r16);
                }
                return Ok(!t.tinted.is_empty());
            }
        }
        let mut b = match self.cached_bank() {
            Some(cached) => cached.to_vec(),
            None => bank(&g.source_bank)?,
        };
        tint(&mut b).map_err(bad)?;
        if b.len() >= 17 * 1536 {
            apply_warlock(&mut b[16 * 1536..17 * 1536])?;
        }
        if !fresh {
            *slot = None;
            let names = match self.set.mesh_parts() {
                Some(names) => names,
                None if full_body => vec![""; self.set.meshes.len()],
                None => return Err(bad("no UnitPart residency of the set's meshes")),
            };
            let views = self.views.as_ref().ok_or_else(|| bad("uploaded actor textures"))?;
            let gpu = self.bind_tint_geometry(g, device, pipeline, ring, &b, views, warlock_tex)?;
            let (tinted, untinted): (Vec<(usize, u32)>, Vec<(usize, u32)>) = if full_body {
                (gpu.draws.iter().map(|d| (d.mesh, d.first)).collect(), Vec::new())
            } else {
                gpu.draws.iter().map(|d| (d.mesh, d.first)).partition(|(m, first)| {
                    names.get(*m).is_some_and(|n| parts.contains(n))
                        && self.set.meshes[*m].groups.iter().find(|grp| grp.first_index == *first)
                            .and_then(|grp| grp.maps.get("MaskTexture"))
                            .is_some_and(|path| views.iter().any(|(uploaded, _)| uploaded == path))
                })
            };
            let receipt = json!({"selector": selector, "parts": parts, "fullBody": full_body, "skin4": gpu.is_skin4(), "tintedDraws": tinted.len(), "otherDraws": untinted.len(),
                "meshes": tinted.iter().map(|(m, f)| format!("{} {} @{f}", names[*m], self.set.meshes[*m].name)).collect::<Vec<_>>()});
            let set = std::sync::Arc::as_ptr(&self.set) as usize;
            *slot = Some(BodyTint { gpu, rebinds: self.rebinds, set, selector, parts: parts.to_vec(), tinted, untinted, full_body, last_r16: None, warlock_bound, receipt });
        }
        let t = slot.as_mut().ok_or_else(|| bad("bound body tint"))?;
        if b.len() >= 17 * 1536 {
            let mut r16 = [0u8; 1536];
            r16.copy_from_slice(&b[16 * 1536..17 * 1536]);
            if !(actor_tint_weapon_fast_on() && t.last_r16.as_ref() == Some(&r16)) {
                t.gpu.write_root16_slice(queue, &r16)?;
                t.last_r16 = Some(r16);
            }
        } else {
            t.gpu.write_root16(queue, &b)?;
            t.last_r16 = None;
        }
        Ok(!t.tinted.is_empty())
    }

    /// [`Self::record`] with the armor parts drawn by `tints` (each staged this frame, one colour each) instead of the
    /// key-0 body draw. When a whole-unit colour state (`full_body`) is active, ALL body and skin meshes draw
    /// through the tinted key-104 pipeline (`mask_floor = 1.0`) and the untinted `self.skin` pass is skipped.
    pub fn record_tinted(&self, pass: &mut wgpu::RenderPass<'_>, tints: &[&BodyTint]) {
        let tints: Vec<&BodyTint> = tints.iter().copied().filter(|t| !t.tinted.is_empty()).collect();
        if tints.is_empty() {
            self.record(pass);
            return;
        }
        if bench_draw::enabled() {
            bench_draw::colour(self, |trace| self.record_tints(pass, &tints, trace));
        } else {
            self.record_tints(pass, &tints, &mut ());
        }
    }

    fn record_tints(&self, pass: &mut wgpu::RenderPass<'_>, tints: &[&BodyTint], trace: &mut impl bench_draw::Draws) {
        if let (Some(g), Some(off)) = (&self.gpu, self.staged) {
            if let Some(full) = tints.iter().copied().find(|t| t.full_body) {
                full.gpu.record_body(pass, off, off, &[], "full_tint", trace);
                #[cfg(feature = "map-shadow")]
                if let Some(h) = &self.hair {
                    h.record_hair(pass, trace);
                }
                return;
            }
            let mut skip = self.skin_skip.clone();
            for t in tints {
                skip.extend(&t.tinted);
            }
            #[cfg(feature = "map-shadow")]
            if let Some(rarm) = self
                .warlock_rarm
                .as_ref()
                .filter(|r| !r.rarm_draws.is_empty() && self.warlock_arm_fresnel_active())
            {
                skip.extend(&rarm.rarm_draws);
            }
            g.record_body(pass, off, off, &skip, "body", trace);
            #[cfg(feature = "map-shadow")]
            if let Some(s) = &self.skin {
                s.record_skin(pass, &[], trace);
            }
            #[cfg(feature = "map-shadow")]
            if let Some(h) = &self.hair {
                h.record_hair(pass, trace);
            }
            for t in tints {
                let mut other = self.skin_skip.clone();
                other.extend(&t.untinted);
                t.gpu.record_body(pass, off, off, &other, "tint", trace);
            }
            #[cfg(feature = "map-shadow")]
            if let Some(rarm) = self
                .warlock_rarm
                .as_ref()
                .filter(|r| !r.rarm_draws.is_empty() && self.warlock_arm_fresnel_active())
            {
                let mut rarm_skip = self.skin_skip.clone();
                rarm_skip.extend(&rarm.other_draws);
                for t in tints {
                    rarm_skip.extend(&t.tinted);
                }
                rarm.gpu.record_body(pass, off, off, &rarm_skip, "warlock_rarm", trace);
            }
        }
    }
}

#[cfg(test)]
mod cold_tint_tests {
    use super::*;

    #[test]
    fn hero_and_hireling_tints_share_gpu_skin4_without_cpu_fallback() {
        assert_eq!(tint_skin_mode(true), TintSkinMode::SharedGpuSkin4);
        assert_eq!(tint_skin_mode(false), TintSkinMode::SharedCpuRaw20);
    }

    #[test]
    #[ignore = "requires installed Sorceress assets (D2R_GAME_FILES)"]
    fn hero_cold_sorceress_key4_meshes_and_palettes_cover_actor() {
        let game = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
        let mut actor = PlayerActor::sorceress(&mut src).unwrap();
        assert!(!actor.set.meshes.is_empty());
        for source in actor.set.meshes.iter() {
            let raw28 = source.raw28.as_ref().expect("key-4 raw28 mesh");
            assert_eq!(raw28.len(), source.vertices.len() * 28);
            assert!(source.palette.len() <= crate::map_hair::PREVIOUS_ENTRY);
            assert!(source.indices.iter().all(|&i| (i as usize) < source.vertices.len()));
        }
        actor.set_player([1.0, 0.0, 0.0], true, 1.0 / 30.0);
        let pose = actor.set.pose_matrices_key(&actor.pose_key_now().unwrap()).unwrap();
        for source in actor.set.meshes.iter() {
            let mut rows = Vec::new();
            gpuskin::palette_rows(&pose.skin, &source.palette, &mut rows).unwrap();
            assert_eq!(rows.len(), source.palette.len() * 48);
        }
    }

    fn gpu() -> (wgpu::Device, wgpu::Queue) {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = if cfg!(windows) { wgpu::Backends::DX12 } else { wgpu::Backends::VULKAN };
        #[cfg(windows)]
        {
            desc.backend_options.dx12 = crate::precise_stage::dx12::compiler_options();
        }
        let adapter = crate::map_terrain::pollster_block(wgpu::Instance::new(desc).request_adapter(&Default::default())).unwrap();
        crate::map_terrain::pollster_block(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: adapter.features() - wgpu::Features::all_experimental_mask(),
            required_limits: adapter.limits(),
            ..Default::default()
        })).unwrap()
    }

    /// A one-texel donor image (`layers`: 6 for the environment cube).
    fn donor_image(device: &wgpu::Device, layers: u32) -> wgpu::TextureView {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: layers },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        }).create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(if layers == 6 { wgpu::TextureViewDimension::Cube } else { wgpu::TextureViewDimension::D2 }),
            ..Default::default()
        })
    }

    /// A state colour's CB2 write: 0x120 colour bytes and the mask floor at 0x148.
    fn colour(root16: &mut [u8], seed: u8) {
        for (i, b) in root16[..0x120].iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(seed);
        }
        root16[0x148..0x14C].copy_from_slice(&1f32.to_le_bytes());
    }

    #[test]
    #[ignore = "requires a GPU and installed Sorceress assets (D2R_GAME_FILES)"]
    fn state_tint_uploads_the_same_bytes_as_the_whole_bank_route() {
        let (device, queue) = gpu();
        let game = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
        let mut actor = PlayerActor::sorceress(&mut src).unwrap();
        let pipeline = StandardPipeline::new(&device, &crate::standard_translate::map_program().unwrap()).unwrap();
        let ring = BankRing::new(&device, 2, 4).unwrap();
        let bank_of = |n: u8| (0..BANK_BYTES).map(|i| (i as u8).wrapping_mul(7).wrapping_add(n)).collect::<Vec<u8>>();
        let mut world = [0f32; 16];
        for i in [0, 5, 10, 15] {
            world[i] = 1.;
        }
        let source = actor_source_bank(&vec![0; BANK_BYTES], &world).unwrap();
        let images = vec![(34, donor_image(&device, 6)), (35, donor_image(&device, 1)), (37, donor_image(&device, 1))];
        let views = payload_views(&device, &queue, "state tint test", &actor.set.textures).unwrap();
        actor.set_player([1., 0., 0.], true, 1. / 30.);
        let mut bind = |actor: &mut PlayerActor| {
            let pose = actor.set.pose_key(&actor.pose_key_now().unwrap()).unwrap();
            actor.gpu = Some(ActorGpu::bind_views(&device, &pipeline, &ring, &pose, source.clone(), &bank_of(0), &images, &views).unwrap());
            actor.rebinds += 1;
        };
        bind(&mut actor);
        actor.donor_images = images.clone();
        actor.views = Some(views.clone());
        actor.staged = Some(0);
        let mut slot = None;
        let mut bound = None;
        // (bank of the frame, state shift, the actor binds again first, the present draw is kept)
        for (frame, (n, shift, rebind, kept)) in [
            (1, 73, false, false), (1, 73, false, true), (2, 73, false, true), (2, 104, false, false),
            (3, 104, false, true), (3, 104, true, false), (4, 104, false, true), (4, 73, false, false),
        ].into_iter().enumerate() {
            if rebind {
                bind(&mut actor);
            }
            actor.last_bank = Some(bank_of(n));
            let seed = shift as u8;
            let whole = |b: &mut [u8]| { colour(&mut b[16 * 1536..17 * 1536], seed); Ok(()) };
            let slice = |r: &mut [u8]| { colour(r, seed); Ok(()) };
            let no_bank = |_: &[u8]| -> Result<Vec<u8>> { panic!("the staged bank is cached") };
            assert!(actor.stage_body_tint(&mut slot, &device, &queue, &pipeline, &ring, &no_bank, &whole, &slice, (u32::MAX, shift), &[], true).unwrap());
            let t = slot.as_ref().unwrap();
            assert!(t.bound_over(&actor) && t.full_body && t.untinted.is_empty() && t.tinted.len() == t.gpu.draws.len());
            assert_eq!(bound.as_ref() == Some(&t.gpu.root16), kept, "frame {frame}: bound draw");
            bound = Some(t.gpu.root16.clone());
            let mut reference = bank_of(n);
            whole(&mut reference).unwrap();
            let reference = crate::map_standard::steady_state_root16(&reference[16 * 1536..17 * 1536]);
            assert_eq!(*t.gpu.root16_written.lock().unwrap(), reference, "frame {frame}: root 16 bytes");
        }
    }

    #[test]
    fn warlock_tinted_rarm_cb2_preserves_item_colour_rows_and_gates_unarmed_fresnel() {
        use d2r_assets::warlock_effects::{self, ModelEffects, ModelRole, RuntimeState, cb2};
        let def = ModelEffects {
            fresnel_effect_settings: warlock_effects::Fresnel {
                hand_fresnel_gradient_cursor: 0.35,
                hand_fresnel_u_scroll_step: -0.7,
                hand_fresnel_v_scroll_step: 0.5,
                hand_fresnel_power: 1.0,
                hand_fresnel_alpha: 1.0,
                hand_noise_base_contribution: 1.0,
                hand_noise_blend_contribution: 1.0,
                hand_uv_scale_x: 5.0,
                hand_uv_scale_y: 10.0,
                weapon_fresnel_gradient_cursor: 0.3,
                weapon_fresnel_u_scroll_step: 0.5,
                weapon_fresnel_v_scroll_step: 1.25,
                weapon_fresnel_power: 1.0,
                weapon_fresnel_alpha: 1.0,
                weapon_noise_base_contribution: 1.0,
                weapon_noise_blend_contribution: 1.0,
                weapon_uv_scale_x: 1.0,
                weapon_uv_scale_y: 1.0,
                vertical_cursor_step: 0.325,
                mirrored_weapon_starting_strength: 0.8,
                is_on_arm: true,
                is_on_weapon: false,
                is_on_mirrored_weapon: true,
            },
            outline_effect_settings: warlock_effects::Outline {
                hand_outline_gradient_cursor: 1.0,
                hand_outline_u_scroll_step: 0.5,
                hand_outline_v_scroll_step: 1.25,
                hand_outline_intensity: 2.3,
                hand_noise_base_contribution: 1.0,
                hand_noise_blend_contribution: 1.0,
                weapon_outline_gradient_cursor: 0.3,
                weapon_outline_u_scroll_step: 0.5,
                weapon_outline_v_scroll_step: 1.25,
                weapon_outline_intensity: 1.5,
                weapon_noise_base_contribution: 1.0,
                weapon_noise_blend_contribution: 1.2,
                vertical_cursor_step: 0.325,
                horizontal_cursor_offset: 0.4,
                mirrored_weapon_starting_strength: 0.8,
                is_on_arm: false,
                is_on_weapon: true,
                is_on_mirrored_weapon: true,
            },
            gradient_remap: "data/hd/vfx/textures/fresnel/a.texture".into(),
            noise_base: "data/hd/vfx/textures/fresnel/b.texture".into(),
            noise_blend: "data/hd/vfx/textures/fresnel/c.texture".into(),
            warlock_effect_gradient: "data/hd/vfx/textures/fresnel/d.texture".into(),
            warlock_effect_mask_hand: "data/hd/vfx/textures/fresnel/e.texture".into(),
            warlock_effect_mask_glove: "data/hd/vfx/textures/fresnel/f.texture".into(),
        };
        let mut r16 = [0u8; 1536];
        // Simulate item colour transform written to CB2[0..17] (0x000..0x120) before Warlock rarm packing.
        for (i, b) in r16[..0x120].iter_mut().enumerate() {
            *b = ((i * 17 + 3) & 0xFF) as u8;
        }
        let saved_tint = r16[..0x120].to_vec();
        let armed = RuntimeState::from_definition(&def);
        warlock_effects::write_cb2_slice(&mut r16, Some(&def), ModelRole::Arm { mask_channel: 2 }, Some(&armed)).unwrap();
        assert_eq!(&r16[..0x120], saved_tint.as_slice(), "Warlock CB2 rows must not overwrite item colour transform");
        assert_eq!(u32::from_le_bytes(r16[cb2::MASK_CHANNEL..cb2::MASK_CHANNEL + 4].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(r16[cb2::FRESNEL_ENABLE..cb2::FRESNEL_ENABLE + 4].try_into().unwrap()), 1);

        let unarmed = RuntimeState::disabled();
        warlock_effects::write_cb2_slice(&mut r16, Some(&def), ModelRole::Arm { mask_channel: 2 }, Some(&unarmed)).unwrap();
        assert_eq!(&r16[..0x120], saved_tint.as_slice());
        assert_eq!(u32::from_le_bytes(r16[cb2::FRESNEL_ENABLE..cb2::FRESNEL_ENABLE + 4].try_into().unwrap()), 0);
        assert_eq!(f32::from_le_bytes(r16[cb2::FRESNEL_ALPHA..cb2::FRESNEL_ALPHA + 4].try_into().unwrap()), 0.0);
    }
}
