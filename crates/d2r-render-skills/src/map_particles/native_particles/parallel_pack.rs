//! bundles cut 12 (AUTHORED host scheduling; original programs, parameters and packaged bytes unchanged):
//! the packaging of one native instance (`NativeEffect::frames`, one `ParticleFrame` per record) is spread over the
//! workers pool when the effect has many records. GPU hold tm25w (Blood Moor crowd): the weather
//! `rain.particles` instance (601 records, about 570 live particles) packaged 3.0 ms per frame on the select
//! thread, the critical path of the stage scope.
//!
//! Each record is packaged by the same steps as the serial loop (live particle `c.particle` of its layer in slot
//! order, `convert_rows`, the atlas sidecar check); records are independent (they only read the instance),
//! so any thread may package any record. The frames are collected in record order and the first error in record
//! order is returned, as the serial loop does. Effects with ribbon records keep the serial loop (their segments
//! are shared per layer and renderer). Off: `D2R_PACK_PARALLEL=0`.
use super::*;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

/// Fewest records worth spreading over the pool (AUTHORED).
pub const PACK_PARALLEL_FROM: usize = 64;
/// Records per claim (AUTHORED).
const CHUNK: usize = 16;
/// Most participants (caller + pool threads, AUTHORED, as the advance).
const WORKERS: usize = 8;

/// In-run override (timing A/B, `timeline` `D2R_PACK_AB`): 0 = the env choice, 1 = on, 2 = off.
static SET: AtomicU8 = AtomicU8::new(0);
/// Timing A/B only: turn the parallel packaging on or off for the next frames.
pub fn set_on(on: bool) {
    SET.store(if on { 1 } else { 2 }, Ordering::Relaxed);
}
/// Whether many-record instances are packaged on the pool (`D2R_PACK_PARALLEL=0` off; printed once).
pub fn on() -> bool {
    match SET.load(Ordering::Relaxed) {
        1 => return true,
        2 => return false,
        _ => {}
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_PACK_PARALLEL").map_or(true, |v| v.trim() != "0");
        println!(
            "906 pack: particle instances with {PACK_PARALLEL_FROM}+ records package their records on the worker pool {} (D2R_PACK_PARALLEL=0 off)",
            if on { "ON" } else { "OFF" }
        );
        on
    })
}

/// Whether direct-PVM template records with `PACK_PARALLEL_FROM`+ live particles
/// package their live slots in parallel on `workers::steal` (`D2R_PACK_INDEXED_PARALLEL=0` off).
pub fn indexed_parallel_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PACK_INDEXED_PARALLEL").map_or(true, |v| v.trim() != "0"))
}

impl NativeEffect {
    /// The parallel packaging applies to this effect (enough records, no ribbon record).
    pub(super) fn pack_parallel(&self) -> bool {
        self.configs.len() >= PACK_PARALLEL_FROM && self.ribbons.iter().all(Option::is_none) && crate::workers::steal_on() && on()
    }
    /// Whether this direct-PVM effect currently has any non-ribbon template record with enough live
    /// particles to benefit from intra-instance parallel `frames_indexed` (`PACK_PARALLEL_FROM`+).
    pub(super) fn has_large_non_ribbon(&self, inst: &EffectInstance) -> bool {
        if !self.direct_pvm || !indexed_parallel_on() || !on() || !crate::workers::steal_on() {
            return false;
        }
        self.configs.iter().zip(&self.ribbons).any(|(c, mode)| {
            mode.is_none()
                && inst.pools[c.layer].particles.iter().filter(|p| !p.is_dead()).count() >= PACK_PARALLEL_FROM
        })
    }
    /// Intra-instance parallel packaging of one direct-PVM non-ribbon template record `r` over its
    /// live particle `ids` (`CHUNK` per claim, up to `WORKERS` participants). Output order and error order
    /// match the serial loop of `frames_indexed` byte for byte.
    pub(super) fn pack_indexed_non_ribbon_parallel(
        &self,
        inst: &EffectInstance,
        r: usize,
        rec: &ParticleRecord,
        base_c: &crate::map_particles::live_particles::ConversionConfig,
        ids: &[usize],
    ) -> Result<Vec<(usize, usize, ParticleFrame)>> {
        let pool = &inst.pools[base_c.layer];
        let plan = live_particles::convert_fast_on()
            .then(|| self.pack_plans.get(r).and_then(Option::as_ref))
            .flatten()
            .filter(|p| p.layer_ext_count == pool.ext_count);
        let has_atlas_file = rec.files.contains_key("atlas.d12");
        let n = ids.len();
        let chunks = n.div_ceil(CHUNK);
        let chunk_slots: Vec<OnceLock<Result<Vec<(usize, usize, ParticleFrame)>>>> = (0..chunks).map(|_| OnceLock::new()).collect();
        let next = AtomicUsize::new(0);
        let workers = std::thread::available_parallelism().map_or(1, |x| x.get()).saturating_sub(1).clamp(1, WORKERS);
        let k = workers.min(crate::workers::capacity() + 1).min(chunks).max(1);
        let run = crate::workers::steal(k, &|| loop {
            let ch = next.fetch_add(1, Ordering::Relaxed);
            if ch >= chunks {
                break;
            }
            let start = ch * CHUNK;
            let end = (start + CHUNK).min(n);
            let res = (|| -> Result<Vec<(usize, usize, ParticleFrame)>> {
                let mut chunk_out = Vec::with_capacity(end - start);
                if let Some(plan) = plan {
                    let ec = pool.ext_count;
                    for slot_idx in start..end {
                        let pi = ids[slot_idx];
                        let ext = &pool.ext[pi * ec..(pi + 1) * ec];
                        let p = &pool.particles[pi];
                        let Some(fr) = live_particles::pack_particle_frame(
                            base_c,
                            plan,
                            ext,
                            p.source_identity,
                            p.self_id,
                            p.parent_self_id,
                            true,
                        )? else {
                            continue;
                        };
                        need(has_atlas_file == fr.side.contains_key("atlas.d12"), "live atlas sidecar layout")?;
                        chunk_out.push((r, slot_idx, fr));
                    }
                } else {
                    let mut c = base_c.clone();
                    for slot_idx in start..end {
                        let rw = self.rows(inst, base_c.layer, ids[slot_idx]);
                        c.particle = slot_idx;
                        let (sample, side) = convert_rows(&c, &rw)?;
                        if sample[304..308] == [0; 4] {
                            continue;
                        }
                        need(has_atlas_file == side.iter().any(|(n, _)| *n == "atlas.d12"), "live atlas sidecar layout")?;
                        chunk_out.push((r, slot_idx, ParticleFrame { sample: sample[..].try_into().map_err(bad)?, side: side.into_iter().collect() }));
                    }
                }
                Ok(chunk_out)
            })();
            let _ = chunk_slots[ch].set(res);
        });
        if run.panicked {
            return Err(bad("pack: an indexed packaging worker panicked"));
        }
        let mut out = Vec::with_capacity(n);
        for slot in chunk_slots {
            out.extend(slot.into_inner().ok_or_else(|| bad("pack: an indexed chunk was not packaged"))??);
        }
        Ok(out)
    }
    /// One record's frame, the steps of the serial loop of [`NativeEffect::frames`] for a non-ribbon record.
    fn record_frame(&self, inst: &EffectInstance, r: usize, live: &[Vec<usize>]) -> Result<ParticleFrame> {
        let (rec, c) = (&self.effect.records[r], &self.configs[r]);
        let fr = match live[c.layer].get(c.particle) {
            Some(&pi) => self.pack_non_ribbon_slot(inst, r, c, pi, false)?.unwrap(),
            None => {
                if live_particles::convert_fast_on() {
                    live_particles::pack_empty_frame(c)
                } else {
                    let (sample, side) = convert_rows(c, &[])?;
                    ParticleFrame { sample: sample[..].try_into().map_err(bad)?, side: side.into_iter().collect() }
                }
            }
        };
        need(rec.files.contains_key("atlas.d12") == fr.side.contains_key("atlas.d12"), "live atlas sidecar layout")?;
        Ok(fr)
    }
    /// [`NativeEffect::frames`] with the records shared between the caller and the pool (same frames, same order).
    pub(super) fn frames_parallel(&self, inst: &EffectInstance) -> Result<Vec<ParticleFrame>> {
        let n = self.configs.len().min(self.effect.records.len()).min(self.ribbons.len()).min(self.ribbon_uv.len());
        // Live particle indices of each layer in slot order (the serial loop's `live()`).
        let live: Vec<Vec<usize>> = inst.pools.iter().map(|p| p.particles.iter().enumerate().filter(|(_, q)| !q.is_dead()).map(|(i, _)| i).collect()).collect();
        let slots: Vec<OnceLock<Result<ParticleFrame>>> = (0..n).map(|_| OnceLock::new()).collect();
        let next = AtomicUsize::new(0);
        let chunks = n.div_ceil(CHUNK);
        let workers = std::thread::available_parallelism().map_or(1, |x| x.get()).saturating_sub(1).clamp(1, WORKERS);
        let k = workers.min(crate::workers::capacity() + 1).min(chunks).max(1);
        let r = crate::workers::steal(k, &|| loop {
            let ch = next.fetch_add(1, Ordering::Relaxed);
            if ch >= chunks {
                break;
            }
            for i in ch * CHUNK..((ch + 1) * CHUNK).min(n) {
                let _ = slots[i].set(self.record_frame(inst, i, &live));
            }
        });
        if r.panicked {
            return Err(bad("pack: a packaging worker panicked"));
        }
        let mut out = Vec::with_capacity(n);
        for s in slots {
            out.push(s.into_inner().ok_or_else(|| bad("pack: a record was not packaged"))??);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::rain::{extend_catalogue, Rain, Seed, DIRECT_PVM_ENV, INTENSITY_ENV, RAIN_PROGRAM};
    use crate::map_particles::{Catalogue, ParticleFrameStats, ParticleStreamer, M4};
    use std::collections::{BTreeMap, BTreeSet};

    // Keep the two ignored tests independent even when an assertion unwinds.
    struct RainEnv(&'static str, Option<std::ffi::OsString>);
    impl RainEnv {
        fn set(key: &'static str, value: &str) -> Self {
            let saved = Self(key, std::env::var_os(key));
            // SAFETY: these installed-weather tests run with --test-threads=1.
            unsafe { std::env::set_var(key, value) };
            saved
        }
    }
    impl Drop for RainEnv {
        fn drop(&mut self) {
            // SAFETY: same isolated run as in set.
            unsafe {
                match &self.1 {
                    Some(value) => std::env::set_var(self.0, value),
                    None => std::env::remove_var(self.0),
                }
            }
        }
    }

    impl NativeEffect {
        /// The serial loop of `frames` before cut 12 for non-ribbon records (`live().nth(c.particle)` per record).
        fn frames_reference(&self, inst: &EffectInstance) -> Result<Vec<ParticleFrame>> {
            let mut out = Vec::new();
            for (rec, c) in self.effect.records.iter().zip(&self.configs) {
                let pool = &inst.pools[c.layer];
                let live = || pool.particles.iter().enumerate().filter(|(_, p)| !p.is_dead()).map(|(i, _)| i);
                let (sample, side) = match live().nth(c.particle) {
                    Some(pi) => convert_rows(c, &self.rows(inst, c.layer, pi))?,
                    None => convert_rows(c, &[])?,
                };
                need(rec.files.contains_key("atlas.d12") == side.iter().any(|(n, _)| *n == "atlas.d12"), "live atlas sidecar layout")?;
                out.push(ParticleFrame { sample: sample[..].try_into().map_err(bad)?, side: side.into_iter().collect() });
            }
            Ok(out)
        }
    }

    /// bundles cut 12 (with prep's byte-compare idea, HOOK-prep-pack-bytecompare.diff): the parallel
    /// packaging of the weather rain.particles instance equals the former serial packaging record by record
    /// (sample and every sidecar, same record order) at the in-game start intensity 0.004 and at review intensity
    /// 0.5, every 30th of 600 frames. CPU only (installed game files, prepared rain entry).
    #[test]
    #[ignore = "installed game files and the prepared rain entry; CPU only"]
    fn pack_equals_serial_reference() {
        const PREPARED_RECORDS: usize = 601;
        d2r_assets::gamefiles::require();
        let repo = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
        // This path distributes prepared records. Direct rain distributes live slots of
        // each renderer template instead and is covered by the indexed test below.
        let mut cat = Catalogue { effects: BTreeMap::new() };
        let lines = {
            let _prepared = RainEnv::set(DIRECT_PVM_ENV, "0");
            extend_catalogue(&mut cat, &repo)
        };
        let rain = cat.effects.get(RAIN_PROGRAM).unwrap_or_else(|| panic!("prepared rain missing: {lines:?}"));
        assert!(rain.direct_pvm.is_none(), "expected prepared rain records");
        assert_eq!(rain.records.len(), PREPARED_RECORDS, "prepared rain record count");
        let cat = std::sync::Arc::new(cat);
        let (n, fz, ys) = (1.0f32, 5000.0f32, 1.0 / (0.4f32).tan());
        let projection: M4 = [ys * 9. / 16., 0., 0., 0., 0., ys, 0., 0., 0., 0., fz / (fz - n), 1., 0., 0., -n * fz / (fz - n), 0.];
        let view = crate::map_viewer::look_to_original([0.0, 400.0, -300.0], [0.0, -std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2]);
        let mut compared = 0usize;
        for x in ["0.004", "0.5"] {
            let _intensity = RainEnv::set(INTENSITY_ENV, x);
            let mut s = ParticleStreamer::new(cat.clone(), BTreeMap::new()).unwrap();
            s.attach_native(super::super::NativeConfig::new(&repo)).unwrap();
            let mut rain = Rain::new(Seed { lo: 1, hi: 0 });
            let mut st = ParticleFrameStats::default();
            let mut most_live = 0;
            let mut most_enabled = 0;
            for f in 0..600u32 {
                let now = f as f64 / 60.0;
                let _ = rain.frame(&mut s, Some((true, 0)), &view, now);
                s.sync(&BTreeSet::new(), now, &mut st);
                let _ = s.select(now, &view, &projection, &mut st);
                if f % 30 != 29 {
                    continue;
                }
                let serial = rain.playing().expect("the rain plays");
                let nset = s.native.as_ref().unwrap();
                let (sim, eff) = (&nset.sims[&serial], &nset.effects[RAIN_PROGRAM]);
                assert!(eff.pack_parallel(), "rain.particles takes the parallel path");
                let (a, b) = (eff.frames_parallel(&sim.inst).unwrap(), eff.frames_reference(&sim.inst).unwrap());
                assert_eq!(a.len(), PREPARED_RECORDS, "intensity {x} frame {f}: all prepared records");
                assert_eq!(a.len(), b.len(), "intensity {x} frame {f}: record count");
                for (r, (fa, fb)) in a.iter().zip(&b).enumerate() {
                    assert!(fa.sample == fb.sample && fa.side == fb.side, "intensity {x} frame {f} record {r} differs");
                }
                compared += a.len();
                most_enabled = most_enabled.max(a.iter().filter(|frame| frame.sample[304..308] != [0; 4]).count());
                most_live = most_live.max(sim.inst.pools.iter().map(|p| p.particles.iter().filter(|q| !q.is_dead()).count()).sum::<usize>());
            }
            assert!(most_live > 100, "intensity {x}: the rain had live particles ({most_live})");
            assert!(most_enabled >= PACK_PARALLEL_FROM, "intensity {x}: only {most_enabled} enabled rain records");
            eprintln!("pack: intensity {x}: up to {most_live} live particles, {most_enabled} enabled records");
        }
        assert_eq!(compared, 2 * 20 * PREPARED_RECORDS);
        eprintln!("pack: {compared} records compared byte for byte");
    }

    /// Intra-instance parallel `frames_indexed` matches serial `frames_indexed_with(..., false)`
    /// byte for byte (same record indices, same sample bytes, same sidecars, same order) on direct-PVM `rain.particles`.
    #[test]
    #[ignore = "installed game files; CPU only"]
    fn pack_indexed_equals_serial_on_rain() {
        d2r_assets::gamefiles::require();
        let repo = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let (n, fz, ys) = (1.0f32, 5000.0f32, 1.0 / (0.4f32).tan());
        let projection: M4 = [ys * 9. / 16., 0., 0., 0., 0., ys, 0., 0., 0., 0., fz / (fz - n), 1., 0., 0., -n * fz / (fz - n), 0.];
        let view = crate::map_viewer::look_to_original([0.0, 400.0, -300.0], [0.0, -std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2]);
        let _intensity = RainEnv::set(INTENSITY_ENV, "0.5");
        let _direct = RainEnv::set(DIRECT_PVM_ENV, "1");
        let mut cat = Catalogue { effects: BTreeMap::new() };
        let _ = extend_catalogue(&mut cat, &repo);
        let mut s = ParticleStreamer::new(std::sync::Arc::new(cat), BTreeMap::new()).unwrap();
        s.attach_native(super::super::NativeConfig::new(&repo)).unwrap();
        let mut rain = Rain::new(Seed { lo: 1, hi: 0 });
        let mut st = ParticleFrameStats::default();
        let mut compared = 0usize;
        let mut most_live = 0usize;
        for f in 0..240u32 {
            let now = f as f64 / 60.0;
            let _ = rain.frame(&mut s, Some((true, 0)), &view, now);
            s.sync(&BTreeSet::new(), now, &mut st);
            let _ = s.select(now, &view, &projection, &mut st);
            if f < 60 || f % 30 != 29 {
                continue;
            }
            let serial = rain.playing().expect("the rain plays");
            let nset = s.native.as_ref().unwrap();
            let (sim, eff) = (&nset.sims[&serial], &nset.effects[RAIN_PROGRAM]);
            assert!(eff.direct_pvm, "rain.particles uses direct-PVM template records");
            assert!(eff.has_large_non_ribbon(&sim.inst), "rain.particles triggers intra-instance parallel frames_indexed");
            let par = eff.frames_indexed_with(&sim.inst, true).unwrap();
            let ser = eff.frames_indexed_with(&sim.inst, false).unwrap();
            assert_eq!(par.len(), ser.len(), "frame {f}: frame count mismatch");
            for (idx, ((ra, fa), (rb, fb))) in par.iter().zip(&ser).enumerate() {
                assert_eq!(ra, rb, "frame {f} slot {idx}: record index mismatch");
                assert!(fa.sample == fb.sample && fa.side == fb.side, "frame {f} slot {idx}: payload mismatch");
            }
            compared += par.len();
            most_live = most_live.max(par.len());
        }
        assert!(most_live >= PACK_PARALLEL_FROM, "expected >= {PACK_PARALLEL_FROM} live rain frames, got {most_live}");
        eprintln!("pack_indexed: {compared} live direct-PVM frames compared byte for byte (max {most_live}/frame)");
    }
}
