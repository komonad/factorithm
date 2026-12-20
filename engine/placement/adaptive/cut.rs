//! Integer compaction along one axis with fixed orthogonal coordinates.
//! A threshold vertex denotes displacement >= k. Infinite-capacity arcs
//! enforce separations. A net pays once per grid line it crosses.
use super::super::{topology::Origin, Topology};
use super::{Answer, Plan};
use crate::board::P;
use std::collections::{BTreeMap, VecDeque};

const SOURCE: usize = 0;
const SINK: usize = 1;
const HARD: i64 = 1 << 46;

#[derive(Clone, Copy)]
struct Edge {
    to: usize,
    reverse: usize,
    room: i64,
}

struct Cut {
    edges: Vec<Vec<Edge>>,
    layer: Vec<usize>,
    next: Vec<usize>,
    count: usize,
    radius: i32,
}

impl Cut {
    fn new(count: usize, radius: i32) -> Self {
        let mut g = Self {
            edges: vec![vec![]; 2 + 2 * radius as usize * count],
            layer: vec![],
            next: vec![],
            count,
            radius,
        };
        for i in 0..count {
            for k in 2 - radius..=radius {
                g.arc(g.threshold(i, k), g.threshold(i, k - 1), HARD);
            }
        }
        g
    }
    fn threshold(&self, i: usize, k: i32) -> usize {
        if k <= -self.radius {
            SOURCE
        } else if k > self.radius {
            SINK
        } else {
            2 + (i * 2 * self.radius as usize) + (k + self.radius - 1) as usize
        }
    }
    fn arc(&mut self, from: usize, to: usize, room: i64) {
        if from == to || from == SINK || to == SOURCE {
            return;
        }
        let a = self.edges[from].len();
        let b = self.edges[to].len();
        self.edges[from].push(Edge {
            to,
            reverse: b,
            room,
        });
        self.edges[to].push(Edge {
            to: from,
            reverse: a,
            room: 0,
        });
    }
    fn restrict(&mut self, i: usize, low: i32, high: i32) {
        self.arc(SOURCE, self.threshold(i, low), HARD);
        self.arc(self.threshold(i, high + 1), SINK, HARD);
    }
    // x_i <= x_j + slack, with nonnegative initial clearance.
    fn separate(&mut self, i: usize, j: usize, slack: i32) {
        debug_assert!(slack >= 0);
        for k in 1 - self.radius + slack..=self.radius {
            self.arc(self.threshold(i, k), self.threshold(j, k - slack), HARD);
        }
    }

    fn net(&mut self, points: &[(Option<usize>, i32)], weight: i64) {
        if points.len() < 2 {
            return;
        }
        let min = points.iter().map(|&(_, x)| x).min().unwrap();
        let max = points.iter().map(|&(_, x)| x).max().unwrap();
        let vertex = |s: &Self, (i, x): (Option<usize>, i32), k: i32| {
            i.map_or_else(
                || if x >= k { SOURCE } else { SINK },
                |i| s.threshold(i, k - x),
            )
        };
        let r = self.radius;
        let mut add = |k| {
            if let &[a, b] = points {
                let (u, v) = (vertex(self, a, k), vertex(self, b, k));
                self.arc(u, v, weight);
                self.arc(v, u, weight);
            } else {
                // One finite arc is cut exactly when the pins straddle k.
                let any = self.edges.len();
                let all = any + 1;
                self.edges.extend([vec![], vec![]]);
                self.arc(any, all, weight);
                for &point in points {
                    let p = vertex(self, point, k);
                    self.arc(p, any, HARD);
                    self.arc(all, p, HARD);
                }
            }
        };
        for k in min - r + 1..=min + r {
            add(k);
        }
        // The middle of a long span is constant throughout the displacement window.
        for k in (min + r).max(max - r) + 1..=max + r {
            add(k);
        }
    }

    fn levels(&mut self) -> bool {
        self.layer.fill(usize::MAX);
        self.layer[SOURCE] = 0;
        let mut queue = VecDeque::from([SOURCE]);
        while let Some(v) = queue.pop_front() {
            for e in &self.edges[v] {
                if e.room > 0 && self.layer[e.to] == usize::MAX {
                    self.layer[e.to] = self.layer[v] + 1;
                    queue.push_back(e.to);
                }
            }
        }
        self.layer[SINK] != usize::MAX
    }
    fn send(&mut self, v: usize, limit: i64) -> i64 {
        if v == SINK {
            return limit;
        }
        while self.next[v] < self.edges[v].len() {
            let idx = self.next[v];
            let Edge { to, room, reverse } = self.edges[v][idx];
            if room > 0 && self.layer[to] == self.layer[v] + 1 {
                let flow = self.send(to, room.min(limit));
                if flow > 0 {
                    self.edges[v][idx].room -= flow;
                    self.edges[to][reverse].room += flow;
                    return flow;
                }
            }
            self.next[v] += 1;
        }
        0
    }

    fn solve(mut self) -> Option<Vec<i32>> {
        self.layer.resize(self.edges.len(), 0);
        self.next.resize(self.edges.len(), 0);
        let mut total = 0;
        while self.levels() {
            self.next.fill(0);
            loop {
                let flow = self.send(SOURCE, HARD - total);
                if flow == 0 {
                    break;
                }
                total += flow;
                if total >= HARD {
                    return None;
                }
            }
        }
        Some(
            (0..self.count)
                .map(|i| {
                    (-self.radius..=self.radius)
                        .rev()
                        .find(|&x| self.layer[self.threshold(i, x)] != usize::MAX)
                        .unwrap()
                })
                .collect(),
        )
    }
}

#[derive(Clone, Copy)]
enum Axis {
    X,
    Y,
}

impl Axis {
    fn along(self, p: P) -> i32 {
        match self {
            Self::X => p.0,
            Self::Y => p.1,
        }
    }
    fn other(self, p: P) -> i32 {
        match self {
            Self::X => p.1,
            Self::Y => p.0,
        }
    }
    fn delta(self, x: i32) -> P {
        match self {
            Self::X => P(x, 0),
            Self::Y => P(0, x),
        }
    }
}

struct Window<'a, 'b> {
    topology: &'a Topology<'b>,
    plan: &'a Plan,
    radius: i32,
    friction: i64,
}

impl Window<'_, '_> {
    fn compact(
        &self,
        axis: Axis,
        offsets: &mut [P],
        size: P,
        shrink: i32,
        beacons: &mut [P],
    ) -> bool {
        let t = self.topology;
        let along = |p| axis.along(p);
        let horizontal = matches!(axis, Axis::X);
        let mut g = Cut::new(t.shelves.len() + beacons.len(), self.radius);
        let mut index = vec![None; t.g.blocks.len()];
        let mut profiles = Vec::<BTreeMap<i32, (i32, i32)>>::new();
        let mut fluids = BTreeMap::<&str, Vec<(Option<usize>, i32)>>::new();
        let limit = along(size) - shrink;
        for (i, &id) in t.shelves.iter().enumerate() {
            let c = &t.g.blocks[id].cell;
            index[id] = Some(i);
            let mut profile = BTreeMap::<i32, (i32, i32)>::new();
            for p in c
                .board
                .occ
                .keys()
                .chain(&c.board.reserved)
                .copied()
                .chain(c.inputs.iter().map(|f| f.pin.before()))
                .chain(c.outputs.iter().map(|f| f.pin.next()))
                .chain(
                    c.board
                        .terminals
                        .values()
                        .flatten()
                        .flat_map(|p| p.neighbors()),
                )
            {
                let point = p + offsets[id];
                let x = along(point);
                let e = profile.entry(axis.other(point)).or_insert((x, x));
                e.0 = e.0.min(x);
                e.1 = e.1.max(x);
            }
            let left = profile.values().map(|r| r.0).min().unwrap();
            let right = profile.values().map(|r| r.1).max().unwrap();
            let (start, end) = if horizontal { (3, 4) } else { (2, 2) };
            let lower = (start - left).min(0);
            let upper = (along(size) - end - 1 - right).max(0) - shrink;
            g.restrict(i, lower, upper);
            g.net(&[(Some(i), 0), (None, 0)], self.friction);
            for (j, prior) in profiles.iter().enumerate() {
                let mut forward = i32::MAX;
                let mut backward = i32::MAX;
                for (&line, &(a, z)) in &profile {
                    if let Some(&(l, h)) = prior.get(&line) {
                        forward = forward.min(a - h - 1);
                        backward = backward.min(l - z - 1);
                    }
                }
                if forward == i32::MAX {
                    continue;
                }
                let keep = if horizontal { 1 } else { 3 };
                if forward >= 0 {
                    g.separate(j, i, (forward - keep).max(0));
                } else if backward >= 0 {
                    g.separate(i, j, (backward - keep).max(0));
                } else {
                    g.separate(i, j, 0);
                    g.separate(j, i, 0);
                }
            }
            profiles.push(profile);
            for (name, points) in &c.board.terminals {
                for &p in points {
                    fluids
                        .entry(name)
                        .or_default()
                        .push((Some(i), along(p + offsets[id])));
                }
            }
        }
        // Retain the relative reach of each witnessed machine/beacon pair.
        // The beacon variables can move with the rows that depend on them.
        for (k, &p) in beacons.iter().enumerate() {
            let j = t.shelves.len() + k;
            let center = along(p);
            let edge = i32::from(horizontal);
            g.restrict(j, 1 + edge - center, limit - 2 - edge - center);
            g.net(&[(Some(j), 0), (None, 0)], 1);
            for (i, &id) in t.shelves.iter().enumerate() {
                let c = &t.g.blocks[id].cell;
                for m in c.board.entities.iter().filter(|e| !e.recipe.is_empty()) {
                    let origin = m.pos + offsets[id] - P(m.size.0 / 2, m.size.1 / 2) - P(4, 4);
                    let end = origin + m.size + P(7, 7);
                    if (origin.0..=end.0).contains(&p.0) && (origin.1..=end.1).contains(&p.1) {
                        g.separate(i, j, center - along(origin));
                        g.separate(j, i, along(end) - center);
                    }
                }
                for line in axis.other(p) - 1..=axis.other(p) + 1 {
                    if let Some(&(lo, hi)) = profiles[i].get(&line) {
                        if hi < center - 1 {
                            g.separate(i, j, center - 2 - hi);
                        } else if lo > center + 1 {
                            g.separate(j, i, lo - 2 - center);
                        } else {
                            g.separate(i, j, 0);
                            g.separate(j, i, 0);
                        }
                    }
                }
            }
            for (k2, &q) in beacons[..k].iter().enumerate() {
                if (axis.other(q) - axis.other(p)).abs() >= 3 {
                    continue;
                }
                let i = t.shelves.len() + k2;
                let gap = (along(q) - center).abs() - 3;
                if gap < 0 {
                    return false;
                }
                if along(q) < center {
                    g.separate(i, j, gap);
                } else {
                    g.separate(j, i, gap);
                }
            }
        }
        for path in &t.paths {
            let source = match path.start {
                Origin::Local(a) => (
                    index[a.owner],
                    along(t.g.source(a).pin.next() + offsets[a.owner]),
                ),
                Origin::External(_) => {
                    if horizontal {
                        (None, 1)
                    } else {
                        continue;
                    }
                }
            };
            let z = path.end;
            let target = if let Some(i) = index[z.owner] {
                (Some(i), along(t.g.sink(z).pin.before() + offsets[z.owner]))
            } else if horizontal {
                (None, limit - 2)
            } else {
                continue;
            };
            g.net(
                &[source, target],
                (12. * path.weight).round().max(1.) as i64,
            );
        }
        for (name, mut pts) in fluids {
            if horizontal && self.plan.inputs_s.contains_key(name) {
                pts.push((None, 0));
            }
            if horizontal && self.plan.outputs_s.contains_key(name) {
                pts.push((None, limit - 1));
            }
            g.net(&pts, 12);
        }
        let Some(shifts) = g.solve() else {
            return false;
        };
        for (p, &x) in beacons.iter_mut().zip(&shifts[t.shelves.len()..]) {
            *p = *p + axis.delta(x);
        }
        for (&id, x) in t.shelves.iter().zip(shifts) {
            offsets[id] = offsets[id] + axis.delta(x);
        }
        true
    }
}

pub(in crate::placement) fn refine(
    t: &Topology,
    plan: &Plan,
    offsets: &mut [P],
    size: &mut P,
    config: &serde_json::Value,
) -> Answer<()> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Spec {
        radius: i32,
        friction: i64,
        shrink: bool,
        vertical: bool,
        beacons: Vec<[i32; 2]>,
    }
    let spec: Spec = serde_json::from_value(config.clone()).map_err(|_| "单元移动参数无效")?;
    let mut beacons = spec
        .beacons
        .into_iter()
        .map(|[x, y]| P(x, y))
        .collect::<Vec<_>>();
    if !(1..=4).contains(&spec.radius)
        || !(1..=32).contains(&spec.friction)
        || t.shelves.len() > 128
        || beacons.len() > 640
        || beacons.iter().any(|p| !p.inside(*size))
    {
        return Err("单元移动超出布局窗口".into());
    }
    let w = Window {
        topology: t,
        plan,
        radius: spec.radius,
        friction: spec.friction,
    };
    let before = offsets.to_vec();
    let old = *size;
    let shrink = i32::from(spec.shrink);
    if w.compact(Axis::X, offsets, *size, shrink, &mut beacons) {
        size.0 -= shrink;
    } else if shrink > 0 {
        w.compact(Axis::X, offsets, *size, 0, &mut beacons);
    }
    if spec.vertical {
        w.compact(Axis::Y, offsets, *size, 0, &mut beacons);
    }
    if before == offsets && *size == old {
        return Err("分离约束下单元位置未变化".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displacement_cost_matches_exhaustive_enumeration() {
        for radius in 1i32..=3 {
            for offset in -6i32..=6 {
                for slack in 0i32..=3 {
                    let mut cut = Cut::new(3, radius);
                    cut.restrict(0, 0, radius);
                    cut.restrict(2, -radius, 0);
                    cut.separate(0, 1, slack);
                    cut.separate(1, 2, 1);
                    cut.net(&[(Some(0), offset), (Some(1), -2)], 7);
                    cut.net(
                        &[(Some(1), 3), (Some(2), offset), (Some(0), 0), (None, 1)],
                        5,
                    );
                    cut.net(&[(Some(2), 5), (None, 2)], 9);
                    let solution = cut.solve().unwrap();
                    let score = |a: i32, b: i32, c: i32| {
                        let net = [3 + b, offset + c, a, 1];
                        7 * (a + offset - b + 2).abs()
                            + 5 * (net.iter().max().unwrap() - net.iter().min().unwrap())
                            + 9 * (3 + c).abs()
                    };
                    let mut best = i32::MAX;
                    for a in 0..=radius {
                        for b in -radius..=radius {
                            for c in -radius..=0 {
                                if a <= b + slack && b <= c + 1 {
                                    best = best.min(score(a, b, c));
                                }
                            }
                        }
                    }
                    let [a, b, c] = solution[..] else {
                        unreachable!()
                    };
                    assert!(a >= 0 && c <= 0 && a <= b + slack && b <= c + 1);
                    assert_eq!(score(a, b, c), best);
                }
            }
        }
    }

    #[test]
    fn incompatible_separations_cannot_be_bought_with_net_savings() {
        let mut g = Cut::new(2, 2);
        g.restrict(0, 1, 2);
        g.restrict(1, -2, 0);
        g.separate(0, 1, 0);
        assert_eq!(g.solve(), None);
    }
}
