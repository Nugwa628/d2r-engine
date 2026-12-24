//! Upload original actor texture sets on a worker before their first bind.
//!
//! A Scene owns the device cache. The worker and inline fallback race to publish a complete
//! view set. Only the publisher may release the payload's resident bytes. `D2R_TEXTURES_AHEAD=0`
//! disables the worker and keeps first-use uploads inline.

#[path = "actor_upload_pool.rs"]
mod images;
pub(crate) use images::trace_direct_upload;
use images::{Images, Pool};
use crate::{Result, actor_mips::ActorTexturePayload};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

type Views = Vec<(String, wgpu::TextureView)>;
type Job = (String, Arc<ActorTexturePayload>);

enum Slot<V> {
    Pending,
    Ready { payload: Weak<ActorTexturePayload>, views: V, worker_ms: Option<f64> },
}

#[derive(Default)]
struct Slots<V> {
    owners: HashSet<&'static str>,
    sets: HashMap<u64, Slot<V>>,
}

impl<V: Clone> Slots<V> {
    /// Takes the finished sets of the payloads `ids`; a set still uploading stays for [`Self::prune_retired`].
    fn take(&mut self, ids: &[u64]) -> Vec<V> {
        ids.iter().filter_map(|id| match self.sets.get(id)? {
            Slot::Pending => None,
            Slot::Ready { .. } => match self.sets.remove(id)? {
                Slot::Ready { views, .. } => Some(views),
                Slot::Pending => None,
            },
        }).collect()
    }

    /// Called on new IDs. In-flight jobs and live consumers keep their own strong handles.
    fn prune_retired(&mut self) {
        self.sets.retain(|_, slot| match slot {
            Slot::Pending => true,
            Slot::Ready { payload, .. } => payload.strong_count() > 0,
        });
    }

    fn reserve(&mut self, id: u64) -> bool {
        if self.sets.contains_key(&id) {
            return false;
        }
        self.prune_retired();
        self.sets.insert(id, Slot::Pending);
        true
    }

    fn discard_pending(&mut self, id: u64) -> bool {
        if matches!(self.sets.get(&id), Some(Slot::Pending)) {
            self.sets.remove(&id);
            true
        } else {
            false
        }
    }

    fn ready(&mut self, id: u64) -> Option<(V, Option<f64>)> {
        match self.sets.get_mut(&id)? {
            Slot::Ready { views, worker_ms, .. } => Some((views.clone(), worker_ms.take())),
            Slot::Pending => None,
        }
    }

    /// Returns the winning views and whether this attempt published them.
    fn publish(&mut self, payload: &Arc<ActorTexturePayload>, views: V, worker_ms: Option<f64>) -> (V, bool) {
        let id = payload.id();
        match self.sets.get(&id) {
            Some(Slot::Ready { views, .. }) => return (views.clone(), false),
            Some(Slot::Pending) => {}
            None => self.prune_retired(),
        }
        self.sets.insert(id, Slot::Ready { payload: Arc::downgrade(payload), views: views.clone(), worker_ms });
        (views, true)
    }
}

/// Ahead and inline texture publications for one GPU device.
pub struct AheadViews {
    device: wgpu::Device,
    queue: wgpu::Queue,
    worker: crate::host_jobs::WorkerOwner,
    epoch: crate::host_jobs::upload_epoch::Owner,
    slots: Arc<Mutex<Slots<Images>>>,
    images: Arc<Pool>,
}

static OWNERS: Mutex<Vec<Weak<AheadViews>>> = Mutex::new(Vec::new());

fn find_owner(owners: &mut Vec<Weak<AheadViews>>, device: &wgpu::Device) -> Option<Arc<AheadViews>> {
    owners.retain(|owner| owner.strong_count() > 0);
    let epoch = crate::host_jobs::uploads();
    owners.iter().filter_map(Weak::upgrade).find(|owner| &owner.device == device && owner.epoch.same(&epoch))
}

/// The live Scene cache for this device, if a Scene has registered one.
pub fn for_device(device: &wgpu::Device) -> Option<Arc<AheadViews>> {
    find_owner(&mut OWNERS.lock().unwrap_or_else(|e| e.into_inner()), device)
}

/// The upload ahead runs unless `D2R_TEXTURES_AHEAD=0`.
pub fn on() -> bool {
    std::env::var("D2R_TEXTURES_AHEAD").map_or(true, |v| v != "0")
}

/// Texture sets taken out of the cache for a release off the frame thread.
#[derive(Default)]
pub struct RetiredViews(Vec<Images>);

impl RetiredViews {
    /// Drops the sets and returns the bytes of the images no other set shares.
    pub fn release(self) -> u64 {
        self.0.into_iter().map(Images::release).sum()
    }
}

impl AheadViews {
    /// Takes the finished sets of the payloads `ids`, whose actors are gone.
    pub fn retire(&self, ids: &[u64]) -> RetiredViews {
        RetiredViews(self.slots.lock().unwrap_or_else(|e| e.into_inner()).take(ids))
    }

    /// Registers a Scene's device or shares the live cache for that same device.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Arc<Self> {
        let mut owners = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(owner) = find_owner(&mut owners, device) {
            return owner;
        }
        let worker = crate::host_jobs::WorkerOwner::capture();
        let images = owners.iter().filter_map(Weak::upgrade)
            .find(|o| &o.device == device && &o.queue == queue)
            .map_or_else(|| Arc::new(Pool::new()), |o| o.images.clone());
        let owner = Arc::new(Self {
            epoch: worker.uploads(),
            worker,
            device: device.clone(),
            queue: queue.clone(),
            slots: Arc::new(Mutex::new(Slots::default())),
            images,
        });
        owners.push(Arc::downgrade(&owner));
        owner
    }

    pub fn start_once(&self, jobs: impl FnOnce() -> Vec<Job>) {
        self.queue_once("kind / attachment", jobs);
    }

    /// Queues this owner group's texture sets once per device. Labels are diagnostic only.
    pub fn queue_once(&self, what: &'static str, jobs: impl FnOnce() -> Vec<Job>) {
        if !on() || self.worker.closed() || !self.slots.lock().unwrap_or_else(|e| e.into_inner()).owners.insert(what) {
            return;
        }
        let jobs = jobs();
        let jobs: Vec<_> = {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            jobs.into_iter()
                .filter(|(_, payload)| !payload.is_empty() && slots.reserve(payload.id()))
                .collect()
        };
        if jobs.is_empty() {
            return;
        }
        let ids: Vec<_> = jobs.iter().map(|(_, payload)| payload.id()).collect();
        println!("906 hitch textures: {} {what} texture sets uploaded off the frame thread (D2R_TEXTURES_AHEAD=0 off)", jobs.len());
        let slots = Arc::downgrade(&self.slots);
        let images = self.images.clone();
        let (device, queue) = (self.device.clone(), self.queue.clone());
        let worker = self.worker.spawn("texture upload".into(), move || {
            let started = Instant::now();
            for (label, payload) in jobs {
                let Some(cache) = slots.upgrade() else { return };
                let pending = matches!(cache.lock().unwrap_or_else(|e| e.into_inner()).sets.get(&payload.id()), Some(Slot::Pending));
                drop(cache);
                if !pending {
                    continue;
                }
                let t0 = Instant::now();
                let result = {
                    let _span = d2r_assets::hitch::span(format!("texture upload {label}"));
                    upload(&images, &device, &queue, &payload)
                };
                let Some(cache) = slots.upgrade() else { return };
                match result {
                    Ok(views) => {
                        publish(&cache, &payload, views, Some(t0.elapsed().as_secs_f64() * 1e3));
                    }
                    Err(e) => {
                        let removed = cache.lock().unwrap_or_else(|e| e.into_inner()).discard_pending(payload.id());
                        if removed {
                            println!("906 hitch textures {label}: upload FAILED off the frame thread ({e:?}); will retry inline at first use");
                        }
                    }
                }
            }
            println!("906 hitch textures: {what} worker finished in {:.0} ms", started.elapsed().as_secs_f64() * 1e3);
        });
        if let Err(e) = worker {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            for id in ids {
                slots.discard_pending(id);
            }
            drop(slots);
            println!("906 hitch textures: {what} worker not started ({e}); will upload inline at first use");
        }
    }

    /// Uploads one texture set on the calling worker thread and publishes it, for a kind
    /// loaded after this device's once-only queue ([`Self::queue_once`]) ran. The caller is a worker of the same
    /// world (the kind's loader, `map_cows/on_demand.rs`), so the frame thread finds the set published at
    /// the kind's first bind. Returns whether this call published the set (false: off, closed, empty, already
    /// queued or published, or the upload failed and the first use retries inline).
    pub fn upload_here(&self, label: &str, payload: &Arc<ActorTexturePayload>) -> bool {
        if !on() || self.worker.closed() || payload.is_empty() || !self.slots.lock().unwrap_or_else(|e| e.into_inner()).reserve(payload.id()) {
            return false;
        }
        let t0 = Instant::now();
        let result = {
            let _span = d2r_assets::hitch::span(format!("texture upload {label}"));
            upload(&self.images, &self.device, &self.queue, payload)
        };
        match result {
            Ok(views) => {
                publish(&self.slots, payload, views, Some(t0.elapsed().as_secs_f64() * 1e3));
                true
            }
            Err(e) => {
                if self.slots.lock().unwrap_or_else(|e| e.into_inner()).discard_pending(payload.id()) {
                    println!("906 hitch textures {label}: upload FAILED on the kind's loader thread ({e:?}); will retry inline at first use");
                }
                false
            }
        }
    }

    /// Adopts the published views or uploads inline while a worker may still be running.
    pub fn get_or_upload(&self, label: &str, payload: &Arc<ActorTexturePayload>) -> Result<Views> {
        self.get_or_upload_observed(label, payload, |_| {})
    }

    pub(crate) fn get_or_upload_observed(
        &self, label: &str, payload: &Arc<ActorTexturePayload>, observe: impl FnOnce(&'static str),
    ) -> Result<Views> {
        let _call = self.epoch.enter().map_err(|s| crate::Error::Invalid(s.into()))?;
        if payload.is_empty() {
            observe("empty");
            return Ok(Vec::new());
        }
        let (ready, pending) = {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            (slots.ready(payload.id()), matches!(slots.sets.get(&payload.id()), Some(Slot::Pending)))
        };
        if let Some((views, worker_ms)) = ready {
            observe(if worker_ms.is_some() { "worker_ready" } else { "cached" });
            if let Some(ms) = worker_ms {
                println!("906 hitch textures {label}: first use took the set uploaded off the frame thread ({ms:.0} ms on the worker)");
            }
            return Ok(views.views());
        }
        if pending {
            println!("906 hitch textures {label}: first use before the worker finished; trying inline");
        }
        observe(if pending { "inline_pending" } else { "inline_unqueued" });
        match upload(&self.images, &self.device, &self.queue, payload) {
            Ok(views) => Ok(publish(&self.slots, payload, views, None).views()),
            Err(e) => self.slots.lock().unwrap_or_else(|p| p.into_inner()).ready(payload.id())
                .map(|(views, _)| views.views()).ok_or(e),
        }
    }
}

fn upload(pool: &Pool, device: &wgpu::Device, queue: &wgpu::Queue, payload: &ActorTexturePayload) -> Result<Images> {
    pool.upload(device, queue, payload.id(), payload.snapshot()?.as_slice())
}

fn publish(cache: &Mutex<Slots<Images>>, payload: &Arc<ActorTexturePayload>, views: Images, worker_ms: Option<f64>) -> Images {
    let (winner, published) = cache.lock().unwrap_or_else(|e| e.into_inner()).publish(payload, views, worker_ms);
    if published {
        payload.release_after_publish();
    }
    winner
}

#[cfg(test)]
mod tests {
    use super::{ActorTexturePayload, Arc, Slots};

    fn payload() -> Arc<ActorTexturePayload> {
        Arc::new(ActorTexturePayload::resident(Vec::new()))
    }

    #[test]
    fn first_complete_publication_wins_in_either_order() {
        for first in [Some(1.), None] {
            let mut cache = Slots::default();
            let payload = payload();
            let id = payload.id();
            assert!(cache.reserve(id));
            assert!(!cache.reserve(id));
            assert_eq!(cache.publish(&payload, 1, first), (1, true));
            assert_eq!(cache.publish(&payload, 2, Some(2.)), (1, false));
            assert!(!cache.discard_pending(id));
            assert_eq!(cache.ready(id), Some((1, first)));
            assert_eq!(cache.ready(id), Some((1, None)));
        }
    }

    #[test]
    fn a_taken_set_is_uploaded_again_and_a_pending_one_stays() {
        let mut cache = Slots::default();
        let (done, pending) = (payload(), payload());
        assert!(cache.reserve(done.id()) && cache.reserve(pending.id()));
        cache.publish(&done, 1, None);
        assert_eq!(cache.take(&[done.id(), pending.id()]), vec![1]);
        assert_eq!(cache.take(&[done.id()]), Vec::<i32>::new());
        assert!(cache.reserve(done.id()), "a later load uploads the set again");
        assert!(!cache.reserve(pending.id()), "still uploading");
    }

    #[test]
    fn failure_is_retryable_and_payload_ids_and_caches_are_distinct() {
        let mut old = Slots::default();
        let mut replacement = Slots::default();
        let first = payload();
        let second = payload();
        assert!(old.reserve(first.id()));
        assert!(old.discard_pending(first.id()));
        assert_eq!(old.ready(first.id()), None);
        assert_eq!(old.publish(&first, 1, None), (1, true));
        assert_eq!(old.publish(&second, 2, None), (2, true));
        assert_eq!(replacement.ready(first.id()), None);
        assert_eq!(replacement.publish(&first, 3, None), (3, true));
        assert_eq!(old.ready(first.id()), Some((1, None)));
        assert_eq!(old.ready(second.id()), Some((2, None)));
    }

    #[test]
    fn new_payloads_prune_retired_views_and_keep_live_and_pending_slots() {
        for ahead in [true, false] {
            let mut cache = Slots::default();
            let retired = payload();
            let active = payload();
            let pending = payload();
            let next = payload();
            let retired_views = Arc::new(1);
            let retired_views_ref = Arc::downgrade(&retired_views);
            assert!(cache.reserve(pending.id()));
            cache.publish(&active, Arc::new(2), None);
            cache.publish(&retired, retired_views, None);
            drop(retired);
            assert!(retired_views_ref.upgrade().is_some());

            if ahead {
                assert!(cache.reserve(next.id()));
            } else {
                assert!(cache.publish(&next, Arc::new(3), None).1);
            }

            assert!(retired_views_ref.upgrade().is_none());
            assert_eq!(cache.ready(active.id()), Some((Arc::new(2), None)));
            assert!(cache.discard_pending(pending.id()));
        }
    }
}
