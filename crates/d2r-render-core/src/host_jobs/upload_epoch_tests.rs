//! The retirement check against wgpu's poll order: a poll takes the finished submissions' closures while it holds
//! the device and runs them after it has released it, so a second poller can find nothing left to take while the
//! receipt it waits for has not run yet.
use super::*;
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};

type Closure = Box<dyn FnOnce() + Send>;

/// The device side of the model: closures of finished submissions, taken by one poll and run by that poll.
#[derive(Default)]
struct Finished(Mutex<Vec<Closure>>);
impl Finished {
    fn register(&self, closure: Closure) {
        self.0.lock().unwrap().push(closure);
    }
    fn take(&self) -> Vec<Closure> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
    fn poll(&self) {
        for closure in self.take() { closure(); }
    }
}

fn owner() -> (Arc<Epoch>, Owner) {
    let epoch = Arc::new(Epoch::default());
    (epoch.clone(), Owner(Some(epoch)))
}

/// One submit with its work-done receipt, as the store's copy path registers it.
fn submit(owner: &Owner, device: &Finished) {
    let call = owner.enter().unwrap();
    let receipt = call.callback();
    device.register(Box::new(move || receipt.complete()));
}

#[test]
fn receipt_run_by_a_concurrent_poller_after_the_wait_is_confirmed() {
    let (epoch, owner) = owner();
    let device = Arc::new(Finished::default());
    submit(&owner, &device);
    epoch.seal();
    epoch.wait_for_calls();
    // The other poller takes the receipt first and runs it only after the retiring thread's poll has returned.
    let taken = Arc::new(Barrier::new(2));
    let checked = Arc::new(Barrier::new(2));
    let other = {
        let (device, taken, checked) = (device.clone(), taken.clone(), checked.clone());
        std::thread::spawn(move || {
            let closures = device.take();
            taken.wait();
            checked.wait();
            std::thread::sleep(Duration::from_millis(50));
            for closure in closures { closure(); }
        })
    };
    taken.wait();
    device.poll();
    assert_eq!(epoch.lock().callbacks, 1, "the model must reproduce the open receipt after the retiring poll");
    checked.wait();
    assert_eq!(epoch.after_poll(Duration::from_secs(5), || Ok(())), Ok(()));
    other.join().unwrap();
}

#[test]
fn the_former_immediate_check_reports_the_same_order_as_a_fault() {
    let (epoch, owner) = owner();
    let device = Finished::default();
    submit(&owner, &device);
    epoch.seal();
    epoch.wait_for_calls();
    let closures = device.take();
    device.poll();
    let error = epoch.after_poll(Duration::ZERO, || Ok(())).unwrap_err();
    assert!(error.starts_with("1 outgoing upload callbacks unconfirmed"), "{error}");
    for closure in closures { closure(); }
}

#[test]
fn a_dropped_receipt_is_reported_at_once_with_its_cause() {
    let (epoch, owner) = owner();
    let device = Finished::default();
    submit(&owner, &device);
    epoch.seal();
    epoch.wait_for_calls();
    drop(device.take());
    let start = Instant::now();
    let error = epoch.after_poll(Duration::from_secs(5), || Ok(())).unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(1), "nothing can complete it, so there is nothing to wait for");
    assert!(error.starts_with("1 outgoing upload callbacks unconfirmed") && error.contains("1 dropped without a run"), "{error}");
}

#[test]
fn a_slow_card_finishing_after_the_former_two_seconds_is_no_fault() {
    let (epoch, owner) = owner();
    let device = Finished::default();
    submit(&owner, &device);
    epoch.seal();
    epoch.wait_for_calls();
    // The card finishes after 2.3 s and only this thread polls: without its polls the receipt never runs.
    let (start, polls) = (Instant::now(), AtomicUsize::new(0));
    let poll = || {
        polls.fetch_add(1, Ordering::Relaxed);
        if start.elapsed() >= Duration::from_millis(2300) { device.poll(); }
        Ok(())
    };
    assert_eq!(epoch.after_poll(RETIRE_LIMIT, poll), Ok(()));
    assert!(start.elapsed() >= Duration::from_millis(2300) && polls.load(Ordering::Relaxed) > 10);
}

#[test]
fn a_card_that_never_finishes_is_given_up_at_the_limit() {
    let (epoch, owner) = owner();
    let device = Finished::default();
    submit(&owner, &device);
    epoch.seal();
    epoch.wait_for_calls();
    let error = epoch.after_poll(Duration::from_millis(100), || Ok(())).unwrap_err();
    assert!(error.contains("not finished after") && error.contains("the device reported no error"), "{error}");
    assert!(RETIRE_LIMIT >= Duration::from_secs(30));
}

#[test]
fn a_lost_device_ends_the_wait_at_once() {
    let (epoch, owner) = owner();
    let device = Finished::default();
    submit(&owner, &device);
    epoch.seal();
    epoch.wait_for_calls();
    let start = Instant::now();
    let error = epoch.after_poll(RETIRE_LIMIT, || Err("device lost".into())).unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(error.contains("device lost"), "{error}");
}

#[test]
fn receipts_run_by_the_retiring_poll_need_no_wait() {
    let (epoch, owner) = owner();
    let device = Finished::default();
    for _ in 0..3 { submit(&owner, &device); }
    epoch.seal();
    epoch.wait_for_calls();
    device.poll();
    let start = Instant::now();
    assert_eq!(epoch.after_poll(Duration::from_secs(5), || Ok(())), Ok(()));
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn an_unsealed_epoch_is_reported_without_waiting_for_its_receipts() {
    let (epoch, owner) = owner();
    let device = Finished::default();
    submit(&owner, &device);
    let start = Instant::now();
    let error = epoch.after_poll(Duration::from_secs(5), || Ok(())).unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(error.contains("upload admission still active") && error.contains("1 outgoing upload callbacks"), "{error}");
    device.poll();
}

#[test]
fn a_failed_health_check_is_still_reported_after_settled_receipts() {
    let (epoch, owner) = owner();
    owner.watch(|| Err("store poll failed".into())).unwrap();
    let device = Finished::default();
    submit(&owner, &device);
    epoch.seal();
    epoch.wait_for_calls();
    device.poll();
    assert_eq!(epoch.after_poll(Duration::from_secs(5), || Ok(())), Err("store poll failed".into()));
}

#[test]
fn poll_until_survives_single_standby_pause_exceeding_limit() {
    let mut calls = 0usize;
    let mut seen_waited = Vec::new();
    let res = poll_until_with(
        "standby object",
        RETIRE_LIMIT,
        MAX_STEP_CREDIT,
        |_, waited| {
            calls += 1;
            seen_waited.push(waited);
            Ok(calls >= 2)
        },
        || Duration::from_millis(182_567),
    );
    assert_eq!(res, Ok(()));
    assert_eq!(calls, 2);
    assert_eq!(seen_waited, vec![Duration::ZERO, MAX_STEP_CREDIT]);
}

#[test]
fn poll_until_still_times_out_on_continuous_active_hang() {
    let mut calls = 0usize;
    let err = poll_until_with(
        "hung object",
        RETIRE_LIMIT,
        MAX_STEP_CREDIT,
        |_, _| {
            calls += 1;
            Ok(false)
        },
        || Duration::from_millis(500),
    )
    .unwrap_err();
    assert_eq!(calls, 120);
    assert!(err.contains("hung object not finished after 60000 ms"), "{err}");
}

#[test]
fn ordinary_retirement_counts_slow_steps_in_full() {
    let mut calls = 0;
    let err = poll_until_with(
        "queue",
        RETIRE_LIMIT,
        Duration::MAX,
        |_, _| {
            calls += 1;
            Ok(false)
        },
        || Duration::from_secs(5),
    )
    .unwrap_err();
    assert_eq!(calls, 12);
    assert!(err.contains("queue not finished after 60000 ms"), "{err}");
}
