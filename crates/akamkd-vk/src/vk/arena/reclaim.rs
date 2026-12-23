//! Reclaim only completely free Vulkan chunks. Taking a free page can never
//! create another empty chunk, so an unchanged or shrinking free list is cheap.
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Scan {
    checked_spare: Option<usize>,
    smallest: Option<usize>,
}

impl Scan {
    pub(super) fn stock(&mut self, pages: usize) {
        if pages != 0 {
            // A stale lower bound after retirement is conservative.
            self.smallest = Some(self.smallest.map_or(pages, |n| n.min(pages)));
            self.returned();
        }
    }

    pub(super) fn returned(&mut self) {
        self.checked_spare = None;
    }

    pub(super) fn take<P>(
        &mut self,
        chunks: &mut HashMap<u64, usize>,
        free: &mut Vec<P>,
        keep: usize,
        memory: impl Fn(&P) -> u64,
    ) -> Vec<u64> {
        if chunks.len() <= keep || self.checked_spare.is_some_and(|n| keep >= n) {
            return Vec::new();
        }
        self.checked_spare = Some(keep);
        if free.len() / self.smallest.unwrap_or(1) <= keep {
            return Vec::new();
        }

        let mut counts = HashMap::<u64, usize>::with_capacity(chunks.len().min(free.len()));
        for piece in free.iter() {
            *counts.entry(memory(piece)).or_default() += 1;
        }
        let mut empty: Vec<_> = counts.into_iter()
            .filter_map(|(id, count)| (chunks.get(&id) == Some(&count)).then_some(id))
            .collect();
        if empty.len() <= keep {
            return Vec::new();
        }
        // Keep the same handles as the original sorted policy.
        empty.sort_unstable();
        empty.truncate(empty.len() - keep);
        for id in &empty {
            chunks.remove(id);
        }
        free.retain(|p| empty.binary_search(&memory(p)).is_err());
        empty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_flushes_skip_page_walks_and_smaller_reserves_rescan() {
        let mut scan = Scan::default();
        let mut chunks = HashMap::from([(1, 2), (2, 2), (3, 2)]);
        scan.stock(2);
        let mut free = vec![3, 1, 2, 3, 1];
        assert_eq!(scan.take(&mut chunks, &mut free, 1, |x| *x), [1]);
        assert_eq!(free, [3, 2, 3]);
        for _ in 0..1000 {
            assert!(scan.take(&mut chunks, &mut free, 1, |_| panic!("unexpected rescan")).is_empty());
        }
        assert_eq!(scan.take(&mut chunks, &mut free, 0, |x| *x), [3]);
        free.push(2);
        scan.returned();
        assert_eq!(scan.take(&mut chunks, &mut free, 0, |x| *x), [2]);
        assert!(free.is_empty() && chunks.is_empty());
    }

    #[test]
    fn varying_page_counts_match_a_full_rescan() {
        let mut scan = Scan::default();
        let mut chunks = HashMap::new();
        let mut free = Vec::new();
        let mut busy = Vec::new();
        let mut seed = 123456789u32;
        for i in 1..=5000u64 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            match seed >> 29 {
                0 => {
                    let n = 1 + (seed as usize % 9);
                    scan.stock(n);
                    chunks.insert(i, n);
                    free.extend(std::iter::repeat_n(i, n));
                }
                1..=4 if !free.is_empty() => busy.push(free.pop().unwrap()),
                _ if !busy.is_empty() => {
                    free.push(busy.swap_remove(seed as usize % busy.len()));
                    scan.returned();
                }
                _ => {}
            }
            let keep = (seed >> 13) as usize % 4;
            let mut expected = Vec::new();
            for (&id, &total) in &chunks {
                if free.iter().filter(|&&v| v == id).count() == total {
                    expected.push(id);
                }
            }
            expected.sort_unstable();
            expected.truncate(expected.len().saturating_sub(keep));
            let remaining: Vec<_> = free.iter().copied().filter(|v| !expected.contains(v)).collect();
            assert_eq!(scan.take(&mut chunks, &mut free, keep, |x| *x), expected);
            assert_eq!(free, remaining);
            assert!(busy.iter().all(|v| chunks.contains_key(v)));
        }
    }
}
