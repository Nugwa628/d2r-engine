//! Lock-free GPU device-lost signal shared between wgpu callbacks and the host thread.
use std::sync::atomic::{
    AtomicBool,
    Ordering::{Acquire, Release},
};
use std::sync::{Condvar, Mutex, MutexGuard};

static LOST: AtomicBool = AtomicBool::new(false);
static WHY: Mutex<Option<String>> = Mutex::new(None);
static TOLD: Condvar = Condvar::new();

fn why() -> MutexGuard<'static, Option<String>> {
    WHY.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn note(reason: String) {
    why().get_or_insert(reason);
    LOST.store(true, Release);
    TOLD.notify_all();
}

pub fn is_lost() -> bool {
    LOST.load(Acquire)
}

pub fn wait() -> String {
    let mut g = why();
    loop {
        if let Some(reason) = &*g {
            return reason.clone();
        }
        g = TOLD.wait(g).unwrap_or_else(|p| p.into_inner());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn waiting_thread_receives_first_loss_reason() {
        let waiter = std::thread::spawn(super::wait);
        assert!(!super::is_lost());
        super::note("Unknown: Device is lost".into());
        super::note("a later one".into());
        assert_eq!(waiter.join().unwrap(), "Unknown: Device is lost");
        assert!(super::is_lost());
        assert_eq!(super::wait(), "Unknown: Device is lost");
    }
}
