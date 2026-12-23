use std::time::{Duration, Instant};

/// Keep recent transfers warm. Only idle host blocks enter the iterator.
/// Retire at most two oldest blocks per maintenance pass, without allocating.
pub(super) fn select(
    available: u64,
    now: Instant,
    blocks: impl Iterator<Item = (usize, Instant)>,
) -> [Option<usize>; 2] {
    const GIB: u64 = 1 << 30;
    let (keep, age) = if available < GIB {
        (0, 6)
    } else if available < 4 * GIB {
        (1, 15)
    } else {
        (3, 45)
    };
    let mut count = 0usize;
    let mut oldest: [Option<(Instant, usize)>; 2] = [None; 2];
    for (id, since) in blocks {
        count += 1;
        if now.saturating_duration_since(since) < Duration::from_secs(age) {
            continue;
        }
        let candidate = (since, id);
        if oldest[0].is_none_or(|first| candidate < first) {
            oldest[1] = oldest[0];
            oldest[0] = Some(candidate);
        } else if oldest[1].is_none_or(|second| candidate < second) {
            oldest[1] = Some(candidate);
        }
    }
    let excess = count.saturating_sub(keep);
    std::array::from_fn(|i| oldest[i].filter(|_| i < excess).map(|(_, id)| id))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_oldest_idle_blocks_are_selected_with_a_bounded_batch() {
        let t = Instant::now();
        let now = t + Duration::from_secs(60);
        let blocks = [(4, t + Duration::from_secs(3)), (9, t), (5, now), (2, t)];
        assert_eq!(select(0, now, blocks.into_iter()), [Some(2), Some(9)]);
        assert_eq!(select(8 << 30, now, blocks.into_iter()), [Some(2), None]);
        assert_eq!(select(8 << 30, now, blocks[..3].iter().copied()), [None, None]);
    }

    #[test]
    fn pressure_never_retires_a_recently_reused_block() {
        let t = Instant::now();
        let block = [(1, t)];
        assert_eq!(select(0, t + Duration::from_secs(5), block.into_iter()), [None, None]);
        assert_eq!(select(0, t + Duration::from_secs(6), block.into_iter()), [Some(1), None]);
        assert_eq!(select(2 << 30, t + Duration::from_secs(60), block.into_iter()), [None, None]);
    }
}
