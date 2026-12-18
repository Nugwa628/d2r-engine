//! Source population and movement-document jobs. A closed owner cannot admit work or publish results.
use super::scene_workers::{Ingress, SceneWorkers, outcomes};
use std::io;
use std::sync::{Arc, RwLock, mpsc};

#[derive(Clone, Default)]
pub struct PopulationPermit(Arc<RwLock<bool>>); // true after cancellation

impl PopulationPermit {
    pub fn active(&self) -> bool { !*self.0.read().unwrap_or_else(|e| e.into_inner()) }

    pub fn publish<T>(&self, complete: impl FnOnce() -> T) -> Option<T> {
        let closed = self.0.read().unwrap_or_else(|e| e.into_inner());
        if *closed { None } else { Some(complete()) }
    }
}

#[derive(Default)]
pub struct PopulationJobs {
    workers: SceneWorkers,
    permit: PopulationPermit,
    launch_error: Option<String>,
    result: Option<Result<(), String>>,
}

impl PopulationJobs {
    pub fn channel<T: Send + 'static>(&mut self) -> io::Result<(Ingress<T>, mpsc::Receiver<T>)> {
        self.workers.channel()
    }

    pub fn spawn(&mut self, name: &str, run: impl FnOnce(PopulationPermit) + Send + 'static) -> io::Result<()> {
        self.spawn_checked(name, move |permit| { run(permit); Ok(()) })
    }

    pub fn spawn_checked(&mut self, name: &str, run: impl FnOnce(PopulationPermit) -> Result<(), String> + Send + 'static) -> io::Result<()> {
        if !self.permit.active() { return Err(io::Error::other("population owner closed")); }
        let permit = self.permit.clone();
        let launch = self.workers.spawner().spawn(name.into(), move |_| run(permit));
        if let Err(e) = &launch {
            self.launch_error.get_or_insert_with(|| format!("{name}: {e}"));
        }
        launch
    }

    pub fn cancel(&mut self) {
        *self.permit.0.write().unwrap_or_else(|e| e.into_inner()) = true;
        self.workers.close_inputs();
    }

    pub fn finish(&mut self) -> Result<(), String> {
        if let Some(result) = &self.result { return result.clone(); }
        self.cancel();
        let joined = self.workers.finish();
        let result = outcomes([self.launch_error.take().map_or(Ok(()), Err), joined]);
        self.result = Some(result.clone());
        result
    }
}

impl Drop for PopulationJobs {
    fn drop(&mut self) {
        if self.result.is_none() && let Err(e) = self.finish() { eprintln!("population retirement: {e}"); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::thread;

    #[test]
    fn permit_publish_succeeds_while_active_and_returns_none_after_cancel() {
        let mut jobs = PopulationJobs::default();
        let (ingress, rx) = jobs.channel::<u32>().expect("open channel");
        let (published_tx, published_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        let post_cancel_ran = Arc::new(AtomicBool::new(false));
        let ran_flag = post_cancel_ran.clone();

        jobs.spawn("permit-check", move |permit| {
            assert!(permit.active());
            let first = permit.publish(|| 42u32);
            published_tx.send(first).unwrap();

            go_rx.recv().unwrap();
            assert!(!permit.active());
            let second = permit.publish(|| {
                ran_flag.store(true, Ordering::Release);
                99u32
            });
            published_tx.send(second).unwrap();
            assert!(rx.recv().is_err(), "channel must be closed after cancel");
        })
        .expect("spawn permit worker");

        assert_eq!(published_rx.recv().unwrap(), Some(42));

        jobs.cancel();
        assert!(ingress.send(1).is_err(), "ingress rejects after cancel");
        assert!(
            jobs.spawn("late-job", |_| {}).is_err(),
            "spawn rejects after cancel"
        );
        assert!(
            jobs.spawn_checked("late-checked", |_| Ok(())).is_err(),
            "spawn_checked rejects after cancel"
        );
        assert!(
            jobs.channel::<u32>().is_err(),
            "channel rejects after cancel"
        );

        go_tx.send(()).unwrap();
        assert_eq!(published_rx.recv().unwrap(), None);
        assert!(
            !post_cancel_ran.load(Ordering::Acquire),
            "publish closure must not execute after cancel"
        );
        jobs.finish().expect("clean finish");
    }

    #[test]
    fn cancel_waits_for_in_flight_publish_before_returning() {
        let mut jobs = PopulationJobs::default();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (cancelling_tx, cancelling_rx) = mpsc::channel();
        let published = Arc::new(AtomicBool::new(false));
        let pub_flag = published.clone();

        jobs.spawn("in-flight-publish", move |permit| {
            let out = permit.publish(|| {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                pub_flag.store(true, Ordering::Release);
                7u32
            });
            assert_eq!(out, Some(7));
        })
        .expect("spawn publisher");

        entered_rx.recv().unwrap();
        let pub_check = published.clone();
        let canceller = thread::spawn(move || {
            cancelling_tx.send(()).unwrap();
            jobs.cancel();
            assert!(
                pub_check.load(Ordering::Acquire),
                "cancel must not return while a publish guard is still held"
            );
            jobs
        });

        cancelling_rx.recv().unwrap();
        thread::yield_now();
        release_tx.send(()).unwrap();

        let mut jobs = canceller.join().expect("canceller joined");
        jobs.finish().expect("finish after cancel");
    }

    #[test]
    fn workers_join_cleanly_on_finish_and_drop() {
        let finished_count = Arc::new(AtomicUsize::new(0));
        {
            let mut jobs = PopulationJobs::default();
            for i in 0..3 {
                let (_ingress, rx) = jobs.channel::<u32>().expect("channel");
                let count = finished_count.clone();
                jobs.spawn(&format!("finish-worker-{i}"), move |permit| {
                    while rx.recv().is_ok() {}
                    assert!(!permit.active());
                    count.fetch_add(1, Ordering::AcqRel);
                })
                .expect("spawn");
            }
            jobs.finish().expect("finish joins all workers");
            assert_eq!(finished_count.load(Ordering::Acquire), 3);
        }

        let dropped_done = Arc::new(AtomicBool::new(false));
        let flag = dropped_done.clone();
        {
            let mut jobs = PopulationJobs::default();
            let (_ingress, rx) = jobs.channel::<u32>().expect("channel");
            jobs.spawn("drop-worker", move |permit| {
                while rx.recv().is_ok() {}
                assert!(!permit.active());
                flag.store(true, Ordering::Release);
            })
            .expect("spawn");
        }
        assert!(
            dropped_done.load(Ordering::Acquire),
            "Drop must cancel and join remaining workers"
        );
    }

    #[test]
    fn worker_errors_and_panics_propagate_and_finish_is_idempotent() {
        let mut jobs = PopulationJobs::default();
        let healthy_done = Arc::new(AtomicBool::new(false));
        let flag = healthy_done.clone();

        jobs.spawn("healthy", move |_| {
            flag.store(true, Ordering::Release);
        })
        .expect("spawn healthy");

        jobs.spawn_checked("checked-err", |_| Err("populate failed".into()))
            .expect("spawn checked error");

        jobs.spawn("panicking", |_| panic!("population boom"))
            .expect("spawn panic");

        let first = jobs.finish();
        let msg = first.as_ref().expect_err("errors and panics must propagate");
        assert!(healthy_done.load(Ordering::Acquire), "healthy worker still joined");
        assert!(msg.contains("checked-err: populate failed"), "missing worker error: {msg}");
        assert!(msg.contains("panicking panicked"), "missing panic report: {msg}");

        let second = jobs.finish();
        assert_eq!(second, first, "finish must cache and return the same outcome");
    }
}
