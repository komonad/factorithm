//! Move a production row into a free strip after routing reveals which side
//! needs the through channel. The replay stores the translation in cell space.
use super::{Graph, Job, Placement};
use crate::board::{Board, P};
use serde_json::json;

pub(crate) struct Rows(Vec<(usize, P, P)>);

impl Rows {
    pub(crate) fn capture(job: &Job, g: &Graph, p: &Placement) -> Option<Self> {
        if job.beacons
            || job.platform()
            || job.recycle_overflow
            || job.floor.contains_key("refit")
            || !matches!(job.floor.get("packing")?.as_str()?, "front" | "dense_front")
            || crate::inserters::allowed(crate::board::STACK)
            || p.size.0.max(p.size.1) > crate::pipeline::LIMIT
        {
            return None;
        }
        let rows = g
            .blocks
            .iter()
            .zip(&p.offsets)
            .enumerate()
            .filter_map(|(i, (b, &pos))| {
                let cell = &b.cell.board;
                if !cell.entities.iter().any(|e| !e.recipe.is_empty()) {
                    return None;
                }
                let (lo, hi) = cell.production_bounds()?;
                Some((i, lo + pos, hi + pos))
            })
            .collect();
        Some(Self(rows))
    }

    fn step(&self, origin: P, extent: P) -> Option<(usize, i32, i32)> {
        let vertical = extent.1 > extent.0;
        let axes = |p: P| if vertical { P(p.1, p.0) } else { p };
        let P(width, depth) = axes(extent);
        if depth < 3 || width < 2 * depth {
            return None;
        }
        let P(x, y) = axes(origin);
        let mut steps = Vec::new();
        for &(id, start, end) in &self.0 {
            let (a, z) = (axes(start), axes(end));
            let overlap = z.0.min(x + width) - a.0.max(x);
            if overlap * 2 < width || overlap * 2 < z.0 - a.0 || z.0 - a.0 < z.1 - a.1 {
                continue;
            }
            let (gap, sign) = if z.1 <= y {
                (y - z.1, 1)
            } else if a.1 >= y + depth {
                (a.1 - y - depth, -1)
            } else {
                continue;
            };
            if gap > 2 {
                continue;
            }
            // Keep one transverse track outside the row for displaced links.
            let P(dx, dy) = axes(P(0, sign * (depth - 1)));
            steps.push((gap, -overlap, id, dx, dy));
        }
        steps
            .into_iter()
            .min()
            .map(|(_, _, id, dx, dy)| (id, dx, dy))
    }

    fn contract(
        &self,
        step: (usize, i32, i32),
        lo: P,
        hi: P,
        hole: P,
        extent: P,
    ) -> Vec<(usize, i32, i32)> {
        let (i, dx, dy) = step;
        let n = P(dx.signum(), dy.signum());
        let project = |p: P| p.0 * n.0 + p.1 * n.1;
        let outer = |a: P, z: P| project(a).max(project(z));
        let edge = outer(lo, hi);
        if outer(hole, hole + extent) != edge {
            return vec![];
        }
        // Sliding the row releases a track along the outside edge.
        // All other cells touching that edge must retreat together.
        let mut moves = vec![(i, dx - n.0, dy - n.1)];
        for &(id, a, z) in &self.0 {
            if id != i && outer(a, z) == edge {
                moves.push((id, -n.0, -n.1));
            }
        }
        moves
    }
    pub(crate) fn proposals(&self, job: &Job, b: &Board) -> Option<Vec<Job>> {
        let (lo, hi) = b.production_bounds()?;
        let (a, d) = crate::report::largest_void(b, lo, hi);
        let step = self.step(a, d)?;
        let edits = [vec![step], self.contract(step, lo, hi, a, d)];
        Some(
            edits
                .into_iter()
                .filter(|v| !v.is_empty())
                .map(|moves| {
                    let mut proposal = job.clone();
                    proposal
                        .floor
                        .insert("refit".into(), json!({"moves":moves}));
                    proposal
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slide_follows_the_free_strip_in_both_orientations() {
        let rows = Rows(vec![(3, P(5, 1), P(26, 8)), (8, P(0, 3), P(4, 8))]);
        assert_eq!(rows.step(P(4, 9), P(25, 5)), Some((3, 0, 4)));
        assert_eq!(rows.step(P(4, 9), P(25, 2)), None);
        assert_eq!(rows.step(P(31, 9), P(25, 5)), None);
        let rotated = Rows(vec![(5, P(10, 4), P(18, 25))]);
        assert_eq!(rotated.step(P(3, 3), P(6, 24)), Some((5, -5, 0)));
    }

    #[test]
    fn contraction_requires_an_open_edge_and_moves_all_its_occupants() {
        let rows = Rows(vec![
            (0, P(5, 1), P(26, 8)),
            (1, P(2, 7), P(4, 14)),
            (2, P(32, 7), P(38, 14)),
            (3, P(35, 1), P(38, 6)),
        ]);
        let hole = P(5, 9);
        let size = P(25, 5);
        let step = rows.step(hole, size).unwrap();
        assert!(rows
            .contract(step, P(0, 0), P(38, 16), hole, size)
            .is_empty());
        assert_eq!(
            rows.contract(step, P(0, 0), P(38, 14), hole, size),
            vec![(0, 0, 3), (1, 0, -1), (2, 0, -1)]
        );
    }
}
