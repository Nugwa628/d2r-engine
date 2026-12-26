//! Queue ownership for the caster, standard facts and extra facts workers of one scene.
use std::io;
use std::sync::{Arc, Mutex, RwLock, Weak, mpsc};
use std::thread::{self, JoinHandle};

type Worker = JoinHandle<Result<(), String>>;

pub struct Ingress<T> {
    gate: Arc<RwLock<()>>,
    sender: Weak<mpsc::Sender<T>>,
}

impl<T> Clone for Ingress<T> {
    fn clone(&self) -> Self {
        Self { gate: self.gate.clone(), sender: self.sender.clone() }
    }
}

impl<T> Ingress<T> {
    pub fn send(&self, item: T) -> Result<(), mpsc::SendError<T>> {
        let _admitted = self.gate.read().unwrap_or_else(|e| e.into_inner());
        match self.sender.upgrade() {
            Some(tx) => tx.send(item),
            None => Err(mpsc::SendError(item)),
        }
    }
}

// Only the owner holds strong input senders. Escaped callbacks hold revocable handles.
#[derive(Default)]
pub struct SceneWorkers {
    gate: Arc<RwLock<()>>,
    inputs: Vec<Box<dyn Send + Sync>>,
    closed: bool,
    children: Spawner,
}

#[derive(Default)]
pub struct Spawner {
    jobs: Arc<Mutex<Vec<Worker>>>,
}

impl Spawner {
    pub fn spawn(&self, name: String, work: impl FnOnce(&Spawner) -> Result<(), String> + Send + 'static) -> io::Result<()> {
        let child = Spawner { jobs: self.jobs.clone() };
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let job = thread::Builder::new().name(name).spawn(move || work(&child))?;
        jobs.push(job);
        Ok(())
    }
}

impl SceneWorkers {
    pub fn construct<T, E>(build: impl FnOnce(&mut Self) -> Result<T, E>) -> Result<T, E>
    where E: std::fmt::Display + From<String> {
        let mut owner = Self::default();
        match build(&mut owner) {
            Ok(value) => Ok(value), // The completed scene holds the owner.
            Err(cause) => match owner.finish() {
                Ok(()) => Err(cause),
                Err(retire) => Err(format!("{cause}; scene workers: {retire}").into()),
            },
        }
    }

    pub fn channel<T: Send + 'static>(&mut self) -> io::Result<(Ingress<T>, mpsc::Receiver<T>)> {
        if self.closed {
            return Err(io::Error::other("scene input has closed"));
        }
        let (tx, rx) = mpsc::channel();
        let owner = Arc::new(tx);
        let ingress = Ingress { gate: self.gate.clone(), sender: Arc::downgrade(&owner) };
        self.inputs.push(Box::new(owner));
        Ok((ingress, rx))
    }

    pub fn spawner(&self) -> &Spawner { &self.children }

    pub fn close_inputs(&mut self) {
        let _cut = self.gate.write().unwrap_or_else(|e| e.into_inner());
        self.closed = true;
        self.inputs.clear();
    }

    pub fn finish(&mut self) -> Result<(), String> {
        self.close_inputs();
        let mut errors = Vec::new();
        loop {
            let jobs = std::mem::take(&mut *self.children.jobs.lock().unwrap_or_else(|e| e.into_inner()));
            if jobs.is_empty() { break; }
            for job in jobs {
                let name = job.thread().name().unwrap_or("scene worker").to_owned();
                match job.join() {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => errors.push(format!("{name}: {e}")),
                    Err(_) => errors.push(format!("{name} panicked")),
                }
            }
        }
        if errors.is_empty() { Ok(()) } else { Err(errors.join(", ")) }
    }
}

impl Drop for SceneWorkers {
    fn drop(&mut self) {
        if let Err(e) = self.finish() { eprintln!("scene worker retirement: {e}"); }
    }
}

/// All cleanup expressions are evaluated, even if an earlier cleanup failed. Repeats of an error are left out.
pub fn outcomes<const N: usize>(checks: [Result<(), String>; N]) -> Result<(), String> {
    let mut errors: Vec<String> = Vec::new();
    for e in checks.into_iter().filter_map(Result::err) {
        if !errors.contains(&e) {
            errors.push(e);
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
}

pub fn failed(cause: impl std::fmt::Display, cleanup: Result<(), String>) -> String {
    match cleanup {
        Ok(()) => cause.to_string(),
        Err(e) => format!("{cause}; {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn ingress_rejects_after_close_inputs_and_disconnects_receiver() {
        let mut workers = SceneWorkers::default();
        let (ingress, rx) = workers.channel::<u32>().expect("open channel");
        let cloned = ingress.clone();

        ingress.send(10).expect("send on original ingress");
        cloned.send(20).expect("send on cloned ingress");
        assert_eq!(rx.recv().unwrap(), 10);
        assert_eq!(rx.recv().unwrap(), 20);

        workers.close_inputs();

        assert!(rx.recv().is_err(), "receiver must disconnect once inputs close");
        assert_eq!(ingress.send(30).unwrap_err().0, 30);
        assert_eq!(cloned.send(40).unwrap_err().0, 40);

        let err = match workers.channel::<u32>() {
            Ok(_) => panic!("channel must fail after close_inputs"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("scene input has closed"), "unexpected error: {err}");
    }

    #[test]
    fn nested_spawner_jobs_all_join_before_finish_returns() {
        let mut workers = SceneWorkers::default();
        let (ingress, rx) = workers.channel::<u32>().expect("open channel");
        let (started_tx, started_rx) = mpsc::channel();
        let completed = Arc::new(AtomicUsize::new(0));
        let grandchild_done = Arc::new(AtomicBool::new(false));

        let c_parent = completed.clone();
        let gc_flag = grandchild_done.clone();
        workers
            .spawner()
            .spawn("parent".into(), move |spawner| {
                started_tx.send(()).unwrap();
                let mut sum = 0u32;
                while let Ok(v) = rx.recv() {
                    sum += v;
                }
                assert_eq!(sum, 7);

                let c_child = c_parent.clone();
                let gc_flag_child = gc_flag.clone();
                spawner
                    .spawn("child".into(), move |child_spawner| {
                        let c_grand = c_child.clone();
                        let gc_flag_grand = gc_flag_child.clone();
                        child_spawner
                            .spawn("grandchild".into(), move |_| {
                                gc_flag_grand.store(true, Ordering::Release);
                                c_grand.fetch_add(1, Ordering::AcqRel);
                                Ok(())
                            })
                            .map_err(|e| e.to_string())?;
                        c_child.fetch_add(1, Ordering::AcqRel);
                        Ok(())
                    })
                    .map_err(|e| e.to_string())?;

                c_parent.fetch_add(1, Ordering::AcqRel);
                Ok(())
            })
            .expect("spawn parent");

        started_rx.recv().unwrap();
        ingress.send(3).unwrap();
        ingress.send(4).unwrap();

        workers.finish().expect("all nested workers finish cleanly");
        assert!(grandchild_done.load(Ordering::Acquire));
        assert_eq!(completed.load(Ordering::Acquire), 3);
        assert!(ingress.send(1).is_err(), "ingress stays closed after finish");

        workers.finish().expect("repeated finish is idempotent");
    }

    #[test]
    fn finish_propagates_worker_errors_and_panics_cleanly() {
        let mut workers = SceneWorkers::default();
        let healthy_done = Arc::new(AtomicBool::new(false));
        let healthy_flag = healthy_done.clone();

        workers
            .spawner()
            .spawn("healthy-worker".into(), move |spawner| {
                spawner
                    .spawn("nested-err-worker".into(), |_| Err("nested failure".into()))
                    .map_err(|e| e.to_string())?;
                healthy_flag.store(true, Ordering::Release);
                Ok(())
            })
            .expect("spawn healthy");

        workers
            .spawner()
            .spawn("err-worker".into(), |_| Err("bad asset".into()))
            .expect("spawn err");

        workers
            .spawner()
            .spawn("panic-worker".into(), |_| panic!("worker exploded"))
            .expect("spawn panic");

        let err = workers.finish().expect_err("errors and panics must propagate");
        assert!(healthy_done.load(Ordering::Acquire), "healthy worker still joined");
        assert!(err.contains("err-worker: bad asset"), "missing worker error: {err}");
        assert!(err.contains("nested-err-worker: nested failure"), "missing nested error: {err}");
        assert!(err.contains("panic-worker panicked"), "missing panic report: {err}");
    }

    #[test]
    fn construct_retires_workers_and_combines_cleanup_errors_on_build_failure() {
        let ok = SceneWorkers::construct::<_, String>(|_| Ok(99u32));
        assert_eq!(ok, Ok(99));

        let joined_on_err = Arc::new(AtomicBool::new(false));
        let flag = joined_on_err.clone();
        let err_only: Result<(), String> = SceneWorkers::construct(|owner| {
            let (_ingress, rx) = owner.channel::<()>().map_err(|e| e.to_string())?;
            owner
                .spawner()
                .spawn("drain-on-fail".into(), move |_| {
                    let _ = rx.recv();
                    flag.store(true, Ordering::Release);
                    Ok(())
                })
                .map_err(|e| e.to_string())?;
            Err("open failed".into())
        });
        assert_eq!(err_only, Err("open failed".into()));
        assert!(joined_on_err.load(Ordering::Acquire), "failed construct must join spawned workers");

        let combined: Result<(), String> = SceneWorkers::construct(|owner| {
            owner
                .spawner()
                .spawn("cleanup-err".into(), |_| Err("retire err".into()))
                .map_err(|e| e.to_string())?;
            owner
                .spawner()
                .spawn("cleanup-panic".into(), |_| panic!("retire panic"))
                .map_err(|e| e.to_string())?;
            Err("open failed".into())
        });
        let msg = combined.expect_err("combined error expected");
        assert!(msg.starts_with("open failed; scene workers: "), "unexpected prefix: {msg}");
        assert!(msg.contains("cleanup-err: retire err"), "missing retire err: {msg}");
        assert!(msg.contains("cleanup-panic panicked"), "missing retire panic: {msg}");
    }

    #[test]
    fn drop_joins_in_flight_workers() {
        let finished = Arc::new(AtomicBool::new(false));
        let flag = finished.clone();
        {
            let mut workers = SceneWorkers::default();
            let (_ingress, rx) = workers.channel::<u32>().expect("open channel");
            workers
                .spawner()
                .spawn("drop-joined".into(), move |_| {
                    while rx.recv().is_ok() {}
                    flag.store(true, Ordering::Release);
                    Ok(())
                })
                .expect("spawn");
        }
        assert!(finished.load(Ordering::Acquire), "Drop must close inputs and join workers");
    }

    #[test]
    fn outcomes_and_failed_aggregate_all_errors() {
        assert_eq!(outcomes([Ok(()), Ok(())]), Ok(()));
        assert_eq!(
            outcomes([Ok(()), Err("first".into()), Ok(()), Err("second".into())]),
            Err("first; second".into())
        );
        assert_eq!(outcomes([Err("same".into()), Err("same".into())]), Err("same".into()));
        assert_eq!(failed("cause", Ok(())), "cause");
        assert_eq!(failed("cause", Err("cleanup".into())), "cause; cleanup");
    }
}
