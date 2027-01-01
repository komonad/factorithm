//! Distance to the fixed surface and the other routed networks. Remove
//! the active net first so an isolated trunk cannot anchor its own path.
use super::{Grid, Route};

impl Grid {
    pub(super) fn price_separation(&mut self, field: &mut Vec<u8>, footprint: &[u8]) {
        let w = self.w;
        field.resize(self.n, 0);
        for (i, v) in field.iter_mut().enumerate() {
            let slot = &self.slots[i];
            let wall = i % w == 0 || i % w + 1 == w;
            *v = if !wall
                && (slot.blocked && !slot.reserved || slot.usage > 0 || self.fixed[i] != 0)
            {
                0
            } else {
                6
            };
        }
        for i in 0..self.n {
            if i >= w {
                field[i] = field[i].min(field[i - w] + 1);
            }
            if i % w != 0 {
                field[i] = field[i].min(field[i - 1] + 1);
            }
        }
        for i in (0..self.n).rev() {
            if i + w < self.n {
                field[i] = field[i].min(field[i + w] + 1);
            }
            if i % w + 1 != w {
                field[i] = field[i].min(field[i + 1] + 1);
            }
        }
        for (i, cost) in field.iter_mut().enumerate() {
            let empty = cost.saturating_sub(1);
            *cost = empty * (empty + 1) / 2;
            self.slots[i].hull_cost = footprint
                .get(i)
                .copied()
                .unwrap_or_default()
                .saturating_add(*cost);
        }
    }
    pub(super) fn reset_separation(&mut self, footprint: &[u8]) {
        for (i, s) in self.slots[..self.n].iter_mut().enumerate() {
            s.hull_cost = footprint.get(i).copied().unwrap_or_default();
        }
    }
}

pub(super) fn exposure(route: &Route, field: &[u8]) -> usize {
    if field.is_empty() {
        return 0;
    }
    route
        .resources
        .iter()
        .filter_map(|&p| field.get(p))
        .map(|&n| usize::from(n))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_parallel_line_scores_the_gap_to_the_nearest_occupied_row() {
        let mut g = Grid::new(14, 8, false);
        for x in 1..13 {
            g.slots[4 * g.w + x].blocked = true;
        }
        let mut field = Vec::new();
        g.price_separation(&mut field, &[]);
        assert_eq!(field[3 * g.w + 5], 0);
        assert_eq!(field[2 * g.w + 5], 1);
        assert_eq!(field[5], 6);
        let run = |y:usize| Route {
            resources: (1..13).map(|x| x + y * 14).collect(),
            ..Route::default()
        };
        assert!(exposure(&run(0), &field) > exposure(&run(2), &field));
        let root = 5;
        g.slots[root].usage = 1;
        g.price_separation(&mut field, &[]);
        assert_eq!(field[6], 0);
        g.slots[root].usage = 0;
        g.price_separation(&mut field, &[]);
        assert_eq!(field[6], 6);
        g.reset_separation(&[]);
        assert_eq!(g.slots[6].hull_cost, 0);
    }
}
