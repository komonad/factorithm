//! Enumerate translations of occupied footprints inside an interface.
//! An exposed contact is part of the footprint. Empty routing space inside
//! the bounding rectangle is available to other blocks.
use crate::board::{Board, P};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
pub(crate) struct Silhouette {
    cells: Vec<P>,
    lo: P,
    hi: P,
    west: Option<i32>,
    east: Option<i32>,
}

impl Silhouette {
    pub(crate) fn read(b: &Board, contacts: impl IntoIterator<Item = P>) -> Option<Self> {
        let cells = b
            .occ
            .keys()
            .chain(&b.reserved)
            .copied()
            .chain(contacts)
            .collect::<BTreeSet<_>>();
        let mut lo = *cells.first()?;
        let mut hi = lo;
        for &p in &cells {
            lo = P(lo.0.min(p.0), lo.1.min(p.1));
            hi = P(hi.0.max(p.0), hi.1.max(p.1));
        }
        let mut west = None;
        let mut east = None;
        for &(p, _, out) in &b.ports {
            let edge = if out { &mut east } else { &mut west };
            let limit = if out { hi.0 } else { lo.0 };
            if p.0 != limit {
                return None;
            }
            *edge = Some(p.0);
        }
        Some(Self {
            cells: cells.into_iter().collect(),
            lo,
            hi: hi + P(1, 1),
            west,
            east,
        })
    }

    fn runs(&self) -> Vec<(i32, i32, i32)> {
        let mut cells = self.cells.clone();
        cells.sort_unstable_by_key(|p| (p.1, p.0));
        let mut runs = vec![];
        for P(x, y) in cells {
            match runs.last_mut() {
                Some((row, _, end)) if *row == y && *end == x - 1 => *end = x,
                _ => runs.push((y, x, x)),
            }
        }
        runs
    }

    fn columns(&self, width: i32) -> std::ops::RangeInclusive<i32> {
        let left = self.west.map(|x| -x);
        let right = self.east.map(|x| width - 1 - x);
        let min = left.unwrap_or(1 - self.lo.0);
        let max = right.unwrap_or(width - 1 - self.hi.0);
        min.max(right.unwrap_or(min))..=max.min(left.unwrap_or(max))
    }

    pub(crate) fn width(&self) -> i32 {
        (self.hi - self.lo).0 + i32::from(self.west.is_none()) + i32::from(self.east.is_none())
    }
}

#[derive(Default, Clone, Debug, serde::Serialize)]
pub(crate) struct Survey {
    pub lower_height: i32,
    pub height: i32,
    pub domains: Vec<usize>,
    pub partials: usize,
    pub collisions: usize,
    pub complete: usize,
    pub exhausted: bool,
}

struct Mask {
    lo: P,
    width: usize,
    height: usize,
    bits: Vec<bool>,
}

impl Mask {
    // The forbidden translations for B are A - B. Testing this set
    // preserves holes, unlike a bounding-box separation constraint.
    fn new(a: &Silhouette, b: &Silhouette) -> Self {
        let lo = a.lo - b.hi + P(1, 1);
        let size = a.hi - b.lo - lo;
        let width = size.0 as usize;
        let height = size.1 as usize;
        let mut bits = vec![false; width * height];
        let other = b.runs();
        // Every pair of closed runs contributes a single closed interval
        // of forbidden offsets, including their two end contacts.
        for (y, x0, x1) in a.runs() {
            for &(v, u0, u1) in &other {
                let base = (y - v - lo.1) as usize * width;
                let l = base + (x0 - u1 - lo.0) as usize;
                let r = base + (x1 - u0 - lo.0) as usize;
                bits[l..=r].fill(true);
            }
        }
        Self {
            lo,
            width,
            height,
            bits,
        }
    }
    fn overlaps(&self, relative: P) -> bool {
        let delta = relative - self.lo;
        let x = delta.0 as usize;
        let y = delta.1 as usize;
        x < self.width && y < self.height && self.bits[x + self.width * y]
    }
}

pub(crate) struct Space {
    forms: Vec<Silhouette>,
    width: i32,
    order: Vec<usize>,
    conflicts: BTreeMap<(usize, usize), Mask>,
    pub lower: i32,
}

impl Space {
    pub(crate) fn new(forms: Vec<Silhouette>, width: i32) -> Option<Self> {
        if forms.is_empty() || width < 3 {
            return None;
        }
        let mut height = 0;
        let mut area = 0;
        let mut density = vec![0; width as usize];
        for s in &forms {
            let xs = s.columns(width);
            if s.width() > width || xs.is_empty() {
                return None;
            }
            height = height.max((s.hi - s.lo).1);
            area += s.cells.len() as i32;
            if xs.start() == xs.end() {
                for q in &s.cells {
                    density[(q.0 + xs.start()) as usize] += 1;
                }
            }
        }
        let lower = height
            .max((area + width - 1) / width)
            .max(*density.iter().max()?);
        let mut order = (0..forms.len()).collect::<Vec<_>>();
        order.sort_by_key(|&i| {
            let s = &forms[i];
            (
                s.columns(width).count(),
                std::cmp::Reverse((s.hi - s.lo).1),
                std::cmp::Reverse(s.cells.len()),
            )
        });
        let mut conflicts = BTreeMap::new();
        for (depth, &i) in order.iter().enumerate() {
            for &j in &order[..depth] {
                conflicts.insert((j, i), Mask::new(&forms[j], &forms[i]));
            }
        }
        Some(Self {
            forms,
            width,
            order,
            conflicts,
            lower,
        })
    }

    pub(crate) fn enumerate(
        &self,
        height: i32,
        limit: usize,
        mut visit: impl FnMut(&[P]),
    ) -> Survey {
        let mut stats = Survey {
            lower_height: self.lower,
            height,
            ..Survey::default()
        };
        let domains = self
            .forms
            .iter()
            .map(|s| {
                (0..=height - (s.hi - s.lo).1)
                    .flat_map(|y| s.columns(self.width).map(move |x| P(x, y - s.lo.1)))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        stats.domains = domains.iter().map(Vec::len).collect();
        if height < self.lower {
            stats.exhausted = true;
            return stats;
        }
        let mut at = vec![P::default(); self.forms.len()];
        let mut walk = Walk {
            space: self,
            domains: &domains,
            stats: &mut stats,
            limit,
            visit: &mut visit,
        };
        walk.descend(0, &mut at);
        stats.exhausted = stats.complete < limit;
        stats
    }
}

struct Walk<'a, F: FnMut(&[P])> {
    space: &'a Space,
    domains: &'a [Vec<P>],
    stats: &'a mut Survey,
    limit: usize,
    visit: &'a mut F,
}
impl<F: FnMut(&[P])> Walk<'_, F> {
    fn descend(&mut self, d: usize, at: &mut [P]) {
        let Some(&i) = self.space.order.get(d) else {
            (self.visit)(at);
            self.stats.complete += 1;
            return;
        };
        let prev = &self.space.order[..d];
        for &p in &self.domains[i] {
            if self.stats.complete >= self.limit {
                return;
            }
            self.stats.partials += 1;
            if prev
                .iter()
                .any(|&j| self.space.conflicts[&(j, i)].overlaps(p - at[j]))
            {
                self.stats.collisions += 1;
                continue;
            }
            at[i] = p;
            self.descend(d + 1, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::E;
    fn shape(cells: &[P]) -> Silhouette {
        Silhouette::read(&Board::default(), cells.iter().copied()).unwrap()
    }

    #[test]
    fn run_differences_match_pairwise_collisions() {
        let a = shape(&[P(-5, -1), P(-4, -1), P(-2, 0), P(0, -1), P(1, -1), P(2, -1)]);
        let b = shape(&[P(2, -4), P(1, -4), P(1, 0), P(2, 0), P(5, 0)]);
        let mask = Mask::new(&a, &b);
        for x in -13..=7 {
            for y in -6..=7 {
                let offset = P(x, y);
                assert_eq!(
                    mask.overlaps(offset),
                    b.cells.iter().any(|q| a.cells.contains(&(*q + offset)))
                );
            }
        }
    }

    #[test]
    fn complementary_silhouettes_share_rows() {
        let a = shape(&[P(0, 0), P(1, 0), P(0, 1)]);
        let b = shape(&[P(1, 0), P(0, 1), P(1, 1)]);
        let space = Space::new(vec![a, b], 5).unwrap();
        let mut hits = vec![];
        let stats = space.enumerate(2, 100, |at| hits.push(at.to_vec()));
        assert_eq!(hits, [vec![P(1, 0), P(2, 0)]]);
        assert!(stats.exhausted);
        assert_eq!(stats.lower_height, 2);
        assert_eq!(stats.domains, [2, 2]);
        assert!(stats.collisions > 0);
    }

    #[test]
    fn output_location_and_pickup_are_obligations() {
        let mut board = Board::default();
        board.belt(P(-1, 0), E).unwrap();
        board.port(P(0, 0), "coal", true).unwrap();
        let free = Silhouette::read(&board, []).unwrap();
        let hand = Silhouette::read(&board, [P(-2, 0)]).unwrap();
        let point = shape(&[P(0, 0)]);
        for (template, n) in [(free, 1), (hand, 0)] {
            let space = Space::new(vec![template, point.clone()], 4).unwrap();
            assert_eq!(
                space
                    .enumerate(1, 100, |at| assert_eq!(at[0], P(3, 0)))
                    .complete,
                n
            );
        }
    }
}
