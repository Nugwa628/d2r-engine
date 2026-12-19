//! Cast step scheduling: switches read once per process, the claim order of the parallel step and the external
//! target list shared by every missile until the unit store changes.

use std::sync::{Arc, Mutex, OnceLock};

/// Client visual missile hits (`D2R_CLIENT_MISSILE_HIT_FX=0` off).
pub(super) fn client_missile_hit_fx() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CLIENT_MISSILE_HIT_FX").map_or(true, |v| v.trim() != "0"))
}

/// Smooth held shrine overlays (`D2R_SHRINE_HOLD_SMOOTH=0` off).
pub(super) fn shrine_hold_smooth() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_SHRINE_HOLD_SMOOTH").map_or(true, |v| v != "0"))
}

/// Parallel cast step (`D2R_CAST_PARALLEL=0` off).
pub(super) fn cast_parallel() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CAST_PARALLEL").map_or(true, |v| v != "0"))
}

/// Cast step on the persistent pool (`D2R_CAST_STEAL=0` off).
pub(super) fn cast_steal() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CAST_STEAL").map_or(true, |v| v.trim() != "0"))
}

/// Pool claims in [`claim_key`] order (`D2R_CAST_LPT=0`: cast order).
pub(super) fn longest_first() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CAST_LPT").map_or(true, |v| v.trim() != "0"))
}

/// A pool-stepped instance builds its draw parts in the same job (`D2R_CAST_DRAW_PAR=0`: after the step).
pub(super) fn draw_in_step() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CAST_DRAW_PAR").map_or(true, |v| v.trim() != "0"))
}

/// Missiles share the target list of one unit store revision (`D2R_EXT_TARGETS_CACHE=0`: one list each).
pub(super) fn targets_cache_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_EXT_TARGETS_CACHE").map_or(true, |v| v.trim() != "0"))
}

pub(crate) fn cast_tick_cull_for(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}

pub(super) fn cast_tick_cull_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cast_tick_cull_for(std::env::var("D2R_CAST_TICK_CULL").ok().as_deref()))
}

/// The claim key of an instance from the wall time of its last ticking step: an instance without one (new) first,
/// then the longest step, so the long steps do not start last and stretch the join.
pub(super) fn claim_key(step_ns: u64) -> u64 {
    if step_ns == 0 { u64::MAX } else { step_ns }
}

/// Sorts `(step_ns, item)` pairs into claim order; equal keys keep their order.
pub(super) fn sort_claims<T>(items: &mut [(u64, T)]) {
    items.sort_by_key(|(ns, _)| std::cmp::Reverse(claim_key(*ns)));
}

/// The last value built for a store revision. A revision grows on every change of the store, so the value equals
/// a fresh build from the same store.
pub(super) struct ByRevision<T> {
    last: Mutex<Option<(u64, Arc<T>)>>,
}

impl<T> ByRevision<T> {
    pub(super) const fn new() -> Self {
        Self { last: Mutex::new(None) }
    }

    /// The value of `revision`: the stored one, or `build()` stored for later calls.
    pub(super) fn get(&self, revision: u64, build: impl FnOnce() -> T) -> Arc<T> {
        let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((r, v)) = last.as_ref() {
            if *r == revision {
                return v.clone();
            }
        }
        let v = Arc::new(build());
        *last = Some((revision, v.clone()));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_order_new_first_then_longest() {
        let mut items = vec![(500, 'a'), (0, 'b'), (2_000, 'c'), (500, 'd'), (0, 'e'), (1, 'f')];
        sort_claims(&mut items);
        let order: String = items.iter().map(|(_, c)| *c).collect();
        assert_eq!(order, "becadf");
    }

    #[test]
    fn claim_order_keeps_every_item() {
        let mut items: Vec<(u64, usize)> = (0..64).map(|i| ((i as u64 * 7919) % 13, i)).collect();
        sort_claims(&mut items);
        let mut seen: Vec<usize> = items.iter().map(|(_, i)| *i).collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..64).collect::<Vec<_>>());
        assert!(items.windows(2).all(|w| claim_key(w[0].0) >= claim_key(w[1].0)));
    }

    #[test]
    fn by_revision_builds_once_per_revision() {
        let cache: ByRevision<Vec<u32>> = ByRevision::new();
        let mut builds = 0;
        let a = cache.get(3, || {
            builds += 1;
            vec![1, 2]
        });
        let b = cache.get(3, || {
            builds += 1;
            vec![9]
        });
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(*b, vec![1, 2]);
        let c = cache.get(4, || {
            builds += 1;
            vec![7]
        });
        assert_eq!(*c, vec![7]);
        assert_eq!(builds, 2);
        // A revision seen before but no longer the last one is built again.
        let d = cache.get(3, || {
            builds += 1;
            vec![5]
        });
        assert_eq!(*d, vec![5]);
        assert_eq!(builds, 3);
    }

    #[test]
    fn by_revision_shared_across_threads() {
        static CACHE: ByRevision<Vec<u32>> = ByRevision::new();
        let built = std::sync::atomic::AtomicUsize::new(0);
        let lists: Vec<Arc<Vec<u32>>> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        CACHE.get(11, || {
                            built.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            vec![4, 5, 6]
                        })
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(built.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(lists.iter().all(|l| Arc::ptr_eq(l, &lists[0])));
    }
}
