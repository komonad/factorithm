//! Multi-source least-cost paths from the exposed faces of the heating towers.
//! Every device needs one contact in its one-tile perimeter, including corners.

use super::{sources, Crossings};
use crate::board::*;
use crate::catalog::data;
use crate::plan::Answer;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};

pub(super) struct Network {
    pub tree: BTreeSet<P>,
    pub displace: BTreeSet<P>,
}

pub(super) struct Grid {
    size: P,
    costs: Vec<u32>,
    roots: BTreeSet<P>,
    devices: Vec<(P, Vec<P>)>,
    cover: Vec<Vec<usize>>,
    movable: BTreeSet<P>,
}

impl Grid {
    pub fn new(
        b: &Board,
        size: P,
        options: &Crossings,
        guard: &BTreeSet<P>,
        extra: &[P],
        movable: BTreeSet<P>,
    ) -> Self {
        let (mut roots, mut hot) = sources(b);
        for e in &b.entities {
            if e.name == HEAT {
                hot.insert(e.pos);
                roots.extend(e.pos.neighbors());
            }
        }
        let cells = size.area() as usize;
        let mut costs = vec![0; cells];
        let penalty = ((size.0 + size.1) * 4) as u32;
        for p in rect(P(1, 0), P(size.0 - 1, size.1)) {
            costs[p.index(size.0)] = if guard.contains(&p) || b.heat_clearance.contains(&p) {
                0
            } else if !b.occ.contains_key(&p) {
                1
            } else if options.allows(p) {
                6
            } else if movable.contains(&p) {
                penalty
            } else {
                0
            };
        }
        let mut devices = Vec::new();
        let mut cover = vec![Vec::new(); cells];
        let mut add = |center, mut sites: Vec<P>| {
            if sites.iter().any(|p| hot.contains(p)) {
                return;
            }
            sites.retain(|&p| p.inside(size) && costs[p.index(size.0)] > 0);
            for &p in &sites {
                cover[p.index(size.0)].push(devices.len());
            }
            devices.push((center, sites));
        };
        for e in &b.entities {
            if data().heat_watts.get(&e.name).is_some_and(|v| *v > 0.) {
                add(e.pos, e.contact().collect());
            }
        }
        for &p in extra {
            add(p, square(p, 3).collect());
        }
        for t in &b.tunnels {
            if t.layer != 3 && !b.filters_lanes(t) && !t.inside().any(|p| b.occ.contains_key(&p)) {
                add(t.a, t.inside().collect());
            }
        }
        Self {
            size,
            costs,
            roots,
            devices,
            cover,
            movable,
        }
    }

    fn paths(&self) -> (Vec<u64>, Vec<P>) {
        let mut distances = vec![u64::MAX; self.costs.len()];
        let mut previous = vec![P(0, 0); self.costs.len()];
        let mut queue = BinaryHeap::new();
        let w = self.size.0;
        for &p in &self.roots {
            if !p.inside(self.size) {
                continue;
            }
            let i = p.index(w);
            if self.costs[i] > 0 {
                distances[i] = u64::from(self.costs[i]);
                queue.push(Reverse((distances[i], p)));
                previous[i] = p;
            }
        }
        while let Some(Reverse((cost, p))) = queue.pop() {
            for q in p.neighbors() {
                if !q.inside(self.size) {
                    continue;
                }
                let i = q.index(w);
                // All incoming edges have the same cost, so the first settled
                // predecessor is always optimal for this tile.
                if self.costs[i] == 0 || distances[i] != u64::MAX {
                    continue;
                }
                distances[i] = cost + u64::from(self.costs[i]);
                previous[i] = p;
                queue.push(Reverse((distances[i], q)));
            }
        }
        (distances, previous)
    }

    fn connect(&self) -> Answer<Network> {
        let (dist, prev) = self.paths();
        let w = self.size.0;
        let mut taken = vec![0; self.devices.len()];
        let mut tree = BTreeSet::new();
        let mut displace = BTreeSet::new();
        let mut desired = Vec::new();
        for (id, (center, sites)) in self.devices.iter().enumerate() {
            let best = sites
                .iter()
                .filter_map(|&p| {
                    let i = p.index(w);
                    (dist[i] != u64::MAX).then_some((dist[i], Reverse(self.cover[i].len()), p))
                })
                .min();
            if let Some((cost, _, p)) = best {
                desired.push((cost, p, id));
            } else if self.movable.contains(center) {
                displace.insert(*center);
            } else {
                return Err(format!("热管无法接近 {center:?}"));
            }
        }
        // Join distant consumers first so nearer ones can share a trunk.
        desired.sort_unstable();
        for (_, mut p, id) in desired.into_iter().rev() {
            if taken[id] > 0 {
                continue;
            }
            while tree.insert(p) {
                let i = p.index(w);
                for &consumer in &self.cover[i] {
                    taken[consumer] += 1;
                }
                if prev[i] == p {
                    break;
                }
                p = prev[i];
            }
        }
        let mut tips = tree.iter().copied().collect::<Vec<_>>();
        tips.sort_unstable_by_key(|p| Reverse(dist[p.index(w)]));
        let mut tips = VecDeque::from(tips);
        while let Some(p) = tips.pop_front() {
            let cover = &self.cover[p.index(w)];
            if !tree.contains(&p) || cover.iter().any(|&i| taken[i] == 1) {
                continue;
            }
            let mut neighbors = p.neighbors().into_iter().filter(|q| tree.contains(q));
            let first = neighbors.next();
            if neighbors.next().is_some() || (first.is_some() && self.roots.contains(&p)) {
                continue;
            }
            tree.remove(&p);
            for &i in cover {
                taken[i] -= 1;
            }
            tips.extend(first);
        }
        Ok(Network { tree, displace })
    }

    /// An isolated heat contact may have only one possible crossing. Delay
    /// forbidding cuts until other branches have had a chance to detour.
    pub fn priced(mut self, options: &Crossings) -> Answer<Network> {
        let penalty = ((self.size.0 + self.size.1) * 20) as u32;
        let mut priority = BTreeMap::<P, u32>::new();
        for _ in 0..self.devices.len().clamp(6, 24) {
            let mut plan = self.connect()?;
            for &p in &plan.tree {
                if self.costs[p.index(self.size.0)] >= penalty && options.allows(p) {
                    *priority.entry(p).or_default() += 1;
                }
            }
            let conflicts = options.prioritized(&plan.tree, &priority);
            if conflicts.is_empty() {
                plan.displace.extend(
                    plan.tree
                        .intersection(&self.movable)
                        .filter(|&&p| !options.allows(p)),
                );
                return Ok(plan);
            }
            for p in conflicts {
                let i = p.index(self.size.0);
                self.costs[i] = self.costs[i].saturating_add(penalty);
            }
            for (&p, &n) in &priority {
                if n > 10 && self.movable.contains(&p) {
                    self.costs[p.index(self.size.0)] = 0;
                }
            }
        }
        Err("地下带的取放口与热管存在冲突".into())
    }

    pub fn plan(mut self, options: &Crossings) -> Answer<Network> {
        let mut reroute = BTreeSet::new();
        for _ in 0..self.devices.len().clamp(6, 32) {
            let mut plan = self.connect()?;
            let conflicts = options.conflicts(&plan.tree);
            if conflicts.is_empty() {
                plan.displace.extend(
                    plan.tree
                        .intersection(&self.movable)
                        .filter(|&&p| !options.allows(p) || reroute.contains(&p)),
                );
                return Ok(plan);
            }
            for p in conflicts {
                self.costs[p.index(self.size.0)] = if self.movable.contains(&p) && reroute.insert(p)
                {
                    ((self.size.0 + self.size.1) * 4) as u32
                } else {
                    0
                };
            }
        }
        Err("地下带的取放口与热管存在冲突".into())
    }
}
