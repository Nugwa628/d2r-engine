//! The spot shadow pass of the in-world `shadowCaster` spots (map preset light sets, for example
//! the Lut Gholein tavern accent spots `act2_town_tavern_accent_spot01_06..08`).
//!
//! Sources: the same original writer as the front-end pass (`frontend::spot_shadow`, which this module
//! follows): t40 = a D16 512x512 array of 4 layers sampled through s6 (comparison, border 0), one layer per shadow
//! slot, cleared to the reverse-depth far value; casters = the original rigid spot caster program
//! (`vs_models_shadows_v` key 2, VS b2 = two identity 3x4 rows) over the windows' Standard models, gated by the
//! caster cache mask `lightMask | 4`; view = `WorldSpotLight::shadow_clip`; receivers read PS CB6 slot k =
//! inverse(grid view) * clip_k * texture bias and the record's +20 index = slot k. The original selects
//! the proxy list for every shadow pass, so shadow proxies also replace visible meshes
//! when casting spot shadows.
//!
//! In the world the receivers are the in-world Standard windows: they already bind the installed shadow receiver
//! pair through `prop_receiver` (t72 and CB6 were placeholders there). This pass gives that receiver real t72
//! layers and CB6 rows, and the casting spots enter the shared light grid with their slot
//! (`MapLightSources::world_casters`).
//!
//! PARTIAL (labelled):
//! - consumers of the shared grid other than the Standard prop receivers (terrain, AlphaThreshold draws, foliage,
//!   grass, particles, units) do not bind this pass's CB6 / t72: they read the casting spots with their own CB6 / t40
//!   binding (a zero CB6 row reads visibility 1, i.e. the spot light without its shadow);
//! - in frames whose model decal grid carries decals, the decal receivers' private grid has no spot records (as for
//!   the non-casting world spots before);
//! - the heroes, the alpha-tested models and the foliage do not cast into the spot maps (as on the front end).
//!
//! HOST POLICY (labelled): the source renders one spot map per frame and publishes a slot from the next frame; here
//! every map renders every frame and is published at once. Which casting spots take the 3 caster views when more are
//! near is UNRESOLVED in the source: the pass takes the ones nearest the camera's view ray (the metric of the world's
//! non-casting spots, `spot_lights::insert_world`), renumbered 0..3 each frame. Caster windows are bound for
//! the windows whose caster bounds meet a selected spot's range sphere.
//!
//! Gate: `D2R_WORLD_SPOT_SHADOW=0` keeps the casting spots WITHHELD in the world (as before).
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::map_bind_input::CasterBindInput;
use crate::map_shadows as sh;
use crate::map_standard::StandardWindow;
use crate::prop_receiver::PropReceiver;
use crate::spot_lights::{CASTER_SLOTS, SPOT_SLOTS, WorldSpotLight};
use super::frontend::spot_shadow::caster_receipt;

/// Two identity 3x4 row sets in VS b2 for the source's rigid spot draws (the Act II capture; as the front end).
const RIGID_SPOT_ROWS: [f32; 24] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.];

/// Spot shadow static map cache kill switch. Off: `D2R_SPOT_SHADOW_CACHE=0`.
pub const SPOT_SHADOW_CACHE_ENV: &str = "D2R_SPOT_SHADOW_CACHE";

/// Whether static 512x512 world spot shadow maps are cached across frames.
pub fn spot_shadow_cache_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| spot_shadow_cache_for(std::env::var(SPOT_SHADOW_CACHE_ENV).ok().as_deref()))
}

fn spot_shadow_cache_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

fn canonical_f32_bits(v: f32) -> u32 {
    if v == 0.0 { 0 } else { v.to_bits() }
}

/// Deterministic invalidation key for one cached world spot shadow map slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpotSlotCacheKey {
    pub label: String,
    pub clip_bits: [u32; 16],
    pub light_mask: u32,
    /// Sorted `(window_key, bind_input_ptr, hidden_hash)` of static caster windows meeting this spot.
    pub casters: Vec<(String, usize, u64)>,
}

impl SpotSlotCacheKey {
    pub fn new(label: String, clip: &[f32; 16], light_mask: u32, mut casters: Vec<(String, usize, u64)>) -> Self {
        casters.sort();
        Self { label, clip_bits: clip.map(canonical_f32_bits), light_mask, casters }
    }
}

/// Planned GPU work for one frame of world spot shadows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpotSlotPlan {
    /// Previously used slots that are no longer active and must be cleared once.
    pub clears: Vec<usize>,
    /// Indices into the active `desired` list whose depth map must be rendered.
    pub renders: Vec<usize>,
    /// Number of active slots served directly from cached depth maps.
    pub hits: usize,
}

/// Computes which spot shadow slots must be cleared or rendered this frame.
pub fn plan_spot_slots(
    cache_on: bool,
    prev_used: &[u32],
    prev_keys: &[Option<SpotSlotCacheKey>; SPOT_SLOTS],
    desired: &[(u32, SpotSlotCacheKey)],
) -> SpotSlotPlan {
    let mut plan = SpotSlotPlan::default();
    for &slot in prev_used {
        if slot as usize >= desired.len() && (slot as usize) < SPOT_SLOTS {
            plan.clears.push(slot as usize);
        }
    }
    for (idx, (slot, key)) in desired.iter().enumerate() {
        let s = *slot as usize;
        if cache_on && s < SPOT_SLOTS && prev_keys[s].as_ref() == Some(key) {
            plan.hits += 1;
        } else {
            plan.renders.push(idx);
        }
    }
    plan
}

fn cb6_bits(matrices: &[[f32; 16]; SPOT_SLOTS]) -> [[u32; 16]; SPOT_SLOTS] {
    std::array::from_fn(|i| matrices[i].map(canonical_f32_bits))
}

struct PendingSpotRender {
    slot: u32,
    label: String,
    clip: [f32; 16],
    mask: u32,
    windows: Vec<String>,
    key: SpotSlotCacheKey,
}

struct PendingSpotWork {
    clears: Vec<usize>,
    renders: Vec<PendingSpotRender>,
}

pub struct WorldSpotShadows {
    receiver: Arc<PropReceiver>,
    casters: sh::CasterPipeline,
    rigid: wgpu::Buffer,
    /// Caster windows by (window key, caster cache mask): the bind input they were bound from (address) and the window.
    windows: BTreeMap<(String, u32), (usize, sh::CasterWindow)>,
    /// Union of each window's caster bounds, by window key and bind input address.
    extents: BTreeMap<String, (usize, [[f32; 3]; 2])>,
    /// Slots drawn last frame (cleared when unused).
    used: Vec<u32>,
    /// Cached key currently stored in each spot shadow layer.
    slot_keys: [Option<SpotSlotCacheKey>; SPOT_SLOTS],
    /// Last CB6 receiver matrix bits written to GPU (starts zero-initialized).
    last_cb6: [[u32; 16]; SPOT_SLOTS],
    /// Deferred shadow clears/renders to record on the main frame encoder.
    pending: Option<PendingSpotWork>,
    frame: u64,
    /// Per slot of the last frame: (label, [caster sections drawn, culled], caster windows).
    drawn: Vec<(String, [usize; 2], usize)>,
    notes: Vec<String>,
}

/// The world spot shadow pass, when the gate is on and the scene has a prop receiver with spot maps. Admits the
/// casting spots (`spot_lights::enable_shadows`); call before the scene syncs its spot sources.
pub fn open(dev: &super::scene::Device, root: &std::path::Path, gate: Arc<sh::CasterGate>, receiver: Option<&Arc<PropReceiver>>) -> Option<WorldSpotShadows> {
    if !crate::prop_receiver::world_spot_shadow_on() {
        println!("1211 world spot shadow pass OFF (D2R_WORLD_SPOT_SHADOW=0): the shadowCaster spots stay WITHHELD in the world");
        return None;
    }
    let Some(receiver) = receiver.filter(|r| r.spot_maps().is_some()) else {
        println!("1211 world spot shadow pass not opened (no prop receiver with spot maps): the shadowCaster spots stay WITHHELD in the world");
        return None;
    };
    match WorldSpotShadows::new(dev, root, gate, receiver.clone()) {
        Ok(p) => {
            if crate::spot_lights::enable_shadows() {
                println!("1211 world spot shadow pass ready: D16 {0}x{0}x{SPOT_SLOTS} (t72 of the prop receivers, CB6 rows), original rigid spot casters, {CASTER_SLOTS} caster views (D2R_WORLD_SPOT_SHADOW=0 = WITHHELD)", sh::SPOT_RESOLUTION);
                Some(p)
            } else {
                println!("1211 world spot shadow pass not opened (the spot path is off): the shadowCaster spots stay WITHHELD in the world");
                None
            }
        }
        Err(e) => {
            println!("1211 world spot shadow pass WITHHELD ({e}): the shadowCaster spots stay WITHHELD in the world");
            None
        }
    }
}

impl WorldSpotShadows {
    fn new(dev: &super::scene::Device, root: &std::path::Path, gate: Arc<sh::CasterGate>, receiver: Arc<PropReceiver>) -> Result<Self, String> {
        let err = |e: crate::Error| e.to_string();
        let backend = match dev.owner.backend() {
            wgpu::Backend::Dx12 => "dx12",
            wgpu::Backend::Vulkan => "vulkan",
            wgpu::Backend::Metal => "metal",
            b => return Err(format!("no original spot caster program for {b:?}")),
        };
        let programs = sh::CasterPrograms::prepare_spot(root, backend).map_err(err)?;
        let casters = sh::CasterPipeline::new(&dev.owner, &programs, sh::depth_policy()).map_err(err)?.with_views(&dev.device, gate);
        use wgpu::util::DeviceExt as _;
        let rigid = dev.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("1211 world rigid spot deformation VS CB2"),
            contents: bytemuck::cast_slice(&RIGID_SPOT_ROWS),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        Ok(Self {
            receiver,
            casters,
            rigid,
            windows: BTreeMap::new(),
            extents: BTreeMap::new(),
            used: vec![],
            slot_keys: std::array::from_fn(|_| None),
            last_cb6: [[0u32; 16]; SPOT_SLOTS],
            pending: None,
            frame: 0,
            drawn: vec![],
            notes: vec![],
        })
    }

    fn note(&mut self, line: String) {
        if !self.notes.contains(&line) {
            println!("1211 world spot shadow {line}");
            self.notes.push(line);
        }
    }

    /// Discards any queued spot shadow work (used when another stage owns the spot slots).
    pub fn clear_pending(&mut self) {
        self.pending = None;
    }

    /// Selects this frame's casting spots, binds missing caster windows, updates CB6 receiver rows
    /// via the frame upload belt when changed, and queues any dirty spot shadow passes for the
    /// main frame encoder ([`Self::encode_pending`]). Performs zero command-encoder creation and
    /// zero GPU submit when no spot lights are active or all active spots hit cache.
    pub fn prepare_frame(&mut self, dev: &super::scene::Device, lights: &mut crate::map_lights::MapLightSources,
        models: &BTreeMap<String, StandardWindow>, bounds: &BTreeMap<String, Arc<Vec<[[f32; 3]; 2]>>>, view: &[f32; 16]) -> Result<(), String> {
        let err = |e: crate::Error| e.to_string();
        let (device, queue) = (&dev.device, &dev.queue);
        self.frame += 1;
        self.pending = None;
        let selected = select(lights.spots.values().flatten(), view);
        // Caster windows: drop the ones of windows that left or were rebound.
        let live = |k: &str| models.get(k).map(|m| Arc::as_ptr(m.bind_input()) as usize);
        self.windows.retain(|(k, _), (id, _)| live(k) == Some(*id));
        self.extents.retain(|k, (id, _)| live(k) == Some(*id));

        if selected.is_empty() && self.used.is_empty() {
            let (_, cb6) = self.receiver.spot_maps().ok_or("the prop receiver has no spot maps")?;
            let zero_matrices = [[0f32; 16]; SPOT_SLOTS];
            let bits = cb6_bits(&zero_matrices);
            if bits != self.last_cb6 {
                crate::frame_upload::write(queue, cb6, 0, bytemuck::cast_slice(&zero_matrices));
                self.last_cb6 = bits;
            }
            self.drawn.clear();
            lights.world_casters = selected;
            return Ok(());
        }

        if !selected.is_empty() {
            for (k, b) in bounds {
                let Some(id) = live(k) else { continue };
                if self.extents.get(k).is_some_and(|(i, _)| *i == id) || b.is_empty() {
                    continue;
                }
                let mut e = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
                for bb in b.iter() {
                    for a in 0..3 {
                        e[0][a] = e[0][a].min(bb[0][a]);
                        e[1][a] = e[1][a].max(bb[1][a]);
                    }
                }
                self.extents.insert(k.clone(), (id, e));
            }
        }
        let mut wanted: Vec<(String, u32)> = vec![];
        for s in &selected {
            let mask = s.light_mask | 4;
            for (k, (_, e)) in &self.extents {
                if sphere_meets_box(s.position, s.distance, e) && !wanted.iter().any(|w| w.0 == *k && w.1 == mask) {
                    wanted.push((k.clone(), mask));
                }
            }
        }
        for (k, mask) in &wanted {
            if self.windows.contains_key(&(k.clone(), *mask)) {
                continue;
            }
            let (Some(m), Some(b)) = (models.get(k), bounds.get(k)) else { continue };
            let input = Arc::new(CasterBindInput::from_standard(m.bind_input()));
            match sh::CasterWindow::bind_masked(device, queue, &self.casters, input, m.facts(), b, *mask, Some(&self.rigid)) {
                Ok(w) => {
                    println!("1211 world spot shadow casters of {k} (mask {mask}): {}", caster_receipt(&w, m.facts().models.len()));
                    self.windows.insert((k.clone(), *mask), (Arc::as_ptr(m.bind_input()) as usize, w));
                }
                Err(e) => self.note(format!("casters of {k} (mask {mask}) REFUSED ({e})")),
            }
        }

        let mut matrices = [[0f32; 16]; SPOT_SLOTS];
        let mut desired: Vec<(u32, SpotSlotCacheKey)> = Vec::with_capacity(selected.len());
        let mut spot_clips: Vec<([f32; 16], u32, Vec<String>)> = Vec::with_capacity(selected.len());
        for (k, s) in selected.iter().enumerate() {
            let slot = k as u32;
            let clip = s.shadow_clip().map_err(err)?;
            let mask = s.light_mask | 4;
            let mut casters = Vec::new();
            let mut win_keys = Vec::new();
            for ((wk, wm), (id, w)) in &self.windows {
                if *wm == mask && wanted.iter().any(|x| x.0 == *wk && x.1 == *wm) {
                    casters.push((wk.clone(), *id, w.hidden_hash()));
                    win_keys.push(wk.clone());
                }
            }
            let key = SpotSlotCacheKey::new(s.label.clone(), &clip, mask, casters);
            desired.push((slot, key));
            spot_clips.push((clip, mask, win_keys));
            matrices[k] = crate::world_host::frontend::spot_shadow::receiver_matrix(view, &clip)?;
        }

        let (_, cb6) = self.receiver.spot_maps().ok_or("the prop receiver has no spot maps")?;
        let bits = cb6_bits(&matrices);
        if bits != self.last_cb6 {
            crate::frame_upload::write(queue, cb6, 0, bytemuck::cast_slice(&matrices));
            self.last_cb6 = bits;
        }

        let plan = plan_spot_slots(spot_shadow_cache_on(), &self.used, &self.slot_keys, &desired);
        self.used = (0..selected.len() as u32).collect();
        let prev_drawn = std::mem::take(&mut self.drawn);
        self.drawn = selected
            .iter()
            .enumerate()
            .map(|(k, s)| {
                if let Some(old) = prev_drawn.get(k).filter(|(lbl, _, _)| *lbl == s.label) {
                    old.clone()
                } else {
                    (s.label.clone(), [0, 0], spot_clips[k].2.len())
                }
            })
            .collect();

        if !plan.clears.is_empty() || !plan.renders.is_empty() {
            let renders = plan
                .renders
                .into_iter()
                .map(|idx| {
                    let (slot, key) = desired[idx].clone();
                    let (clip, mask, windows) = spot_clips[idx].clone();
                    PendingSpotRender { slot, label: selected[idx].label.clone(), clip, mask, windows, key }
                })
                .collect();
            self.pending = Some(PendingSpotWork { clears: plan.clears, renders });
        }
        lights.world_casters = selected;
        Ok(())
    }

    /// Records any queued spot shadow clears and dirty renders onto the main frame command encoder.
    /// Returns `Ok(true)` if any GPU pass was recorded, `Ok(false)` when skipped (0 active or 100% cache hit).
    pub fn encode_pending(&mut self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder) -> Result<bool, String> {
        let Some(pending) = self.pending.take() else {
            return Ok(false);
        };
        let (maps, _) = self.receiver.spot_maps().ok_or("the prop receiver has no spot maps")?;
        let clear = sh::depth_policy().clear;
        for slot in pending.clears {
            drop(depth_pass(encoder, &maps.layers[slot], clear));
            self.slot_keys[slot] = None;
        }
        for r in pending.renders {
            let k = r.slot as usize;
            self.casters.write_view(queue, r.slot, &r.clip);
            let mut n = [0usize; 2];
            let mut windows = 0usize;
            {
                let mut pass = depth_pass(encoder, &maps.layers[k], clear);
                pass.set_pipeline(&self.casters.pipeline);
                for wk in &r.windows {
                    if let Some((_, w)) = self.windows.get(&(wk.clone(), r.mask)) {
                        let (a, b) = w.record(&mut pass, r.slot, &r.clip);
                        n = [n[0] + a, n[1] + b];
                        windows += 1;
                    }
                }
            }
            self.slot_keys[k] = Some(r.key);
            if let Some(entry) = self.drawn.get_mut(k) {
                *entry = (r.label, n, windows);
            }
        }
        Ok(true)
    }

    /// Standalone convenience wrapper: prepares the frame and only submits an encoder when GPU work is needed.
    pub fn frame(&mut self, dev: &super::scene::Device, lights: &mut crate::map_lights::MapLightSources,
        models: &BTreeMap<String, StandardWindow>, bounds: &BTreeMap<String, Arc<Vec<[[f32; 3]; 2]>>>, view: &[f32; 16]) -> Result<(), String> {
        self.prepare_frame(dev, lights, models, bounds, view)?;
        if self.pending.is_some() {
            let mut encoder = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("1211 world spot shadow casters") });
            if self.encode_pending(&dev.queue, &mut encoder)? {
                dev.queue.submit([encoder.finish()]);
            }
        }
        Ok(())
    }

    /// Diagnostics: per slot (label, [caster sections drawn, culled], caster windows).
    pub fn state(&self) -> String {
        format!("world spot shadow slots {:?}, caster windows bound {}", self.drawn, self.windows.len())
    }
}

/// The casting spots (a slot from the piece sync) nearest the camera's view ray that reach within 120 HD of it, at
/// most [`CASTER_SLOTS`], renumbered 0.. in that order (HOST POLICY, module notes).
pub fn select<'a>(spots: impl IntoIterator<Item = &'a WorldSpotLight>, view: &[f32; 16]) -> Vec<WorldSpotLight> {
    let mut near: Vec<(f32, &WorldSpotLight)> = vec![];
    for s in spots.into_iter().filter(|s| s.slot.is_some()) {
        let v = s.position;
        let px = v[0] * view[0] + v[1] * view[4] + v[2] * view[8] + view[12];
        let py = v[0] * view[1] + v[1] * view[5] + v[2] * view[9] + view[13];
        if !(px.is_finite() && py.is_finite()) {
            continue;
        }
        let d2 = px * px + py * py;
        let reach = s.distance.max(0.0) + 120.0;
        if d2 <= reach * reach {
            near.push((d2, s));
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.label.cmp(&b.1.label)));
    near.into_iter().take(CASTER_SLOTS).enumerate().map(|(k, (_, s))| WorldSpotLight { slot: Some(k as u32), ..s.clone() }).collect()
}

fn sphere_meets_box(c: [f32; 3], r: f32, b: &[[f32; 3]; 2]) -> bool {
    let d2: f32 = (0..3).map(|a| {
        let d = (b[0][a] - c[a]).max(0.0).max(c[a] - b[1][a]);
        d * d
    }).sum();
    d2 <= r.max(0.0) * r.max(0.0)
}

fn depth_pass<'a>(encoder: &'a mut wgpu::CommandEncoder, view: &wgpu::TextureView, clear: f32) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("1211 world spot shadow caster depth"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store }),
            stencil_ops: None,
        }),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(label: &str, at: [f32; 3], slot: Option<u32>) -> WorldSpotLight {
        WorldSpotLight {
            label: label.into(), position: at, direction: [0., 0., -1.], power: 1., color: [1.; 3], distance: 10., attenuation: 1.,
            cos_half: 0.9, sin_half: 0.43, diffuse: 1., specular: 1., world: [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [at[0], at[1], at[2], 1.]],
            light_mask: 1, slot,
        }
    }

    #[test]
    fn world_casters_take_the_nearest_three_and_renumber() {
        let ident: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let all = [
            spot("far", [100., 0., 0.], Some(0)),
            spot("plain", [0., 0., 0.], None),
            spot("a", [3., 0., 0.], Some(1)),
            spot("b", [1., 0., 0.], Some(0)),
            spot("c", [2., 0., 0.], Some(2)),
            spot("d", [4., 0., 0.], Some(0)),
            spot("out", [500., 0., 0.], Some(0)),
        ];
        let s = select(all.iter(), &ident);
        let got: Vec<(&str, Option<u32>)> = s.iter().map(|s| (s.label.as_str(), s.slot)).collect();
        assert_eq!(got, [("b", Some(0)), ("c", Some(1)), ("a", Some(2))]);
        assert!(sphere_meets_box([0., 0., 0.], 1.0, &[[0.5, -1., -1.], [2., 1., 1.]]));
        assert!(!sphere_meets_box([0., 0., 0.], 1.0, &[[1.5, -1., -1.], [2., 1., 1.]]));
    }

    #[test]
    fn spot_shadow_cache_gate_and_empty_skip() {
        assert!(spot_shadow_cache_for(None));
        assert!(spot_shadow_cache_for(Some("1")));
        assert!(!spot_shadow_cache_for(Some("0")));
        assert!(!spot_shadow_cache_for(Some(" 0 ")));

        let empty_keys: [Option<SpotSlotCacheKey>; SPOT_SLOTS] = std::array::from_fn(|_| None);
        let plan = plan_spot_slots(true, &[], &empty_keys, &[]);
        assert!(plan.clears.is_empty());
        assert!(plan.renders.is_empty());
        assert_eq!(plan.hits, 0);

        let zeros = [[0f32; 16]; SPOT_SLOTS];
        assert_eq!(cb6_bits(&zeros), [[0u32; 16]; SPOT_SLOTS]);
    }

    #[test]
    fn spot_shadow_slot_cache_hits_invalidations_and_retirement() {
        let clip_a = [1.0f32, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let mut clip_b = clip_a;
        clip_b[12] = 2.0;
        let k0 = SpotSlotCacheKey::new("tavern_spot01".into(), &clip_a, 5, vec![("w1".into(), 100, 0)]);
        let k1 = SpotSlotCacheKey::new("tavern_spot02".into(), &clip_b, 5, vec![("w1".into(), 100, 0)]);

        let mut keys: [Option<SpotSlotCacheKey>; SPOT_SLOTS] = std::array::from_fn(|_| None);
        // Cold miss for two spots.
        let p0 = plan_spot_slots(true, &[], &keys, &[(0, k0.clone()), (1, k1.clone())]);
        assert!(p0.clears.is_empty());
        assert_eq!(p0.renders, vec![0, 1]);
        assert_eq!(p0.hits, 0);

        keys[0] = Some(k0.clone());
        keys[1] = Some(k1.clone());
        // Steady state: 100% cache hit, zero clears and zero renders.
        let p1 = plan_spot_slots(true, &[0, 1], &keys, &[(0, k0.clone()), (1, k1.clone())]);
        assert!(p1.clears.is_empty());
        assert!(p1.renders.is_empty());
        assert_eq!(p1.hits, 2);

        // Caster window rebind invalidates only affected slot.
        let k1_rebound = SpotSlotCacheKey::new("tavern_spot02".into(), &clip_b, 5, vec![("w1".into(), 200, 0)]);
        let p2 = plan_spot_slots(true, &[0, 1], &keys, &[(0, k0.clone()), (1, k1_rebound)]);
        assert!(p2.clears.is_empty());
        assert_eq!(p2.renders, vec![1]);
        assert_eq!(p2.hits, 1);

        // Kill switch disables caching and redraws both active slots.
        let p_off = plan_spot_slots(false, &[0, 1], &keys, &[(0, k0.clone()), (1, k1.clone())]);
        assert_eq!(p_off.renders, vec![0, 1]);
        assert_eq!(p_off.hits, 0);

        // Retiring all active spots schedules clears for previously used slots once.
        let p_retire = plan_spot_slots(true, &[0, 1], &keys, &[]);
        assert_eq!(p_retire.clears, vec![0, 1]);
        assert!(p_retire.renders.is_empty());
    }
}
