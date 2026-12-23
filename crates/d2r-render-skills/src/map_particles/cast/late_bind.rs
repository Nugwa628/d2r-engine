//! The first use of a deferred effect program: bound on a worker while its casts hold a placeholder instance.
use super::*;
use std::collections::VecDeque;
use std::sync::Condvar;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Longest wait of a standing effect for its first drawable frame (AUTHORED); a moving one keeps to its path.
const HOLD_S: f64 = 1.0;
/// Effects without a cast waiting for them that go to the GPU stream at once, so a cast's own effect is next soon.
const QUIET_BATCH: usize = 4;
/// Attempts to build an effect whose GPU build failed (a lost shader translator, for example).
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
        *self.out.lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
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

struct Queue {
    jobs: VecDeque<Job>,
    /// Queued or being bound.
    open: Vec<(usize, Arc<Ticket>)>,
    running: bool,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue { jobs: VecDeque::new(), open: Vec::new(), running: false });

/// Programs requested and not drawable yet (`true` = a cast waits), with their count for the per-step check.
static COMING: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());
static COMING_N: AtomicUsize = AtomicUsize::new(0);
/// Failed GPU builds per program.
static FAILED: Mutex<BTreeMap<String, u8>> = Mutex::new(BTreeMap::new());
static ANY_FAILED: AtomicBool = AtomicBool::new(false);

fn queue() -> std::sync::MutexGuard<'static, Queue> {
    QUEUE.lock().unwrap_or_else(|p| p.into_inner())
}

pub(super) fn expect(program: &str, urgent: bool) {
    let mut g = COMING.lock().unwrap_or_else(|p| p.into_inner());
    *g.entry(program.to_owned()).or_default() |= urgent;
    COMING_N.store(g.len(), Ordering::Release);
}

/// `program` is drawable now, or will not be: nothing waits for it any longer.
pub(crate) fn settled(program: &str) {
    if COMING_N.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut g = COMING.lock().unwrap_or_else(|p| p.into_inner());
    g.remove(program);
    COMING_N.store(g.len(), Ordering::Release);
}

fn coming(program: &str) -> bool {
    COMING_N.load(Ordering::Acquire) != 0 && COMING.lock().unwrap_or_else(|p| p.into_inner()).contains_key(program)
}

/// The GPU build of `program` failed; its next cast may try again.
pub(crate) fn gpu_failed(program: &str) {
    *FAILED.lock().unwrap_or_else(|p| p.into_inner()).entry(program.to_owned()).or_default() += 1;
    ANY_FAILED.store(true, Ordering::Release);
    settled(program);
}

/// Before a cast uses the bound `effect`: send it to the GPU again when its last build failed.
pub(super) fn retry_gpu(program: &str, effect: &NativeEffect) {
    if !ANY_FAILED.load(Ordering::Acquire) || coming(program) {
        return;
    }
    if FAILED.lock().unwrap_or_else(|p| p.into_inner()).get(program).is_some_and(|&n| n < GPU_TRIES) {
        expect(program, true);
        enqueue_lazy_effect(program.to_owned(), effect.effect.clone());
    }
}

/// The effects for the next GPU stream: those a cast waits for, else a few of the others.
pub(super) fn next_batch(pending: &mut BTreeMap<String, Arc<ParticleEffect>>) -> BTreeMap<String, Arc<ParticleEffect>> {
    let coming = COMING.lock().unwrap_or_else(|p| p.into_inner());
    let quiet = |k: &String| coming.get(k) == Some(&false);
    let mut keys: Vec<String> = pending.keys().filter(|k| !quiet(k)).cloned().collect();
    if keys.is_empty() {
        keys.extend(pending.keys().take(QUIET_BATCH).cloned());
    }
    keys.into_iter().filter_map(|k| pending.remove_entry(&k)).collect()
}

/// Bind `program` on the worker, before the other queued ones when a cast waits for it.
pub(super) fn request(lazy: &Arc<LazyDirect>, program: &str, urgent: bool) -> Arc<Ticket> {
    expect(program, urgent);
    let id = Arc::as_ptr(lazy) as usize;
    let mut q = queue();
    if let Some((_, t)) = q.open.iter().find(|(l, t)| *l == id && t.program == program) {
        let t = t.clone();
        if urgent && let Some(i) = q.jobs.iter().position(|j| !j.urgent && Arc::ptr_eq(&j.ticket, &t)) {
            let mut job = q.jobs.remove(i).expect("position in range");
            job.urgent = true;
            q.push(job);
        }
        return t;
    }
    let ticket = Arc::new(Ticket { program: program.to_owned(), out: Mutex::new(None), done: Condvar::new() });
    q.open.push((id, ticket.clone()));
    q.push(Job { lazy: lazy.clone(), ticket: ticket.clone(), urgent });
    if !q.running {
        q.running = std::thread::Builder::new().name("cast-late-bind".into()).spawn(work).is_ok();
        if !q.running {
            let left = std::mem::take(&mut q.jobs);
            q.open.clear();
            drop(q);
            for job in left {
                settled(&job.ticket.program);
                job.ticket.set(Err("the bind thread did not start".into()));
            }
        }
    }
    ticket
}

impl Queue {
    fn push(&mut self, job: Job) {
        let at = if job.urgent { self.jobs.iter().take_while(|j| j.urgent).count() } else { self.jobs.len() };
        self.jobs.insert(at, job);
    }
}

fn work() {
    loop {
        let job = {
            let mut q = queue();
            let Some(job) = q.jobs.pop_front() else {
                q.running = false;
                break;
            };
            job
        };
        let program = &job.ticket.program;
        let r = if d2r_assets::stop::requested() {
            Err(d2r_assets::stop::STOPPED.to_string())
        } else if !job.urgent && !current(&job.lazy) {
            Err("its world closed".to_string())
        } else {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.lazy.bind_one(program)))
                .unwrap_or_else(|_| Err(format!("{program}: the bind panicked")))
        };
        let out = match r {
            Ok((effect, native)) => Ok(deliver(&job.lazy, program, effect, native)),
            Err(e) => {
                settled(program);
                Err(e)
            }
        };
        queue().open.retain(|(_, t)| !Arc::ptr_eq(t, &job.ticket));
        job.ticket.set(out);
    }
    crate::workers::collect_current_thread();
}

fn current(lazy: &Arc<LazyDirect>) -> bool {
    STATE.lock().is_ok_and(|g| g.as_ref().and_then(|s| s.lazy.as_ref()).is_some_and(|l| Arc::ptr_eq(l, lazy)))
}

/// Into the state it was requested from (a later world binds its own), then to the catalogue and the GPU.
fn deliver(lazy: &Arc<LazyDirect>, program: &str, effect: Arc<ParticleEffect>, native: Arc<NativeEffect>) -> Arc<NativeEffect> {
    let mut g = STATE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(state) = g.as_mut().filter(|s| s.lazy.as_ref().is_some_and(|l| Arc::ptr_eq(l, lazy))) {
        if let Some(bound) = state.effects.get(program) {
            settled(program);
            return bound.clone();
        }
        state.effects.insert(program.to_owned(), native.clone());
        enqueue_lazy_effect(program.to_owned(), effect);
    } else {
        settled(program);
    }
    native
}

/// Queue every unbound program of `plan`, once per plan, so its impact effects are ready when the missile ends.
pub(super) fn prefetch(state: &State, key: u32, plan: &MissilePlan) {
    let Some(lazy) = state.lazy.as_ref() else { return };
    if !lazy.prefetched.lock().unwrap_or_else(|p| p.into_inner()).insert(key) {
        return;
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

    /// The catalogue of this world lacks the bound program (it went to the world before): send it again, once.
    pub(super) fn send_again(&mut self) {
        if self.late.is_none() && !std::mem::replace(&mut self.sent_again, true) {
            expect(&self.key, true);
            enqueue_lazy_effect(self.key.clone(), self.effect.effect.clone());
        }
    }
}

#[cfg(test)]
#[path = "late_bind_tests.rs"]
mod tests;
