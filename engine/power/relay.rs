//! Shortest relay paths through the graph of physically available pole pads.

use super::{clearance::Clearance, free, Grid};
use crate::board::*;
use crate::plan::Answer;
use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap};

struct Network<'a> {
    nodes: &'a [(P, usize)],
    components: &'a [usize],
    start: usize,
}

impl Network<'_> {
    /// The next relay may have to lead away from the nearest component.
    /// Query all reachable pads before committing an intermediate node.
    fn path(&self, grid: &Grid, size: P, costs: &[i32]) -> Option<Vec<P>> {
        let mut queue = BinaryHeap::new();
        let mut dist = vec![i32::MAX; costs.len()];
        let mut prev = vec![None; costs.len()];
        let id = |p: P| p.index(size.0);
        let mut goals = Vec::new();
        for (i, &(p, _)) in self.nodes.iter().enumerate() {
            if self.components[i] == self.start {
                dist[id(p)] = 0;
                queue.push(Reverse((0, p)));
            } else {
                goals.push(p);
            }
        }
        let radius = grid.spec.reach as i32;
        while let Some(Reverse((d, p))) = queue.pop() {
            if dist[id(p)] != d {
                continue;
            }
            if d > 0 && goals.iter().any(|&z| grid.linked(p, z)) {
                let mut path = vec![p];
                let mut q = p;
                while let Some(t) = prev[id(q)] {
                    if dist[id(t)] > 0 {
                        path.push(t)
                    }
                    q = t;
                }
                return Some(path);
            }
            for q in rect(
                P((p.0 - radius).max(0), (p.1 - radius).max(0)),
                P(
                    (p.0 + radius + 1).min(size.0),
                    (p.1 + radius + 1).min(size.1),
                ),
            ) {
                let k = id(q);
                if costs[k] == 0 || dist[k] <= d + costs[k] || !grid.linked(p, q) {
                    continue;
                }
                if (p.0 - q.0).abs().max((p.1 - q.1).abs()) < grid.spec.size {
                    continue;
                }
                let tilt = i32::from(grid.align != "free" && p.0 != q.0 && p.1 != q.1);
                let next = d + costs[k] + tilt;
                if next < dist[k] {
                    prev[k] = Some(p);
                    dist[k] = next;
                    queue.push(Reverse((next, q)));
                }
            }
        }
        None
    }
}

pub(super) fn bridge(
    grid: &Grid,
    b: &mut Board,
    size: P,
    nodes: &mut [(P, usize)],
    component: &[usize],
) -> Answer<Vec<P>> {
    let mut counts = vec![0; nodes.len()];
    for &k in component {
        counts[k] += 1
    }
    let start = (0..counts.len())
        .filter(|&i| counts[i] > 0)
        .min_by_key(|&i| counts[i])
        .unwrap();
    let network = Network {
        nodes,
        components: component,
        start,
    };
    let mut costs = vec![0; size.area() as usize];
    for p in rect(P(1, 0), P(size.0 - 1, size.1)) {
        if free(b, size, p, grid.spec.size) {
            costs[p.index(size.0)] = 100;
        }
    }
    if let Some(path) = network.path(grid, size, &costs) {
        if !crate::heat::perimeter::covered(b) {
            return Ok(path);
        }
        // A relay can close the last heat crossing between production rows.
        // Check the combined pad footprint, including the poles already fixed.
        let access = crate::heat::Access::new(b, size);
        let limit = access.radius(std::iter::empty());
        let radius =
            |points: &[P]| access.radius(points.iter().flat_map(|&p| square(p, grid.spec.size)));
        let mut best = (radius(&path), path.clone());
        let mut candidate = path;
        while best.0 > limit {
            let Some(&cut) = candidate.iter().max_by_key(|&&p| radius(&[p])) else {
                break;
            };
            costs[cut.index(size.0)] = 0;
            let Some(next) = network.path(grid, size, &costs) else {
                break;
            };
            candidate = next;
            let depth = radius(&candidate);
            if depth < best.0 {
                best = (depth, candidate.clone());
            }
        }
        return Ok(best.1);
    }
    let island = nodes[start].0;
    if b.entities.iter().all(|e| e.name != TOWER) {
        let clearance = Clearance::new(b);
        for p in rect(P(1, 0), P(size.0 - 1, size.1)) {
            if costs[p.index(size.0)] != 0 {
                continue;
            }
            let mut displaced = 0;
            let open = square(p, grid.spec.size).all(|q| {
                if !q.inside(size) || q.0 == 0 || q.0 == size.0 - 1 || b.reserved.contains(&q) {
                    return false;
                }
                if !b.occ.contains_key(&q) {
                    return true;
                }
                displaced += 1;
                clearance.allows(q)
            });
            if open {
                costs[p.index(size.0)] = 100 + displaced * 25;
            }
        }
        for _ in 0..8 {
            let Some(path) = network.path(grid, size, &costs) else {
                break;
            };
            let cuts = path
                .iter()
                .flat_map(|&p| square(p, grid.spec.size))
                .collect::<BTreeSet<_>>();
            if let Some(blocked) = clearance.conflict(&cuts) {
                for &p in &path {
                    if square(p, grid.spec.size).any(|q| q == blocked) {
                        costs[p.index(size.0)] = 0;
                    }
                }
                continue;
            }
            clearance.apply(b, &cuts)?;
            for (p, id) in nodes {
                *id = b.occ[p];
            }
            return Ok(path);
        }
    }
    Err(format!("电网分量 {island:?} 缺少可连通的中继站"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::Spec;
    #[test]
    fn a_relay_can_leave_the_short_heat_route_open() -> Answer<()> {
        let spec = Spec {
            supply: 2.,
            reach: 4.6,
            size: 1,
        };
        let grid = Grid {
            name: "small-electric-pole",
            quality: "normal",
            align: "adaptive",
            spec: &spec,
        };
        let mut b = Board::default();
        let size = P(19, 15);
        b.add(TOWER, P(4, 7), N, serde_json::json!({}))?;
        crate::heat::perimeter::reserve(&mut b, size)?;
        let mut nodes = vec![];
        for y in 1..size.1 - 1 {
            let p = P(8, y);
            match y {
                3 | 11 => grid.put(&mut b, &mut nodes, p)?,
                7 => (),
                _ => {
                    b.belt(p, N)?;
                }
            }
        }
        let access = crate::heat::Access::new(&b, size);
        let bound = access.radius(std::iter::empty());
        assert!(access.radius([P(8, 7)].into_iter()) > bound);
        let route = bridge(&grid, &mut b, size, &mut nodes, &[0, 1])?;
        assert_eq!(route.len(), 1);
        assert_eq!(access.radius(route.into_iter()), bound);
        Ok(())
    }

    #[test]
    fn an_obstructed_direct_path_can_take_a_step_away_from_the_destination() {
        let spec = Spec {
            supply: 2.,
            reach: 4.,
            size: 1,
        };
        let grid = Grid {
            name: "small-electric-pole",
            quality: "normal",
            align: "strict",
            spec: &spec,
        };
        let size = P(11, 8);
        let network = Network {
            nodes: &[(P(1, 5), 0), (P(9, 5), 1)],
            components: &[0, 1],
            start: 0,
        };
        let mut costs = vec![0; size.area() as usize];
        for p in [P(1, 1), P(5, 1), P(9, 1)] {
            costs[p.index(size.0)] = 100;
        }
        let path = network.path(&grid, size, &costs).unwrap();
        assert_eq!(path, vec![P(9, 1), P(5, 1), P(1, 1)]);
    }
}
