//! Release a complete edge of a placement. Reinsert large elements before
//! wiring junctions so a one-tile interface cannot reserve an entire bay.
use super::*;

struct Edge<'a> {
    shape: &'a [Shape],
    row: Vec<Option<Row>>,
    nets: &'a [Vec<Net>],
    size: P,
    roof: P,
    cut: i32,
    base: i32,
}

impl Edge<'_> {
    fn span(&self, i: usize, point: P) -> i32 {
        let s = &self.shape[i];
        point.0
            + s.halo
                .iter()
                .chain(&s.clear)
                .map(|p| p.0 + 1)
                .max()
                .unwrap_or(s.hi.0)
                .max(s.hi.0)
    }

    fn wire(&self, i: usize, p: P, sites: &[P], free: &[bool]) -> i32 {
        self.nets[i]
            .iter()
            .map(|link| {
                let mut weight = 2;
                let goal = link.target
                    + link.other.map_or(P::default(), |j| {
                        if free[j] {
                            weight = 1;
                        }
                        sites[j]
                    });
                (p + link.origin).distance(goal) * weight
            })
            .sum()
    }
    fn pattern(&self, i: usize, p: P, sites: &[P], free: &[bool]) -> i32 {
        let Some(row) = self.row[i] else {
            return 0;
        };
        sites
            .iter()
            .enumerate()
            .filter(|&(j, _)| j != i && !free[j])
            .map(|(j, &at)| self.row[j].map_or(0, |peer| row.affinity(p, peer, at)))
            .sum()
    }

    fn rank(&self, pos: &[P]) -> (i64, i32) {
        let mut end = self.base;
        let mut links = 0;
        let mut alignment = 0;
        let all = vec![false; pos.len()];
        for (i, &p) in pos.iter().enumerate() {
            end = end.max(self.span(i, p));
            links += self.wire(i, p, pos, &all);
            alignment += self.pattern(i, p, pos, &all);
        }
        let area = i64::from(end + (end - self.roof.0).max(0)) * i64::from(self.size.1);
        (area + i64::from(links - alignment) / 2, end)
    }

    fn place(
        &self,
        axis: usize,
        original: &[P],
        grid: &mut [Slot],
        front: &[usize],
    ) -> Option<Vec<P>> {
        let mut sites = original.to_vec();
        let mut free = vec![false; sites.len()];
        let mut order = front.to_vec();
        for &i in &order {
            free[i] = true;
            self.shape[i].write(grid, self.size, sites[i], -1);
        }
        order.sort_by_key(|&i| {
            let s = &self.shape[i];
            let span = s.hi - s.lo;
            let degree = self.nets[i].len();
            let priority = match axis {
                0 => span.area(),
                1 => span.0,
                _ => degree as i32,
            };
            (
                s.solid.len() <= 2,
                Reverse(priority),
                Reverse(degree),
                sites[i].1,
            )
        });
        let mut edge = self.base;
        for (j, &p) in original.iter().enumerate() {
            if !free[j] {
                edge = edge.max(self.span(j, p));
            }
        }
        for i in order {
            let s = &self.shape[i];
            let width = self.span(i, P::default());
            let mut best = None;
            let cap = self.roof.0.min(self.size.0 - 1).max(edge);
            let limit = (cap + 3).min(self.size.0 - 1) - s.hi.0;
            for y in 1 - s.lo.1..=self.roof.1 - 1 - s.hi.1 {
                for x in 1 - s.lo.0..=limit {
                    let at = P(x, y);
                    let Some(fringe) = s.cost(grid, self.size, at, true) else {
                        continue;
                    };
                    let length = self.wire(i, at, &sites, &free);
                    let pattern = self.pattern(i, at, &sites, &free);
                    let away = (self.cut - x - s.lo.0).max(0);
                    let right = x + width;
                    let excess = (right - cap).max(0);
                    let spread = (right - edge).max(0);
                    let scale = (s.hi.1 - s.lo.1).clamp(2, 14);
                    let rate = if axis == 1 { 3 } else { 1 };
                    let penalty =
                        excess * self.size.1 + away * scale / 2 + spread * scale / 3 + fringe * 3;
                    let rank = (
                        penalty + length - pattern * rate,
                        (at.1 - original[i].1).abs(),
                        at,
                    );
                    if best.is_none_or(|v| rank < v) {
                        best = Some(rank);
                    }
                }
            }
            let (_, _, point) = best?;
            sites[i] = point;
            free[i] = false;
            s.write(grid, self.size, point, 1);
            edge = edge.max(self.span(i, point));
        }
        Some(sites)
    }
}

pub(super) fn pack(
    job: &Job,
    graph: &Graph,
    shapes: &[Shape],
    nets: &[Vec<Net>],
    base: &Board,
    grid: &mut [Slot],
    size: P,
    offsets: &mut [P],
) -> usize {
    let fixed = base.bounds().1 .0;
    let end = shapes
        .iter()
        .zip(offsets.iter())
        .map(|(s, p)| p.0 + s.hi.0)
        .max()
        .unwrap_or(fixed);
    let width = shapes.iter().map(|s| s.hi.0 - s.lo.0).max().unwrap_or(1);
    let cut = (end - width).max(fixed);
    let mut front = Vec::new();
    for (i, &p) in offsets.iter().enumerate() {
        let s = &shapes[i];
        if p.0 + s.hi.0 > cut || s.solid.len() <= 2 {
            front.push(i);
        }
    }
    if front.len() < 2 {
        return 0;
    }
    let edge = Edge {
        shape: shapes,
        row: graph.blocks.iter().map(Row::of).collect(),
        nets,
        size,
        base: fixed,
        cut,
        roof: P(
            working_depth(job, end).saturating_add(1).min(end),
            job.max_interface.unwrap_or(size.1).min(size.1),
        ),
    };
    let start = edge.rank(offsets);
    let mut best = start;
    let mut chosen = None;
    for order in 0..3 {
        let mut board = grid.to_vec();
        if let Some(pos) = edge.place(order, offsets, &mut board, &front) {
            let grade = edge.rank(&pos);
            if grade < best && grade.1 <= start.1 {
                chosen = Some((pos, board));
                best = grade;
            }
        }
    }
    let Some((points, board)) = chosen else {
        return 0;
    };
    let count = points
        .iter()
        .zip(offsets.iter())
        .filter(|(a, b)| a != b)
        .count();
    offsets.copy_from_slice(&points);
    grid.copy_from_slice(&board);
    count
}
