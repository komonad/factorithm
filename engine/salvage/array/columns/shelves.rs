//! Place each overflow processor on the two faces of its own mixed belt.
//! At pitches greater than the reach of one processor only adjacent rows
//! can collide. A partial packing is then described by its last row.
use super::{east, Board, Rack, P};

struct Form<'a> {
    board: &'a Board,
    width: i32,
    first: i32,
    spans: Vec<Option<(i32, i32)>>,
}

impl<'a> Form<'a> {
    fn new(board: &'a Board, rack: &Board, q: P, pitch: i32) -> Option<Self> {
        let mut spans = vec![None; (2 * pitch - 1) as usize];
        let mut width = 0;
        for &P(x, y) in board.occ.keys().chain(&board.reserved) {
            if y.abs() >= pitch || x < 0 {
                return None;
            }
            let (a, b) = spans[(y + pitch - 1) as usize].get_or_insert((x, x + 1));
            *a = (*a).min(x);
            *b = (*b).max(x + 1);
            width = width.max(x + 1);
        }
        let mut first = q.0;
        for &P(x, y) in rack.occ.keys().chain(&rack.reserved) {
            let dy = y - q.1;
            if dy == 0 && x >= q.0 {
                return None;
            }
            if dy.abs() < pitch {
                if let Some((a, _)) = spans[(dy + pitch - 1) as usize] {
                    first = first.max(x + 1 - a);
                }
            }
        }
        Some(Self {
            board,
            width,
            first,
            spans,
        })
    }

    /// If two rows share a horizontal strip, either processor may be
    /// installed first. The other starts beyond its occupied row ends.
    fn limits(&self, next: &Self, pitch: i32) -> (i32, i32) {
        let mut right = i32::MIN;
        let mut left = i32::MAX;
        for (above, below) in self.spans[pitch as usize..].iter().zip(&next.spans) {
            if let (Some((a, b)), Some((c, d))) = (above, below) {
                right = right.max(b - c);
                left = left.min(a - d);
            }
        }
        (left, right)
    }
}

#[derive(Clone, Copy)]
struct Node {
    form: usize,
    x: i32,
    prev: usize,
    cost: (i32, usize, usize),
}

pub(super) fn solve(
    rack: &Rack,
    queues: &[P],
    tails: &[Board],
    options: &[Vec<Board>],
    pitch: i32,
) -> Option<Board> {
    let forms = queues
        .iter()
        .zip(tails)
        .zip(options)
        .map(|((&q, base), variants)| {
            std::iter::once(base)
                .chain(variants)
                .filter_map(|b| Form::new(b, &rack.board, q, pitch))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    // Two alternating strips always accommodate the most balanced form.
    let mut start = 0;
    let mut width = 0;
    for row in &forms {
        let narrow = row.iter().min_by_key(|f| (f.width, f.first))?;
        start = start.max(narrow.first);
        width = width.max(narrow.width);
    }
    let edge = start + width * 2;
    let mut paths: Vec<Vec<Node>> = Vec::new();
    for (i, row) in forms.iter().enumerate() {
        let mut states = Vec::new();
        for (form, current) in row.iter().enumerate() {
            let limits = if i == 0 {
                vec![]
            } else {
                forms[i - 1]
                    .iter()
                    .map(|f| f.limits(current, pitch))
                    .collect()
            };
            for x in current.first..=edge - current.width {
                let end = x + current.width;
                let n = (x - queues[i].0) as usize + current.board.entities.len();
                let cost = (end, n, usize::from(form != 0));
                let (cost, prev) = if let Some(prior) = paths.last() {
                    let pick = prior
                        .iter()
                        .enumerate()
                        .filter_map(|(index, node)| {
                            let (left, right) = limits[node.form];
                            let d = x - node.x;
                            if d > left && d < right {
                                return None;
                            }
                            Some((
                                (node.cost.0.max(end), node.cost.1 + n, node.cost.2 + cost.2),
                                index,
                            ))
                        })
                        .min();
                    let Some(best) = pick else { continue };
                    best
                } else {
                    (cost, 0)
                };
                states.push(Node {
                    form,
                    x,
                    prev,
                    cost,
                });
            }
        }
        if states.is_empty() {
            return None;
        }
        paths.push(states);
    }
    let mut index = paths
        .last()?
        .iter()
        .enumerate()
        .min_by_key(|(_, n)| n.cost)?
        .0;
    let mut chosen = Vec::new();
    for row in paths.iter().rev() {
        chosen.push(row[index]);
        index = row[index].prev;
    }
    let mut b = rack.board.clone();
    for ((row, &q), node) in forms.iter().zip(queues).zip(chosen.iter().rev()) {
        east(&mut b, q.1, q.0, node.x, "").ok()?;
        b.append(row[node.form].board, P(node.x, q.1)).ok()?;
    }
    Some(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::E;
    use crate::plan::Answer;

    // The three belts have six rows of service, but only four strips
    // of free space. Both outside processors can use the exterior faces.
    fn profile(upper: usize, lower: usize) -> Board {
        let mut b = Board::default();
        for x in 0..upper.max(lower) as i32 {
            b.belt(P(x, 0), E).unwrap();
            for y in 1..=2 {
                if x < upper as i32 {
                    b.belt(P(x, -y), E).unwrap();
                }
                if x < lower as i32 {
                    b.belt(P(x, y), E).unwrap();
                }
            }
        }
        b
    }

    #[test]
    fn independent_faces_fill_both_sides_of_a_shared_corridor() -> Answer<()> {
        let rack = Rack::default();
        let tails = [profile(2, 2), profile(3, 3), profile(2, 2)];
        let queues = [P(2, 2), P(2, 5), P(2, 8)];
        let old = solve(&rack, &queues, &tails, &[vec![], vec![], vec![]], 3).unwrap();
        let forms = [vec![profile(4, 0)], vec![], vec![profile(0, 4)]];
        let packed = solve(&rack, &queues, &tails, &forms, 3).unwrap();
        assert_eq!(old.bounds().1 .0, 7);
        assert_eq!(packed.bounds().1 .0, 6);
        assert!(packed.get(P(3, 0)).is_some());
        assert!(packed.get(P(3, 10)).is_some());
        Ok(())
    }

    #[test]
    fn a_tail_cannot_cross_an_adjacent_pickup_line() {
        let rack = Rack::default();
        let tails = [profile(2, 2), profile(3, 3)];
        let queues = [P(0, 0), P(0, 2)];
        assert!(solve(&rack, &queues, &tails, &[vec![], vec![]], 2).is_none());
    }
}
