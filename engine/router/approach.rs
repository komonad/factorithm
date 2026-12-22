//! Probe short connections before committing the position of a junction.
//! Device footprints and underground reservations are permanent. Each trial
//! releases all of its contacts and paths when the trial ends.
use super::{Grid, SURFACE_STEP};
use crate::board::{Board, Pin, P};

pub(crate) struct Probe {
    pub(super) grid: Grid,
    closed: Vec<usize>,
    size: P,
}

impl Probe {
    pub(crate) fn new(board: &Board, size: P) -> Self {
        let mut grid = Grid::new(size.0 as usize, size.1 as usize, true);
        grid.polish = 28;
        grid.bend = 8;
        for p in board.occ.keys().chain(&board.reserved) {
            if p.inside(size) {
                grid.slots[p.index(size.0)].blocked = true;
            }
        }
        for y in 0..size.1 {
            for x in [0, size.0 - 1] {
                grid.slots[P(x, y).index(size.0)].blocked = true;
            }
        }
        for t in &board.tunnels {
            if t.layer == 3 || !t.a.inside(size) || !t.b.inside(size) {
                continue;
            }
            let layer = (t.layer + usize::from(t.d % 2)) * grid.n;
            for i in 0..=t.a.distance(t.b) {
                grid.slots[layer + t.a.step(t.d, i).index(size.0)].blocked = true;
            }
        }
        Self {
            grid,
            size,
            closed: Vec::new(),
        }
    }
    pub(crate) fn commit(&mut self, p: P) {
        if p.inside(self.size) {
            self.grid.slots[p.index(self.size.0)].blocked = true;
        }
    }
    fn hold(&mut self, i: usize) {
        if !self.grid.slots[i].blocked {
            self.grid.slots[i].blocked = true;
            self.closed.push(i);
        }
    }
    pub(crate) fn price(
        &mut self,
        blocked: impl Iterator<Item = P>,
        pins: &mut [(Pin, Pin)],
    ) -> i32 {
        for p in blocked {
            if p.inside(self.size) {
                self.hold(p.index(self.size.0));
            }
        }
        let mut score = 0;
        pins.sort_by_key(|(a, z)| a.p.distance(z.p));
        for &(a, z) in pins.iter() {
            let span = a.p.distance(z.p);
            if span > 30 || !a.p.inside(self.size) || !z.p.inside(self.size) {
                continue;
            }
            let begin = a.p.index(self.size.0);
            let end = z.p.index(self.size.0);
            let limit = SURFACE_STEP * (span + 18);
            let Some(r) = self
                .grid
                .belt_until(begin, a.d as usize, end, z.d as usize, limit)
            else {
                score += 26;
                continue;
            };
            let mut length = 1;
            let mut pairs = 0;
            for e in &r.edges {
                length += 1 + self.grid.distance(e.from, e.to);
                pairs += i32::from(e.kind >= 4);
            }
            score += 2 * (length - span).max(0) + 3 * pairs + r.bends as i32;
            for i in r.resources {
                self.hold(i);
            }
        }
        for i in self.closed.drain(..) {
            self.grid.slots[i].blocked = false;
        }
        score
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, W};
    #[test]
    fn each_trial_releases_detours_and_bores() {
        let mut p = Probe::new(&Board::default(), P(24, 12));
        let mut pins = [(Pin::new(P(3, 6), E), Pin::new(P(14, 6), E))];
        let empty = p.price(std::iter::empty(), &mut pins);
        assert_eq!(empty, 0);
        assert!(p.price([P(8, 6)].into_iter(), &mut pins) > empty);
        assert_eq!(p.price(std::iter::empty(), &mut pins), empty);
        pins[0].0.d = W;
        assert!(p.price(std::iter::empty(), &mut pins) > empty);
    }
}
