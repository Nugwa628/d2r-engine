use super::{
    LazyTerrainBase, ProducerError,
    terrain_cache::{HEADER_BYTES, MAGIC, RING_DIMENSION, UNIQUE_BASE},
};
use std::{
    path::Path,
    sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

fn packet(identity: &str, value: u8) -> (Arc<[u8]>, Arc<str>) {
    let mut b = vec![0; HEADER_BYTES];
    b[..8].copy_from_slice(MAGIC);
    b[8..12].copy_from_slice(&RING_DIMENSION.to_le_bytes());
    b[12..16].copy_from_slice(&RING_DIMENSION.to_le_bytes());
    for word in [1u32, 10, 2, 2, 1, 1, 0, 16] {
        b.extend_from_slice(&word.to_le_bytes());
    }
    b.extend_from_slice(&[value; 16]);
    (b.into(), Arc::from(identity))
}

#[test]
fn concurrent_lazy_base_shares_success_and_failure_until_retired() {
    for fail in [false, true] {
        let lazy = LazyTerrainBase::new(Path::new("."));
        let calls = AtomicUsize::new(0);
        let start = Barrier::new(5);
        let results = thread::scope(|s| {
            let jobs: Vec<_> = (0..5)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        lazy.get_with(|| {
                            calls.fetch_add(1, Ordering::SeqCst);
                            if fail {
                                Err(ProducerError::Failed("cancelled".into()))
                            } else {
                                Ok(packet("content", 1))
                            }
                        })
                    })
                })
                .collect();
            jobs.into_iter()
                .map(|j| j.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let replay = lazy.get_with(|| panic!("reloaded before release"));
        if fail {
            let expected = results[0].as_ref().unwrap_err().to_string();
            assert!(expected.contains("cancelled"));
            assert!(
                results
                    .iter()
                    .all(|r| r.as_ref().unwrap_err().to_string() == expected)
            );
            assert_eq!(replay.unwrap_err().to_string(), expected);
            assert_eq!(lazy.release_idle(), 0);
        } else {
            let value = replay.unwrap();
            assert!(
                results
                    .iter()
                    .all(|r| Arc::ptr_eq(r.as_ref().unwrap(), &value))
            );
            assert_eq!(lazy.release_idle(), value.byte_len());
        }
        assert_eq!(
            lazy.get_with(|| Ok(packet("new", 2))).unwrap().identity(),
            "new"
        );
    }
}

#[test]
fn retiring_pending_load_cannot_overwrite_successor() {
    for (old, new) in [("", ""), ("A", "B"), ("", "B"), ("A", "")] {
        let lazy = LazyTerrainBase::new(Path::new("."));
        let (begin, started) = mpsc::sync_channel(0);
        let (end, go) = mpsc::sync_channel(0);
        thread::scope(|s| {
            let older = lazy.clone();
            let job = s.spawn(move || {
                older
                    .get_with(|| {
                        begin.send(()).unwrap();
                        go.recv().unwrap();
                        Ok(packet(old, 1))
                    })
                    .unwrap()
            });
            started.recv().unwrap();
            assert_eq!(lazy.release_idle(), 0);
            let current = lazy
                .get_with(|| Ok(packet(new, if new.is_empty() { 1 } else { 2 })))
                .unwrap();
            end.send(()).unwrap();
            let retired = job.join().unwrap();
            assert!(!Arc::ptr_eq(&retired, &current));
            assert!(Arc::ptr_eq(
                &lazy.get_with(|| panic!("stale publication")).unwrap(),
                &current
            ));
            for (id, base) in [(old, retired.clone()), (new, current.clone())] {
                if id.is_empty() {
                    assert!(base.identity().starts_with(UNIQUE_BASE));
                } else {
                    assert_eq!(base.identity(), id);
                }
            }
            assert_eq!(lazy.release_idle(), current.byte_len());
            let reloaded = lazy.get_with(|| Ok(packet("", 1))).unwrap();
            if old.is_empty() {
                assert_eq!(reloaded.identity(), retired.identity());
            }
            if new.is_empty() {
                assert_eq!(reloaded.identity(), current.identity());
            }
        });
    }
}

#[test]
fn panicking_lazy_base_owner_leaves_slot_retryable() {
    let lazy = LazyTerrainBase::new(Path::new("."));
    let (begin, started) = mpsc::sync_channel(0);
    let (end, go) = mpsc::sync_channel(0);
    thread::scope(|s| {
        let base = lazy.clone();
        let owner = s.spawn(move || {
            base.get_with(|| {
                begin.send(()).unwrap();
                go.recv().unwrap();
                panic!("source interrupted");
            })
        });
        started.recv().unwrap();
        let retry = s.spawn(|| lazy.get_with(|| Ok(packet("retry", 1))).unwrap());
        end.send(()).unwrap();
        assert!(owner.join().is_err());
        let result = retry.join().unwrap();
        assert_eq!(result.identity(), "retry");
        assert!(Arc::ptr_eq(
            &result,
            &lazy.get_with(|| panic!("unexpected second retry")).unwrap()
        ));
    });
}

#[test]
fn speculative_failure_does_not_poison_foreground_recovery() {
    let lazy = LazyTerrainBase::new(Path::new("."));
    let err = lazy
        .get_speculative_with(|| Err(ProducerError::Failed("transient preload error".into())))
        .unwrap_err();
    assert!(err.to_string().contains("transient preload error"));

    // Without calling release_idle(), foreground generation must still load cleanly.
    let fg = lazy.get_with(|| Ok(packet("foreground", 7))).unwrap();
    assert_eq!(fg.identity(), "foreground");

    // Once loaded, speculative preload reuses the resident base without reloading.
    let reused = lazy
        .get_speculative_with(|| panic!("unexpected speculative reload"))
        .unwrap();
    assert!(Arc::ptr_eq(&fg, &reused));

    // After release_idle(), a speculative load succeeds and insert_prewarmed populates the shared slot.
    assert_eq!(lazy.release_idle(), fg.byte_len());
    let prewarmed = lazy.get_speculative_with(|| Ok(packet("warm", 9))).unwrap();
    assert_eq!(prewarmed.identity(), "warm");
    lazy.insert_prewarmed(prewarmed.clone());
    let adopted = lazy
        .get_with(|| panic!("foreground should reuse prewarmed base"))
        .unwrap();
    assert!(Arc::ptr_eq(&prewarmed, &adopted));
}
