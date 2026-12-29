//! Integer translations represented by nested threshold vertices.
use std::collections::VecDeque;
use crate::board::P;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Axis {
    X,
    Y,
}

impl Axis {
    pub(crate) fn along(self, p: P) -> i32 {
        match self {
            Self::X => p.0,
            Self::Y => p.1,
        }
    }
    pub(crate) fn other(self, p: P) -> i32 {
        match self {
            Self::X => p.1,
            Self::Y => p.0,
        }
    }
    pub(crate) fn delta(self, x: i32) -> P {
        match self {
            Self::X => P(x, 0),
            Self::Y => P(0, x),
        }
    }
}

const SOURCE: usize = 0;
const SINK: usize = 1;
const HARD: i64 = 1 << 46;

#[derive(Clone, Copy)]
struct Edge {
    to: usize,
    reverse: usize,
    room: i64,
}

pub(crate) struct Cut {
    edges: Vec<Vec<Edge>>,
    layer: Vec<usize>,
    next: Vec<usize>,
    count: usize,
    radius: i32,
}

impl Cut {
    pub(crate) fn new(count: usize, radius: i32) -> Self {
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
    pub(crate) fn restrict(&mut self, i: usize, low: i32, high: i32) {
        self.arc(SOURCE, self.threshold(i, low), HARD);
        self.arc(self.threshold(i, high + 1), SINK, HARD);
    }
    // x_i <= x_j + slack, with nonnegative initial clearance.
    pub(crate) fn separate(&mut self, i: usize, j: usize, slack: i32) {
        debug_assert!(slack >= 0);
        for k in 1 - self.radius + slack..=self.radius {
            self.arc(self.threshold(i, k), self.threshold(j, k - slack), HARD);
        }
    }

    /// A signed marginal cost per unit of displacement. A negative price
    /// charges the missing thresholds above the chosen translation.
    pub(crate) fn price(&mut self, id: usize, weight: i64) {
        for k in 1 - self.radius..=self.radius {
            let v = self.threshold(id, k);
            if weight < 0 {
                self.arc(SOURCE, v, -weight);
            } else if weight > 0 {
                self.arc(v, SINK, weight);
            }
        }
    }

    pub(crate) fn net(&mut self, points: &[(Option<usize>, i32)], weight: i64) {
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
    // A blocking path can span every row. Keep it off the Wasm stack.
    fn send(&mut self, limit: i64, path: &mut Vec<(usize, i64)>) -> i64 {
        let (mut v, mut flow) = (SOURCE, limit);
        path.clear();
        while v != SINK {
            if self.next[v] == self.edges[v].len() {
                let Some((parent, capacity)) = path.pop() else { return 0 };
                v = parent;
                flow = capacity;
                self.next[v] += 1;
                continue;
            }
            let e = self.edges[v][self.next[v]];
            if e.room > 0 && self.layer[e.to] == self.layer[v] + 1 {
                path.push((v, flow));
                v = e.to;
                flow = e.room.min(flow);
            } else {
                self.next[v] += 1;
            }
        }
        for &(v, _) in path.iter() {
            let i = self.next[v];
            let e = self.edges[v][i];
            self.edges[v][i].room -= flow;
            self.edges[e.to][e.reverse].room += flow;
        }
        flow
    }

    pub(crate) fn solve(mut self) -> Option<Vec<i32>> {
        self.layer.resize(self.edges.len(), 0);
        self.next.resize(self.edges.len(), 0);
        let mut total = 0;
        let mut path = vec![];
        while self.levels() {
            self.next.fill(0);
            loop {
                let flow = self.send(HARD - total, &mut path);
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
