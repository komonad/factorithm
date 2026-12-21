//! Reconsider long belt detours together with the routes occupying a shortcut.
//! A transaction releases complete routes. A replacement becomes visible
//! only after every displaced belt has another legal path.
use super::{Grid, Net, Route, Slot, INF};
use std::cmp::Reverse;

#[derive(Default, Copy, Clone, Debug)]
struct Bill {
    length: usize,
    pairs: usize,
    bends: usize,
    longest: usize,
    cost: u64,
}
impl Bill {
    fn include(&mut self, b: Self) {
        self.length += b.length;
        self.pairs += b.pairs;
        self.bends += b.bends;
        self.longest = self.longest.max(b.longest);
        self.cost += b.cost;
    }
    fn beats(self, before: Self) -> bool {
        self.cost < before.cost
            && self.length < before.length
            && self.longest <= before.longest
            && self.bends <= before.bends + 4
            && self.pairs <= before.pairs + ((before.length - self.length) / 14).min(3)
    }
}

struct Round<'a> {
    routes: &'a [Route],
    nets: &'a [Net],
    owners: &'a [usize],
    width: usize,
}
impl Round<'_> {
    fn bill(&self, i: usize, r: &Route) -> Bill {
        let Net::Belt(start, _, finish, _) = self.nets[i] else {
            return Bill::default();
        };
        let distance = |a: usize, b: usize| {
            (a % self.width).abs_diff(b % self.width) + (a / self.width).abs_diff(b / self.width)
        };
        let length = r
            .edges
            .iter()
            .map(|e| 1 + distance(e.from, e.to))
            .sum::<usize>();
        let pairs = r.edges.iter().filter(|e| e.kind >= 4).count();
        let excess = (length + 1).saturating_sub(distance(start, finish));
        let cost = (10 * length + 57 * pairs + 12 * r.bends) as u64
            + (excess.saturating_sub(6) as u64).pow(2) / 3;
        Bill {
            length,
            pairs,
            bends: r.bends,
            longest: excess,
            cost,
        }
    }
    fn propose(
        &self,
        g: &mut Grid,
        head: usize,
        tax: i32,
        depth: usize,
    ) -> Option<Vec<(usize, Route)>> {
        let mut trail = Vec::<(usize, Slot)>::new();
        let mut queue = vec![head];
        let mut choices = Vec::new();
        let mut before = Bill::default();
        let mut after = Bill::default();
        let result = (|| {
            let mut at = 0;
            while at < queue.len() {
                let i = queue[at];
                let Net::Belt(a, d, z, end) = self.nets[i] else {
                    return None;
                };
                let prior = self.bill(i, &self.routes[i]);
                before.include(prior);
                for &p in &self.routes[i].resources {
                    // An earlier proposal can already own a displaced tile.
                    if g.slots[p].history >= INF {
                        continue;
                    }
                    trail.push((p, g.slots[p]));
                    g.slots[p].usage -= 1;
                }
                g.weight = if at == 0 {
                    tax
                } else if at < depth {
                    64
                } else {
                    INF
                };
                let next = g.belt(a, d, z, end)?;
                if !next.simple() {
                    return None;
                }
                let bill = self.bill(i, &next);
                if at == 0 && (bill.length + 2 >= prior.length || bill.cost >= prior.cost) {
                    return None;
                }
                after.include(bill);
                for &p in &next.resources {
                    let old = g.slots[p];
                    if old.history >= INF {
                        return None;
                    }
                    if old.usage > 0 {
                        let victim = self.owners[p];
                        if victim == usize::MAX {
                            return None;
                        }
                        if !queue.contains(&victim) {
                            if queue.len() >= 7 {
                                return None;
                            }
                            queue.push(victim);
                        }
                    }
                    trail.push((p, old));
                    g.slots[p].history = INF;
                }
                choices.push((i, next));
                at += 1;
            }
            after.beats(before).then_some(choices)
        })();
        for (p, s) in trail.into_iter().rev() {
            g.slots[p] = s
        }
        result
    }
}

impl Grid {
    pub(super) fn shorten_detours(
        &mut self,
        nets: &[Net],
        routes: &mut [Route],
        protected: &[usize],
    ) {
        let previous = (self.bend, self.polish, self.weight);
        self.bend = 6;
        self.polish = 32;
        let mut owners = vec![usize::MAX; self.slots.len()];
        for (i, r) in routes.iter().enumerate() {
            if matches!(nets[i], Net::Belt(..)) {
                for &p in &r.resources {
                    owners[p] = i
                }
            }
        }
        for (p, s) in self.slots.iter_mut().enumerate() {
            s.history = if s.usage > 0 && owners[p] == usize::MAX {
                INF
            } else {
                0
            };
        }
        for &p in protected {
            self.slots[p].history = INF;
        }
        let width = self.w;
        for pass in 0..2 {
            let env = Round {
                routes,
                nets,
                owners: &owners,
                width,
            };
            let mut order = routes
                .iter()
                .enumerate()
                .filter_map(|(i, r)| {
                    let v = env.bill(i, r);
                    (v.longest >= 8).then_some((Reverse(v.longest), i))
                })
                .collect::<Vec<_>>();
            order.sort_unstable();
            let mut improved = false;
            for &(_, head) in order.iter().take(22) {
                for tax in [INF, 52, 20, 7] {
                    let env = Round {
                        routes,
                        nets,
                        owners: &owners,
                        width,
                    };
                    let Some(changes) = env.propose(self, head, tax, pass * 2 + 1) else {
                        continue;
                    };
                    for (i, _) in &changes {
                        for &p in &routes[*i].resources {
                            owners[p] = usize::MAX;
                            self.slots[p].usage -= 1;
                        }
                    }
                    for (i, r) in changes {
                        for &p in &r.resources {
                            debug_assert_eq!(self.slots[p].usage, 0);
                            self.slots[p].usage += 1;
                            owners[p] = i;
                        }
                        routes[i] = r;
                    }
                    improved = true;
                }
            }
            if !improved && pass == 1 {
                break;
            }
        }
        (self.bend, self.polish, self.weight) = previous;
    }
}
