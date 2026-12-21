use super::{Layout, P};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Runs {
    pub score: i64,
    pub longest: i64,
    pub pairs: usize,
}

/// Parallel hands share a line normal to their pickup direction.
pub(super) fn arms(arms: &BTreeSet<(P, u8)>) -> Runs {
    let mut value = Runs::default();
    for &(p, d) in arms {
        let step = if d % 2 == 0 { P(2, 0) } else { P(0, 2) };
        if arms.contains(&(p - step, d)) {
            continue;
        }
        let mut n = 1;
        let mut end = p;
        while arms.contains(&(end + step, d)) {
            end = end + step;
            n += 1;
        }
        value.score += n * n;
        value.longest = value.longest.max(n);
        value.pairs += n as usize / 2;
    }
    value
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Span {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

impl Span {
    fn touches(self, next: Self, bridges: &BTreeSet<(i32, i32, i32)>) -> bool {
        if self.right == next.left {
            return true;
        }
        // An inserter in the gap must reach both machines, and its line
        // of travel must cross their shared transverse span.
        let low = self.top.max(next.top);
        let high = self.bottom.min(next.bottom);
        matches!(next.left.checked_sub(self.right), Some(2 | 6))
            && high > low + 1
            && bridges
                .range((self.right, next.left, low + 1)..(self.right, next.left, high))
                .next()
                .is_some()
    }
}

pub(super) fn machines(layout: &Layout) -> Runs {
    let mut result = Runs {
        score: layout.machines.len() as i64,
        ..Runs::default()
    };
    for horizontal in [true, false] {
        let orient = |p: P| if horizontal { p } else { P(p.1, p.0) };
        let mut spans = layout
            .machines
            .iter()
            .map(|&(p, size)| {
                let P(x, y) = orient(p);
                let P(w, h) = orient(size);
                Span {
                    left: x - w,
                    right: x + w,
                    top: y - h,
                    bottom: y + h,
                }
            })
            .collect::<Vec<_>>();
        let mut bridges = BTreeSet::new();
        for &(p, d) in &layout.arms {
            if (d % 2 == 1) == horizontal {
                let P(x, y) = orient(p);
                let radius = if layout.long.contains(&p) { 3 } else { 1 };
                bridges.insert((x - radius, x + radius, y));
            }
        }
        // Touching machines can line up on a common edge or center line.
        // A run with identical cross-sections appears in all three passes.
        for axis in 0..4 {
            let key = |s: Span| match axis {
                0 => (i64::from(s.top), 0),
                1 => (i64::from(s.bottom), 0),
                2 => (i64::from(s.top) + i64::from(s.bottom), 0),
                _ => (i64::from(s.top), s.bottom),
            };
            spans.sort_unstable_by_key(|&s| (key(s), s.left));
            let mut n = 0;
            for (i, &span) in spans.iter().enumerate() {
                if i == 0 || key(span) != key(spans[i - 1]) || !spans[i - 1].touches(span, &bridges)
                {
                    n = 0;
                }
                result.score += if axis == 3 { -4 * n } else { 2 * n };
                n += 1;
                result.longest = result.longest.max(n);
            }
        }
    }
    result
}
