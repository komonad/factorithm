//! Reconnect two feeds as two single-material approaches and a shared trunk.
//! Reversing a pickup row can also displace one neighboring connection.
use super::*;
use crate::board::{Pin, P};
mod lanes;

impl Probe {
    /// A blocked side of a row can force a junction before congestion routing.
    /// Only the junction is fixed. All three paths remain negotiable.
    pub(crate) fn junction(&mut self, sources: [(Pin, Pin); 2], heading: u8) -> Option<Pin> {
        let g = &mut self.grid;
        let size = P(g.w as i32, g.height as i32);
        if sources
            .iter()
            .any(|(a, z)| !a.p.inside(size) || !a.next().inside(size) || !z.p.inside(size))
        {
            return None;
        }
        let legs = sources.map(|(a, z)| Leg {
            start: a.p.index(size.0),
            dir: a.d as usize,
            end: z.p.index(size.0),
            arrival: z.d as usize,
        });
        let limit = Cost {
            score: usize::MAX,
            length: g.n + 3,
            turns: g.n,
            pairs: g.n,
        };
        let weight = g.weight;
        g.weight = INF;
        let result = g.find_trunk(legs, heading as usize, limit);
        g.weight = weight;
        let site = result?[2].edges[0];
        let [x, y] = g.coords[site.from];
        Some(Pin::new(P(x, y), site.kind as u8))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Merge {
    pub inputs: [usize; 2],
    pub heading: usize,
    /// Both lanes terminate at inserters without another belt consumer.
    pub swappable: bool,
    /// The far end is available only on a reversible pickup row. In an
    /// installed merge it records that the row actually changed direction.
    pub far: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
struct Leg {
    start: usize,
    dir: usize,
    end: usize,
    arrival: usize,
}
impl Leg {
    fn read(net: &Net) -> Option<Self> {
        match *net {
            Net::Belt(start, dir, end, arrival) => Some(Self {
                start,
                dir,
                end,
                arrival,
            }),
            _ => None,
        }
    }
    fn bound(&self, g: &Grid) -> i32 {
        if g.step(self.start,self.dir)==Some(self.end){return 0;}
        let goal = if self.arrival & 4 == 0 {
            g.step(self.end, (self.arrival % 4) ^ 2).unwrap_or(self.end)
        } else {
            self.end
        };
        (0..4).filter(|&d|d==self.dir || g.departures[self.start]&(1<<d)!=0)
            .filter_map(|d|g.step(self.start,d)).map(|start|g.distance(start,goal))
            .min().unwrap_or(0) + i32::from(self.arrival & 4 == 0)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Cost {
    score: usize,
    length: usize,
    pairs: usize,
    turns: usize,
}
impl Cost {
    fn add(&mut self, route: &Route, grid: &Grid) {
        let [length, pairs, bends, _] = route.estimate(grid);
        self.length += length;
        self.pairs += pairs;
        self.turns += bends;
        self.score += 10 * length + 32 * pairs + 12 * bends;
    }
    fn better(&self, old: Self) -> bool {
        self.score < old.score
            && self.length + 2 <= old.length
            && self.turns <= old.turns + 2
            && self.pairs <= old.pairs + 1
    }
}

impl Grid {
    fn occupy(&mut self, r: &Route, delta: i32) {
        for &i in &r.resources {
            self.slots[i].usage += delta;
            debug_assert!((0..=1).contains(&self.slots[i].usage));
        }
    }

    fn triplet(
        &mut self,
        legs: [Leg; 3],
        order: [usize; 3],
        limit: usize,
    ) -> Option<([Route; 3], Cost)> {
        let site = legs[2].start;
        let mut result: [Route; 3] = Default::default();
        let mut cost = Cost::default();
        self.slots[site].usage += 1;
        let success = (|| {
            for index in order {
                let l = legs[index];
                let available = limit.checked_sub(cost.length)?;
                let bound = (available.min(1_000_000) as i32 + 1) * 18 + 90;
                let r = self.belt_until(l.start, l.dir, l.end, l.arrival, bound)?;
                if !r.simple() {
                    return None;
                }
                cost.add(&r, self);
                if cost.length >= limit {
                    return None;
                }
                self.occupy(&r, 1);
                result[index] = r;
            }
            Some(())
        })();
        self.slots[site].usage -= 1;
        for route in &result {
            self.occupy(route, -1);
        }
        success?;
        result[2].edges.insert(
            0,
            Edge {
                from: site,
                to: site,
                kind: legs[2].dir,
            },
        );
        result[2].resources.push(site);
        cost.length += 1;
        cost.score += 10;
        Some((result, cost))
    }

    fn find_trunk(&mut self, ends: [Leg; 2], heading: usize, old: Cost) -> Option<[Route; 3]> {
        let [a, b] = ends;
        let sink = a.end;
        let median = |k: usize| {
            let (x, y, z) = (
                self.coords[a.start][k],
                self.coords[b.start][k],
                self.coords[sink][k],
            );
            z.clamp(x.min(y), x.max(y))
        };
        let (cx, cy) = (median(0), median(1));
        let mut places = Vec::new();
        let free = |p: usize| {
            !self.slots[p].blocked && self.slots[p].usage == 0 && self.slots[p].history < INF
        };
        for x in (cx - 12).max(1)..=(cx + 12).min(self.w as i32 - 2) {
            for y in (cy - 12).max(0)..=(cy + 12).min(self.height as i32 - 1) {
                let p = y as usize * self.w + x as usize;
                if !free(p) || self.distance(p, sink) < 3 {
                    continue;
                }
                for dir in 0..4 {
                    let branch = |l: Leg| {
                        let approach = (l.arrival % 4 + dir + 4 - heading) % 4;
                        Leg {
                            end: p,
                            arrival: approach | (l.arrival & 8),
                            ..l
                        }
                    };
                    let legs = [
                        branch(a),
                        branch(b),
                        Leg {
                            start: p,
                            dir,
                            end: sink,
                            arrival: heading | 4 | (a.arrival & b.arrival & 8),
                        },
                    ];
                    if !self.step(p, dir).is_some_and(free)
                        || legs[..2].iter().any(|l| {
                            let enter = l.arrival % 4;
                            if self.step(l.start, l.dir) == Some(p) {
                                return enter != l.dir;
                            }
                            !self.step(p, enter ^ 2).is_some_and(free)
                        })
                    {
                        continue;
                    }
                    let cost = 1 + legs.iter().map(|l| l.bound(self)).sum::<i32>();
                    if cost + 2 > old.length as i32 {
                        continue;
                    }
                    let changes = legs.iter().filter(|l| l.dir != l.arrival % 4).count();
                    places.push(((cost as usize + changes, p, dir), legs));
                }
            }
        }
        places.sort_unstable_by_key(|p| p.0);
        let mut best = old;
        let mut chosen = None;
        for (_, legs) in places.into_iter().take(36) {
            for order in [[2, 0, 1], [0, 1, 2], [1, 0, 2]] {
                if let Some((routes, cost)) =
                    self.triplet(legs, order, (best.length + 3).min(old.length))
                {
                    if cost.better(old) && cost < best {
                        best = cost;
                        chosen = Some(routes);
                    }
                }
            }
        }
        chosen
    }

    fn reversed(&mut self, ends: [Leg; 2], m: Merge, limit: Cost) -> Option<[Route; 3]> {
        let far = m.far?;
        let mut selected = None;
        let mut target = limit;
        // Only inserters take material from this row. Neither lane is
        // forwarded to another belt, so either assignment is admissible.
        for side in [2, 0] {
            let legs = ends.map(|l| Leg {
                end: far,
                arrival: l.arrival ^ side,
                ..l
            });
            if let Some(routes) = self.find_trunk(legs, m.heading ^ 2, target) {
                target = Cost::default();
                for path in &routes {
                    target.add(path, self);
                }
                selected = Some(routes);
            }
        }
        selected
    }

    fn exchange_near(
        &mut self,
        ends: [Leg; 2],
        m: Merge,
        limit: Cost,
        nets: &[Net],
        routes: &mut [Route],
        installed: &[Merge],
    ) -> Option<[Route; 3]> {
        let far = m.far?;
        let mut order = Vec::new();
        for (i, n) in nets.iter().enumerate() {
            if m.inputs.contains(&i) || installed.iter().any(|t| t.inputs.contains(&i)) {
                continue;
            }
            let Some(leg) = Leg::read(n) else { continue };
            let gap = routes[i]
                .resources
                .iter()
                .filter(|&&p| p < self.n)
                .map(|&p| self.distance(p, far))
                .min()
                .unwrap_or(i32::MAX);
            if gap <= 3 {
                order.push((gap, i, leg));
            }
        }
        order.sort_by_key(|&(gap, i, _)| (gap, i));
        for (_, i, l) in order.into_iter().take(4) {
            self.occupy(&routes[i], -1);
            let mut before = limit;
            before.add(&routes[i], self);
            if let Some(next) = self.reversed(ends, m, limit) {
                for r in &next {
                    self.occupy(r, 1);
                }
                let other = self.belt(l.start, l.dir, l.end, l.arrival);
                for r in &next {
                    self.occupy(r, -1);
                }
                if let Some(other) = other.filter(Route::simple) {
                    let mut after = Cost::default();
                    for r in next.iter().chain([&other]) {
                        after.add(r, self);
                    }
                    if after.better(before) {
                        self.occupy(&other, 1);
                        routes[i] = other;
                        return Some(next);
                    }
                }
            }
            self.occupy(&routes[i], 1);
        }
        None
    }

    fn best_approach(
        &mut self,
        ends: [Leg; 2],
        mut m: Merge,
        old: Cost,
        nets: &[Net],
        routes: &mut [Route],
        installed: &[Merge],
    ) -> Option<([Route; 3], Merge)> {
        let mut forward = self.find_trunk(ends, m.heading, old);
        if m.swappable {
            let flipped = ends.map(|l| Leg {
                arrival: l.arrival ^ 2,
                ..l
            });
            let mut limit = old;
            if let Some(paths) = &forward {
                limit = Cost::default();
                for path in paths {
                    limit.add(path, self);
                }
            }
            if let Some(better) = self.find_trunk(flipped, m.heading, limit) {
                forward = Some(better);
            }
        }
        let face = m.far.and_then(|far| {
            Some((
                self.step(ends[0].end, m.heading ^ 2)?,
                self.step(far, m.heading)?,
            ))
        });
        if let Some((tail, mouth)) = face.filter(|&(tail, mouth)| {
            !self.slots[tail].blocked
                && self.slots[tail].usage == 0
                && self.guards[tail] == 0
                && self.coords[mouth][0] > 0
                && self.coords[mouth][0] + 1 < self.w as i32
        }) {
            let closed = self.slots[mouth].blocked;
            self.slots[mouth].blocked = false;
            self.slots[tail].blocked = true;
            let mut limit = old;
            if let Some(paths) = &forward {
                limit = Cost::default();
                for path in paths {
                    limit.add(path, self);
                }
            }
            if let Some(rev) = self
                .reversed(ends, m, limit)
                .or_else(|| self.exchange_near(ends, m, limit, nets, routes, installed))
            {
                return Some((rev, m));
            }
            self.slots[tail].blocked = false;
            self.slots[mouth].blocked = closed;
        }
        m.far = None;
        forward.map(|routes| (routes, m))
    }
    pub(super) fn merge_trunks(
        &mut self,
        nets: &[Net],
        routes: &mut Vec<Route>,
        eligible: &[Merge],
        installed: &mut Vec<Merge>,
    ) {
        let original = (self.weight, self.bend, self.polish);
        self.weight = INF;
        self.bend = 6;
        self.polish = 24;
        let mut order = eligible.to_vec();
        // Shorten the fixed rows first to expose space near reversible ends.
        order.sort_by_key(|m| {
            (
                m.far.is_some(),
                Reverse(
                    m.inputs
                        .iter()
                        .map(|&i| routes[i].estimate(self)[0])
                        .sum::<usize>(),
                ),
            )
        });
        for m in order {
            let [a, b] = m.inputs;
            let (Some(x), Some(y)) = (Leg::read(&nets[a]), Leg::read(&nets[b])) else {
                continue;
            };
            if x.end != y.end || routes[a].edges.is_empty() || routes[b].edges.is_empty() {
                continue;
            }
            let mut old = Cost::default();
            for i in [a, b] {
                old.add(&routes[i], self);
            }
            if old.length < 10 {
                continue;
            }
            let goals = [x, y].map(|l| self.step(l.end, (l.arrival % 4) ^ 2).unwrap());
            let saved = goals.map(|p| self.guards[p]);
            for p in goals {
                self.guards[p] = 0;
            }
            for i in [a, b] {
                self.occupy(&routes[i], -1);
            }
            if let Some(([left, right, trunk], change)) =
                self.best_approach([x, y], m, old, nets, routes, installed)
            {
                routes[a] = left;
                routes[b] = right;
                self.occupy(&trunk, 1);
                routes.push(trunk);
                installed.push(change);
            } else {
                for (p, val) in goals.into_iter().zip(saved) {
                    self.guards[p] = val;
                }
            }
            for i in [a, b] {
                self.occupy(&routes[i], 1);
            }
        }
        (self.weight, self.bend, self.polish) = original;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Grid, Vec<Net>, Vec<Route>, Merge) {
        let mut g = Grid::new(35, 15, false);
        g.weight = INF;
        let goal = 7 * 35 + 31;
        let mut nets = Vec::new();
        let mut routes = Vec::new();
        g.slots[goal].blocked = true;
        for (y, arrival) in [(4, 2), (10, 0)] {
            let start = y * 35 + 1;
            g.slots[start].blocked = true;
            let path = g.belt(start, 1, goal, arrival).unwrap();
            g.occupy(&path, 1);
            nets.push(Net::Belt(start, 1, goal, arrival));
            let incoming = g.step(goal, arrival ^ 2).unwrap();
            g.guards[incoming] = start + 1;
            routes.push(path);
        }
        (
            g,
            nets,
            routes,
            Merge {
                inputs: [0, 1],
                heading: 1,
                swappable: false,
                far: None,
            },
        )
    }

    #[test]
    fn long_parallel_feeds_share_one_disjoint_run_and_keep_their_lanes() {
        let (mut g, nets, mut routes, m) = fixture();
        let length = |r: &[Route], g: &Grid| r.iter().map(|q| q.estimate(g)[0]).sum::<usize>();
        let before = length(&routes, &g);
        let mut installed = vec![];
        g.merge_trunks(&nets, &mut routes, &[m], &mut installed);
        assert_eq!(installed, [m]);
        assert!(length(&routes, &g) + 15 < before);
        let join = routes[2].edges[0];
        for (i, side) in [(0, 1), (1, 3)] {
            let last = routes[i].edges.last().unwrap();
            assert_eq!((last.kind + 4 - join.kind) % 4, side);
            assert_eq!(g.step(last.to, last.kind % 4), Some(join.from));
        }
        let all = routes
            .iter()
            .flat_map(|r| r.resources.iter().copied())
            .collect::<Vec<_>>();
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());
        assert_eq!(g.slots.iter().filter(|s| s.usage == 1).count(), all.len());
    }

    #[test]
    fn a_failed_merge_restores_every_reservation() {
        let (mut g, nets, mut routes, m) = fixture();
        for s in &mut g.slots {
            s.history = INF;
        }
        let usage = g.slots.iter().map(|s| s.usage).collect::<Vec<_>>();
        let guards = g.guards.clone();
        let mut installed = vec![];
        g.merge_trunks(&nets, &mut routes, &[m], &mut installed);
        assert!(installed.is_empty());
        assert_eq!(routes.len(), 2);
        assert_eq!(guards, g.guards);
        assert!(g.slots.iter().map(|s| s.usage).eq(usage));
    }

    #[test]
    fn a_failed_reversal_restores_the_end_reservations() {
        let (mut g, nets, mut routes, mut m) = fixture();
        let far = 7 * g.w + 6;
        let before = g.step(far, m.heading).unwrap();
        m.far = Some(far);
        let [a, b] = m.inputs.map(|i| Leg::read(&nets[i]).unwrap());
        let tail = g.step(a.end, m.heading ^ 2).unwrap();
        g.slots[before].blocked = true;
        for s in &mut g.slots {
            s.history = INF;
        }
        let snapshot = g
            .slots
            .iter()
            .map(|s| (s.usage, s.blocked))
            .collect::<Vec<_>>();
        let limit = Cost {
            score: 1200,
            length: 80,
            pairs: 2,
            turns: 5,
        };
        assert!(g
            .best_approach([a, b], m, limit, &nets, &mut routes, &[])
            .is_none());
        assert!(!g.slots[tail].blocked);
        assert!(g.slots.iter().map(|s| (s.usage, s.blocked)).eq(snapshot));
    }

    #[test]
    fn reversal_and_a_crossing_must_change_together() {
        let (mut g, mut nets, mut routes, mut m) = fixture();
        let p = |x: usize, y: usize| 35 * y + x;
        m.heading = 3;
        m.far = Some(p(10, 7));
        for x in 10..=31 {
            g.slots[p(x, 7)].blocked = true;
        }
        for x in [9, 10] {
            for y in [6, 8] {
                g.slots[p(x, y)].blocked = true;
            }
        }
        g.slots[p(9, 7)].blocked = true;
        // The crossing owns the only surface approach and the horizontal
        // tunnel layers are already occupied at that column.
        for layer in [2, 8] {
            g.slots[layer * g.n + p(8, 7)].blocked = true;
        }
        let (a, z) = (p(8, 5), p(8, 9));
        for point in [a, z] {
            g.slots[point].blocked = true;
        }
        let cross = g.belt(a, 2, z, 2).unwrap();
        assert!(cross.resources.contains(&p(8, 7)));
        g.occupy(&cross, 1);
        nets.push(Net::Belt(a, 2, z, 2));
        routes.push(cross);
        let mut installed = vec![];
        g.merge_trunks(&nets, &mut routes, &[m], &mut installed);
        assert_eq!(installed, [m]);
        assert!(!routes[2].resources.contains(&p(8, 7)));
        assert!(routes[3].resources.contains(&p(8, 7)));
        let all = routes
            .iter()
            .flat_map(|r| r.resources.iter().copied())
            .collect::<Vec<_>>();
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());
        assert_eq!(g.slots.iter().filter(|s| s.usage == 1).count(), all.len());
    }
}
