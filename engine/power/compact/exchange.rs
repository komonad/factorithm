//! Exact one- and two-site covers for the loads unique to a local group.
//! Copper reach is checked against the remaining connected components.
use super::{Box2, Demand};
use crate::{
    board::{rect, Board, P},
    power::{free, frontage, Grid},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Site {
    cost: usize,
    loads: Vec<usize>,
}

struct Cover<'a> {
    sites: BTreeMap<P, Site>,
    locations: Vec<Vec<P>>,
    count: Vec<usize>,
    active: BTreeSet<P>,
    neighbors: BTreeMap<P, Vec<P>>,
    grid: &'a Grid<'a>,
}

impl Cover<'_> {
    fn erase(&mut self, p: P) {
        self.active.remove(&p);
        for &load in &self.sites[&p].loads {
            self.count[load] -= 1;
        }
        for q in self.neighbors.remove(&p).unwrap() {
            self.neighbors.get_mut(&q).unwrap().retain(|&r| r != p);
        }
    }
    fn insert(&mut self, p: P) {
        let adjacent = self
            .active
            .iter()
            .copied()
            .filter(|&q| self.grid.linked(p, q))
            .collect::<Vec<_>>();
        for &q in &adjacent {
            self.neighbors.get_mut(&q).unwrap().push(p);
        }
        self.neighbors.insert(p, adjacent);
        self.active.insert(p);
        for &load in &self.sites[&p].loads {
            self.count[load] += 1;
        }
    }

    fn components(&self) -> Vec<Vec<P>> {
        let mut remaining = self.active.clone();
        let mut groups = Vec::new();
        while let Some(p) = remaining.pop_first() {
            let mut seen = vec![p];
            let mut j = 0;
            while j < seen.len() {
                for &q in &self.neighbors[&seen[j]] {
                    if remaining.remove(&q) {
                        seen.push(q);
                    }
                }
                j += 1;
            }
            groups.push(seen);
        }
        groups
    }

    fn replace(&mut self, old: &[P]) {
        if !old.iter().all(|p| self.active.contains(p)) {
            return;
        }
        let mut best = old.to_vec();
        let mut price = old.iter().map(|p| self.sites[p].cost).sum::<usize>();
        for &p in old {
            self.erase(p);
        }
        let mut missing = old
            .iter()
            .flat_map(|p| self.sites[p].loads.iter().copied())
            .filter(|&j| self.count[j] == 0)
            .collect::<Vec<_>>();
        missing.sort_unstable();
        missing.dedup();
        if !missing.is_empty() && missing.len() < 128 {
            missing.sort_by_key(|&j| self.locations[j].len());
            let mut cover = BTreeMap::<P, u128>::new();
            for (bit, &j) in missing.iter().enumerate() {
                for &p in &self.locations[j] {
                    *cover.entry(p).or_default() |= 1u128 << bit;
                }
            }
            let mut groups = None;
            let mut reach = BTreeMap::<P, (u128, u128)>::new();
            let mut links = |p: P| {
                *reach.entry(p).or_insert_with(|| {
                    let comps = groups.get_or_insert_with(|| self.components());
                    if comps.len() >= 127 {
                        return (0, 1);
                    }
                    let mask = comps
                        .iter()
                        .enumerate()
                        .fold(0u128, |mask, (i, component)| {
                            if component.iter().any(|&q| self.grid.linked(p, q)) {
                                mask | (1 << i)
                            } else {
                                mask
                            }
                        });
                    (mask, (1 << comps.len()) - 1)
                })
            };
            let all = (1u128 << missing.len()) - 1;
            for &p in &self.locations[missing[0]] {
                let cp = self.sites[&p].cost;
                let residual = all & !cover[&p];
                if residual == 0 {
                    if cp < price {
                        let (lp, m) = links(p);
                        if lp == m {
                            best = vec![p];
                            price = cp;
                        }
                    }
                    continue;
                }
                if cp + 100 >= price {
                    continue;
                }
                for &q in &self.locations[missing[residual.trailing_zeros() as usize]] {
                    if cover[&q] & residual != residual {
                        continue;
                    }
                    let c = cp + self.sites[&q].cost;
                    if c >= price {
                        continue;
                    }
                    let (lp, m) = links(p);
                    let (lq, _) = links(q);
                    if lp | lq == m && (lp & lq != 0 || self.grid.linked(p, q)) {
                        best = vec![p, q];
                        price = c;
                    }
                }
            }
        }
        for p in best {
            self.insert(p);
        }
    }
}

pub(super) fn improve(
    b: &Board,
    size: P,
    body: &Box2,
    grid: &Grid,
    loads: &[Demand],
    fixed: &BTreeSet<P>,
    active: &mut BTreeSet<P>,
) {
    if !(3..=384).contains(&active.len()) {
        return;
    }
    let mut state = Cover {
        sites: BTreeMap::new(),
        locations: vec![vec![]; loads.len()],
        count: vec![0; loads.len()],
        active: BTreeSet::new(),
        neighbors: BTreeMap::new(),
        grid,
    };
    let cost = |p| 100 + [66, 30, 4, 0][frontage(b, p)];
    for &p in active.iter() {
        state.sites.insert(
            p,
            Site {
                cost: cost(p),
                loads: vec![],
            },
        );
    }
    for (j, load) in loads.iter().enumerate() {
        for p in rect(load.locations.lo, load.locations.hi) {
            if !(active.contains(&p) || body.contains(p) && free(b, size, p, 1)) {
                continue;
            }
            state.locations[j].push(p);
            state
                .sites
                .entry(p)
                .or_insert_with(|| Site {
                    cost: cost(p),
                    loads: vec![],
                })
                .loads
                .push(j);
        }
    }
    for &p in active.iter() {
        state.insert(p);
    }
    let mut schedule = state
        .active
        .iter()
        .filter(|&p| !fixed.contains(p))
        .copied()
        .collect::<Vec<_>>();
    schedule.sort_by_key(|p| std::cmp::Reverse(state.sites[p].cost));
    for p in schedule {
        let Some(neighbors) = state.neighbors.get(&p) else {
            continue;
        };
        let mut near = neighbors
            .iter()
            .copied()
            .filter(|q| !fixed.contains(q))
            .collect::<Vec<_>>();
        near.sort_by_key(|&q| q.square(p));
        near.truncate(6);
        for (i, &q) in near.iter().enumerate() {
            state.replace(&[p, q]);
            for &z in &near[..i] {
                state.replace(&[p, q, z]);
            }
        }
    }
    *active = state.active;
}
