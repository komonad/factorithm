//! Adjacent beacon rows can occupy two parallel corridors while serving
//! only the outside machines. A corridor is shareable only after relocating
//! production blocks and checking the resulting service and routes.
use crate::board::{Board, Entity, BEACON, P};
use crate::catalog::data;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) type Contacts<'a> = BTreeMap<P, Vec<&'a Entity>>;

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Debug)]
pub(crate) enum Axis {
    Horizontal,
    Vertical,
}

impl Axis {
    pub fn point(self, along: i32, normal: i32) -> P {
        match self {
            Self::Horizontal => P(along, normal),
            Self::Vertical => P(normal, along),
        }
    }

    fn coord(self, p: P) -> (i32, i32) {
        let P(a, n) = self.point(p.0, p.1);
        (a, n)
    }

    fn outside(self, clients: &[&Entity], center: i32, side: i32) -> bool {
        !clients.is_empty()
            && clients.iter().all(|e| {
                let (_, x) = self.coord(e.pos);
                let (_, w) = self.coord(e.size);
                let lo = x - w / 2;
                if side < 0 {
                    lo + w <= center - 1
                } else {
                    lo >= center + 2
                }
            })
    }
}

#[derive(Debug)]
pub(crate) struct Band {
    pub axis: Axis,
    pub start: i32,
    pub end: i32,
    pub normal: i32,
    pub clients: [BTreeSet<P>; 2],
}

impl Band {
    pub fn span(&self) -> i32 {
        self.end - self.start
    }
}

/// Use the common face in tiles. An offset pair contributes one or two
/// tiles, so a staggered pair cannot count the same column twice.
pub(crate) fn bands(contacts: &Contacts<'_>) -> Vec<Band> {
    let mut pieces = Vec::new();
    for (&p, clients) in contacts {
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let (a, n) = axis.coord(p);
            if !axis.outside(clients, n, -1) {
                continue;
            }
            for delta in -2..=2 {
                let q = axis.point(a + delta, n + 3);
                let Some(other) = contacts.get(&q) else {
                    continue;
                };
                if axis.outside(other, n + 3, 1) {
                    pieces.push((axis, n, a - 1 + delta.max(0), a + 2 + delta.min(0), p, q));
                }
            }
        }
    }
    pieces.sort_unstable();
    let mut result = Vec::<Band>::new();
    for (axis, normal, start, end, p, q) in pieces {
        if result
            .last()
            .is_none_or(|b| b.axis != axis || b.normal != normal || b.end < start)
        {
            result.push(Band {
                axis,
                normal,
                start,
                end,
                clients: Default::default(),
            });
        }
        let b = result.last_mut().unwrap();
        b.end = b.end.max(end);
        for (set, site) in b.clients.iter_mut().zip([p, q]) {
            set.extend(contacts[&site].iter().map(|e| e.pos));
        }
    }
    // One isolated opposing pair does not form two rows.
    result.retain(|b| b.span() >= 6);
    result.sort_by_key(|b| std::cmp::Reverse(b.span()));
    result
}

pub(crate) fn on_board(b: &Board) -> Vec<Band> {
    let machines = b
        .entities
        .iter()
        .filter(|e| data().machines.contains_key(&e.name))
        .collect::<Vec<_>>();
    let contacts = b
        .entities
        .iter()
        .filter(|e| e.name == BEACON)
        .map(|e| {
            let p = e.pos;
            let clients = machines
                .iter()
                .copied()
                .filter(|m| {
                    let a = m.pos - P(m.size.0 / 2, m.size.1 / 2) - P(4, 4);
                    let z = a + m.size + P(8, 8);
                    p.0 >= a.0 && p.0 < z.0 && p.1 >= a.1 && p.1 < z.1
                })
                .collect::<Vec<_>>();
            (p, clients)
        })
        .collect();
    bands(&contacts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::N;
    use serde_json::json;

    fn strip(axis: Axis, offset: i32, count: i32, distance: i32) -> Board {
        let mut b = Board::default();
        for i in 0..count {
            let x = 3 * i;
            for (u, v) in [(x, 0), (x + offset, 10 + distance)] {
                b.add("assembling-machine-3", axis.point(u, v), N, json!({}))
                    .unwrap();
            }
            b.beacon(axis.point(x, 5)).unwrap();
            if distance > 0 {
                b.beacon(axis.point(x + offset, 5 + distance)).unwrap();
            }
        }
        b
    }

    #[test]
    fn counts_overlapping_columns_once_in_either_orientation() {
        for axis in [Axis::Horizontal, Axis::Vertical] {
            for offset in [-2, -1, 0, 1, 2] {
                let g = on_board(&strip(axis, offset, 4, 3));
                assert_eq!(g.len(), 1);
                assert_eq!(g[0].axis, axis);
                assert_eq!(g[0].span(), 12 - offset.abs());
                assert_eq!(g[0].clients[0].len(), 4);
                assert_eq!(g[0].clients[1].len(), 4);
            }
        }
    }

    #[test]
    fn excludes_shared_and_isolated_pairs() {
        for axis in [Axis::Horizontal, Axis::Vertical] {
            assert!(on_board(&strip(axis, 0, 5, 0)).is_empty());
            assert!(on_board(&strip(axis, 0, 1, 3)).is_empty());
            assert!(on_board(&strip(axis, 0, 2, 4)).is_empty());
        }
    }
}
