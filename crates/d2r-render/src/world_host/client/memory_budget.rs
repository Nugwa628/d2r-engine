//! Over-budget VRAM drain before area changes or world close (DXGI on Windows, VK_EXT_memory_budget on Linux).
use super::WorldScene;
use std::sync::atomic::Ordering::{Acquire, Release};
use std::time::{Duration, Instant};

const ROOM_WAIT: Duration = Duration::from_secs(1);

pub(crate) fn over_budget(vram: Option<(u64, u64)>) -> bool {
    vram.is_some_and(|(used, budget)| budget > 0 && used > budget)
}

fn wait_until(end: Instant, mut done: impl FnMut() -> bool) -> bool {
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl WorldScene {
    // Drains outgoing GPU allocations up to 1s when adapter usage exceeds OS budget so old and new areas do not overlap.
    pub fn drain_over_budget(&mut self) {
        if crate::card_lost::is_lost() {
            return;
        }
        let s = &self.scene;
        let (vendor, device) = (s.dev.info.vendor, s.dev.info.device);
        let card = || crate::vram_tracking::query(vendor, device).map(|v| (v.usage, v.budget));
        let before = card();
        if !over_budget(before) {
            return;
        }
        let (started, end) = (Instant::now(), Instant::now() + ROOM_WAIT);
        let blocks = || s.uploads.queue().actual_allocator_report().map_or(0, |r| r.total_reserved_bytes);
        let blocks_before = blocks();
        let idle = s.dev.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(ROOM_WAIT) }).is_ok();
        let mut done = idle;
        if idle {
            s.frames_done.fetch_max(s.frame_now, Release);
            let dropped = s.dropper.passed();
            done = wait_until(end, || dropped.load(Acquire));
        }
        if done {
            s.uploads.queue().reclaim_under_pressure();
            let cleaned = s.uploads.queue().cleaned();
            done = wait_until(end, || cleaned.load(Acquire));
        }
        let gib = |b: u64| b as f64 / (1u64 << 30) as f64;
        let (was, now) = (before.unwrap_or_default(), card().unwrap_or_default());
        println!(
            "area change on a card over its budget: waited {:.0} ms for outgoing memory ({}); {:.2} GiB used before, {:.2} after, of a {:.2} GiB budget; blocks {:.2} GiB before, {:.2} after",
            started.elapsed().as_secs_f64() * 1e3,
            if done { "all freed" } else if idle { "time limit, the rest is freed later" } else { "time limit, the card was still busy" },
            gib(was.0), gib(now.0), gib(now.1), gib(blocks_before), gib(blocks()),
        );
    }

    // Reclaims allocator blocks after `finish_workers_with` has already run checked GPU drain and joined the dropper.
    pub(crate) fn reclaim_over_budget_after_drain(&mut self, drained_ok: bool) {
        if !drained_ok || crate::card_lost::is_lost() {
            return;
        }
        let s = &self.scene;
        let (vendor, device) = (s.dev.info.vendor, s.dev.info.device);
        let card = || crate::vram_tracking::query(vendor, device).map(|v| (v.usage, v.budget));
        let before = card();
        if !over_budget(before) {
            return;
        }
        let (started, end) = (Instant::now(), Instant::now() + ROOM_WAIT);
        let blocks = || s.uploads.queue().actual_allocator_report().map_or(0, |r| r.total_reserved_bytes);
        let blocks_before = blocks();
        s.uploads.queue().reclaim_under_pressure();
        let cleaned = s.uploads.queue().cleaned();
        let done = wait_until(end, || cleaned.load(Acquire));
        let gib = |b: u64| b as f64 / (1u64 << 30) as f64;
        let (was, now) = (before.unwrap_or_default(), card().unwrap_or_default());
        println!(
            "area change on a card over its budget: waited {:.0} ms for outgoing memory ({}); {:.2} GiB used before, {:.2} after, of a {:.2} GiB budget; blocks {:.2} GiB before, {:.2} after",
            started.elapsed().as_secs_f64() * 1e3,
            if done { "all freed" } else { "time limit, the rest is freed later" },
            gib(was.0), gib(now.0), gib(now.1), gib(blocks_before), gib(blocks()),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_over_budget_card_waits_at_area_change() {
        let g = 1u64 << 30;
        assert!(over_budget(Some((9 * g / 4, 5 * g / 3))));
        for vram in [None, Some((5 * g, 0)), Some((10 * g, 10 * g)), Some((10 * g - 1, 10 * g)), Some((g, 2 * g))] {
            assert!(!over_budget(vram), "{vram:?}");
        }
    }

    #[test]
    fn wait_ends_when_done_and_at_limit() {
        let start = Instant::now();
        let mut looks = 0;
        assert!(wait_until(start + Duration::from_secs(60), || {
            looks += 1;
            looks == 3
        }));
        assert_eq!(looks, 3);
        assert!(start.elapsed() < Duration::from_secs(30));
        let start = Instant::now();
        assert!(!wait_until(start + Duration::from_millis(20), || false));
        assert!(start.elapsed() >= Duration::from_millis(20));
        assert!(wait_until(start, || true));
    }

    #[test]
    fn dropper_passed_waits_until_prior_drops_finish() {
        use std::sync::atomic::AtomicBool;
        struct Slow(std::sync::Arc<AtomicBool>);
        impl Drop for Slow {
            fn drop(&mut self) {
                std::thread::sleep(Duration::from_millis(30));
                self.0.store(true, Release);
            }
        }
        let released = std::sync::Arc::new(AtomicBool::new(false));
        let dropper = crate::map_binder::Dropper::start(None);
        dropper.drop_after_frame(1, Slow(released.clone()));
        let passed = dropper.passed();
        assert!(wait_until(Instant::now() + Duration::from_secs(60), || passed.load(Acquire)));
        assert!(released.load(Acquire));
    }
}
