//! Effects first used after the start, built beside the start's own streams.
//!
//! Two lanes: the effects a cast waits for, and one at a time those prepared ahead, so a cast never waits for the
//! latter. A lane has no part in the loading screen's gate or in the start's prefetched translations, and numbers
//! its pairs for itself: they get their place in the GPU's list when they arrive ([`MapParticlesGpu::poll_first_use`]).
use super::super::cast::late_bind;
use super::*;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct Lanes([Option<Lane>; 2]);

struct Lane {
    job: crate::host_jobs::Job<std::result::Result<SharedResources, String>>,
    stream: stream::Stream,
    /// The lane's own pair numbers start here; `at` is where each went in the GPU's list.
    base: usize,
    at: BTreeMap<usize, usize>,
    new: Arc<OnceLock<NewPairs>>,
}

type Bindings = BTreeMap<usize, ([Vec<BindingManifestEntry>; 2], bool)>;

struct Build {
    device: wgpu::Device,
    queue: wgpu::Queue,
    repo: PathBuf,
    compare: wgpu::CompareFunction,
    shared: SharedResources,
    known: Known,
    bindings: Bindings,
    base: usize,
    new: Arc<OnceLock<NewPairs>>,
    urgent: bool,
}

impl Build {
    fn run(self, effects: &BTreeMap<String, Arc<ParticleEffect>>, tx: &mpsc::Sender<stream::Chunk>, cancel: &Arc<AtomicBool>) -> Result<SharedResources> {
        let Self { device, queue, repo, compare, mut shared, known, mut bindings, base, new, urgent } = self;
        if !urgent {
            super::super::castbg::background_thread();
        }
        let t = std::time::Instant::now();
        let keep = super::super::castspawn::keep_device_on();
        let before: BTreeSet<String> = shared.images.keys().cloned().collect();
        let _share = imageshare::StartShareGuard::enter(keep);
        let _ = new.set(new_pairs(effects, base, &known)?);
        let (mut ready, mut later, of_record) = late_pairs_from(effects, &repo, base, |_, rec| first_use_profile(rec), &known, BTreeMap::new())?;
        let first = late_first_use(&repo, effects, &of_record, base, later.len()).into_iter().map(|i| base + i).collect();
        let mut pool = (pipes::pipeline_threads() > 0 && !later.is_empty())
            .then(|| pipes::Pool::start(&device, compare, first, std::mem::take(&mut ready), std::mem::take(&mut later), true, pipes::pipeline_threads(), cancel.clone()));
        let mut laps = GpuTimings::default();
        let mut spare = BTreeMap::new();
        let mut ahead = stream::read_ahead(&device, &effects.values().collect::<Vec<_>>(), &shared, &mut laps, cancel);
        for (key, effect) in effects {
            if d2r_assets::stop::requested() || cancel.load(Ordering::Acquire) {
                break;
            }
            let jobs: Vec<(usize, usize)> = (0..effect.records.len()).map(|r| (r, of_record[&(key.clone(), r)])).collect();
            let (r, _) = stream::build_effect(&device, &queue, compare, key, effect, &jobs, &mut bindings, pool.as_mut(), &mut ready, &mut later, &mut spare, &mut shared, &mut ahead, &mut laps, cancel);
            if tx.send((key.clone(), r)).is_err() {
                break; // the particles GPU closed
            }
        }
        if keep && !cancel.load(Ordering::Acquire) {
            imageshare::keep_more(&device, shared.images.iter().filter(|(k, _)| !before.contains(*k)).map(|(_, i)| i.clone()).collect());
        }
        println!("906 cast first use: {} effects built {} in {:.0} ms ({})", effects.len(), if urgent { "for a cast" } else { "ahead" }, t.elapsed().as_secs_f64() * 1e3, effects.keys().cloned().collect::<Vec<_>>().join(", "));
        Ok(shared)
    }
}

impl MapParticlesGpu {
    /// Starts the builds that wait for a lane; `true` when one started. Until the start has numbered its pairs they
    /// wait, or its prefetched translations would not fit.
    pub fn start_first_use(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, projection: &M4) -> bool {
        if !late_bind::has_lazy_gpu() || super::super::castbg::unnumbered() {
            return false;
        }
        let mut started = false;
        for (lane, urgent) in [(0, true), (1, false)] {
            if self.first_use.0[lane].is_some() {
                continue;
            }
            let mut effects = late_bind::take_gpu(urgent);
            effects.retain(|k, e| {
                let new = !(0..e.records.len()).any(|r| self.records.contains(k, r));
                if !new {
                    late_bind::settled(k);
                }
                new
            });
            if effects.is_empty() {
                continue;
            }
            let keys: BTreeSet<String> = effects.keys().cloned().collect();
            let liquid = (super::super::liquid::ahead_on() && super::super::liquid::on()).then(|| liquid_ahead::late_batch(&effects, None, true)).flatten();
            match self.start_lane(device, queue, repo, effects, projection, urgent) {
                Ok(l) => {
                    self.first_use.0[lane] = Some(l);
                    liquid.into_iter().for_each(|batch| self.liquid.ahead(batch));
                    started = true;
                }
                Err(e) => {
                    println!("906 cast first use: the build of {} effects did not start ({e})", keys.len());
                    keys.iter().for_each(|k| late_bind::gpu_failed(k));
                }
            }
        }
        started
    }

    fn start_lane(&self, device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, effects: BTreeMap<String, Arc<ParticleEffect>>, projection: &M4, urgent: bool) -> Result<Lane> {
        let compare = crate::map_terrain::depth_convention(projection)?.compare();
        let known: Known = self.known.iter().filter(|(_, v)| self.pairs.get(v.0).is_some_and(|p| p.is_some())).map(|(k, v)| (k.clone(), *v)).collect();
        let bindings: Bindings = known.values().filter_map(|v| self.pairs[v.0].as_ref().map(|g| (v.0, (g.bindings.clone(), g.lit)))).collect();
        let (base, new) = (self.pairs.len(), Arc::new(OnceLock::new()));
        let build = Build { device: device.clone(), queue: queue.clone(), repo: repo.to_path_buf(), compare, shared: self.shared.clone(), known, bindings, base, new: new.clone(), urgent };
        let (stream, tx, cancel) = stream::Stream::open(effects.keys().cloned().collect());
        let job = crate::host_jobs::Builder::new()
            .name(if urgent { "particles-first-use" } else { "particles-ahead" }.into())
            .spawn(move || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build.run(&effects, &tx, &cancel).map_err(|e| e.to_string())))
                    .unwrap_or_else(|_| Err("the builder panicked".into()))
            })
            .map_err(|e| bad(format!("first use builder thread: {e}")))?;
        Ok(Lane { job, stream, base, at: BTreeMap::new(), new })
    }

    /// Takes the effects that arrived; never waits.
    pub(super) fn poll_first_use(&mut self) {
        for lane in 0..self.first_use.0.len() {
            let Some(mut l) = self.first_use.0[lane].take() else { continue };
            let ended = l.job.is_finished(); // before the last chunks are taken
            for (key, r) in l.stream.take() {
                let Ok((mut built, mut records)) = r else { continue };
                let first = self.pair_end();
                let numbers: Vec<usize> = built.iter().map(|(i, _)| *i).collect();
                let used: Vec<usize> = records.iter().map(|(_, rg)| rg.pair).collect();
                let Some((new, places)) = place(&numbers, &used, l.base, first, &l.at, |i| self.pairs.get(i).is_some_and(|p| p.is_some())) else {
                    println!("906 particles: cast effect {key} WITHHELD (a shader pair it shares with a withheld effect is missing)");
                    late_bind::gpu_failed(&key);
                    continue;
                };
                built.iter_mut().for_each(|(i, _)| *i = new[i]);
                records.iter_mut().zip(places).for_each(|((_, rg), i)| rg.pair = i);
                if absorb_chunks(&mut self.pairs, &mut self.records, self.lit.is_some(), self.soft.is_some(), vec![(key.clone(), Ok((built, records)))]) {
                    l.at.extend(new);
                } else {
                    late_bind::gpu_failed(&key);
                }
            }
            if !ended {
                self.first_use.0[lane] = Some(l);
                continue;
            }
            for (k, mut v) in l.new.get().cloned().into_iter().flatten() {
                if let Some(&i) = l.at.get(&v.0).filter(|i| self.pairs.get(**i).is_some_and(|p| p.is_some())) {
                    v.0 = i;
                    self.known.entry(k).or_insert(v);
                }
            }
            let out = l.job.join().unwrap_or_else(|_| Err("the builder's thread failed".into()));
            l.stream.settle_rest(out.is_err());
            match out {
                Ok(shared) => self.absorb(shared),
                Err(e) => println!("906 cast first use: the build failed ({e}); its effects are withheld until a later cast"),
            }
        }
    }

    /// The first pair number no running late build has taken.
    fn pair_end(&self) -> usize {
        let late = self.late.as_ref().map(|l| l.end).into_iter().chain(self.deferred.as_ref().filter(|d| d.stream.is_some()).map(|d| d.end));
        late.fold(self.pairs.len(), usize::max)
    }
}

/// Where an arrived effect's new pairs go, counted from `first`, and the place of each record's pair. `None`: a pair
/// is neither among them nor `present`, as its own effect was withheld.
fn place(built: &[usize], records: &[usize], base: usize, first: usize, at: &BTreeMap<usize, usize>, present: impl Fn(usize) -> bool) -> Option<(BTreeMap<usize, usize>, Vec<usize>)> {
    let new: BTreeMap<usize, usize> = built.iter().enumerate().map(|(n, i)| (*i, first + n)).collect();
    let of = |p: &usize| new.get(p).copied().or_else(|| if *p < base { Some(*p) } else { at.get(p).copied() }.filter(|i| present(*i)));
    let places = records.iter().map(of).collect::<Option<Vec<_>>>()?;
    Some((new, places))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_effect_whose_shared_pair_never_arrived_is_refused() {
        let (base, none) = (4, BTreeMap::new());
        let start = |i: usize| i < base;
        // The effect that brought pair 4 was withheld: a second one with its own pair 5 cannot be placed.
        assert_eq!(place(&[5], &[1, 4, 5], base, 6, &none, start), None);
        assert_eq!(place(&[5], &[1, 5], base, 6, &none, start), Some((BTreeMap::from([(5, 6)]), vec![1, 6])));
        // Pair 4 arrived at 6.
        let at = BTreeMap::from([(4, 6)]);
        assert_eq!(place(&[5], &[4, 5], base, 7, &at, |i| i < base || i == 6), Some((BTreeMap::from([(5, 7)]), vec![6, 7])));
        assert_eq!(place(&[], &[4], base, 7, &at, start), None);
    }
}
