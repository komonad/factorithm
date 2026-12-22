//! A terminal pickup line permits either commodity on the near lane.
//! The approaches move together, including their guard ownership.
use super::*;

impl Grid {
    fn switches(&self, m: Merge, nets: &[Net]) -> Option<([Leg; 2], [usize; 2])> {
        let [i, j] = m.inputs;
        let legs = [Leg::read(&nets[i])?, Leg::read(&nets[j])?];
        let [a, b] = legs;
        if !m.swappable
            || a.end != b.end
            || a.arrival % 4 != ((b.arrival % 4) ^ 2)
            || legs.iter().any(|l| l.arrival & 4 != 0 || l.arrival >= 16)
        {
            return None;
        }
        let goals = [
            self.step(a.end, (a.arrival % 4) ^ 2)?,
            self.step(b.end, (b.arrival % 4) ^ 2)?,
        ];
        if legs.iter().any(|l| {
            self.step(l.start, l.dir)
                .is_some_and(|p| goals.contains(&p) || p == l.end)
        }) {
            return None;
        }
        Some((legs, goals))
    }

    fn try_lanes(&mut self, legs: [Leg; 2], first: usize) -> Option<([Route; 2], Cost)> {
        let path = |g: &mut Grid, l: Leg| {
            g.belt(l.start, l.dir, l.end, l.arrival)
                .filter(Route::simple)
        };
        let a = path(self, legs[first])?;
        for &p in &a.resources {
            self.slots[p].usage += 1;
        }
        let other = path(self, legs[first ^ 1]);
        for &p in &a.resources {
            self.slots[p].usage -= 1;
        }
        let b = other?;
        let mut cost = Cost::default();
        cost.add(&a, self);
        cost.add(&b, self);
        let routes = if first == 0 { [a, b] } else { [b, a] };
        Some((routes, cost))
    }

    // An inaccessible approach must be reconsidered before the first round:
    // the ordinary router stops immediately if a single path is impossible.
    pub(in crate::router) fn seed_lanes(&mut self, merges: &[Merge], nets: &mut [Net]) {
        let old = (self.weight, self.bend);
        self.weight = 60;
        self.bend = 6;
        for &m in merges {
            let Some((legs, [a, b])) = self.switches(m, nets) else {
                continue;
            };
            let base = self.try_lanes(legs, 0).map(|v| v.1);
            let swapped = legs.map(|l| Leg {
                arrival: l.arrival ^ 2,
                ..l
            });
            self.guards.swap(a, b);
            if self
                .try_lanes(swapped, 0)
                .is_some_and(|(_, cost)| base.is_none_or(|v| cost < v && cost.length <= v.length))
            {
                for i in m.inputs {
                    if let Net::Belt(_, _, _, d) = &mut nets[i] {
                        *d ^= 2;
                    }
                }
            } else {
                self.guards.swap(a, b);
            }
        }
        (self.weight, self.bend) = old;
    }

    pub(in crate::router) fn flip_lanes(
        &mut self,
        merges: &[Merge],
        nets: &mut [Net],
        routes: &mut [Route],
        archive: &mut Archive,
        hard: bool,
    ) {
        let old = (self.weight, self.bend, self.polish);
        self.weight = INF;
        self.bend = 6;
        self.polish = 24;
        for &m in merges {
            let Some((legs, [a, b])) = self.switches(m, nets) else {
                continue;
            };
            let blocked = m
                .inputs
                .iter()
                .any(|&i| routes[i].resources.iter().any(|&p| self.slots[p].usage > 1));
            if !hard && !blocked {
                continue;
            }
            let mut base = Cost::default();
            for i in m.inputs {
                base.add(&routes[i], self);
                for &p in &routes[i].resources {
                    self.slots[p].usage -= 1;
                }
            }
            let swapped = legs.map(|l| Leg {
                arrival: l.arrival ^ 2,
                ..l
            });
            self.guards.swap(a, b);
            let best = (0..2)
                .filter_map(|first| self.try_lanes(swapped, first))
                .min_by_key(|v| v.1);
            if let Some((pair, _)) = best.filter(|(_, cost)| {
                blocked
                    || (*cost < base && cost.length <= base.length && cost.pairs <= base.pairs + 1)
            }) {
                for (i, path) in m.inputs.into_iter().zip(pair) {
                    if let Net::Belt(_, _, _, d) = &mut nets[i] {
                        *d ^= 2;
                    }
                    routes[i] = path;
                    archive.paths[i].clear();
                }
            } else {
                self.guards.swap(a, b);
            }
            for i in m.inputs {
                for &p in &routes[i].resources {
                    self.slots[p].usage += 1;
                }
            }
        }
        (self.weight, self.bend, self.polish) = old;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_driver_identity_when_exchanging_guarded_arrivals() {
        let mut g = Grid::new(17, 15, false);
        let goal = 7 * 17 + 12;
        let top = 2 * 17 + 3;
        let lower = 12 * 17 + 3;
        for tile in [goal, top, lower] {
            g.slots[tile].blocked = true;
        }
        g.guards[goal + 17] = top + 1;
        g.guards[goal - 17] = lower + 1;
        let mut nets = [Net::Belt(top, 1, goal, 8), Net::Belt(lower, 1, goal, 2)];
        let mut m = Merge {
            inputs: [0, 1],
            heading: 1,
            far: None,
            swappable: false,
        };
        g.seed_lanes(&[m], &mut nets);
        assert_eq!(g.guards[goal + 17], top + 1);
        m.swappable = true;
        g.seed_lanes(&[m], &mut nets);
        assert_eq!(g.guards[goal - 17], top + 1);
        assert_eq!(g.guards[goal + 17], lower + 1);
        assert!(matches!(nets[0], Net::Belt(_, _, _, 10)));
        assert!(matches!(nets[1], Net::Belt(_, _, _, 0)));
        assert!(g.slots.iter().all(|s| s.usage == 0));
    }
}
