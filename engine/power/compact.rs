//! Compact the existing wire tree without changing endpoints, degrees or
//! service. A move must keep every uniquely supplied load within reach.
use super::{clearance::Clearance, Board, Grid, P, POLE};
use crate::board::{rect, square};
use std::cmp::Reverse;
use std::collections::BTreeSet;
#[path = "compact/exchange.rs"]
mod exchange;

#[derive(Clone, Copy)]
struct Box2 {
    lo: P,
    hi: P,
}
impl Box2 {
    fn contains(self, p: P) -> bool {
        (p - self.lo).inside(self.hi - self.lo)
    }
    fn intersect(&mut self, other: Self) {
        self.lo = P(self.lo.0.max(other.lo.0), self.lo.1.max(other.lo.1));
        self.hi = P(self.hi.0.min(other.hi.0), self.hi.1.min(other.hi.1));
    }
    fn extra(self, p: P, side: i32) -> [i32; 4] {
        let lo = p - P(side / 2, side / 2);
        let hi = lo + P(side, side);
        [
            (self.lo.0 - lo.0).max(0),
            (self.lo.1 - lo.1).max(0),
            (hi.0 - self.hi.0).max(0),
            (hi.1 - self.hi.1).max(0),
        ]
    }
}

// Remove the moving station from both indices before comparing its sites.
// Each touched row or column then contributes exactly the number of new
// two-axis stations, including the moving station when both neighbours exist.
struct Axes {
    rows: Vec<Vec<usize>>,
    columns: Vec<Vec<usize>>,
    count: Vec<[usize; 2]>,
    radius: i32,
}
impl Axes {
    fn set(&mut self, points: &[P], i: usize, add: bool) {
        let p = points[i];
        self.count[i] = [0, 0];
        for (axis, line) in [
            &mut self.rows[p.1 as usize],
            &mut self.columns[p.0 as usize],
        ]
        .into_iter()
        .enumerate()
        {
            if !add {
                line.retain(|&k| k != i);
            }
            for &j in line
                .iter()
                .filter(|&&j| p.distance(points[j]) <= self.radius)
            {
                if add {
                    self.count[j][axis] += 1;
                    self.count[i][axis] += 1;
                } else {
                    self.count[j][axis] -= 1;
                }
            }
            if add {
                line.push(i);
            }
        }
    }

    fn benefit(&self, points: &[P], p: P) -> (usize, usize) {
        let mut both = 0;
        let mut nearby = [false; 2];
        let mut used = 0;
        for (axis, line) in [&self.rows[p.1 as usize], &self.columns[p.0 as usize]]
            .into_iter()
            .enumerate()
        {
            used += usize::from(!line.is_empty());
            for &j in line {
                if p.distance(points[j]) <= self.radius {
                    nearby[axis] = true;
                    both += usize::from(self.count[j][axis] == 0 && self.count[j][1 - axis] > 0);
                }
            }
        }
        (both + usize::from(nearby == [true, true]), used)
    }
}

struct Demand {
    locations: Box2,
    count: usize,
}

pub(super) fn relocate(
    b: &mut Board,
    size: P,
    bounds: (P, P),
    poles: &[(P, usize)],
    grid: &Grid,
    lightning: Option<f64>,
) {
    if poles.is_empty() {
        return;
    }
    let body = Box2 {
        lo: bounds.0,
        hi: bounds.1,
    };
    let side = grid.spec.size;
    let mut points = poles.iter().map(|&(p, _)| p).collect::<Vec<_>>();
    let mut by_id = vec![None; b.entities.len()];
    let mut axes = Axes {
        rows: vec![vec![]; size.1 as usize],
        columns: vec![vec![]; size.0 as usize],
        count: vec![[0; 2]; points.len()],
        radius: if grid.name == POLE {
            18
        } else {
            grid.spec.reach as i32
        },
    };
    for (i, &(_, id)) in poles.iter().enumerate() {
        by_id[id] = Some(i);
        axes.set(&points, i, true);
    }
    let mut links = vec![Vec::new(); poles.len()];
    for &[a, ac, z, zc] in &b.wires {
        if ac == 5 && zc == 5 {
            if let (Some(i), Some(j)) = (by_id[a - 1], by_id[z - 1]) {
                links[i].push(j);
                links[j].push(i);
            }
        }
    }

    // Moving the final obstruction would change the geometry of an item route.
    let mut fixed = vec![false; poles.len()];
    for tunnel in b.tunnels.iter().filter(|t| t.layer != 3) {
        let mut occupants = tunnel
            .inside()
            .filter_map(|q| b.occ.get(&q))
            .map(|&id| by_id[id]);
        if let Some(Some(i)) = occupants.next() {
            if occupants.all(|j| j.is_some()) {
                fixed[i] = true;
            }
        }
    }
    let mut occupied = vec![0; size.area() as usize];
    for (&p, &i) in &b.occ {
        if p.inside(size) {
            occupied[p.index(size.0)] = i + 1;
        }
    }
    if !b.tails.is_empty() {
        for &p in &b.reserved {
            if p.inside(size) && !b.occ.contains_key(&p) {
                occupied[p.index(size.0)] = usize::MAX;
            }
        }
    }
    let rods = b
        .entities
        .iter()
        .filter(|e| e.name == "lightning-rod")
        .map(|e| e.center())
        .collect::<Vec<_>>();
    let mut loads = b
        .entities
        .iter()
        .filter(|e| e.electrical())
        .map(|e| {
            let (lo, hi) = grid.window(e);
            let locations = Box2 { lo, hi };
            Demand {
                locations,
                count: points.iter().filter(|&&p| locations.contains(p)).count(),
            }
        })
        .collect::<Vec<_>>();

    let radius = grid.spec.reach as i32;
    let range = P(radius, radius);
    let mut order = (0..poles.len()).filter(|&i| !fixed[i]).collect::<Vec<_>>();
    order.sort_by_key(|&i| Reverse(body.extra(points[i], side).iter().sum::<i32>()));
    let mut moved = false;
    // Alternate the traversal so an early move cannot permanently block
    // a later neighbour from aligning on the same row or column.
    for _ in 0..3 {
        let mut changed = false;
        for &i in &order {
            let id = poles[i].1;
            let old = points[i];
            let extra = body.extra(old, side);
            let slack = extra.iter().sum::<i32>();
            if slack == 0 && grid.align == "free" {
                continue;
            }
            let mut limits = Box2 {
                lo: P(1, 0),
                hi: P(size.0 - 1, size.1),
            };
            for load in &loads {
                if load.count == 1 && load.locations.contains(old) {
                    limits.intersect(load.locations);
                }
            }
            for &j in &links[i] {
                let p = points[j];
                limits.intersect(Box2 {
                    lo: p - range,
                    hi: p + range + P(1, 1),
                });
            }
            axes.set(&points, i, false);
            let score = |p: P| {
                let axial = links[i]
                    .iter()
                    .filter(|&&j| p.0 == points[j].0 || p.1 == points[j].1)
                    .count();
                let (both, shared) = axes.benefit(&points, p);
                let fit = if side == 1 { super::frontage(b, p) } else { 0 };
                (fit, axial, both, shared)
            };
            let incumbent = score(old);
            let mut best = (Reverse(slack), incumbent, Reverse(0), old);
            for p in rect(limits.lo, limits.hi) {
                if p == old || !links[i].iter().all(|&j| grid.linked(p, points[j])) {
                    continue;
                }
                let over = body.extra(p, side);
                if (0..4).any(|k| over[k] > extra[k]) {
                    continue;
                }
                let extent = over.iter().sum::<i32>();
                if extent == slack && grid.align == "free" {
                    continue;
                }
                let alignment = if grid.align == "free" {
                    incumbent
                } else {
                    score(p)
                };
                if extent == slack
                    && (alignment.0 < incumbent.0
                        || (alignment.0 == incumbent.0
                            && (alignment.1 < incumbent.1 || alignment.2 < incumbent.2)))
                {
                    continue;
                }
                let trial = (Reverse(extent), alignment, Reverse(p.square(old)), p);
                if trial <= best {
                    continue;
                }
                if !square(p, side).all(|q| {
                    q.inside(size)
                        && q.0 > 0
                        && q.0 < size.0 - 1
                        && matches!(occupied[q.index(size.0)],v if v==0||v==id+1)
                }) {
                    continue;
                }
                if let Some(r) = lightning {
                    let h = (side % 2) as f64 * 0.5;
                    if !rods.iter().any(|&(x, y)| {
                        (p.0 as f64 + h - x).powi(2) + (p.1 as f64 + h - y).powi(2) <= r * r
                    }) {
                        continue;
                    }
                }
                best = trial;
            }
            let new = best.3;
            if old != new {
                for q in square(old, side) {
                    occupied[q.index(size.0)] = 0;
                }
                for q in square(new, side) {
                    occupied[q.index(size.0)] = id + 1;
                }
                for load in &mut loads {
                    load.count -= usize::from(load.locations.contains(old));
                    load.count += usize::from(load.locations.contains(new));
                }
                points[i] = new;
                changed = true;
                moved = true;
            }
            axes.set(&points, i, true);
        }
        if !changed {
            break;
        }
        order.reverse();
    }
    if moved {
        for &(p, _) in poles {
            for q in square(p, side) {
                b.occ.remove(&q);
            }
        }
        for (p, &(_, id)) in points.into_iter().zip(poles) {
            b.entities[id].pos = p;
            b.occ.extend(square(p, side).map(|q| (q, id)));
        }
    }
}

/// Check reachability without the old pole. A replacement needs access
/// to each remaining component, not necessarily the same wire endpoints.
fn islands(i: usize, edges: &[Vec<usize>], points: &[Option<P>]) -> Vec<Vec<usize>> {
    let mut visited = vec![false; points.len()];
    visited[i] = true;
    let mut groups = Vec::new();
    for &start in &edges[i] {
        if points[start].is_none() || visited[start] {
            continue;
        }
        let mut group = Vec::new();
        let mut queue = vec![start];
        visited[start] = true;
        while let Some(j) = queue.pop() {
            group.push(j);
            for &k in &edges[j] {
                if points[k].is_some() && !visited[k] {
                    queue.push(k);
                    visited[k] = true;
                }
            }
        }
        groups.push(group);
    }
    groups
}

pub(super) fn reconnect(b: &mut Board, size: P, bounds: (P, P), grid: &Grid) {
    let mut points = b
        .entities
        .iter()
        .filter_map(|e| (e.name == grid.name).then_some(Some(e.pos)))
        .collect::<Vec<_>>();
    if points.len() < 2 || points.len() > 1024 {
        return;
    }
    let body = Box2 {
        lo: bounds.0,
        hi: bounds.1,
    };
    let mut loads = b
        .entities
        .iter()
        .filter(|e| e.electrical())
        .map(|e| {
            let (lo, hi) = grid.window(e);
            let locations = Box2 { lo, hi };
            Demand {
                locations,
                count: points
                    .iter()
                    .flatten()
                    .filter(|&&p| locations.contains(p))
                    .count(),
            }
        })
        .collect::<Vec<_>>();
    let mut fixed = BTreeSet::new();
    for &[a, u, z, v] in &b.wires {
        if u != 5 || v != 5 {
            fixed.insert(b.entities[a - 1].pos);
            fixed.insert(b.entities[z - 1].pos);
        }
    }
    for t in b.tunnels.iter().filter(|t| t.layer != 3) {
        if t.inside().filter_map(|p| b.get(p)).all(|e| e.is_pole()) {
            if let Some(p) = t.inside().find(|&p| b.get(p).is_some()) {
                fixed.insert(p);
            }
        }
    }
    let original = points.iter().flatten().copied().collect::<Vec<_>>();
    let mut edges = vec![Vec::new(); points.len()];
    for (i, &p) in original.iter().enumerate() {
        for (j, &q) in original[..i].iter().enumerate() {
            if grid.linked(p, q) {
                edges[i].push(j);
                edges[j].push(i);
            }
        }
    }
    let mut used = original.iter().copied().collect::<BTreeSet<_>>();
    let mut order = (0..points.len()).collect::<Vec<_>>();
    order.sort_by_key(|&i| super::frontage(b, original[i]));
    let r = grid.spec.reach as i32;
    for pass in 0..2 {
        for &i in &order {
            let Some(old) = points[i] else { continue };
            if fixed.contains(&old) || edges[i].is_empty() {
                continue;
            }
            let mut limits = Box2 {
                lo: P(1, 0),
                hi: P(size.0 - 1, size.1),
            };
            let mut essential = false;
            for demand in &loads {
                if demand.count == 1 && demand.locations.contains(old) {
                    essential = true;
                    limits.intersect(demand.locations);
                }
            }
            let grade = super::frontage(b, old);
            if essential && grade >= 2 {
                continue;
            }
            let groups = islands(i, &edges, &points);
            let mut selection = None;
            if essential || groups.len() > 1 {
                if grade >= 2 || pass > 0 {
                    continue;
                }
                if !essential {
                    limits.intersect(Box2 {
                        lo: old - P(r, r),
                        hi: old + P(r + 1, r + 1),
                    });
                }
                let extra = body.extra(old, 1);
                selection = rect(limits.lo, limits.hi)
                    .filter(|&p| !used.contains(&p) && super::free(b, size, p, 1))
                    .filter(|&p| body.extra(p, 1).iter().zip(extra).all(|(q, z)| *q <= z))
                    .filter(|&p| super::frontage(b, p) > grade)
                    .filter(|&p| {
                        groups
                            .iter()
                            .all(|g| g.iter().any(|&j| grid.linked(p, points[j].unwrap())))
                    })
                    .max_by_key(|&p| {
                        let aligned = points
                            .iter()
                            .flatten()
                            .filter(|&&q| (p.0 == q.0 || p.1 == q.1) && grid.linked(p, q))
                            .count();
                        (super::frontage(b, p), aligned, Reverse(p.square(old)))
                    });
                if selection.is_none() {
                    continue;
                }
            }
            used.remove(&old);
            for j in std::mem::take(&mut edges[i]) {
                edges[j].retain(|&q| q != i);
            }
            points[i] = selection;
            for demand in &mut loads {
                demand.count -= usize::from(demand.locations.contains(old));
                demand.count +=
                    usize::from(selection.is_some_and(|p| demand.locations.contains(p)));
            }
            if let Some(p) = selection {
                used.insert(p);
                for (j, q) in points.iter().enumerate() {
                    if i != j && q.is_some_and(|q| grid.linked(p, q)) {
                        edges[i].push(j);
                        edges[j].push(i);
                    }
                }
            }
        }
        order.reverse();
    }
    exchange::improve(b, size, &body, grid, &loads, &fixed, &mut used);
    if used.len() == original.len() && original.iter().all(|p| used.contains(p)) {
        return;
    }
    let mut trial = b.clone();
    trial.wires.retain(|w| w[1] != 5 || w[3] != 5);
    let mut removed = BTreeSet::new();
    removed.extend(original.into_iter().filter(|p| !used.contains(p)));
    trial.remove_unwired(&removed);
    for &p in &used {
        if trial.get(p).is_none() && grid.add_pole(&mut trial, p).is_err() {
            return;
        }
    }
    let mut nodes = trial
        .entities
        .iter()
        .enumerate()
        .filter_map(|(i, e)| (e.name == grid.name).then_some((e.pos, i)))
        .collect::<Vec<_>>();
    if grid.tree(&mut trial, size, &mut nodes).is_ok() && nodes.len() == used.len() {
        *b = trial;
    }
}

/// Remaining supply and cable constraints when a station vacates its footprint.
pub(crate) struct Mobility<'a> {
    grid: Grid<'a>,
    bounds: Box2,
    points: Vec<P>,
}

impl<'a> Mobility<'a> {
    pub(crate) fn new(b: &Board, job: &'a crate::plan::Job) -> Option<Self> {
        let grid = Grid::parse(job).ok()?;
        if grid.align == "strict" {
            return None;
        }
        let points = b
            .entities
            .iter()
            .filter(|e| e.name == grid.name)
            .map(|e| e.pos)
            .collect();
        let (lo, hi) = b.bounds();
        Some(Self {
            grid,
            bounds: Box2 {
                lo: lo + P(1, 0),
                hi: hi - P(1, 0),
            },
            points,
        })
    }

    pub(crate) fn poles(&self) -> impl Iterator<Item = P> + '_ {
        self.points.iter().copied()
    }

    pub(crate) fn release(
        &self,
        b: &Board,
        old: P,
        pad: P,
        beacon: P,
        paths: &Clearance,
    ) -> Option<P> {
        let id = b.occ[&old];
        let grid = &self.grid;
        let mut limits = self.bounds;
        let mut wires = Vec::new();
        let radius = grid.spec.reach as i32;
        let delta = P(radius, radius);
        for &[a, ac, z, zc] in &b.wires {
            let other = if a == id + 1 {
                z
            } else if z == id + 1 {
                a
            } else {
                continue;
            };
            let e = &b.entities[other - 1];
            if ac != 5 || zc != 5 || e.name != grid.name {
                return None;
            }
            wires.push(e.pos);
            limits.intersect(Box2 {
                lo: e.pos - delta,
                hi: e.pos + delta + P(1, 1),
            });
        }
        let supplied = |r: Box2| self.points.iter().any(|&p| p != old && r.contains(p));
        for e in b
            .entities
            .iter()
            .filter(|e| e.pos != beacon && e.electrical())
        {
            let (lo, hi) = grid.window(e);
            let r = Box2 { lo, hi };
            if r.contains(old) && !supplied(r) {
                limits.intersect(r);
            }
        }
        let mut target = b.get(beacon)?.clone();
        target.pos = pad;
        let (lo, hi) = grid.window(&target);
        let service = Box2 { lo, hi };
        if !supplied(service) {
            limits.intersect(service);
        }
        let side = grid.spec.size;
        let mut best = None;
        for p in rect(limits.lo, limits.hi) {
            if !wires.iter().all(|&q| grid.linked(p, q)) {
                continue;
            }
            let mut cuts = BTreeSet::new();
            if !square(p, side).all(|q| {
                if !self.bounds.contains(q) || (q.0 - pad.0).abs() <= 1 && (q.1 - pad.1).abs() <= 1
                {
                    return false;
                }
                if b.occ.get(&q) == Some(&id) {
                    return true;
                }
                if b.reserved.contains(&q) {
                    return false;
                }
                if !b.occ.contains_key(&q) {
                    return true;
                }
                paths.allows(q) && cuts.insert(q)
            }) {
                continue;
            }
            let aligned = wires.iter().filter(|q| grid.align != "free" && (q.0 == p.0 || q.1 == p.1)).count();
            let rank = (Reverse(cuts.len()), aligned, Reverse(p.square(old)), p);
            if best.as_ref().is_none_or(|r| *r < rank) && paths.conflict(&cuts).is_none() {
                best = Some(rank);
            }
        }
        best.map(|r| r.3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        board::{BULK, E, N, POWER},
        power::Spec,
        regularity,
    };
    use serde_json::json;
    fn spec() -> Spec {
        Spec {
            supply: 9.,
            reach: 18.,
            size: 2,
        }
    }

    #[test]
    fn a_single_tile_pole_can_use_an_arm_pad_and_reconnect() {
        let job = crate::plan::Job::parse(r#"{"power":{"pole":"medium-electric-pole"}}"#).unwrap();
        let grid = Grid::parse(&job).unwrap();
        let mut b = Board::default();
        let mut nodes = Vec::new();
        for x in [4, 7, 12, 16] {
            b.add("fast-inserter", P(x, 4), N, json!({})).unwrap();
        }
        for p in [P(5, 2), P(9, 2), P(14, 2)] {
            grid.put(&mut b, &mut nodes, p).unwrap();
        }
        let size = P(21, 9);
        grid.tree(&mut b, size, &mut nodes).unwrap();
        reconnect(&mut b, size, (P(1, 0), P(20, 8)), &grid);
        let poles = b
            .entities
            .iter()
            .filter(|e| e.is_pole())
            .collect::<Vec<_>>();
        assert!(poles.len() <= 2);
        assert!(poles.iter().all(|e| super::super::frontage(&b, e.pos) >= 2));
        assert_eq!(b.wires.len() + 1, poles.len());
        for e in b.entities.iter().filter(|e| e.electrical()) {
            assert!(poles
                .iter()
                .any(|p| grid.choices(e).any(|site| p.pos == site)));
        }
    }

    #[test]
    fn moving_a_station_keeps_unique_loads_and_all_wire_endpoints() {
        let mut b = Board::default();
        let size = P(27, 23);
        let spec = spec();
        let grid = Grid {
            name: POLE,
            align: "adaptive",
            quality: "normal",
            spec: &spec,
        };
        let mut nodes = Vec::new();
        for p in [P(2, 3), P(19, 4), P(20, 18)] {
            b.add(BULK, p, N, json!({})).unwrap();
        }
        b.add(POWER, P(9, 8), N, json!({})).unwrap();
        let bounds = b.bounds();
        for p in [P(5, 4), P(18, 6), P(20, 20)] {
            grid.put(&mut b, &mut nodes, p).unwrap();
        }
        b.wire(nodes[0].1, nodes[1].1, 5);
        b.wire(nodes[1].1, nodes[2].1, 5);
        let before = b.wires.clone();
        relocate(&mut b, size, bounds, &nodes, &grid, None);
        assert_eq!(b.wires, before);
        assert_eq!(b.bounds(), bounds);
        let metrics = regularity::from_board(&b);
        assert!(metrics["axial_links"].as_u64().unwrap() >= 1);
        for &[i, _, j, _] in &b.wires {
            assert!(grid.linked(b.entities[i - 1].pos, b.entities[j - 1].pos));
        }
        for (id, e) in b.entities.iter().enumerate() {
            for p in e.tiles() {
                assert_eq!(b.occ[&p], id);
            }
            if e.electrical() {
                assert!(nodes
                    .iter()
                    .any(|&(_, n)| grid.choices(e).any(|q| q == b.entities[n].pos)));
            }
        }
    }

    #[test]
    fn a_small_body_can_use_an_external_station() {
        let mut b = Board::default();
        let spec = spec();
        let grid = Grid {
            name: POLE,
            align: "strict",
            quality: "normal",
            spec: &spec,
        };
        b.add(BULK, P(5, 2), N, json!({})).unwrap();
        let bounds = b.bounds();
        let nodes = super::super::cover(&mut b, P(11, 6), &grid, Some(bounds)).unwrap();
        assert_eq!(nodes.len(), 1);
        assert!(grid.choices(&b.entities[0]).any(|p| p == nodes[0].0));
    }

    #[test]
    fn a_station_above_an_item_tunnel_cannot_leave_a_clear_span() {
        let mut b = Board::default();
        let spec = spec();
        let grid = Grid {
            name: POLE,
            align: "adaptive",
            quality: "normal",
            spec: &spec,
        };
        b.underground(P(2, 6), P(9, 6), E, 1).unwrap();
        let bounds = b.bounds();
        let mut nodes = Vec::new();
        grid.put(&mut b, &mut nodes, P(5, 6)).unwrap();
        relocate(&mut b, P(15, 12), bounds, &nodes, &grid, None);
        assert!(b.tunnels[0].inside().any(|p| b.get(p).is_some()));
    }
}
