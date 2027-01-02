//! Compare the last material pickups before binding a return corridor.
//! Heat must reach the far wall along an orthogonal path. A pair of
//! opposing arms can plug an otherwise open aisle completely.
use super::*;
use std::collections::VecDeque;

pub(super) struct Reach {
    width: i32,
    origin: P,
    open: Vec<bool>,
    targets: Vec<bool>,
    size: P,
}

impl Reach {
    pub fn new(base: &Board, span: P, mid: i32) -> Self {
        let width = span.0;
        let mut open = vec![true; span.area() as usize];
        let mut targets = vec![false; open.len()];
        for e in &base.entities {
            if e.name != HEAT {
                for p in e.tiles().filter(|p| p.inside(span)) {
                    open[p.index(width)] = false;
                }
            }
            if e.name == TOWER {
                for (x, y, _) in crate::geometry::heating_sockets() {
                    let p = e.pos + P(x, y);
                    if p.inside(span) {
                        targets[p.index(width)] = true;
                    }
                }
            }
        }
        Self {
            width,
            origin: P(width - 1, mid),
            open,
            targets,
            size: span,
        }
    }

    pub fn cost(&self, unit: &Board) -> i32 {
        let mut open = self.open.clone();
        for p in unit.occ.keys().filter(|p| p.inside(self.size)) {
            open[p.index(self.width)] = false;
        }
        let mut queue = VecDeque::from([(self.origin, 0)]);
        open[self.origin.index(self.width)] = false;
        while let Some((p, d)) = queue.pop_front() {
            if self.targets[p.index(self.width)] {
                return d;
            }
            for q in p.neighbors().into_iter().filter(|p| p.inside(self.size)) {
                if std::mem::take(&mut open[q.index(self.width)]) {
                    queue.push_back((q, d + 1));
                }
            }
        }
        self.size.area()
    }
}
