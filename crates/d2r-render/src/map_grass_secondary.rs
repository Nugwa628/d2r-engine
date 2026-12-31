//! Submit the primary first. Matching Siege windows share one optional
//! Ruins upload only while there are verified consumers in this scene.
use super::{AtlasLease, GrassDomain, GrassOwners, RendererPrepared, frame_grass, gd};
use crate::map_clutter_draw::ClutterDomain;
use d2r_map::grass::biomes::{BiomeRows, single_biome_rows};
use d2r_map::renderer_prep::GrassTileSource;
use d2r_map::renderer_prep::PreparedToken;
use serde_json::Value;
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};

pub(super) const SIEGE: &str = "expansion_siege";
pub(super) const RUINS: &str = "expansion_ruins";

fn eligible(enabled: bool, primary: &str, key: &str, row: &Value) -> bool {
    if !enabled || primary != SIEGE {
        return false;
    }
    matches!(GrassOwners::from_row(true,key,Some(row)),GrassOwners::Mixed(owners)
        if owners.stems().eq([SIEGE,RUINS]))
}

fn same_packet(key: &str, prepared: &Value, registered: &Value) -> bool {
    eligible(true, SIEGE, key, registered)
        && ["grassInput", "grassBiomes"]
            .iter()
            .all(|&field| prepared["provenance"][field] == registered["provenance"][field])
}

#[derive(Clone)]
pub(super) struct Material {
    pub(super) grass_cb11: Arc<[u8]>,
    pub(super) atlas: wgpu::Texture,
    pub(super) clutter: Arc<ClutterDomain>,
    _lease: Arc<AtlasLease>,
}

// Only the pending worker input can change. Taking it freezes the token used
// for every cancellation check through upload and publication.
struct Leader<T, I> {
    token: T,
    queued: Option<I>,
}

impl<T: Clone, I> Leader<T, I> {
    fn begin(&mut self) -> Option<(T, I)> {
        let input = self.queued.take()?;
        Some((self.token.clone(), input))
    }

    fn reuse(
        &mut self,
        demanded: bool,
        payload_live: bool,
        replacement: impl FnOnce() -> (T, I),
    ) -> bool {
        if self.queued.is_some() && (!demanded || !payload_live) {
            let (token, input) = replacement();
            self.token = token;
            self.queued = Some(input);
            return true;
        }
        demanded
    }
}

struct Shared {
    rows: BiomeRows,
    leader: Mutex<Leader<PreparedToken, GrassTileSource>>,
    result: OnceLock<Option<Material>>,
}

pub(super) struct Pending {
    token: PreparedToken,
    shared: Arc<Shared>,
}
impl Pending {
    pub(super) fn ready(&self) -> Option<Material> {
        let material = self.shared.result.get()?.as_ref()?;
        self.token.check().ok()?;
        Some(material.clone())
    }
    pub(super) fn matches(&self, source: &RendererPrepared, registered: Option<&Value>) -> bool {
        self.token.is(source)
            && source
                .grass_source_row()
                .ok()
                .zip(registered)
                .is_some_and(|(a, b)| same_packet(source.key(), a, b))
    }
}

// There is only one supported pair and a process-fixed quality level.
// Reuse requires the exact source rows checked by GrassTemplate::tile_material.
// The producer owns no payload, atlas or strong consumer reference.
#[derive(Default)]
pub(crate) struct Requests {
    current: Mutex<Weak<Shared>>,
    sender: OnceLock<Option<mpsc::SyncSender<Job>>>,
}

pub(crate) struct Job {
    target: Weak<Shared>,
}

impl Requests {
    pub(crate) fn prepare(
        &self,
        facts: &super::GrassFacts,
        source: &RendererPrepared,
    ) -> Option<Job> {
        let primary = facts.biome.as_str();
        if primary != SIEGE
            || !frame_grass::enabled()
            || !frame_grass::mixed_enabled()
            || matches!(gd::lit_mode(), gd::LitMode::Replay)
        {
            return None;
        }
        let enabled = std::env::var("D2R_GRASS_TILE_MATERIAL").map_or(true, |v| v.trim() != "0");
        if !eligible(
            enabled,
            primary,
            source.key(),
            source.grass_source_row().ok()?,
        ) {
            return None;
        }

        let rows = single_biome_rows(&facts.inputs.constants[2]).ok()?;
        let mut built = facts.prebuilt.lock().ok()?;
        let prebuilt = built.as_mut()?;
        let mut current = self.current.lock().ok()?;
        let token = source.token();
        let same = current.upgrade().filter(|s| {
            if &s.rows != rows {
                return false;
            }
            let mut leader = s.leader.lock().unwrap_or_else(|e| e.into_inner());
            if leader.token.key() == source.key() && !leader.token.is(source) {
                return false;
            }
            if let Some(material) = s.result.get() {
                return material.is_some();
            }
            // Token liveness survives payload release. A still-queued weak
            // source then needs a live, independently verified contributor.
            let demanded = leader.token.check().is_ok();
            let payload_live = leader.queued.as_ref().is_none_or(|input| !input.expired());
            leader.reuse(demanded, payload_live, || {
                (token.clone(), source.deferred_grass_tile())
            })
        });
        let (shared, job) = if let Some(shared) = same {
            (shared, None)
        } else {
            let shared = Arc::new(Shared {
                rows: *rows,
                leader: Mutex::new(Leader {
                    token: token.clone(),
                    queued: Some(source.deferred_grass_tile()),
                }),
                result: OnceLock::new(),
            });
            *current = Arc::downgrade(&shared);
            let job = Job {
                target: current.clone(),
            };
            (shared, Some(job))
        };
        prebuilt.pending = Some(Box::new(Pending { token, shared }));
        job
    }

    #[cfg(feature = "map-viewer")]
    pub(crate) fn enqueue(
        &self,
        workers: &crate::world_host::scene_workers::Spawner,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        d: &Arc<GrassDomain>,
        gate: &Arc<Mutex<()>>,
        job: Job,
    ) {
        let sender = self.sender.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<Job>(1);
            let (device, queue, d, gate) = (device.clone(), queue.clone(), d.clone(), gate.clone());
            workers
                .spawn("grass tile material".into(), move |_| {
                    while let Ok(job) = rx.recv() {
                        let Some((token, input)) = job.target.upgrade().and_then(|s| {
                            let mut leader = s.leader.lock().unwrap_or_else(|e| e.into_inner());
                            leader.begin()
                        }) else {
                            continue;
                        };
                        let result = stage(input, &device, &queue, &d, &gate, &job.target, &token);
                        if let Some(out) = job.target.upgrade() {
                            if frame_grass::trace() {
                                eprintln!(
                                    "grass tile material {} prepared={}",
                                    token.key(),
                                    result.is_some()
                                );
                            }
                            let _ = out.result.set(result);
                            if let Some(frame) = d.frame_grass() {
                                frame
                                    .donor_changed
                                    .store(true, std::sync::atomic::Ordering::Release);
                            }
                        }
                    }
                    Ok(())
                })
                .ok()
                .map(|_| tx)
        });
        let target = job.target.clone();
        if !sender.as_ref().is_some_and(|tx| tx.try_send(job).is_ok())
            && let Some(out) = target.upgrade()
        {
            if frame_grass::trace() {
                let leader = out.leader.lock().unwrap_or_else(|e| e.into_inner());
                eprintln!("grass tile material {} unavailable", leader.token.key());
            }
            let _ = out.result.set(None);
        }
    }
}

fn stage(
    input: GrassTileSource,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    d: &GrassDomain,
    gate: &Mutex<()>,
    target: &Weak<Shared>,
    token: &PreparedToken,
) -> Option<Material> {
    let wanted = || target.upgrade().is_some_and(|_| token.check().is_ok());
    if !wanted() {
        return None;
    }
    let (grass_cb11, material) = input.read(RUINS).ok()??;
    if !wanted() {
        return None;
    }
    let identity = material.identity().to_owned();
    let (atlas, lease) = if let Some(atlas) = d.atlas_share.acquire(&identity) {
        drop(material);
        (atlas, hold(d, &identity))
    } else {
        let (atlas, copies) =
            gd::upload_atlas_pooled(device, &material, Some(&d.grass_pool)).ok()?;
        // These byte views are the last temporary pin. Neither GPU pacing
        // nor cold clutter setup needs the packet.
        drop(material);
        super::submit_grass_copies(device, queue, Some(gate), &[], &copies, wanted).ok()?;
        if !wanted() {
            return None;
        }
        let atlas = d.atlas_share.publish(&identity, atlas, &d.grass_pool);
        (atlas, hold(d, &identity))
    };
    if !wanted() {
        return None;
    }
    let clutter = d.clutter_for(device, queue, RUINS)?;
    if !wanted() {
        return None;
    }
    Some(Material {
        grass_cb11,
        atlas,
        clutter,
        _lease: Arc::new(lease),
    })
}

fn hold(d: &GrassDomain, key: &str) -> AtlasLease {
    AtlasLease {
        key: key.to_owned(),
        share: d.atlas_share.clone(),
        pool: d.grass_pool.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const KEY: &str = "64-128";

    #[test]
    fn released_queued_grass_payload_uses_live_contributor() {
        let original = Arc::new(1);
        let fresh = Arc::new(2);
        let mut leader = Leader {
            token: "original",
            queued: Some(Arc::downgrade(&original)),
        };
        assert!(leader.reuse(true, true, || panic!("live queue was replaced")));
        drop(original);
        let live = leader.queued.as_ref().unwrap().upgrade().is_some();
        assert!(!live);
        assert!(leader.reuse(true, live, || ("fresh", Arc::downgrade(&fresh))));
        let (token, input) = leader.begin().unwrap();
        assert_eq!(token, "fresh");
        assert!(Arc::ptr_eq(&input.upgrade().unwrap(), &fresh));
        assert!(leader.begin().is_none());
        assert!(leader.reuse(true, false, || panic!(
            "upload restarted after the source read"
        )));
        assert!(!leader.reuse(false, true, || panic!("revoked in-flight job rebound")));
        assert_eq!(leader.token, "fresh");
        assert!(leader.begin().is_none());
    }

    #[test]
    fn revoked_grass_ticket_can_yield_only_before_dequeue() {
        let mut leader = Leader {
            token: "old",
            queued: Some(1),
        };
        assert!(leader.reuse(false, true, || ("new", 2)));
        assert_eq!(leader.begin(), Some(("new", 2)));
        assert!(!leader.reuse(false, false, || panic!(
            "should not switch the active cancellation token"
        )));
        assert_eq!(leader.token, "new");
    }
    fn row() -> Value {
        let label = d2r_map::generation::stream_source::content_label(&[17; 32]);
        json!({"storageSchema":d2r_map::generation::stream_source::ROW_SCHEMA,
        "inputs":[{"role":"grass-input","reference":{"path":label}}],
        "provenance":{"producer":"d2r-map generation::window_producer (908)","window":KEY,"grassInput":label,
          "grassBiomes":{"primary":SIEGE,"parts":[[RUINS,[0,1,18,19]]]}}})
    }
    #[test]
    fn only_a_verified_siege_pair_can_prebuild_ruins() {
        let a = row();
        assert!(eligible(true, SIEGE, KEY, &a));
        assert!(!eligible(false, SIEGE, KEY, &a));
        assert!(!eligible(true, RUINS, KEY, &a));
        assert!(!eligible(true, SIEGE, "48-128", &a));
        for part in [
            json!([]),
            json!([[RUINS, [1, 1]]]),
            json!([[RUINS, [3]], ["expansion_town", [4]]]),
            json!([["expansion_ruins_snow", [1]]]),
        ] {
            let mut other = a.clone();
            other["provenance"]["grassBiomes"]["parts"] = part;
            assert!(!eligible(true, SIEGE, KEY, &other));
        }
        let mut single = a;
        single["provenance"]
            .as_object_mut()
            .unwrap()
            .remove("grassBiomes");
        assert!(!eligible(true, SIEGE, KEY, &single));
    }

    #[test]
    fn replacement_requires_matching_input_and_tile_ownership() {
        let a = row();
        assert!(same_packet(KEY, &a, &a));
        let mut other = a.clone();
        other["provenance"]["grassBiomes"]["parts"][0][1] = json!([1]);
        assert!(!same_packet(KEY, &a, &other));
        let mut other = a.clone();
        other["inputs"][0]["reference"]["path"] = json!("different");
        other["provenance"]["grassInput"] = json!("different");
        assert!(eligible(true, SIEGE, KEY, &other));
        assert!(!same_packet(KEY, &a, &other));
    }
}
