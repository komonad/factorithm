//! Couple neighbouring rows before assigning final routes. Two rows can
//! exchange floor space even if neither has a legal improving move alone.
use super::*;
use std::cmp::Reverse;
mod edge;

#[derive(Clone, Copy)]
struct Row {
    lo: P,
    hi: P,
    count: i32,
    step: usize,
}

impl Row {
    fn of(block: &crate::synthesis::Block) -> Option<Self> {
        let cell = &block.cell;
        let machines = cell
            .board
            .entities
            .iter()
            .filter(|e| e.production_site() && e.name != BEACON)
            .collect::<Vec<_>>();
        let points = machines.iter().flat_map(|e| e.tiles()).collect::<Vec<_>>();
        if points.is_empty() {
            return None;
        }
        let (lo, hi) = frame(&points);
        Some(Self {
            lo,
            hi,
            count: machines.len() as i32,
            step: cell.step,
        })
    }

    fn affinity(self, at: P, other: Self, pos: P) -> i32 {
        let (a, z) = (self.lo + at, self.hi + at);
        let (l, r) = (other.lo + pos, other.hi + pos);
        let dx = a.0.max(l.0) - z.0.min(r.0);
        let dy = a.1.max(l.1) - z.1.min(r.1);
        let alike = self.step == other.step;
        let mut score = 0;
        let sites = self.count.min(other.count);
        if dx < 0 && (3..=8).contains(&dy) {
            // A three-tile strip shared by both rows yields a reward
            // proportional to its overlap. A machine face may also carry
            // two tracks between the building and the strip.
            let ends = i32::from(a.0 == l.0) + i32::from(z.0 == r.0);
            score += (-dx) * (3 - (dy - 7).abs()).max(0) + ends * sites * 3;
            if alike && ends > 0 {
                score += sites * 3;
            }
        }
        if dy < 0 && (0..=6).contains(&dx) {
            let aligned = a.1 == l.1 || z.1 == r.1;
            if aligned {
                score += (-dy) * (7 - dx) + sites * if alike { 6 } else { 2 };
            }
        }
        score
    }
}

struct Field<'a> {
    shapes: &'a [Shape],
    rows: Vec<Option<Row>>,
    nets: &'a [Vec<Net>],
    pressure: Vec<i32>,
    size: P,
    limit: i32,
    start: i32,
}

impl Field<'_> {
    fn strain(&self, i: usize, at: P) -> i32 {
        if self.pressure.is_empty() {
            return 0;
        }
        let s = &self.shapes[i];
        let at_tile = |q: &P| {
            let p = *q + at;
            if p.inside(self.size) {
                self.pressure[p.index(self.size.0)]
            } else {
                0
            }
        };
        s.solid.iter().map(at_tile).sum::<i32>()
            + s.halo.iter().map(at_tile).sum::<i32>() / 2
            + s.clear.iter().map(at_tile).sum::<i32>() * 2
    }

    fn edge(&self, i: usize, at: P) -> i32 {
        at.0 + self.shapes[i].hi.0 + 1
    }
    fn envelope(&self, end: i32) -> i32 {
        (end + 2 * (end - self.limit).max(0)) * self.size.1
    }

    fn local(&self, i: usize, at: P, offsets: &[P], skip: usize) -> i32 {
        let s = &self.shapes[i];
        let wiring = self.nets[i]
            .iter()
            .filter(|v| v.other != Some(skip))
            .map(|net| {
                (net.origin + at)
                    .distance(net.target + net.other.map_or(P::default(), |j| offsets[j]))
            })
            .sum::<i32>();
        let mut regular = 0;
        if let Some(row) = self.rows[i] {
            for (j, &p) in offsets.iter().enumerate() {
                if j == i || j == skip {
                    continue;
                }
                if let Some(peer) = self.rows[j] {
                    regular += row.affinity(at, peer, p);
                }
            }
        }
        let weight = (s.hi.1 - s.lo.1).clamp(2, 14);
        let pull = (at.0 + s.lo.0) * weight / 2;
        pull + 2 * wiring - regular + self.strain(i, at)
    }

    fn coupled(&self, a: usize, p: P, b: usize, q: P) -> i32 {
        let wire = self.nets[a]
            .iter()
            .filter(|net| net.other == Some(b))
            .map(|net| (net.origin + p).distance(net.target + q))
            .sum::<i32>();
        let alignment = self.rows[a]
            .zip(self.rows[b])
            .map_or(0, |(l, r)| l.affinity(p, r, q));
        2 * wire - alignment
    }

    fn moves(&self, i: usize, j: usize, edge: i32, grid: &[Slot], pos: &[P]) -> Vec<(P, i32)> {
        let s = &self.shapes[i];
        let old = pos[i];
        let mut choices = vec![(old, self.local(i, old, pos, j))];
        let xmax = (edge + 3).min(self.size.0);
        let visible = |q: P| {
            q.distance(old) <= 5
                || q.distance(pos[j]) <= 5
                || (q.0 - old.0).abs() <= 2
                || (q.1 - old.1).abs() <= 1
        };
        let mut offers = Vec::new();
        for y in 1 - s.lo.1..=self.size.1 - 1 - s.hi.1 {
            for x in 1 - s.lo.0..=xmax - 1 - s.hi.0 {
                let p = P(x, y);
                if p == old || !visible(p) && p.0 > old.0 {
                    continue;
                }
                let Some(fringe) = s.cost(grid, self.size, p, true) else {
                    continue;
                };
                let cost = self.local(i, p, pos, j) + 2 * fringe;
                offers.push((
                    cost + self.envelope(edge.max(self.edge(i, p))),
                    old.distance(p),
                    p,
                    cost,
                ));
            }
        }
        offers.sort_unstable();
        for (_, _, at, cost) in offers {
            if choices.len() > 2 && choices.iter().any(|(p, _)| p.distance(at) < 3) {
                continue;
            }
            choices.push((at, cost));
            if choices.len() == 9 {
                break;
            }
        }
        choices
    }

    fn exchange(&self, pair: (usize, usize), offsets: &mut [P], grid: &mut [Slot]) -> bool {
        let (i, j) = pair;
        let left = &self.shapes[i];
        let right = &self.shapes[j];
        let (a, b) = (offsets[i], offsets[j]);
        let mut end = self.start;
        for (k, &q) in offsets.iter().enumerate() {
            if k != i && k != j {
                end = end.max(self.edge(k, q));
            }
        }
        let edge = end.max(self.edge(i, a)).max(self.edge(j, b));
        left.write(grid, self.size, a, -1);
        right.write(grid, self.size, b, -1);
        let xs = self.moves(i, j, edge, grid, offsets);
        let ys = self.moves(j, i, edge, grid, offsets);
        let rank = |(p, l): (P, i32), (q, r): (P, i32)| {
            let extent = end.max(self.edge(i, p)).max(self.edge(j, q));
            let cost = self.envelope(extent) + l + r + self.coupled(i, p, j, q);
            (cost, p.distance(a) + q.distance(b), p, q)
        };
        let mut best = rank(xs[0], ys[0]);
        for &x in &xs {
            left.write(grid, self.size, x.0, 1);
            for &y in &ys {
                let candidate = rank(x, y);
                if candidate >= best {
                    continue;
                }
                if right.cost(grid, self.size, y.0, true).is_some() {
                    best = candidate;
                }
            }
            left.write(grid, self.size, x.0, -1);
        }
        offsets[i] = best.2;
        offsets[j] = best.3;
        left.write(grid, self.size, best.2, 1);
        right.write(grid, self.size, best.3, 1);
        (a, b) != (best.2, best.3)
    }
}

fn pressure_map(size: P, feedback: &Pressure) -> Vec<i32> {
    let mut values = vec![0; size.area() as usize];
    for (&center, penalty) in feedback
        .hot
        .iter()
        .map(|q| (q, 4))
        .chain(feedback.lost.iter().map(|q| (q, 2)))
    {
        for q in square(center, 5).filter(|p| p.inside(size)) {
            let d = center.distance(q);
            values[q.index(size.0)] += penalty * (3 - d).max(0);
        }
    }
    values
}

// The working edge is a hint for row exchange. Final admission and
// candidate ranking always use the job's physical limits.
fn working_depth(job: &Job, fallback: i32) -> i32 {
    job.floor
        .get("packing_depth")
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .or(job.max_depth)
        .unwrap_or(fallback)
}

pub(super) fn adjust(
    job: &Job,
    graph: &Graph,
    shapes: &[Shape],
    nets: &[Vec<Net>],
    base: &Board,
    grid: &mut [Slot],
    size: P,
    offsets: &mut [P],
    feedback: Option<&Pressure>,
) -> usize {
    let moved = if feedback.is_none() {
        edge::pack(job, graph, shapes, nets, base, grid, size, offsets)
    } else {
        0
    };
    let field = Field {
        shapes,
        nets,
        size,
        rows: graph.blocks.iter().map(Row::of).collect(),
        pressure: feedback.map_or_else(Vec::new, |v| pressure_map(size, v)),
        limit: working_depth(job, size.0).saturating_add(2),
        start: base.bounds().1 .0,
    };
    let mut pairs = BTreeSet::new();
    let active = (0..shapes.len())
        .filter(|&i| {
            matches!(
                graph.blocks[i].kind,
                "row" | "recovery" | "node" | "fluid" | "assembly" | "drain"
            )
        })
        .collect::<Vec<_>>();
    for &i in &active {
        let p = offsets[i];
        let strain = field.strain(i, p);
        if feedback.is_some() && strain == 0 {
            continue;
        }
        let mut others = Vec::new();
        for &j in &active {
            if i == j {
                continue;
            }
            let q = offsets[j];
            let a = &shapes[i];
            let b = &shapes[j];
            let dx = (p.0 + a.lo.0).max(q.0 + b.lo.0) - (p.0 + a.hi.0).min(q.0 + b.hi.0);
            let dy = (p.1 + a.lo.1).max(q.1 + b.lo.1) - (p.1 + a.hi.1).min(q.1 + b.hi.1);
            let linked = nets[i].iter().filter(|v| v.other == Some(j)).count() as i32;
            let value =
                4 * linked + (-dx).max(0).min(12) + (-dy).max(0).min(12) - dx.max(0) - dy.max(0);
            others.push((Reverse(value), j));
        }
        others.sort_unstable();
        for &(_, j) in others.iter().take(2) {
            pairs.insert((i.min(j), j.max(i)));
        }
    }
    let mut order = pairs.into_iter().collect::<Vec<_>>();
    order.sort_by_key(|&(i, j)| {
        Reverse((
            field.strain(i, offsets[i]) + field.strain(j, offsets[j]),
            field.edge(i, offsets[i]).max(field.edge(j, offsets[j])),
        ))
    });
    moved
        + order
            .into_iter()
            .filter(|&p| field.exchange(p, offsets, grid))
            .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_occupied_bays_can_exchange_their_loads() -> Answer<()> {
        let mut b = Board::default();
        for x in 0..4 {
            b.belt(P(x, 0), E)?;
        }
        let shapes = [0, 1].map(|_| Shape::new(&b, std::iter::empty(), std::iter::empty()));
        let size = P(6, 4);
        let mut grid = vec![Slot::default(); size.area() as usize];
        let start = [P(1, 1), P(1, 2)];
        for (s, p) in shapes.iter().zip(start) {
            s.write(&mut grid, size, p, 1);
        }
        let mut at = start;
        let nets = [1, 0].map(|i| {
            vec![Net {
                origin: P(0, 0),
                other: None,
                target: start[i],
            }]
        });
        let field = Field {
            shapes: &shapes,
            nets: &nets,
            size,
            rows: vec![None, None],
            pressure: Vec::new(),
            limit: size.0,
            start: 0,
        };
        assert!(field.exchange((0, 1), &mut at, &mut grid));
        assert_eq!(at, [start[1], start[0]]);
        assert!(!field.exchange((0, 1), &mut at, &mut grid));
        assert_eq!(grid.iter().filter(|s| s.solid == 1).count(), 8);
        Ok(())
    }

    #[test]
    fn conflict_penalties_are_local_and_clipped() {
        let size = P(12, 10);
        let feedback = Pressure {
            hot: BTreeSet::from([P(0, 0)]),
            lost: vec![P(11, 9)],
        };
        let p = pressure_map(size, &feedback);
        assert_eq!(p.len(), 120);
        assert!(p[0] > p[1] && p[1] > p[2]);
        assert!(p[119] > p[118]);
        assert_eq!(p[5], 0);
    }

    #[test]
    fn common_tower_strips_favour_equal_endpoints() {
        let row = Row {
            lo: P(1, 0),
            hi: P(21, 4),
            count: 5,
            step: 1,
        };
        let paired = |p| row.affinity(P(0, 0), row, p);
        assert!(paired(P(0, 11)) > paired(P(3, 11)));
        assert!(paired(P(3, 11)) > paired(P(3, 20)));
        assert!(paired(P(21, 0)) > paired(P(21, 1)));
    }
}
