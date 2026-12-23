//! The per-frame CPU skin + pose of many monster units
//! off the frame thread, for any monster kind (each job names its own `ActorSet`).
//!
//! Every job runs the same calls as the sequential staging would: `ActorSet::skin_into` (the same
//! `skin_mesh` bytes as `skin`, CPU test `skin_into_equals_skin`) and `ActorSet::pose_matrices` of
//! that (clip, t), or for a unit mid-crossfade the `ActorSet::skin_into_key` / `pose_matrices_key` of its
//! crossfade [`PoseKey`]. Only where and when they run changes (AUTHORED host scheduling, no source value
//! changes). A failed job is left out; the caller's sequential path then runs and reports it.
//!
//! Threads: the persistent workers pool, claim-based with revocation (`steal`; no thread spawn per
//! frame and no wait for a thread to be scheduled; hold on34 measured a 30-35 ms p99 for scoped threads
//! spawned every frame on a host at 100 % CPU). `D2R_PRESKIN_POOL=0` spawns scoped
//! threads per call instead (the draws a52d4f19 path).

use crate::map_actor::{ActorSet, PoseKey};
use crate::palette_ahead::{Packed, Plan};
use crate::upload::Reserved;
use std::sync::{Arc, Mutex, OnceLock};

/// One unit's skin job: caller key, the unit's kind set, clip and time inside the clip, and its crossfade key (None: plain pose).
pub type Job<'a, K> = (K, &'a ActorSet, &'static str, f32, Option<PoseKey>);

/// One finished job: its pose identity, raw20 arrays (mesh order; empty for a key-4 GPU-skinned kind) and pose matrices.
pub struct Done {
    clip: &'static str,
    t_bits: u32,
    fade: Option<PoseKey>,
    pub raw: Vec<Vec<u8>>,
    pub pose: d2r_animation::Pose,
    /// The unit's palettes of `pose`, already in the upload belt (posted jobs with an [`Ahead`] only).
    pub palettes: Option<Packed>,
}

/// The palettes a posted job packs after its pose, and the belt space they go to.
pub struct Ahead {
    pub plan: Plan,
    pub space: Reserved,
}

impl Done {
    /// Whether this job posed exactly `clip` at `t` (bitwise) blended by `fade`: the pose a stage wants.
    pub fn is(&self, clip: &str, t: f32, fade: Option<&PoseKey>) -> bool {
        self.clip == clip
            && self.t_bits == t.to_bits()
            && match (&self.fade, fade) {
                (None, None) => true,
                (Some(done), Some(want)) => done.same_pose(want),
                _ => false,
            }
    }
}

/// True unless `D2R_PRESKIN_POOL=0`.
pub fn pool_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PRESKIN_POOL").map_or(true, |v| v.trim() != "0"))
}

fn one(set: &ActorSet, clip: &'static str, t: f32, fade: Option<&PoseKey>) -> Option<Done> {
    let mut raw = Vec::new();
    // item 3c: a kind drawn by the original key-4 GPU skin needs only the pose (empty raw arrays).
    let gpu_skinned = crate::map_actor::gpuskin::skips_cpu_skin(set);
    let pose = match (fade, gpu_skinned) {
        (Some(key), true) => set.pose_matrices_key(key).ok()?,
        (Some(key), false) => set.skin_into_key_with_pose(key, &mut raw).ok()?,
        (None, true) => set.pose_matrices(clip, t).ok()?,
        (None, false) => set.skin_into_key_with_pose(&PoseKey::plain(clip, t), &mut raw).ok()?,
    };
    Some(Done { clip, t_bits: t.to_bits(), fade: fade.cloned(), raw, pose, palettes: None })
}

/// True unless `D2R_PRESKIN_POST=0` (draws cut 10: the jobs are posted to the pool before the frame's
/// other staging and joined where the units stage; `=0` runs them at the units' stage as before).
pub fn post_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PRESKIN_POST").map_or(true, |v| v.trim() != "0"))
}

/// One posted job: caller key, the unit's kind set (shared), clip and time inside the clip, crossfade key, and the
/// palettes to pack from the pose (None: the stage writes them).
pub type OwnedJob<K> = (K, Arc<ActorSet>, &'static str, f32, Option<PoseKey>, Option<Ahead>);

struct Posted<K> {
    jobs: Vec<PostedJob<K>>,
    next: std::sync::atomic::AtomicUsize,
    done: Mutex<Vec<(K, Done)>>,
}

/// An [`OwnedJob`] whose palette space is taken by the worker that claims it.
struct PostedJob<K> {
    key: K,
    set: Arc<ActorSet>,
    clip: &'static str,
    t: f32,
    fade: Option<PoseKey>,
    ahead: Mutex<Option<Ahead>>,
}

/// draws cut 10: preskin jobs posted to the workers pool ([`post`]); [`PostedSkin::join`] returns
/// the finished ones by key, exactly as [`preskin`] would for the same jobs (same calls, same bytes).
pub struct PostedSkin<K> {
    shared: Arc<Posted<K>>,
    ticket: Option<crate::workers::Posted>,
}

/// Posts the jobs and returns at once. Fewer than two jobs: nothing is posted and the join returns nothing
/// (the caller's sequential path runs, as with [`preskin`]).
pub fn post<K: Copy + Send + Sync + Eq + std::hash::Hash + 'static>(jobs: Vec<OwnedJob<K>>) -> PostedSkin<K> {
    let n = jobs.len();
    let jobs = jobs.into_iter().map(|(key, set, clip, t, fade, ahead)| PostedJob { key, set, clip, t, fade, ahead: Mutex::new(ahead) }).collect();
    let shared = Arc::new(Posted { jobs, next: std::sync::atomic::AtomicUsize::new(0), done: Mutex::new(Vec::with_capacity(n)) });
    if n < 2 {
        return PostedSkin { shared, ticket: None };
    }
    let s = shared.clone();
    let work: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let mut bytes = Vec::new();
        loop {
            let i = s.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(j) = s.jobs.get(i) else { break };
            // Taken even when the pose fails: no reserved space outlives the join.
            let ahead = j.ahead.lock().unwrap_or_else(|p| p.into_inner()).take();
            if let Some(mut d) = one(&j.set, j.clip, j.t, j.fade.as_ref()) {
                d.palettes = ahead.map(|a| {
                    let packed = a.plan.pack(&d.pose.skin, &mut bytes);
                    packed.at(a.space.fill(&bytes))
                });
                s.done.lock().unwrap_or_else(|p| p.into_inner()).push((j.key, d));
            }
        }
    });
    PostedSkin { shared, ticket: Some(crate::workers::post(n, work)) }
}

impl<K: Copy + Send + Sync + Eq + std::hash::Hash> PostedSkin<K> {
    /// Finishes the unclaimed jobs on the caller, waits for the started ones, returns the finished jobs by key.
    pub fn join(mut self) -> std::collections::HashMap<K, Done> {
        let mut out = std::collections::HashMap::new();
        let Some(t) = self.ticket.take() else { return out };
        let r = t.join();
        crate::frame_trace::add(crate::frame_trace::Slot::PreskinRevoked, r.revoked as u64);
        out.extend(std::mem::take(&mut *self.shared.done.lock().unwrap_or_else(|p| p.into_inner())));
        out
    }
}

/// Runs every job and returns the finished ones by key. Fewer than two jobs: nothing is returned (the
/// caller's sequential path is as fast). Shares are interleaved (job i to share i % n).
pub fn preskin<K: Copy + Send + Sync + Eq + std::hash::Hash>(jobs: &[Job<'_, K>]) -> std::collections::HashMap<K, Done> {
    let mut out = std::collections::HashMap::new();
    if jobs.len() < 2 {
        return out;
    }
    if pool_on() {
        // Claim-based on the workers pool: the frame thread skins units itself, pool threads
        // scheduled in time take the next ones, unstarted pool jobs are taken back.
        let n = jobs.len().min(crate::workers::capacity() + 1).max(1);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done: Mutex<Vec<(K, Done)>> = Mutex::new(Vec::with_capacity(jobs.len()));
        let r = crate::workers::steal(n, &|| loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(j) = jobs.get(i) else { break };
            if let Some(d) = one(j.1, j.2, j.3, j.4.as_ref()) {
                done.lock().unwrap_or_else(|p| p.into_inner()).push((j.0, d));
            }
        });
        crate::frame_trace::add(crate::frame_trace::Slot::PreskinRevoked, r.revoked as u64);
        out.extend(done.into_inner().unwrap_or_else(|p| p.into_inner()));
        return out;
    }
    let n = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(2, 8).min(jobs.len());
    let run = |i: usize| jobs.iter().skip(i).step_by(n).filter_map(|j| one(j.1, j.2, j.3, j.4.as_ref()).map(|d| (j.0, d))).collect::<Vec<_>>();
    std::thread::scope(|s| {
        let handles: Vec<_> = (1..n).map(|i| s.spawn(move || run(i))).collect();
        out.extend(run(0));
        for h in handles {
            if let Ok(v) = h.join() {
                out.extend(v);
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fade(from: &str, from_t: f32, to: &str, t: f32, w_out: f32) -> PoseKey {
        PoseKey { clip: to.into(), t, from: Some((from.into(), from_t, w_out)), run_cast_layer: None, equipment_layer: None, xr: None }
    }

    fn done(clip: &'static str, t: f32, fade: Option<PoseKey>) -> Done {
        Done { clip, t_bits: t.to_bits(), fade, raw: Vec::new(), pose: d2r_animation::Pose::default(), palettes: None }
    }

    #[test]
    fn a_finished_job_matches_only_its_exact_pose_and_blend() {
        let plain = done("walk", 0.25, None);
        assert!(plain.is("walk", 0.25, None));
        assert!(!plain.is("attack1", 0.25, None) && !plain.is("walk", 0.2500001, None));
        assert!(!plain.is("walk", 0.25, Some(&fade("neutral", 0.1, "walk", 0.25, 0.5))), "a plain pose is not a blend");

        let key = fade("neutral", 0.1, "walk", 0.25, 0.5);
        let blended = done("walk", 0.25, Some(key.clone()));
        assert!(blended.is("walk", 0.25, Some(&key)));
        assert!(!blended.is("walk", 0.25, None), "a blend is not the plain pose");
        for other in [
            fade("attack1", 0.1, "walk", 0.25, 0.5),
            fade("neutral", 0.1000001, "walk", 0.25, 0.5),
            fade("neutral", 0.1, "walk", 0.25, 0.4999999),
        ] {
            assert!(!blended.is("walk", 0.25, Some(&other)), "{other:?}");
        }
    }
}
