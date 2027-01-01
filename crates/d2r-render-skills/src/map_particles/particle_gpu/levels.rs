use super::*;
use std::collections::HashMap;
use std::sync::Weak;

pub(super) type Worked = std::result::Result<(Vec<u8>, usize), String>;

struct Entry {
    of: Weak<ParticleEffect>,
    levels: Arc<[u8]>,
}

pub(super) struct Levels {
    by_key: HashMap<String, Entry>,
    seen: Weak<Catalogue>,
    pub(super) unmapped: usize,
    pub(super) worked: usize,
}

impl Levels {
    pub(super) fn new() -> Self {
        Self { by_key: HashMap::new(), seen: Weak::new(), unmapped: 0, worked: 0 }
    }

    pub(super) fn follow(&mut self, catalogue: &Arc<Catalogue>, work: &(dyn Fn(&ParticleEffect) -> Worked + Sync)) -> usize {
        if std::ptr::eq(self.seen.as_ptr(), Arc::as_ptr(catalogue)) {
            return 0;
        }
        let n = self.add(&catalogue.effects, work);
        self.seen = Arc::downgrade(catalogue);
        n
    }

    pub(super) fn add(&mut self, effects: &BTreeMap<String, Arc<ParticleEffect>>, work: &(dyn Fn(&ParticleEffect) -> Worked + Sync)) -> usize {
        let is = |entry: &Entry, e: &Arc<ParticleEffect>| std::ptr::eq(entry.of.as_ptr(), Arc::as_ptr(e));
        let new: Vec<(&String, &Arc<ParticleEffect>)> = effects.iter().filter(|(k, e)| !self.by_key.get(*k).is_some_and(|x| is(x, e))).collect();
        if new.is_empty() {
            return 0;
        }
        // Share levels across catalogue keys pointing to the same effect allocation.
        let mut known: HashMap<*const ParticleEffect, Arc<[u8]>> = self.by_key.values().filter(|x| x.of.strong_count() > 0).map(|x| (x.of.as_ptr(), x.levels.clone())).collect();
        let mut todo: Vec<&Arc<ParticleEffect>> = Vec::new();
        for (_, e) in &new {
            if !known.contains_key(&Arc::as_ptr(e)) && !todo.iter().any(|t| Arc::ptr_eq(t, e)) {
                todo.push(e);
            }
        }
        let results: Vec<std::sync::OnceLock<Worked>> = (0..todo.len()).map(|_| Default::default()).collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let run = || loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(e) = todo.get(i) else { break };
            let _ = results[i].set(work(e));
        };
        if todo.len() < 2 {
            run();
        } else {
            std::thread::scope(|s| {
                for _ in 0..todo.len().min(8) {
                    s.spawn(run);
                }
            });
        }
        for (e, r) in todo.iter().zip(results) {
            let (levels, unmapped) = match r.into_inner().expect("every effect was worked out") {
                Ok(x) => x,
                Err(err) => {
                    println!("transp {}: draw resolution unavailable, records stay full ({err})", e.key);
                    (vec![0; e.records.len()], e.records.len())
                }
            };
            self.unmapped += unmapped;
            known.insert(Arc::as_ptr(e), levels.into());
        }
        self.worked += todo.len();
        for (k, e) in new {
            self.by_key.insert(k.clone(), Entry { of: Arc::downgrade(e), levels: known[&Arc::as_ptr(e)].clone() });
        }
        todo.len()
    }

    pub(super) fn level(&self, key: &str, record: usize) -> u8 {
        self.by_key.get(key).and_then(|x| x.levels.get(record)).copied().unwrap_or(0)
    }

    pub(super) fn count(&self, level: u8) -> usize {
        self.by_key.values().flat_map(|x| x.levels.iter()).filter(|l| **l == level).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn effect(own_name: &str) -> Arc<ParticleEffect> {
        Arc::new(ParticleEffect {
            key: own_name.into(),
            bundle: std::path::PathBuf::new(),
            duration: 1.0,
            bounds: [0.; 6],
            records: vec![],
            geometry: vec![],
            textures: vec![],
            atlas_tiles: vec![],
            direct_pvm: None,
        })
    }

    fn catalogue(of: &[(&str, &Arc<ParticleEffect>)]) -> Arc<Catalogue> {
        Arc::new(Catalogue { effects: of.iter().map(|(k, e)| (k.to_string(), (*e).clone())).collect() })
    }

    fn by_name<'a>(calls: &'a AtomicUsize, levels: &'a [(&'a str, &'a [u8])]) -> impl Fn(&ParticleEffect) -> Worked + Sync + 'a {
        move |e| {
            calls.fetch_add(1, Ordering::Relaxed);
            levels.iter().find(|(n, _)| *n == e.key).map(|(_, l)| (l.to_vec(), 0)).ok_or_else(|| "no such program".to_string())
        }
    }

    const PLACED: &str = "data/hd/vfx/particles/objects/braziers/brazier/vfx_brazier.particles";
    const AS_WRITTEN: &str = "data/hd/vfx/particles/objects/braziers/brazier/VFX_Brazier.particles";

    #[test]
    fn levels_are_found_by_the_catalogue_key_draws_use() {
        let calls = AtomicUsize::new(0);
        let work = by_name(&calls, &[(AS_WRITTEN, &[1, 2, 0])]);
        let e = effect(AS_WRITTEN);
        let cat = catalogue(&[(PLACED, &e)]);
        let mut t = Levels::new();
        assert_eq!(t.follow(&cat, &work), 1);
        assert_eq!([t.level(PLACED, 0), t.level(PLACED, 1), t.level(PLACED, 2)], [1, 2, 0]);
        assert_eq!(t.level(PLACED, 3), 0);
        assert_eq!(t.level("data/hd/vfx/particles/unknown.particles", 0), 0);
        for _ in 0..100 {
            assert_eq!(t.follow(&cat, &work), 0);
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn another_catalogue_works_out_only_new_effects() {
        let calls = AtomicUsize::new(0);
        let work = by_name(&calls, &[("a", &[1]), ("b", &[2]), ("c", &[1, 1])]);
        let (a, b, c) = (effect("a"), effect("b"), effect("c"));
        let mut t = Levels::new();
        assert_eq!(t.add(&catalogue(&[("a", &a), ("b", &b)]).effects, &work), 2);
        let first = catalogue(&[("a", &a), ("b", &b)]);
        assert_eq!(t.follow(&first, &work), 0);
        let second = catalogue(&[("a", &a), ("b", &b), ("c", &c)]);
        assert_eq!(t.follow(&second, &work), 1);
        assert_eq!((t.level("a", 0), t.level("b", 0), t.level("c", 1)), (1, 2, 1));
        assert_eq!((calls.load(Ordering::Relaxed), t.worked), (3, 3));
        assert_eq!((t.count(0), t.count(1), t.count(2)), (0, 3, 1));
    }

    #[test]
    fn levels_belong_to_the_effect_under_the_key() {
        let calls = AtomicUsize::new(0);
        let shared = effect("Shared");
        let mut t = Levels::new();
        assert_eq!(t.follow(&catalogue(&[("shared", &shared), ("other/shared", &shared)]), &by_name(&calls, &[("Shared", &[2, 1])])), 1);
        assert_eq!((t.level("shared", 0), t.level("other/shared", 1)), (2, 1));
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        let (whole, cut) = (effect("same name"), effect("same name"));
        let n = AtomicUsize::new(0);
        let work = move |e: &ParticleEffect| -> Worked {
            assert_eq!(e.key, "same name");
            Ok((if n.fetch_add(1, Ordering::Relaxed) == 0 { vec![2, 1, 0] } else { vec![1, 0] }, 0))
        };
        let mut t = Levels::new();
        assert_eq!(t.add(&catalogue(&[("1 whole", &whole)]).effects, &work), 1);
        assert_eq!(t.add(&catalogue(&[("1 whole", &whole), ("2 cut", &cut)]).effects, &work), 1);
        assert_eq!([t.level("1 whole", 0), t.level("1 whole", 1), t.level("2 cut", 0), t.level("2 cut", 1)], [2, 1, 1, 0]);

        let calls = AtomicUsize::new(0);
        let (old, new) = (effect("old"), effect("new"));
        let work = by_name(&calls, &[("old", &[1]), ("new", &[2])]);
        let mut t = Levels::new();
        t.follow(&catalogue(&[("k", &old)]), &work);
        assert_eq!(t.level("k", 0), 1);
        assert_eq!(t.follow(&catalogue(&[("k", &new)]), &work), 1);
        assert_eq!(t.level("k", 0), 2);
    }

    #[test]
    fn failed_effect_stays_full_and_is_asked_once() {
        let calls = AtomicUsize::new(0);
        let work = by_name(&calls, &[("good", &[1])]);
        let (good, bad) = (effect("good"), effect("bad"));
        let cat = catalogue(&[("bad", &bad), ("good", &good)]);
        let mut t = Levels::new();
        assert_eq!(t.follow(&cat, &work), 2);
        assert_eq!((t.level("bad", 0), t.level("good", 0)), (0, 1));
        assert_eq!(t.follow(&catalogue(&[("bad", &bad), ("good", &good)]), &work), 0);
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }
}
