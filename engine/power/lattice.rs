//! A single pair of pitches and one origin govern every station, including
//! relays. A usable connected component must intersect every service window.

use super::{clearance::Clearance, Answer, Board, Grid, Link, P};
use crate::board::{rect, square, Entity, BEACON, N};
use serde_json::json;
use std::cmp::Reverse;
use std::collections::BTreeSet;

type Window = (P, P);

#[derive(Clone, Copy, Debug)]
struct Lattice {
    pitch: P,
    origin: P,
}

impl Lattice {
    fn contains(self, p: P) -> bool {
        (p.0 - self.origin.0) % self.pitch.0 == 0 && (p.1 - self.origin.1) % self.pitch.1 == 0
    }

    fn sites(self, (lo, hi): Window) -> impl Iterator<Item = P> {
        let x = lo.0 + (self.origin.0 - lo.0).rem_euclid(self.pitch.0);
        let y = lo.1 + (self.origin.1 - lo.1).rem_euclid(self.pitch.1);
        (y..hi.1).step_by(self.pitch.1 as usize).flat_map(move |j| {
            (x..hi.0)
                .step_by(self.pitch.0 as usize)
                .map(move |i| P(i, j))
        })
    }

    fn neighbors(self, p: P, reach: i32) -> impl Iterator<Item = P> {
        let horizontal = (1..=reach / self.pitch.0).flat_map(move |k| {
            let step = P(k * self.pitch.0, 0);
            [p - step, p + step]
        });
        let vertical = (1..=reach / self.pitch.1).flat_map(move |k| {
            let step = P(0, k * self.pitch.1);
            [p - step, p + step]
        });
        horizontal.chain(vertical)
    }
}

fn pitches(grid: &Grid) -> Vec<P> {
    // Even the densest candidate leaves at least one supply radius
    // between adjacent rows and columns.
    let max = (2. * grid.spec.supply).min(grid.spec.reach).floor() as i32;
    let min = (grid.spec.supply.ceil() as i32)
        .max(grid.spec.size)
        .min(max);
    let mut values = rect(P(min, min), P(max + 1, max + 1)).collect::<Vec<_>>();
    values.sort_by_key(|p| (Reverse(p.area()), (p.0 - p.1).abs()));
    values
}

fn compatible(grid: &Grid, points: &[P]) -> Vec<Lattice> {
    let Some(&origin) = points.first() else {
        return vec![];
    };
    pitches(grid)
        .into_iter()
        .map(|pitch| Lattice { pitch, origin })
        .filter(|l| points.iter().all(|&p| l.contains(p)))
        .collect()
}

pub(super) fn extension(grid: &Grid, b: &Board) -> impl Fn(P) -> bool {
    let points: Vec<_> = b
        .entities
        .iter()
        .filter(|e| e.is_pole())
        .map(|e| e.pos)
        .collect();
    let grids = compatible(grid, &points);
    move |p| grids.iter().any(|l| l.contains(p))
}

/// On each occupied row and column the nearest reachable neighbor is
/// sufficient. A longer collinear wire can only bypass an existing edge.
fn edges(grid: &Grid, nodes: &[(P, usize)]) -> Answer<BTreeSet<(usize, usize)>> {
    let mut wires = BTreeSet::new();
    if nodes.is_empty() {
        return Ok(wires);
    }
    let mut groups = crate::solver::Components::new(nodes.len());
    let mut order: Vec<_> = (0..nodes.len()).collect();
    for axis in [|p: P| (p.0, p.1), |p: P| (p.1, p.0)] {
        order.sort_unstable_by_key(|&i| axis(nodes[i].0));
        for pair in order.windows(2) {
            let (i, j) = (pair[0], pair[1]);
            let ((p, a), (q, z)) = (nodes[i], nodes[j]);
            if axis(p).0 == axis(q).0 && grid.linked(p, q) {
                groups.join(i, j);
                wires.insert((a.min(z), a.max(z)));
            }
        }
    }
    let root = groups.root(0);
    if (1..nodes.len()).any(|i| groups.root(i) != root) {
        return Err("等距电网不连通".into());
    }
    Ok(wires)
}

pub(super) fn mesh(b: &mut Board, grid: &Grid, nodes: &[(P, usize)]) -> Answer<()> {
    let edges = edges(grid, nodes)?;
    let ids: BTreeSet<_> = nodes.iter().map(|&(_, i)| i + 1).collect();
    b.wires
        .retain(|&[i, k, j, t]| !(k == 5 && t == 5 && ids.contains(&i) && ids.contains(&j)));
    for (a, z) in edges {
        b.wire(a, z, 5);
    }
    Ok(())
}

pub(super) fn check(b: &Board, grid: &Grid) -> Answer<()> {
    let nodes: Vec<_> = b
        .entities
        .iter()
        .enumerate()
        .filter_map(|(i, e)| e.is_pole().then_some((e.pos, i)))
        .collect();
    if nodes.is_empty() {
        return Ok(());
    }
    let positions: Vec<_> = nodes.iter().map(|&(p, _)| p).collect();
    if compatible(grid, &positions).is_empty() {
        return Err("电杆没有共同的等距网格".into());
    }
    let copper: BTreeSet<_> = b
        .wires
        .iter()
        .filter_map(|&[a, k, z, t]| {
            (k == 5 && t == 5 && b.entities[a - 1].is_pole() && b.entities[z - 1].is_pole())
                .then_some((a.min(z) - 1, a.max(z) - 1))
        })
        .collect();
    if edges(grid, &nodes)? != copper {
        return Err("等距电网的相邻杆站未按行列连接".into());
    }
    Ok(())
}

struct Space {
    size: P,
    reach: i32,
    windows: Vec<Window>,
    costs: Vec<Option<u32>>,
}

struct Layout {
    lattice: Lattice,
    points: Vec<P>,
}

impl Space {
    fn new(
        b: &Board,
        size: P,
        grid: &Grid,
        links: &[Link],
        anchors: &BTreeSet<P>,
        clearance: Option<&Clearance>,
    ) -> Self {
        let costs = super::guard::impacts(b, size, grid.spec.size, links, anchors, clearance)
            .into_iter()
            .map(|site| {
                site.map(|impact| {
                    1 + u32::from(impact.beacons > 0) * 12 + u32::from(impact.cuts) * 2
                })
            })
            .collect();
        let window = |e: &Entity| {
            let (lo, hi) = grid.window(e);
            (
                P(lo.0.max(1), lo.1.max(0)),
                P(hi.0.min(size.0 - 1), hi.1.min(size.1)),
            )
        };
        let mut windows = b
            .entities
            .iter()
            .filter(|e| e.electrical())
            .map(window)
            .chain(
                anchors
                    .iter()
                    .map(|&p| window(&Entity::new(BEACON, p, N, json!({})))),
            )
            .collect::<Vec<_>>();
        if windows.is_empty() {
            windows.push((P(1, 0), P(size.0 - 1, size.1)));
        }
        windows.sort_unstable_by_key(|&(lo, hi)| ((hi - lo).area(), lo, hi));
        windows.dedup();
        Self {
            size,
            reach: grid.spec.reach.floor() as i32,
            windows,
            costs,
        }
    }

    fn place(&mut self, b: &mut Board, grid: &Grid, clearance: &Clearance) -> Answer<Layout> {
        loop {
            let Some(layout) = self.solve(grid) else {
                let min = pitches(grid).last().unwrap().0;
                return Err(format!(
                    "严格对齐需要间距至少 {min} 格的等距电网，当前布局无法覆盖全部用电设备"
                ));
            };
            let cuts = layout
                .points
                .iter()
                .flat_map(|&p| square(p, grid.spec.size))
                .collect();
            if let Some(q) = clearance.conflict(&cuts) {
                let bad = layout
                    .points
                    .iter()
                    .find(|&&p| square(p, grid.spec.size).any(|s| s == q))
                    .unwrap();
                self.costs[bad.index(self.size.0)] = None;
                continue;
            }
            clearance.apply(b, &cuts)?;
            return Ok(layout);
        }
    }

    fn solve(&self, grid: &Grid) -> Option<Layout> {
        let width = self.size.0;
        // Only phases intersecting the smallest window can supply it.
        // Every connected component of a lattice is visited at most once.
        let (lo, hi) = self.windows[0];
        let starts = rect(lo, hi)
            .filter(|p| self.costs[p.index(width)].is_some())
            .collect::<Vec<_>>();
        if starts.is_empty() {
            return None;
        }
        let mut marks = vec![0usize; self.costs.len()];
        let mut stamp = 0;
        let mut points = Vec::<P>::new();
        let mut winner = None;
        for pitch in pitches(grid) {
            let previous = stamp;
            for &origin in &starts {
                if marks[origin.index(width)] > previous {
                    continue;
                }
                let lattice = Lattice { pitch, origin };
                stamp += 1;
                points.clear();
                points.push(origin);
                marks[origin.index(width)] = stamp;
                let mut score = 0;
                let mut index = 0;
                while index < points.len() {
                    let p = points[index];
                    index += 1;
                    score += self.costs[p.index(width)].unwrap();
                    for q in lattice.neighbors(p, self.reach) {
                        if !q.inside(self.size) {
                            continue;
                        }
                        let k = q.index(width);
                        if marks[k] <= previous && self.costs[k].is_some() {
                            marks[k] = stamp;
                            points.push(q)
                        }
                    }
                }
                let rank = (score, Reverse(pitch.area()), origin);
                if winner.as_ref().is_some_and(|(key, _)| rank >= *key) {
                    continue;
                }
                if self
                    .windows
                    .iter()
                    .all(|&w| lattice.sites(w).any(|p| marks[p.index(width)] == stamp))
                {
                    winner = Some((
                        rank,
                        Layout {
                            lattice,
                            points: points.clone(),
                        },
                    ));
                }
            }
        }
        let mut layout = winner?.1;
        self.prune(&mut layout);
        Some(layout)
    }

    /// Retain every unique supplier and every articulation needed by the
    /// remaining network. High-cost pads are tested for removal first.
    fn prune(&self, layout: &mut Layout) {
        let mut keep = layout.points.iter().copied().collect::<BTreeSet<_>>();
        layout
            .points
            .sort_by_key(|p| Reverse(self.costs[p.index(self.size.0)]));
        let mut sole = BTreeSet::new();
        for &w in &self.windows {
            let mut available = layout.lattice.sites(w).filter(|p| keep.contains(p));
            let first = available.next().unwrap();
            if available.next().is_none() {
                sole.insert(first);
            }
        }
        for &p in &layout.points {
            if keep.len() <= 1 || sole.contains(&p) {
                continue;
            }
            keep.remove(&p);
            let serves = self
                .windows
                .iter()
                .filter(|&&(lo, hi)| (p - lo).inside(hi - lo))
                .all(|&w| layout.lattice.sites(w).any(|q| keep.contains(&q)));
            if !serves || !layout.lattice.connected(&keep, self.reach) {
                keep.insert(p);
            }
        }
        layout.points = keep.into_iter().collect();
    }
}

impl Lattice {
    fn connected(self, sites: &BTreeSet<P>, reach: i32) -> bool {
        let first = *sites.first().unwrap();
        let mut seen = BTreeSet::from([first]);
        let mut stack = vec![first];
        while let Some(p) = stack.pop() {
            for q in self.neighbors(p, reach) {
                if sites.contains(&q) && seen.insert(q) {
                    stack.push(q);
                }
            }
        }
        seen.len() == sites.len()
    }
}

pub(super) fn reserve(
    b: &mut Board,
    size: P,
    grid: &Grid,
    links: &[Link],
    anchors: &BTreeSet<P>,
) -> Answer<Vec<P>> {
    let clearance = Clearance::routing(b, links);
    let mut space = Space::new(b, size, grid, links, anchors, Some(&clearance));
    let layout = space.place(b, grid, &clearance)?;
    let mut installed = Vec::new();
    for &p in &layout.points {
        grid.put(b, &mut installed, p)?;
    }
    Ok(layout.points)
}

pub(super) fn cover(b: &mut Board, size: P, grid: &Grid) -> Answer<Vec<(P, usize)>> {
    // Routing may reserve stations before roboports and pumps are known.
    // Rebuild on the complete load set before emitting any copper wires.
    let previous = b
        .entities
        .iter()
        .filter_map(|e| (e.name == grid.name).then_some(e.pos))
        .collect::<BTreeSet<_>>();
    if b.wires.iter().any(|w| {
        [w[0], w[2]]
            .iter()
            .any(|&i| previous.contains(&b.entities[i - 1].pos))
    }) {
        return Err("无法移动已有接线的供电设备".into());
    }
    b.remove_unwired(&previous);
    // Moving a load after deriving its service window would invalidate coverage.
    let clearance = Clearance::routing(b, &[]);
    let mut space = Space::new(b, size, grid, &[], &BTreeSet::new(), Some(&clearance));
    let layout = space.place(b, grid, &clearance)?;
    let mut nodes = Vec::new();
    for p in layout.points {
        grid.put(b, &mut nodes, p)?;
    }
    b.open_spans()?;
    mesh(b, grid, &nodes)?;
    if nodes.iter().any(|&(p, _)| !layout.lattice.contains(p)) {
        return Err("供电设备偏离求解网格".into());
    }
    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BULK, E, POLE, TURBO};
    use crate::power::grids;

    fn grid(quality: &'static str) -> Grid<'static> {
        Grid {
            name: POLE,
            quality,
            align: "strict",
            spec: &grids()[POLE][quality],
        }
    }

    #[test]
    fn relays_and_suppliers_share_one_sparse_lattice() -> Answer<()> {
        let size = P(69, 48);
        for quality in ["normal", "legendary"] {
            let mut b = Board::default();
            let grid = grid(quality);
            for y in [2, 21, 44] {
                for x in [3, 19, 44, 64] {
                    b.add(BULK, P(x, y), N, json!({}))?;
                }
            }
            let poles = cover(&mut b, size, &grid)?;
            assert!(poles.len() >= 4);
            assert!(pitches(&grid).into_iter().any(|pitch| {
                let lattice = Lattice {
                    pitch,
                    origin: poles[0].0,
                };
                pitch.0 as f64 >= grid.spec.supply
                    && pitch.1 as f64 >= grid.spec.supply
                    && poles.iter().all(|&(p, _)| lattice.contains(p))
            }));
            assert!(b
                .entities
                .iter()
                .filter(|e| e.electrical())
                .all(|e| grid.choices(e).any(|q| poles.iter().any(|&(p, _)| p == q))));
            assert!(b.wires.len() + 1 >= poles.len());
            check(&b, &grid)?;
            for &[a, _, z, _] in &b.wires {
                assert!(grid.linked(b.entities[a - 1].pos, b.entities[z - 1].pos));
            }
        }
        Ok(())
    }

    #[test]
    fn nearest_neighbors_close_every_rectangular_face() -> Answer<()> {
        let grid = grid("normal");
        let mut b = Board::default();
        let mut nodes = Vec::new();
        for y in [1, 10] {
            for x in [2, 11, 20] {
                grid.put(&mut b, &mut nodes, P(x, y))?;
            }
        }
        mesh(&mut b, &grid, &nodes)?;
        assert_eq!(b.wires.len(), 7);
        assert!(b
            .wires
            .iter()
            .all(|&[a, _, z, _]| b.entities[a - 1].pos.distance(b.entities[z - 1].pos) == 9));
        check(&b, &grid)?;
        let legal = extension(&grid, &b);
        assert!(legal(P(29, 1)));
        assert!(!legal(P(21, 1)));
        b.wires.pop();
        assert!(check(&b, &grid).is_err());
        Ok(())
    }

    #[test]
    fn unevenly_spaced_collinear_sites_are_not_a_lattice() {
        let size = P(40, 12);
        let grid = grid("normal");
        let mut costs = vec![None; size.area() as usize];
        let mut windows = Vec::new();
        for x in [3, 18, 35] {
            let p = P(x, 4);
            costs[p.index(size.0)] = Some(1);
            windows.push((p, p + P(1, 1)));
        }
        let space = Space {
            size,
            reach: 18,
            windows,
            costs,
        };
        assert!(space.solve(&grid).is_none());
    }

    #[test]
    fn a_reserved_grid_crosses_a_belt_without_moving_the_contact() -> Answer<()> {
        let size = P(14, 6);
        let grid = grid("normal");
        let mut b = Board::default();
        for x in 1..size.0 - 1 {
            b.add(TURBO, P(x, 2), E, json!({}))?;
        }
        b.add(BULK, P(3, 3), N, json!({}))?;
        let pad = P(8, 3);
        let free = square(pad, 2).collect::<BTreeSet<_>>();
        b.reserved
            .extend(rect(P(1, 0), size).filter(|p| !free.contains(p)));
        let poles = reserve(&mut b, size, &grid, &[], &BTreeSet::new())?;
        assert_eq!(poles, [pad]);
        assert_eq!(b.tunnels.len(), 1);
        assert!(b.tunnels[0].inside().any(|p| free.contains(&p)));
        assert_eq!(b.get(P(3, 2)).unwrap().name, TURBO);
        Ok(())
    }
}
