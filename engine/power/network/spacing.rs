//! Re-cover a cluster as a unit. A pole's exclusive loads can move to
//! several different sites, even when no one-site replacement is legal.
use super::{Cover, Network, Pads};
use std::cmp::Reverse;

pub(super) const CLEAR: i32 = 9;

/// Count pairs on the board, independently of which copper edges are used.
/// Keep close sites legal for receivers with few available footprints.
pub(super) fn penalty(square: i32) -> usize {
    let deficit = (CLEAR - square).max(0) as usize;
    deficit * deficit + 64 * usize::from(square <= 4)
}

struct Window<'a> {
    pads: &'a Pads,
    fixed: usize,
    rows: Vec<usize>,
    best: (usize, usize),
    solution: Vec<usize>,
    remaining: usize,
    cost: Vec<usize>,
}

impl Window<'_> {
    fn visit(&mut self, c: &mut Cover, energy: usize) {
        let n = c.sites.len() - self.fixed;
        if self.remaining == 0 || (n, energy) >= self.best {
            return;
        }
        self.remaining -= 1;
        let pads = self.pads;
        let scarce = self
            .rows
            .iter()
            .copied()
            .filter(|&k| c.hits[k] == 0)
            .min_by_key(|&k| pads.rows[k].iter().filter(|&&i| c.blocked[i] == 0).count());
        let Some(k) = scarce else {
            if !c.sites.is_empty() && Network::new(pads, c).count == 1 {
                self.best = (n, energy);
                self.solution.clear();
                self.solution.extend_from_slice(&c.sites[self.fixed..]);
            }
            return;
        };
        if (n + 1, energy) >= self.best {
            return;
        }
        let mut choices = Vec::new();
        for &i in &pads.rows[k] {
            if c.blocked[i] != 0 {
                continue;
            }
            let gain = pads.covers[i].iter().filter(|&&j| c.hits[j] == 0).count();
            let p = pads.sites[i];
            let cost = self.cost[i]
                + c.sites[self.fixed..]
                    .iter()
                    .map(|&v| penalty(pads.spacing(p.square(pads.sites[v]))))
                    .sum::<usize>();
            if (n + 1, energy + cost) < self.best {
                choices.push((Reverse(gain), cost, i));
            }
        }
        choices.sort_unstable();
        // Branches partition covers by their first selected site in this row.
        let mut used = 0;
        for &(_, cost, i) in &choices {
            if self.remaining == 0 {
                break;
            }
            c.add(pads, i);
            self.visit(c, energy + cost);
            c.remove(pads, c.sites.len() - 1);
            c.blocked[i] += 1;
            used += 1;
        }
        for &(_, _, i) in &choices[..used] {
            c.blocked[i] -= 1;
        }
    }
}

fn exchange(pads: &Pads, c: &mut Cover, removed: &[usize], budget: usize) -> bool {
    for &u in removed {
        let index = c.sites.iter().position(|&i| i == u).unwrap();
        c.remove(pads, index);
    }
    let rows = c
        .hits
        .iter()
        .enumerate()
        .filter_map(|(k, &n)| (n == 0).then_some(k))
        .collect::<Vec<_>>();
    let mut cost = vec![usize::MAX; pads.sites.len()];
    for &u in rows.iter().flat_map(|&k| &pads.rows[k]).chain(removed) {
        if cost[u] == usize::MAX {
            cost[u] = c
                .sites
                .iter()
                .map(|&v| penalty(pads.spacing(pads.sites[u].square(pads.sites[v]))))
                .sum();
        }
    }
    let energy = removed
        .iter()
        .enumerate()
        .map(|(i, &u)| {
            cost[u]
                + removed[..i]
                    .iter()
                    .map(|&v| penalty(pads.spacing(pads.sites[u].square(pads.sites[v]))))
                    .sum::<usize>()
        })
        .sum();
    let mut window = Window {
        pads,
        fixed: c.sites.len(),
        rows,
        best: (removed.len(), energy),
        solution: removed.to_vec(),
        remaining: budget,
        cost,
    };
    window.visit(c, 0);
    for &u in &window.solution {
        c.add(pads, u);
    }
    window.best < (removed.len(), energy)
}

pub(super) fn improve(pads: &Pads, c: &mut Cover) {
    let n = c.sites.len();
    let budget = (100_000 / n.max(1)).clamp(80, 2000);
    for width in [3, 5, 7] {
        let mut order = c.sites.clone();
        order.sort_by_cached_key(|&u| {
            let near = c
                .sites
                .iter()
                .filter(|&&v| v != u)
                .map(|&v| pads.sites[u].square(pads.sites[v]))
                .min();
            (near, u)
        });
        for u in order {
            if c.sites.len() < 2 || !c.sites.contains(&u) {
                continue;
            }
            let mut region = c.sites.clone();
            region.sort_unstable_by_key(|&v| (pads.sites[u].square(pads.sites[v]), v));
            region.truncate(width);
            if width > 5 && pads.spacing(pads.sites[u].square(pads.sites[region[1]])) >= CLEAR {
                continue;
            }
            exchange(pads, c, &region, budget);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::P;

    fn coupled(range: i32) -> Pads {
        // Two pairs satisfy all four loads. No solution changes a single site.
        Pads {
            preference: Default::default(),
            sites: vec![P(0, 0), P(1, 0), P(-1, 0), P(3, 0)],
            rows: vec![vec![0, 2], vec![1, 3], vec![0, 3], vec![1, 2]],
            covers: vec![vec![0, 2], vec![1, 3], vec![0, 3], vec![1, 2]],
            overlaps: (0..4).map(|i| vec![i]).collect(),
            initial: vec![0, 1],
            range,
            ranges: Vec::new(),
            align: false,
            cost: vec![0; 4],
        }
    }

    #[test]
    fn exclusive_loads_can_change_owners_together() {
        let pads = coupled(16);
        let mut cover = Cover::new(&pads, &pads.initial);
        assert!(!exchange(&pads, &mut cover, &[0], 30));
        assert!(!exchange(&pads, &mut cover, &[1], 30));
        improve(&pads, &mut cover);
        cover.sites.sort_unstable();
        assert_eq!(cover.sites, [2, 3]);
        assert_eq!(cover.blocked, [0, 0, 1, 1]);
        assert_eq!(cover.hits, [1; 4]);
        assert_eq!(Network::new(&pads, &cover).count, 1);
    }

    #[test]
    fn spacing_preserves_reach_and_footprint_constraints() {
        for mut pads in [coupled(15), coupled(16)] {
            if pads.range == 16 {
                pads.overlaps[2].push(3);
                pads.overlaps[3].push(2);
            }
            let mut cover = Cover::new(&pads, &pads.initial);
            improve(&pads, &mut cover);
            cover.sites.sort_unstable();
            assert_eq!(cover.sites, [0, 1]);
            assert_eq!(cover.hits, [1; 4]);
            assert_eq!(cover.blocked, [1, 1, 0, 0]);
        }
    }
}
