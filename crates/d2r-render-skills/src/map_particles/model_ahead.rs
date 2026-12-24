//! Cast and missile models loaded on workers before their first use.
//!
//! An effect that is bound names its model sets with [`want`] (the hammer body, the Standard bodies), and the model
//! missiles know their models once their rows are registered. The scene starts the loads, a worker reads the model
//! and uploads its textures, and the first use finds it ready. A first use that comes earlier waits for the rest of
//! its own load, so a shot is never missing: at worst it costs what the load on the frame thread did.
use super::castapi::modelmissile as mm;
use super::standard_body::load_set;
use crate::classfx::blessed_hammer::BODY_LOD0;
use crate::host_jobs::{self, Job};
use crate::map_actor::ModelInstances;
use crate::views_ahead::AheadViews;
use d2r_assets::source::ExtractedFolder;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// A model set, its pose variants and its material lines.
pub type Set = (ModelInstances, usize, Vec<String>);
type Load<T> = Result<T, String>;
type Pair = (usize, [f32; 16]);

/// Model sets read at the same time, so that a loading world keeps its processors (AUTHORED).
const AT_ONCE: usize = 2;

static WANTED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
static WANTED_LEN: AtomicUsize = AtomicUsize::new(0);

/// A bound effect draws the model set `set`: every scene of this process loads it ahead.
pub fn want(set: &'static str) {
    let mut w = WANTED.lock().unwrap_or_else(|e| e.into_inner());
    if !w.contains(&set) {
        w.push(set);
        WANTED_LEN.store(w.len(), Ordering::Release);
    }
}

pub(super) fn wanted(is: impl Fn(&str) -> bool) -> bool {
    WANTED.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|s| is(s))
}

/// Reads one model set from the installed files.
pub fn load(root: &Path, set: &str) -> Load<Set> {
    let mut src = ExtractedFolder::new(root.join(".local/extracted")).map_err(|e| e.to_string())?;
    if set != BODY_LOD0 {
        return load_set(&mut src, set);
    }
    let mut models = ModelInstances::load(&mut src, &[set]).map_err(|e| e.to_string())?;
    models.apply_material_blocks(&mut src).map_err(|e| e.to_string())?;
    Ok((models, 1, Vec::new()))
}

fn load_missiles(root: &Path, paths: &[String]) -> Load<ModelInstances> {
    let mut src = ExtractedFolder::new(root.join(".local/extracted")).map_err(|e| e.to_string())?;
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    ModelInstances::load(&mut src, &refs).map_err(|e| e.to_string())
}

/// Runs `load` on a worker of this world and uploads the textures of its result there.
fn spawn<T: Send + 'static>(
    name: String, views: &Arc<AheadViews>, load: impl FnOnce() -> Load<T> + Send + 'static, models: fn(&T) -> &ModelInstances,
) -> std::io::Result<Job<Load<T>>> {
    let views = Arc::downgrade(views);
    host_jobs::Builder::new().name("model ahead".into()).spawn(move || {
        if host_jobs::closing() || d2r_assets::stop::requested() {
            return Err("its world closed".into());
        }
        let _span = d2r_assets::hitch::span(format!("model ahead {name}"));
        let loaded = load()?;
        if let Some(views) = views.upgrade() {
            for (label, payload) in models(&loaded).texture_sets() {
                views.upload_here(&label, &payload);
            }
        }
        Ok(loaded)
    })
}

fn finish<T>(job: Job<Load<T>>) -> Load<T> {
    job.join().unwrap_or_else(|_| Err("the load panicked".into()))
}

/// The model sets of the bound effects, for one scene.
#[derive(Default)]
pub struct SetsAhead(Queue<Set>);

struct Queue<T> {
    seen: usize,
    waiting: VecDeque<&'static str>,
    jobs: Vec<(&'static str, Job<Load<T>>)>,
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self { seen: 0, waiting: VecDeque::new(), jobs: Vec::new() }
    }
}

impl<T> Queue<T> {
    fn start(&mut self, mut spawn: impl FnMut(&'static str) -> std::io::Result<Job<Load<T>>>) {
        while !self.waiting.is_empty() && self.jobs.iter().filter(|(_, j)| !j.is_finished()).count() < AT_ONCE {
            let Some(set) = self.waiting.pop_front() else { return };
            match spawn(set) {
                Ok(job) => self.jobs.push((set, job)),
                Err(e) => println!("906 model ahead {set}: no worker ({e}); loads at its first use"),
            }
        }
    }

    fn take(&mut self, set: &str) -> Option<Load<T>> {
        self.waiting.retain(|s| *s != set);
        let at = self.jobs.iter().position(|(s, _)| *s == set)?;
        Some(finish(self.jobs.swap_remove(at).1))
    }
}

impl SetsAhead {
    /// Every frame: starts the loads that effects bound since the last call asked for.
    pub fn poll(&mut self, root: &Path, views: &Arc<AheadViews>) {
        let q = &mut self.0;
        if WANTED_LEN.load(Ordering::Acquire) > q.seen {
            let w = WANTED.lock().unwrap_or_else(|e| e.into_inner());
            q.waiting.extend(&w[q.seen..]);
            q.seen = w.len();
        }
        q.start(|set| {
            let root = root.to_path_buf();
            spawn(set.into(), views, move || load(&root, set), |s: &Set| &s.0)
        });
    }

    /// The first use of `set`: its result, waiting for a load that is still running. `None`: not started.
    pub fn take(&mut self, set: &str) -> Option<Load<Set>> {
        self.0.take(set)
    }
}

/// The model missiles: shared models, loaded again when registered rows bring new ones, and one instance per flight.
#[derive(Default)]
pub struct MissileModels {
    pub models: Option<ModelInstances>,
    /// This frame's staging list.
    pub worlds: Vec<Pair>,
    paths: Vec<String>,
    loaded: Option<u64>,
    job: Option<(u64, Vec<String>, Job<Load<ModelInstances>>)>,
}

impl MissileModels {
    /// Every frame, before staging: starts or adopts the load, and lists the flights `live`.
    pub fn update(&mut self, root: &Path, views: &Arc<AheadViews>, live: &[(String, [f32; 16])]) {
        if mm::modelmissile_on() {
            self.sync(root, views, live);
        }
        self.worlds.clear();
        if let Some(m) = &self.models {
            self.worlds.extend(live.iter().filter_map(|(p, w)| m.index(p).map(|i| (i, *w))));
        }
    }

    fn sync(&mut self, root: &Path, views: &Arc<AheadViews>, live: &[(String, [f32; 16])]) {
        loop {
            let missing = live.iter().any(|(p, _)| !self.paths.contains(p));
            if let Some((_, _, job)) = &self.job {
                if !missing && !job.is_finished() {
                    return;
                }
                let Some((rows, paths, job)) = self.job.take() else { return };
                self.adopt(rows, paths, finish(job));
                continue;
            }
            let rows = mm::rows_generation();
            if self.loaded == Some(rows) {
                return;
            }
            let paths = mm::model_paths();
            if paths == self.paths {
                self.loaded = Some(rows);
                return;
            }
            let (at, list) = (root.to_path_buf(), paths.clone());
            match spawn("missiles".into(), views, move || load_missiles(&at, &list), |m| m) {
                Ok(job) => self.job = Some((rows, paths, job)),
                Err(_) if missing => {
                    let loaded = load_missiles(root, &paths);
                    self.adopt(rows, paths, loaded);
                }
                Err(_) => return,
            }
        }
    }

    fn adopt(&mut self, rows: u64, paths: Vec<String>, loaded: Load<ModelInstances>) {
        self.loaded = Some(rows);
        match loaded {
            Ok(m) => {
                println!("906 monfx model missiles: {} shared models {paths:?}", paths.len());
                (self.models, self.paths) = (Some(m), paths);
            }
            Err(e) => println!("906 monfx model missiles WITHHELD ({e})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(value: u8) -> std::io::Result<Job<Load<u8>>> {
        host_jobs::spawn_unowned("model ahead test", move || Ok(value))
    }

    #[test]
    fn a_first_use_waits_for_its_own_load_and_takes_it_once() {
        let mut q = Queue::<u8>::default();
        let (go, gate) = std::sync::mpsc::channel::<()>();
        q.waiting.push_back("a");
        let mut gate = Some(gate);
        q.start(|_| {
            let gate = gate.take().unwrap();
            host_jobs::spawn_unowned("model ahead test", move || gate.recv().map(|_| 7).map_err(|e| e.to_string()))
        });
        assert!(!q.jobs[0].1.is_finished());
        go.send(()).unwrap();
        assert_eq!(q.take("a"), Some(Ok(7)));
        assert_eq!(q.take("a"), None);
    }

    #[test]
    fn at_most_two_loads_run_and_a_waiting_set_is_left_to_its_first_use() {
        let mut q = Queue::<u8>::default();
        q.waiting.extend(["a", "b", "c", "d"]);
        let mut gates = Vec::new();
        q.start(|_| {
            let (go, gate) = std::sync::mpsc::channel::<()>();
            gates.push(go);
            host_jobs::spawn_unowned("model ahead test", move || gate.recv().map(|_| 1).map_err(|e| e.to_string()))
        });
        assert_eq!((q.jobs.len(), q.waiting.len()), (AT_ONCE, 2));
        assert_eq!(q.take("c"), None, "not started: the caller loads it");
        for go in &gates {
            go.send(()).unwrap();
        }
        assert_eq!((q.take("a"), q.take("b")), (Some(Ok(1)), Some(Ok(1))));
        let mut started = Vec::new();
        q.start(|set| { started.push(set); job(2) });
        assert_eq!(started, ["d"], "the set in use is not read twice");
    }

    #[test]
    fn a_failed_load_reports_its_reason_once() {
        let mut q = Queue::<u8>::default();
        q.waiting.push_back("a");
        q.start(|_| host_jobs::spawn_unowned("model ahead test", || Err("no file".to_string())));
        assert_eq!(q.take("a"), Some(Err("no file".into())));
        assert_eq!(q.take("a"), None);
    }

    #[test]
    fn installed_hammer_loads_ahead_with_its_material() {
        let game = d2r_assets::gamefiles::require();
        let root = game.mirror().parent().and_then(Path::parent).unwrap();
        let (models, variants, _) = load(root, BODY_LOD0).unwrap();
        assert_eq!((models.index(BODY_LOD0), variants), (Some(0), 1));
    }
}
