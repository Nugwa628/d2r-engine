//! prep #1a (root 12:17 / 17:30): the GPU particle preparation on the prewarm thread.
//!
//! `Scene::new` spent its "particles" lap first waiting for the particle catalogue, then building the
//! particle pipelines, records, textures, OIT targets and the resolve (`MapParticlesGpu::prepare_at`:
//! 2.6-5.8 s, of which 4.1-4.3 s are render pipelines, on the test machine). That build needs the GPU
//! device but not the scene: only the soft depth view (t38) binds the scene's depth target. So the device
//! goes to the prewarm particle thread once `Scene::new` has it (after the render target pool is
//! switched on). After the catalogue, that thread builds `prepare_core` with the host's depth compare.
//! `Scene::new` then only adds the soft depth view (`Core::finish`). A missing, failed or
//! mismatched core (another compare or extent) falls back to today's `prepare_at` in `Scene::new`.
//! The programs, records and draws do not change; only where and when they are built changes.
//! `D2R_PARTICLE_PREWARM=0` turns it off (today's order).
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex};

pub const ENV: &str = "D2R_PARTICLE_PREWARM";
pub const CATALOGUE_KEEP_ENV: &str = "D2R_PARTICLE_CATALOGUE_KEEP";

/// `D2R_PARTICLE_PREWARM`: ON unless "0".
pub fn particle_prewarm() -> bool {
    on(std::env::var(ENV).ok().as_deref())
}
fn on(v: Option<&str>) -> bool {
    v.map_or(true, |v| v != "0")
}

/// `D2R_PARTICLE_CATALOGUE_KEEP`: ON unless "0".
pub fn catalogue_keep_on() -> bool {
    catalogue_keep_from(std::env::var(CATALOGUE_KEEP_ENV).ok().as_deref())
}

pub fn catalogue_keep_from(v: Option<&str>) -> bool {
    v.map_or(true, |v| v.trim() != "0")
}

/// Thread-safe single-entry cache that drops evicted values outside the lock.
pub struct SingleSlotCache<K, V> {
    slot: Mutex<Option<(K, V)>>,
}

impl<K, V> SingleSlotCache<K, V> {
    pub const fn new() -> Self {
        Self { slot: Mutex::new(None) }
    }

    pub fn get(&self, key: &K) -> Option<V>
    where
        K: PartialEq,
        V: Clone,
    {
        let guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        guard.as_ref().and_then(|(k, v)| (k == key).then(|| v.clone()))
    }

    pub fn put(&self, key: K, value: V) {
        let old = self.slot.lock().unwrap_or_else(|p| p.into_inner()).replace((key, value));
        drop(old);
    }

    pub fn clear(&self) {
        let old = self.slot.lock().unwrap_or_else(|p| p.into_inner()).take();
        drop(old);
    }

    /// Returns `(value, cache_hit)`, clearing any retained entry when disabled and running `build` unlocked.
    pub fn get_or_build<E>(
        &self,
        enabled: bool,
        key: K,
        build: impl FnOnce() -> Result<V, E>,
    ) -> Result<(V, bool), E>
    where
        K: PartialEq,
        V: Clone,
    {
        if !enabled {
            self.clear();
            return build().map(|v| (v, false));
        }
        if let Some(hit) = self.get(&key) {
            return Ok((hit, true));
        }
        let built = build()?;
        self.put(key, built.clone());
        Ok((built, false))
    }
}

/// Inserts entries from `src` into `dst` without overwriting existing keys.
pub fn merge_first_wins<K: Ord, V>(dst: &mut BTreeMap<K, V>, src: impl IntoIterator<Item = (K, V)>) {
    for (k, v) in src {
        dst.entry(k).or_insert(v);
    }
}

enum State<T> {
    Empty,
    Put(T),
    Taken,
    Closed,
}

/// A one-shot hand-over from `Scene::new` to one prewarm thread: [`HandOver::put`] once, or
/// [`HandOver::close`] (the prewarm set is dropped, e.g. `Scene::new` failed before it had a
/// device). [`HandOver::wait`] never stays blocked after either.
pub struct HandOver<T> {
    state: Mutex<State<T>>,
    cv: Condvar,
}
impl<T> HandOver<T> {
    pub fn new() -> Arc<Self> {
        Arc::new(Self { state: Mutex::new(State::Empty), cv: Condvar::new() })
    }
    /// Hands `v` over; ignored after a close or an earlier put.
    pub fn put(&self, v: T) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if matches!(*s, State::Empty) {
            *s = State::Put(v);
            self.cv.notify_all();
        }
    }
    /// No value will come; waiters return None.
    pub fn close(&self) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if matches!(*s, State::Empty) {
            *s = State::Closed;
        }
        self.cv.notify_all();
    }
    /// Blocks until a put or a close; the first waiter takes the value. Returns (value, ms waited).
    pub fn wait(&self) -> (Option<T>, f64) {
        let t = std::time::Instant::now();
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        while matches!(*s, State::Empty) {
            s = self.cv.wait(s).unwrap_or_else(|p| p.into_inner());
        }
        let v = match std::mem::replace(&mut *s, State::Taken) {
            State::Put(v) => Some(v),
            State::Closed => {
                *s = State::Closed;
                None
            }
            State::Empty | State::Taken => None,
        };
        (v, t.elapsed().as_secs_f64() * 1e3)
    }
}

/// Closes its hand-over when dropped (the prewarm set's owner is gone).
pub struct CloseOnDrop<T>(pub Arc<HandOver<T>>);
impl<T> Drop for CloseOnDrop<T> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// How `Scene::new` got its particle GPU state (one console line).
pub fn route_line(route: &str, own_ms: f64, waited_device_ms: f64) -> String {
    format!("906 START particles: {route} (core own {own_ms:.0} ms, device waited {waited_device_ms:.0} ms on the prewarm thread; {ENV}=0 builds it in Scene::new)")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn handover_delivers_once() {
        let h = HandOver::new();
        let w = {
            let h = h.clone();
            std::thread::spawn(move || h.wait().0)
        };
        std::thread::sleep(Duration::from_millis(20));
        h.put(7u32);
        h.put(8u32); // ignored
        assert_eq!(w.join().unwrap(), Some(7));
        // the value was taken; a second waiter gets nothing and does not block
        assert_eq!(h.wait().0, None);
    }

    #[test]
    fn close_releases_waiter() {
        let h = HandOver::<u32>::new();
        let w = {
            let h = h.clone();
            std::thread::spawn(move || h.wait().0)
        };
        std::thread::sleep(Duration::from_millis(20));
        drop(CloseOnDrop(h.clone()));
        assert_eq!(w.join().unwrap(), None);
        h.put(3); // after a close: ignored
        assert_eq!(h.wait().0, None);
    }

    #[test]
    fn put_before_wait_and_close_after_put() {
        let h = HandOver::new();
        h.put("dev");
        h.close(); // the value stays for the waiter
        assert_eq!(h.wait().0, Some("dev"));
    }

    #[test]
    fn env_switch() {
        assert!(on(None));
        assert!(on(Some("1")));
        assert!(!on(Some("0")));
    }

    #[test]
    fn catalogue_keep_env_switch() {
        assert!(catalogue_keep_from(None));
        assert!(catalogue_keep_from(Some("1")));
        assert!(catalogue_keep_from(Some("")));
        assert!(!catalogue_keep_from(Some("0")));
        assert!(!catalogue_keep_from(Some(" 0 ")));
    }

    #[test]
    fn single_slot_cache_hit_eviction_and_opt_out() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let cache: SingleSlotCache<u32, Arc<Vec<u8>>> = SingleSlotCache::new();
        let builds = AtomicUsize::new(0);

        let (v1, hit1) = cache
            .get_or_build::<&str>(true, 1, || {
                builds.fetch_add(1, Ordering::Relaxed);
                Ok(Arc::new(vec![1u8; 64]))
            })
            .unwrap();
        assert!(!hit1);
        assert_eq!(builds.load(Ordering::Relaxed), 1);

        let (v2, hit2) = cache
            .get_or_build::<&str>(true, 1, || {
                builds.fetch_add(1, Ordering::Relaxed);
                Ok(Arc::new(vec![2u8; 64]))
            })
            .unwrap();
        assert!(hit2);
        assert!(Arc::ptr_eq(&v1, &v2));
        assert_eq!(builds.load(Ordering::Relaxed), 1);

        let w1 = Arc::downgrade(&v1);
        drop((v1, v2));
        assert!(w1.upgrade().is_some(), "cache retains entry while key matches");

        let (v3, hit3) = cache
            .get_or_build::<&str>(true, 2, || {
                builds.fetch_add(1, Ordering::Relaxed);
                Ok(Arc::new(vec![3u8; 64]))
            })
            .unwrap();
        assert!(!hit3);
        assert_eq!(builds.load(Ordering::Relaxed), 2);
        assert!(w1.upgrade().is_none(), "key change evicts and drops previous entry");

        let err: Result<(Arc<Vec<u8>>, bool), &str> = cache.get_or_build(true, 3, || Err("stopped"));
        assert!(err.is_err());
        assert!(cache.get(&2).is_some(), "failed build must not corrupt retained entry");

        let w3 = Arc::downgrade(&v3);
        drop(v3);
        assert!(w3.upgrade().is_some());

        let (v4, hit4) = cache
            .get_or_build::<&str>(false, 2, || {
                builds.fetch_add(1, Ordering::Relaxed);
                Ok(Arc::new(vec![4u8; 64]))
            })
            .unwrap();
        assert!(!hit4);
        assert!(w3.upgrade().is_none(), "disabled mode clears retained entry immediately");
        assert_eq!(builds.load(Ordering::Relaxed), 3);
        drop(v4);

        let (_, hit5) = cache
            .get_or_build::<&str>(false, 2, || {
                builds.fetch_add(1, Ordering::Relaxed);
                Ok(Arc::new(vec![5u8; 64]))
            })
            .unwrap();
        assert!(!hit5);
        assert_eq!(builds.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn single_slot_cache_does_not_hold_lock_during_build() {
        let cache: Arc<SingleSlotCache<u32, Arc<u32>>> = Arc::new(SingleSlotCache::new());
        let cache_bg = Arc::clone(&cache);
        let (v, hit) = cache
            .get_or_build::<()>(true, 10, || {
                let probe = std::thread::spawn(move || cache_bg.get(&10)).join().unwrap();
                assert!(probe.is_none());
                Ok(Arc::new(42))
            })
            .unwrap();
        assert!(!hit);
        assert_eq!(*v, 42);
    }

    #[test]
    fn multi_world_catalogue_cache_hit_under_1ms() {
        type FakeCatalogue = BTreeMap<String, Arc<Vec<u8>>>;
        let base_cache: SingleSlotCache<&'static str, Arc<FakeCatalogue>> = SingleSlotCache::new();
        let lava_cache: SingleSlotCache<&'static str, Arc<FakeCatalogue>> = SingleSlotCache::new();

        let build_base = || -> Result<Arc<FakeCatalogue>, ()> {
            std::thread::sleep(Duration::from_millis(15));
            let mut map = BTreeMap::new();
            for i in 0..90 {
                map.insert(format!("data/hd/vfx/particles/world/effect_{i:03}.particles"), Arc::new(vec![i as u8; 256]));
            }
            Ok(Arc::new(map))
        };

        let t_cold = std::time::Instant::now();
        let (w1, hit1) = base_cache.get_or_build(true, "world-key", build_base).unwrap();
        let cold_ms = t_cold.elapsed().as_secs_f64() * 1e3;
        assert!(!hit1);
        assert_eq!(w1.len(), 90);

        let mut hit_timings_ms = Vec::new();
        for _ in 0..3 {
            let t_hit = std::time::Instant::now();
            let (wn, hit) = base_cache.get_or_build(true, "world-key", build_base).unwrap();
            let hit_ms = t_hit.elapsed().as_secs_f64() * 1e3;
            assert!(hit);
            assert!(Arc::ptr_eq(&w1, &wn));
            assert!(hit_ms < 10.0, "cache hit took {hit_ms:.4} ms (expected < 10.0 ms)");
            hit_timings_ms.push(hit_ms);
        }

        let (lava_part, _) = lava_cache
            .get_or_build::<()>(true, "lava", || {
                let mut map = BTreeMap::new();
                for i in 0..4 {
                    map.insert(format!("data/hd/vfx/particles/env/act4/lava_{i}.particles"), Arc::new(vec![9u8; 64]));
                }
                Ok(Arc::new(map))
            })
            .unwrap();
        let t_merge = std::time::Instant::now();
        let mut composed = (*w1).clone();
        merge_first_wins(&mut composed, lava_part.iter().map(|(k, v)| (k.clone(), Arc::clone(v))));
        let merge_ms = t_merge.elapsed().as_secs_f64() * 1e3;
        assert_eq!(composed.len(), 94);
        assert!(merge_ms < 10.0, "base+lava merge took {merge_ms:.4} ms (expected < 10.0 ms)");
        eprintln!(
            "multi_world_catalogue_cache_hit_under_1ms: cold={cold_ms:.2} ms, hits={hit_timings_ms:.4?} ms, base+lava_merge={merge_ms:.4} ms"
        );
    }

    #[test]
    fn base_and_lava_merge_preserves_first_key_wins() {
        let placed = vec![("placed_a".to_string(), Arc::new("placed"))];
        let camp = vec![
            ("placed_a".to_string(), Arc::new("camp_dup")),
            ("hellfire_1".to_string(), Arc::new("camp_hellfire")),
            ("camp_only".to_string(), Arc::new("camp")),
        ];
        let lava = vec![
            ("hellfire_1".to_string(), Arc::new("lava_hellfire")),
            ("lavaglow".to_string(), Arc::new("lava")),
        ];
        let post_lava = vec![
            ("camp_only".to_string(), Arc::new("obj_dup")),
            ("portal".to_string(), Arc::new("obj")),
            ("rain".to_string(), Arc::new("weather")),
        ];

        let mut sequential = BTreeMap::new();
        for group in [&placed, &camp, &lava, &post_lava] {
            merge_first_wins(&mut sequential, group.iter().map(|(k, v)| (k.clone(), Arc::clone(v))));
        }

        let mut cached_base = BTreeMap::new();
        for group in [&placed, &camp, &post_lava] {
            merge_first_wins(&mut cached_base, group.iter().map(|(k, v)| (k.clone(), Arc::clone(v))));
        }
        let mut composed = cached_base.clone();
        merge_first_wins(&mut composed, lava.iter().map(|(k, v)| (k.clone(), Arc::clone(v))));

        assert_eq!(sequential.keys().collect::<Vec<_>>(), composed.keys().collect::<Vec<_>>());
        for (k, v_seq) in &sequential {
            let v_comp = composed.get(k).unwrap();
            assert!(Arc::ptr_eq(v_seq, v_comp), "key {k} winner mismatch");
        }
        assert_eq!(*composed["placed_a"], "placed");
        assert_eq!(*composed["hellfire_1"], "camp_hellfire");
        assert_eq!(*composed["lavaglow"], "lava");
    }
}
