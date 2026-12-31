//! The first use of a deferred effect program: bound on a worker while its casts hold a placeholder instance.
use super::*;
use std::collections::VecDeque;
use std::sync::Condvar;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// Longest wait of a standing effect for its first drawable frame (AUTHORED); a moving one keeps to its path.
const HOLD_S: f64 = 1.0;
/// GPU builds of an effect in one world before it counts as refused (a lost shader translator, for example).
const GPU_TRIES: u8 = 3;

type Bind = std::result::Result<Arc<NativeEffect>, String>;
type Make = Box<dyn FnOnce(&NativeEffect) -> Result<EffectInstance> + Send + Sync>;
type Then = Box<dyn FnOnce(&mut CastFx) -> Result<()> + Send + Sync>;

/// One program on its way from the worker.
pub(super) struct Ticket {
    program: String,
    out: Mutex<Option<Bind>>,
    done: Condvar,
}

impl Ticket {
    fn get(&self) -> Option<Bind> {
        self.out.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
    fn set(&self, r: Bind) {
        self.out.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert(r);
        self.done.notify_all();
    }
    pub(super) fn wait(&self) -> Bind {
        let mut g = self.out.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(r) = g.as_ref() {
                return r.clone();
            }
            g = self.done.wait(g).unwrap_or_else(|p| p.into_inner());
        }
    }
}

/// A program for a new effect: bound, or on its way.
pub(super) enum Bound {
    Ready(Arc<NativeEffect>),
    Late(Arc<Ticket>),
}

/// What a cast instance still needs to run once its program is bound.
pub(super) struct Late {
    ticket: Arc<Ticket>,
    make: Make,
    then: Vec<Then>,
}

struct Job {
    lazy: Arc<LazyDirect>,
    ticket: Arc<Ticket>,
    /// A cast waits for it.
    urgent: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// Requested, not drawable yet.
    Coming,
    Drawable,
    Failed,
}

struct Entry {
    stage: Stage,
    /// A cast waits for it.
    urgent: bool,
    /// Failed GPU builds in this world.
    tries: u8,
}

/// Everything a world has on its way to a first use. [`retire`] replaces it whole when the world, or its device, goes.
struct FirstUse {
    /// Counts the worlds of this process: work of an earlier one is dropped where it arrives.
    world: u64,
    /// The cast state of this world is installed (until then [`STATE`] may be the last world's).
    installed: bool,
    jobs: VecDeque<Job>,
    /// Queued or being bound.
    open: Vec<(Arc<LazyDirect>, Arc<Ticket>)>,
    running: bool,
    entries: BTreeMap<String, Entry>,
    /// Plans whose programs were all requested ([`prefetch`]).
    prefetched: BTreeSet<u32>,
    /// The hero class prepared as a whole.
    class: Option<u8>,
    /// Bound effects for the streamer's catalogue, then those for the GPU.
    catalogue: Vec<(String, Arc<ParticleEffect>)>,
    gpu: BTreeMap<String, Arc<ParticleEffect>>,
}

impl FirstUse {
    const fn new(world: u64) -> Self {
        Self {
            world, installed: false, jobs: VecDeque::new(), open: Vec::new(), running: false, entries: BTreeMap::new(),
            prefetched: BTreeSet::new(), class: None, catalogue: Vec::new(), gpu: BTreeMap::new(),
        }
    }

    fn expect(&mut self, program: &str, urgent: bool) {
        let e = self.entries.entry(program.to_owned()).or_insert(Entry { stage: Stage::Drawable, urgent: false, tries: 0 });
        e.urgent = urgent || (e.urgent && e.stage == Stage::Coming);
        e.stage = Stage::Coming;
        self.count();
    }

    fn count(&self) {
        UNDRAWABLE.store(self.entries.values().filter(|e| e.stage != Stage::Drawable).count(), Ordering::Release);
    }

    fn coming(&self, program: &str) -> bool {
        self.entries.get(program).is_some_and(|e| e.stage == Stage::Coming)
    }

    fn forget(&mut self, program: &str) {
        self.entries.remove(program);
        self.count();
    }

    fn submit(&mut self, program: String, effect: Arc<ParticleEffect>, urgent: bool) {
        self.expect(&program, urgent);
        if !self.catalogue.iter().any(|(k, _)| *k == program) {
            self.catalogue.push((program, effect));
        }
    }

    fn push(&mut self, job: Job) {
        let at = if job.urgent { self.jobs.iter().take_while(|j| j.urgent).count() } else { self.jobs.len() };
        self.jobs.insert(at, job);
    }

    /// Nothing queued is bound any longer; the tickets to answer without the lock.
    fn give_up(&mut self) -> Vec<Arc<Ticket>> {
        self.running = false;
        self.jobs.clear();
        let open: Vec<_> = std::mem::take(&mut self.open).into_iter().map(|(_, t)| t).collect();
        for t in &open {
            self.entries.remove(&t.program);
        }
        self.count();
        open
    }
}

static OWNER: Mutex<FirstUse> = Mutex::new(FirstUse::new(1));
/// Programs of [`OWNER`] that cannot be drawn, for the checks on every step.
static UNDRAWABLE: AtomicUsize = AtomicUsize::new(0);
/// Counts the installed cast states and the retired worlds ([`prewarm_epoch`]).
static EPOCH: AtomicU64 = AtomicU64::new(0);

fn owner() -> std::sync::MutexGuard<'static, FirstUse> {
    OWNER.lock().unwrap_or_else(|p| p.into_inner())
}

fn refuse(tickets: Vec<Arc<Ticket>>, why: &str) {
    for t in tickets {
        t.set(Err(why.into()));
    }
}

/// The world closed (an act change, character select, a new device, the end): nothing of it reaches the next one.
pub(crate) fn retire() {
    let mut old = {
        let mut g = owner();
        let next = FirstUse::new(g.world + 1);
        let old = std::mem::replace(&mut *g, next);
        g.count();
        old
    };
    EPOCH.fetch_add(1, Ordering::AcqRel);
    refuse(old.give_up(), "its world closed");
}

/// The cast state of this world is installed.
pub(super) fn installed() {
    owner().installed = true;
    EPOCH.fetch_add(1, Ordering::AcqRel);
}

/// The current world, for work that ends on a thread of its own ([`enqueue_lazy_effect_of`]).
pub fn world() -> u64 {
    owner().world
}

/// Changes when [`prewarm_skills`] has something new to work with.
pub fn prewarm_epoch() -> u64 {
    EPOCH.load(Ordering::Acquire)
}

/// `program` is drawable now.
pub(crate) fn settled(program: &str) {
    let mut g = owner();
    if let Some(e) = g.entries.get_mut(program) {
        e.stage = Stage::Drawable;
        g.count();
    }
}

/// The build of `program` ended with its GPU: a later cast sends it again.
pub(crate) fn dropped(program: &str) {
    let mut g = owner();
    if g.coming(program) {
        g.forget(program);
    }
}

/// Programs requested and not drawable yet.
pub fn first_use_waiting() -> usize {
    owner().entries.values().filter(|e| e.stage == Stage::Coming).count()
}

fn coming(program: &str) -> bool {
    UNDRAWABLE.load(Ordering::Acquire) != 0 && owner().coming(program)
}

/// Not on the GPU: still coming, or its build failed.
pub(super) fn undrawable(program: &str) -> bool {
    UNDRAWABLE.load(Ordering::Acquire) != 0 && owner().entries.get(program).is_some_and(|e| e.stage != Stage::Drawable)
}

/// The GPU build of `program` failed; its next cast may try again, [`GPU_TRIES`] times in a world.
pub(crate) fn gpu_failed(program: &str) {
    let mut g = owner();
    let e = g.entries.entry(program.to_owned()).or_insert(Entry { stage: Stage::Failed, urgent: false, tries: 0 });
    e.stage = Stage::Failed;
    e.tries = e.tries.saturating_add(1);
    g.count();
}

/// A cast uses the bound `effect`: its GPU build goes first, or starts when this world has none.
pub(super) fn used(lazy: Option<&Arc<LazyDirect>>, program: &str, effect: &NativeEffect) {
    let mut g = owner();
    let submit = match g.entries.get_mut(program) {
        Some(e) if e.stage == Stage::Coming => {
            e.urgent = true;
            false
        }
        Some(e) => e.stage == Stage::Failed && e.tries < GPU_TRIES,
        None => lazy.is_some_and(|l| l.bound(program).is_some()),
    };
    if submit {
        g.submit(program.to_owned(), effect.effect.clone(), true);
    }
}

/// Send a bound `effect` to the catalogue and the GPU of the current world.
pub fn enqueue_lazy_effect(key: String, effect: Arc<ParticleEffect>) {
    owner().submit(key, effect, true);
}

/// [`enqueue_lazy_effect`] for work begun in `world`; `false` when that world closed.
pub fn enqueue_lazy_effect_of(world: u64, key: String, effect: Arc<ParticleEffect>) -> bool {
    let mut g = owner();
    let current = g.world == world;
    if current {
        g.submit(key, effect, true);
    }
    current
}

/// Absorb the bound effects into `streamer.catalogue` and queue them for the GPU.
pub fn absorb_lazy_catalogue(streamer: &mut ParticleStreamer) {
    let items = std::mem::take(&mut owner().catalogue);
    if items.is_empty() {
        return;
    }
    let mut effects = streamer.catalogue.effects.clone();
    for (k, e) in &items {
        if let Some(n) = streamer.native.as_mut() {
            n.ensure_registered(k, e.clone());
        }
        effects.entry(k.clone()).or_insert_with(|| e.clone());
    }
    streamer.catalogue = Arc::new(Catalogue { effects });
    owner().gpu.extend(items);
}

/// Whether bound effects wait for the GPU.
pub fn has_lazy_gpu() -> bool {
    !owner().gpu.is_empty()
}

/// The next effects for the GPU: every one a cast waits for (`urgent`), or one of the others.
pub(crate) fn take_gpu(urgent: bool) -> BTreeMap<String, Arc<ParticleEffect>> {
    let mut g = owner();
    let g = &mut *g;
    let keys: Vec<String> = g.gpu.keys().filter(|k| g.entries.get(*k).is_none_or(|e| e.urgent) == urgent).take(if urgent { usize::MAX } else { 1 }).cloned().collect();
    keys.into_iter().filter_map(|k| g.gpu.remove_entry(&k)).collect()
}

/// Bind `program` on the worker, before the other queued ones when a cast waits for it.
pub(super) fn request(lazy: &Arc<LazyDirect>, program: &str, urgent: bool) -> Arc<Ticket> {
    let mut q = owner();
    q.expect(program, urgent);
    if let Some((_, t)) = q.open.iter().find(|(l, t)| Arc::ptr_eq(l, lazy) && t.program == program) {
        let t = t.clone();
        if urgent && let Some(i) = q.jobs.iter().position(|j| !j.urgent && Arc::ptr_eq(&j.ticket, &t)) {
            let mut job = q.jobs.remove(i).expect("position in range");
            job.urgent = true;
            q.push(job);
        }
        return t;
    }
    let ticket = Arc::new(Ticket { program: program.to_owned(), out: Mutex::new(None), done: Condvar::new() });
    q.open.push((lazy.clone(), ticket.clone()));
    q.push(Job { lazy: lazy.clone(), ticket: ticket.clone(), urgent });
    if !q.running {
        let world = q.world;
        // A job of the world: its close waits for the program being bound, and the rest is refused.
        q.running = crate::host_jobs::Builder::new().name("cast-late-bind".into()).spawn(move || work(world)).is_ok();
        if !q.running {
            let left = q.give_up();
            drop(q);
            refuse(left, "the bind thread did not start");
        }
    }
    ticket
}

fn work(world: u64) {
    loop {
        let job = {
            let mut q = owner();
            if q.world != world {
                break;
            }
            if d2r_assets::stop::requested() || crate::host_jobs::closing() {
                let left = q.give_up();
                drop(q);
                refuse(left, d2r_assets::stop::STOPPED);
                break;
            }
            let Some(job) = q.jobs.pop_front() else {
                q.running = false;
                break;
            };
            job
        };
        let program = &job.ticket.program;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.lazy.bind_one(program)))
            .unwrap_or_else(|_| Err(format!("{program}: the bind panicked")));
        let out = match r {
            Ok((effect, native)) => {
                super::super::cast_decals::read_textures_ahead(program, &native);
                Ok(deliver(world, &job.lazy, program, effect, native))
            }
            Err(e) => {
                let mut g = owner();
                if g.world == world {
                    g.forget(program);
                }
                Err(e)
            }
        };
        owner().open.retain(|(_, t)| !Arc::ptr_eq(t, &job.ticket));
        job.ticket.set(out);
    }
    crate::workers::collect_current_thread();
}

/// Into the state it was requested from, then to the catalogue and the GPU of its world while that is open.
fn deliver(world: u64, lazy: &Arc<LazyDirect>, program: &str, effect: Arc<ParticleEffect>, native: Arc<NativeEffect>) -> Arc<NativeEffect> {
    let mut g = STATE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(state) = g.as_mut().filter(|s| s.lazy.as_ref().is_some_and(|l| Arc::ptr_eq(l, lazy))) {
        state.effects.entry(program.to_owned()).or_insert_with(|| native.clone());
    }
    let mut o = owner();
    if o.world == world {
        o.submit(program.to_owned(), effect, false);
    }
    native
}

/// Request every program of `plan` this world has not, once per plan, so its impact effects are ready when the missile ends.
pub(super) fn prefetch(state: &State, key: u32, plan: &MissilePlan) {
    let Some(lazy) = state.lazy.as_ref() else { return };
    {
        let mut g = owner();
        if !g.installed || !g.prefetched.insert(key) {
            return;
        }
    }
    let caster = plan.caster.as_ref().map(|c| c.program.clone());
    for program in plan.bindings().map(|(_, p)| p.program.clone()).chain(caster) {
        if !program.is_empty() && !state.effects.contains_key(&program) && lazy.has_spec(&program) {
            request(lazy, &program, false);
        }
    }
}

/// Prepare the effects of the hero's own skills in the background, in this order; repeats cost nothing.
pub fn prewarm_skills(skills: &[u32]) {
    let Ok(g) = STATE.lock() else { return };
    let Some(state) = g.as_ref() else { return };
    for skill in skills {
        if let Some(Ok(plan)) = state.plans.get(skill) {
            prefetch(state, *skill, plan);
        }
    }
}

/// Prepare every skill of the hero's class, once per world with deferred programs.
pub fn prebind_hero_class_if_loaded(class_id: u8) {
    if !lazy_bind_on() || super::super::castspawn::legacy_2d() || owner().class == Some(class_id) {
        return;
    }
    let Some(lazy) = STATE.lock().ok().and_then(|g| g.as_ref()?.lazy.clone()) else { return };
    let world = {
        let mut g = owner();
        if !g.installed {
            return;
        }
        g.class = Some(class_id);
        g.world
    };
    let spawned = crate::host_jobs::Builder::new().name("cast-prebind-class".into()).spawn(move || {
        if crate::host_jobs::closing() || owner().world != world {
            return;
        }
        let Ok(code) = super::super::particle_gpu::classpre::hero_code(&lazy.repo, class_id) else { return };
        let own: Vec<u32> = own_class(&lazy.repo, &code).into_iter().collect();
        if !crate::host_jobs::closing() && owner().world == world {
            prewarm_skills(&own);
        }
    });
    if spawned.is_err() {
        let mut g = owner();
        if g.world == world && g.class == Some(class_id) {
            g.class = None;
        }
    }
}

/// The classic picture is shown and the world gets no frames: casts still waiting end here, for their moment passes
/// unseen, and nothing more is prepared ahead. What is bound or building belongs to this world and stays.
pub fn pause_first_use(casts: &mut [CastFx]) {
    for fx in casts.iter_mut().filter(|fx| fx.waiting() && !fx.is_persistent()) {
        fx.report.finished = true;
    }
    let quiet: Vec<_> = {
        let mut g = owner();
        let g = &mut *g;
        let (keep, quiet): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut g.jobs).into_iter().partition(|j| j.urgent);
        g.jobs = keep;
        for j in &quiet {
            g.entries.remove(&j.ticket.program);
            g.open.retain(|(_, t)| !Arc::ptr_eq(t, &j.ticket));
        }
        g.count();
        (g.prefetched, g.class) = (BTreeSet::new(), None);
        quiet.into_iter().map(|j| j.ticket).collect()
    };
    EPOCH.fetch_add(1, Ordering::AcqRel);
    refuse(quiet, "the classic picture is shown");
}

/// The instance of a new effect: made now, or a placeholder until its program arrives.
pub(super) fn instance(
    bound: Bound,
    make: impl FnOnce(&NativeEffect) -> Result<EffectInstance> + Send + Sync + 'static,
) -> Result<(Arc<NativeEffect>, EffectInstance, Option<Box<Late>>)> {
    match bound {
        Bound::Ready(effect) => {
            let inst = make(&effect)?;
            Ok((effect, inst, None))
        }
        Bound::Late(ticket) => {
            static PENDING: std::sync::LazyLock<Arc<NativeEffect>> = std::sync::LazyLock::new(|| Arc::new(NativeEffect::pending()));
            let effect = PENDING.clone();
            let inst = EffectInstance::new(effect.program.clone(), InstanceConfig::default()).map_err(|e| bad(e.0))?;
            Ok((effect, inst, Some(Box::new(Late { ticket, make: Box::new(make), then: Vec::new() }))))
        }
    }
}

impl CastFx {
    /// Finish the instance: now, or in the same order when its program arrives.
    pub(super) fn then(&mut self, f: impl FnOnce(&mut Self) -> Result<()> + Send + Sync + 'static) -> Result<()> {
        match self.late.as_mut() {
            Some(late) => {
                late.then.push(Box::new(f));
                Ok(())
            }
            None => f(self),
        }
    }

    /// Whether the first tick may run: the program is bound and, for a standing effect, drawable (or [`HOLD_S`] passed).
    pub(super) fn first_use_ready(&mut self, now: f64) -> Result<bool> {
        if self.report.live_ticks > 0 {
            return Ok(true);
        }
        if let Some(r) = self.late.as_ref().and_then(|l| l.ticket.get()) {
            let late = self.late.take().expect("checked above");
            self.effect = r.map_err(bad)?;
            self.inst = (late.make)(&self.effect)?;
            self.active_light_range = self.effect.static_light_range;
            for f in late.then {
                f(self)?;
            }
            self.catch_up = !self.stands();
        }
        if self.late.is_none() && !coming(&self.key) {
            return Ok(true);
        }
        let start = *self.start.get_or_insert(now);
        if (now - start) as f32 >= self.release_delay_s && self.stands() && now - *self.held_since.get_or_insert(now) < HOLD_S {
            self.start = Some(now - f64::from(self.release_delay_s));
            return Ok(false);
        }
        Ok(self.late.is_none())
    }

    fn stands(&self) -> bool {
        self.overlay || (self.unit_flight.is_none() && self.speed_at(0.0) == 0.0 && self.path(0.0).0 == self.path(0.2).0)
    }

    /// Not started, for its program is on its way.
    fn waiting(&self) -> bool {
        self.report.live_ticks == 0 && (self.late.is_some() || coming(&self.key))
    }

    /// The catalogue lacks the bound program: send it, unless it is on its way.
    pub(super) fn missing(&self) {
        if self.late.is_none() {
            let mut g = owner();
            if g.entries.get(&self.key).is_none_or(|e| e.stage == Stage::Drawable) {
                g.submit(self.key.clone(), self.effect.effect.clone(), true);
            }
        }
    }
}

#[cfg(test)]
#[path = "late_bind_tests.rs"]
mod tests;
