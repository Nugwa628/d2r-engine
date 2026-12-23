//! d2r bundles cut 7 (local authored, where / when only): the exp-orb tick and packaging of one host frame run
//! on the workers pool. The calling thread (the particle worker of cut 2) takes part and claims orbs from a
//! shared counter, as the map instance advance (`native_particles::advance_all`) does. The orbs are independent instances:
//! the same ticks, the same packaged frames, failures handled in handle order and the first packaging error in orb
//! order, as on the serial path.
//!
//! ON by default; `D2R_ORB_PAR=0` runs both serially (read once), as does `D2R_STEAL=0`.
//! `D2R_ORB_AB=<n>` (timeline) alternates on / off in blocks of `n` frames.

use super::native_particles::NativeEffect;
use super::{ParticleFrame, bad};
use crate::Result;
use d2r_particles::pvm::EffectInstance;
use d2r_particles::pvm::runtime::RuntimeError;
use d2r_particles::pvm::set::{InstanceSet, Tick};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// Fewest live orbs for the parallel path.
const PAR_FROM: usize = 2;
/// Most participants (the caller included), as the map instance advance.
const PAR_MAX: usize = 8;

static OFF: AtomicBool = AtomicBool::new(false);

/// In-run A/B (timeline): turns the parallel path off for the following frames.
pub fn set_orb_par_off(off: bool) {
    OFF.store(off, Ordering::Relaxed);
}

/// True unless `D2R_ORB_PAR=0`, `D2R_STEAL=0` or the in-run A/B turned it off.
pub fn orb_par() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = std::env::var("D2R_ORB_PAR").map_or(true, |v| v.trim() != "0");
        println!("906 orbpar: exp-orb tick and packaging on the worker pool {} (D2R_ORB_PAR=0 off)", if on { "ON" } else { "OFF" });
        on
    });
    on && !OFF.load(Ordering::Relaxed) && crate::workers::steal_on()
}

fn participants(items: usize) -> usize {
    let cores = crate::workers::cores().saturating_sub(1).clamp(1, PAR_MAX);
    cores.min(crate::workers::capacity() + 1).min(items)
}

/// Runs `f` once on every item, claimed from a shared counter by the caller and up to `n - 1` pool threads.
fn claim<T: Send>(items: Vec<T>, f: &(dyn Fn(usize, T) + Sync)) {
    let n = participants(items.len());
    let items: Vec<Mutex<Option<T>>> = items.into_iter().map(|t| Mutex::new(Some(t))).collect();
    let next = AtomicUsize::new(0);
    let r = crate::workers::steal(n, &|| loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        let Some(item) = items.get(i) else { break };
        if let Some(t) = item.lock().unwrap_or_else(|p| p.into_inner()).take() {
            f(i, t);
        }
    });
    // The serial path would have unwound the particle worker; do the same.
    assert!(!r.panicked, "906 orbpar: an orb worker panicked");
}

/// As `set.advance(dt)`: one 60 Hz tick of every live orb, failed instances removed and returned in handle order.
pub fn advance(set: &mut InstanceSet, dt: f32) -> Vec<(u64, RuntimeError)> {
    if !orb_par() || set.handles().count() < PAR_FROM || participants(usize::MAX) < 2 {
        return set.advance(dt);
    }
    let failed = Mutex::new(Vec::new());
    claim(set.ticks(), &|_, mut t: Tick<'_>| {
        if let Err(e) = t.tick(dt) {
            failed.lock().unwrap_or_else(|p| p.into_inner()).push((t.handle, e));
        }
    });
    let mut failed = failed.into_inner().unwrap_or_else(|p| p.into_inner());
    failed.sort_by_key(|(h, _)| *h);
    set.reap(&failed);
    failed
}

/// The packaged frames of every orb `(handle, instance, effect)`, in input order. An absent instance is the
/// serial path's "orb instance" error. Returns `None` when the serial path is to run.
pub fn package(jobs: &[(u64, Option<&EffectInstance>, &NativeEffect)]) -> Option<Vec<(u64, Result<Vec<(usize, ParticleFrame)>>)>> {
    if !orb_par() || jobs.len() < PAR_FROM || participants(jobs.len()) < 2 {
        return None;
    }
    let out: Vec<Mutex<Option<Result<Vec<(usize, ParticleFrame)>>>>> = jobs.iter().map(|_| Mutex::new(None)).collect();
    claim(jobs.iter().collect(), &|i, (_, inst, effect)| {
        let r = match inst {
            Some(inst) => effect.frames_indexed(inst),
            None => Err(bad("orb instance")),
        };
        *out[i].lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
    });
    Some(jobs.iter().zip(out).map(|((h, _, _), r)| (*h, r.into_inner().unwrap_or_else(|p| p.into_inner()).unwrap_or_else(|| Err(bad("orb packaging not run"))))).collect())
}

#[cfg(test)]
mod tests {
    use super::super::experience_orbs::{ORB_BUNDLES, Orbs, TIMELINE, Timeline};
    use super::super::Catalogue;
    use std::path::PathBuf;

    fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }

    /// bundles cut 7: the recorded exp-orb timeline stepped with the parallel tick and packaging gives the same
    /// orbs, the same packaged frames (sample and every sidecar) and the same report counts as the serial path,
    /// every frame, with the camera moving. CPU only.
    #[test]
    #[ignore = "reads the 903 timeline, orb bundles and containers; CPU only"]
    fn orb_par_equals_serial() {
        let keys = ORB_BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
        let catalogue = Catalogue::load_with(&repo(), &keys, false).unwrap();
        let load = || Orbs::new(&repo(), &catalogue, Timeline::load(&repo().join(TIMELINE)).unwrap()).unwrap();
        let (mut serial, mut par) = (load(), load());
        let frames = serial.timeline.frames.len();
        assert!(frames > 100, "timeline frames {frames}");
        let (mut compared, mut most) = (0usize, 0usize);
        for f in 0..frames {
            let mut view = [0f32; 16];
            for i in 0..4 {
                view[i * 5] = 1.0;
            }
            view[12] = (f as f32 * 0.05).sin() * 3.0;
            view[14] = -8.0 - (f % 60) as f32 * 0.1;
            super::set_orb_par_off(true);
            serial.step(&view).unwrap();
            super::set_orb_par_off(false);
            par.step(&view).unwrap();
            let ids = |o: &Orbs| o.orbs.iter().map(|o| (o.id, o.handle, o.retiring)).collect::<Vec<_>>();
            assert_eq!(ids(&serial), ids(&par), "frame {f}: orbs");
            assert_eq!(serial.frames.keys().collect::<Vec<_>>(), par.frames.keys().collect::<Vec<_>>(), "frame {f}: packaged orbs");
            for (h, a) in &serial.frames {
                let b = &par.frames[h];
                assert_eq!(a.len(), b.len(), "frame {f} orb {h}: records");
                for (r, ((rx, x), (ry, y))) in a.iter().zip(b).enumerate() {
                    assert_eq!(rx, ry, "frame {f} orb {h} record {r}: index");
                    assert!(x.sample == y.sample, "frame {f} orb {h} record {r}: sample");
                    assert_eq!(x.side, y.side, "frame {f} orb {h} record {r}: sidecars");
                    compared += 1;
                }
            }
            most = most.max(serial.orbs.len());
        }
        let (a, b) = (&serial.report, &par.report);
        assert_eq!((a.spawned, a.despawned, a.colour_swaps, a.frames_with_missing_orb, a.max_live), (b.spawned, b.despawned, b.colour_swaps, b.frames_with_missing_orb, b.max_live));
        assert!(a.errors.is_empty() && b.errors.is_empty(), "{:?} {:?}", a.errors, b.errors);
        assert!(most >= 2, "the parallel path ran ({most} orbs at most)");
        eprintln!("orbpar: {frames} frames, {compared} records compared, up to {most} orbs");
    }

    /// bundles particle select bench (CPU only, timing, no assertion on time): the weather `rain.particles`
    /// instance (the Blood Moor crowd's visible instance) at the in-game start intensity, per frame: the whole
    /// `ParticleStreamer::select`, the packaging (`NativeEffect::frames`) and the clone of the packaged frames.
    /// Env: D2R_GAME_FILES, D2R_RAIN_INTENSITY (default 0.004), D2R_PREPARED_DIR (default the user cache).
    #[test]
    #[ignore = "installed game files and the prepared rain entry; CPU only bench"]
    fn select_bench() {
        use super::super::rain::{extend_catalogue, Rain, Seed, RAIN_PROGRAM};
        use super::super::{ParticleFrameStats, ParticleStreamer, M4};
        use std::collections::{BTreeMap, BTreeSet};
        d2r_assets::gamefiles::require();
        if std::env::var_os("D2R_RAIN_INTENSITY").is_none() {
            // SAFETY: an ignored test run alone (`--test-threads 1`).
            unsafe { std::env::set_var("D2R_RAIN_INTENSITY", "0.004") };
        }
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut cat = Catalogue { effects: BTreeMap::new() };
        for l in extend_catalogue(&mut cat, &repo) {
            eprintln!("{l}");
        }
        let records = cat.effects[RAIN_PROGRAM].records.len();
        let mut s = ParticleStreamer::new(std::sync::Arc::new(cat), BTreeMap::new()).unwrap();
        s.attach_native(super::super::native_particles::NativeConfig::new(&repo)).unwrap();
        let (n, fz, ys) = (1.0f32, 5000.0f32, 1.0 / (0.4f32).tan());
        let projection: M4 = [ys * 9. / 16., 0., 0., 0., 0., ys, 0., 0., 0., 0., fz / (fz - n), 1., 0., 0., -n * fz / (fz - n), 0.];
        let view = crate::map_viewer::look_to_original([0.0, 400.0, -300.0], [0.0, -std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2]);
        let mut rain = Rain::new(Seed { lo: 1, hi: 0 });
        let mut st = ParticleFrameStats::default();
        let mut digest = 0xcbf2_9ce4_8422_2325u64;
        let fnv = |h: &mut u64, b: &[u8]| {
            for x in b {
                *h = (*h ^ *x as u64).wrapping_mul(0x100_0000_01b3);
            }
        };
        let (mut sel, mut pack, mut clone, mut live, mut draws) = (vec![], vec![], vec![], vec![], vec![]);
        for f in 0..900u32 {
            let now = f as f64 / 60.0;
            for l in rain.frame(&mut s, Some((true, 0)), &view, now) {
                eprintln!("{l}");
            }
            s.sync(&BTreeSet::new(), now, &mut st);
            let t = std::time::Instant::now();
            let d = s.select(now, &view, &projection, &mut st);
            let t_sel = t.elapsed().as_secs_f64() * 1e3;
            let Some(serial) = rain.playing() else { continue };
            let nset = s.native.as_ref().unwrap();
            let (Some(sim), Some(eff)) = (nset.sims.get(&serial), nset.effects.get(RAIN_PROGRAM)) else { continue };
            let t = std::time::Instant::now();
            let fr = eff.frames(&sim.inst).unwrap();
            let t_pack = t.elapsed().as_secs_f64() * 1e3;
            // Fingerprint of every packaged byte (samples and sidecars) of this frame.
            for x in &fr {
                fnv(&mut digest, &x.sample);
                for (k, v) in &x.side {
                    fnv(&mut digest, k.as_bytes());
                    fnv(&mut digest, v);
                }
            }
            let t = std::time::Instant::now();
            let c = fr.clone();
            let t_clone = t.elapsed().as_secs_f64() * 1e3;
            drop(c);
            if f >= 300 {
                sel.push(t_sel);
                pack.push(t_pack);
                clone.push(t_clone);
                live.push(sim.inst.pools.iter().map(|p| p.particles.iter().filter(|q| !q.is_dead()).count()).sum::<usize>() as f64);
                draws.push(d.iter().filter(|x| x.instance == serial).count() as f64);
            }
        }
        let p50 = |v: &mut Vec<f64>| {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v.get(v.len() / 2).copied().unwrap_or(f64::NAN)
        };
        eprintln!(
            "select_bench rain {records} records, frames 300..900: select {:.3} ms, package {:.3} ms, clone {:.3} ms (p50); live particles {:.0}, rain draws {:.0}",
            p50(&mut sel), p50(&mut pack), p50(&mut clone), p50(&mut live), p50(&mut draws)
        );
        // The packaged bytes must not change: the first run writes the fingerprint, later runs compare.
        let file = std::env::var("D2R_SELECT_BENCH_DIGEST").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join("select_bench.digest"));
        let text = format!("{digest:016x}");
        match std::fs::read_to_string(&file) {
            Ok(old) => assert_eq!(old.trim(), text, "packaged rain bytes changed ({})", file.display()),
            Err(_) => std::fs::write(&file, &text).unwrap(),
        }
        eprintln!("select_bench digest {text} ({})", file.display());
    }
}
