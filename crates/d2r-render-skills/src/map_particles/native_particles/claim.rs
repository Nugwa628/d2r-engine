//! Cost-balanced chunks claimed heaviest first through the pool's atomic cursor; results live in the items, so claim order never changes output.

use crate::workers::{Steal, steal_each};
use std::ops::Range;

/// Chunks per worker the cost split aims for (more chunks even out the tail, fewer cost fewer claims).
const CHUNKS_PER_WORKER: u64 = 6;
/// Most items one chunk holds, however cheap they are.
const MAX_CHUNK_ITEMS: usize = 8;

/// Cuts `costs` into contiguous ranges of about equal cost (each with its summed cost); a heavy item gets its own chunk.
pub(super) fn balanced_chunks(costs: &[u64], workers: usize) -> Vec<(Range<usize>, u64)> {
    let total = costs.iter().fold(0u64, |a, &c| a.saturating_add(c));
    let target = (total / (workers.max(1) as u64).saturating_mul(CHUNKS_PER_WORKER)).max(1);
    let mut chunks = Vec::new();
    let (mut start, mut acc) = (0usize, 0u64);
    for (i, &cost) in costs.iter().enumerate() {
        if i > start && (acc.saturating_add(cost) > target || i - start >= MAX_CHUNK_ITEMS) {
            chunks.push((start..i, acc));
            start = i;
            acc = 0;
        }
        acc = acc.saturating_add(cost);
    }
    if start < costs.len() {
        chunks.push((start..costs.len(), acc));
    }
    chunks
}

struct Chunk<'a, T, E> {
    items: &'a mut [T],
    cost: u64,
    failed: Vec<E>,
}

/// Runs `each` on every item over `n` participants, chunks claimed heaviest first; returns what each pushed to its
/// chunk's failure list, in claim order.
pub(super) fn run<T: Send, E: Send>(n: usize, items: &mut [T], costs: &[u64], each: &(dyn Fn(&mut T, &mut Vec<E>) + Sync)) -> (Steal, Vec<E>) {
    assert_eq!(items.len(), costs.len());
    let mut rest = items;
    let mut chunks: Vec<Chunk<T, E>> = Vec::new();
    for (range, cost) in balanced_chunks(costs, n) {
        let (head, tail) = std::mem::take(&mut rest).split_at_mut(range.len());
        chunks.push(Chunk { items: head, cost, failed: Vec::new() });
        rest = tail;
    }
    chunks.sort_by_key(|c| std::cmp::Reverse(c.cost));
    let stolen = steal_each(n, &mut chunks, &|chunk| {
        for item in chunk.items.iter_mut() {
            each(item, &mut chunk.failed);
        }
    });
    (stolen, chunks.into_iter().flat_map(|c| c.failed).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covers(chunks: &[(Range<usize>, u64)], n: usize) -> bool {
        let mut at = 0;
        chunks.iter().all(|(c, _)| {
            let ok = c.start == at && c.end > c.start;
            at = c.end;
            ok
        }) && at == n
    }

    #[test]
    fn chunks_tile_the_items_in_order_with_their_costs() {
        for n in [0usize, 1, 7, 8, 9, 100, 1829] {
            let costs: Vec<u64> = (0..n as u64).map(|i| 1 + i * 7919 % 13).collect();
            for workers in [1, 2, 7, 8] {
                let chunks = balanced_chunks(&costs, workers);
                assert!(covers(&chunks, n), "n {n} workers {workers}");
                assert!(chunks.iter().all(|(c, cost)| c.len() <= MAX_CHUNK_ITEMS && *cost == costs[c.clone()].iter().sum::<u64>()));
            }
        }
    }

    #[test]
    fn a_heavy_item_gets_a_chunk_of_its_own() {
        let mut costs = vec![1u64; 40];
        costs[17] = 10_000;
        let chunks = balanced_chunks(&costs, 4);
        assert!(covers(&chunks, 40));
        assert!(chunks.contains(&(17..18, 10_000)), "{chunks:?}");
        assert!(chunks.len() < 40, "cheap items still share chunks");
    }

    #[test]
    fn zero_and_mixed_zero_costs_still_tile_under_the_item_cap() {
        let zeros = balanced_chunks(&[0; 20], 4);
        assert!(covers(&zeros, 20));
        assert!(zeros.iter().all(|(c, cost)| c.len() <= MAX_CHUNK_ITEMS && *cost == 0));
        let mut mixed = vec![0u64; 30];
        mixed[3] = 5_000;
        mixed[22] = 5_000;
        let chunks = balanced_chunks(&mixed, 4);
        assert!(covers(&chunks, 30));
        assert!(chunks.contains(&(3..4, 5_000)) && chunks.contains(&(22..23, 5_000)), "{chunks:?}");
    }

    #[test]
    fn saturating_costs_do_not_overflow() {
        let chunks = balanced_chunks(&[u64::MAX, u64::MAX, 1], 8);
        assert!(covers(&chunks, 3));
    }

    #[test]
    fn equal_costs_batch_up_to_the_item_cap() {
        let chunks = balanced_chunks(&[5; 64], 1);
        assert_eq!(chunks.len(), 64 / MAX_CHUNK_ITEMS);
        assert!(covers(&chunks, 64));
    }

    #[test]
    fn every_item_is_visited_once_and_failures_are_collected_whatever_the_participants() {
        let n = 1829usize;
        let costs: Vec<u64> = (0..n as u64).map(|i| 1 + i * 31 % 97).collect();
        for participants in [1usize, 2, 4, 8] {
            let mut items: Vec<(usize, usize)> = (0..n).map(|i| (i, 0)).collect();
            let (stolen, mut failed) = run(participants, &mut items, &costs, &|item, failed| {
                item.1 += item.0 * 3 + 1;
                if item.0 % 100 == 7 {
                    failed.push(item.0);
                }
            });
            assert!(!stolen.panicked);
            assert!(items.iter().all(|&(i, v)| v == i * 3 + 1), "participants {participants}");
            failed.sort_unstable();
            assert_eq!(failed, (0..n).filter(|i| i % 100 == 7).collect::<Vec<_>>(), "participants {participants}");
        }
    }

    #[test]
    fn the_heaviest_chunk_is_first_in_claim_order() {
        let mut items = vec![0usize, 1, 2, 3];
        let order = std::sync::Mutex::new(Vec::new());
        run::<_, ()>(1, &mut items, &[1, 1, 900, 1], &|item, _| order.lock().unwrap().push(*item));
        assert_eq!(order.lock().unwrap()[0], 2);
        assert_eq!(order.lock().unwrap().len(), 4);
    }
}
