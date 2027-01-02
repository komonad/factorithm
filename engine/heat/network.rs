//! Thermal connectivity uses tower sockets and orthogonal pipe edges. A
//! device heated by two branches does not connect the branches to each other.
use super::{Board, Crossings, HEAT, P, TOWER};
use crate::{catalog::data, geometry::heating_sockets, plan::Answer};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};

pub(super) struct Network {
    pub towers: BTreeMap<P, usize>,
    pub pipes: BTreeSet<P>,
    pub neighbors: BTreeMap<P, BTreeSet<P>>,
    pub groups: BTreeMap<P, usize>,
    pub counts: Vec<usize>,
    pub distance: BTreeMap<P, usize>,
}

impl Network {
    pub fn trace(b: &Board) -> Answer<Self> {
        Self::components(b, false)
    }

    // While joining a perimeter, a run between ports can still lack a
    // source. Retain it as an independent component for the bridge search.
    fn components(b: &Board, pending: bool) -> Answer<Self> {
        let t = &data().thermal;
        let mut pipes = BTreeSet::new();
        let mut towers = BTreeMap::new();
        let mut neighbors = BTreeMap::<P, BTreeSet<P>>::new();
        let mut queue = VecDeque::new();
        let mut distance = BTreeMap::new();
        for (id, e) in b.entities.iter().enumerate() {
            match e.name.as_str() {
                TOWER => {
                    towers.insert(e.pos, id);
                    queue.push_back(e.pos);
                    distance.insert(e.pos, 0usize);
                }
                HEAT => {
                    pipes.insert(e.pos);
                }
                _ => {}
            }
        }
        if towers.is_empty() {
            return Err("供热网络缺少供热塔".into());
        }
        for &p in towers.keys() {
            for &(dx, dy, d) in &t.ports {
                let socket = (p + P(dx, dy)).step((d / 4) as u8, 1);
                let next = if pipes.contains(&socket) {
                    socket
                } else if let Some(e) = b
                    .get(socket)
                    .filter(|e| e.name == TOWER && e.pos == socket + P(dx, dy))
                {
                    e.pos
                } else {
                    continue;
                };
                neighbors.entry(p).or_default().insert(next);
                neighbors.entry(next).or_default().insert(p);
            }
        }
        for &p in &pipes {
            neighbors
                .entry(p)
                .or_default()
                .extend(p.neighbors().into_iter().filter(|p| pipes.contains(p)));
        }
        while let Some(p) = queue.pop_front() {
            let d = distance[&p];
            for &next in neighbors.get(&p).into_iter().flatten() {
                if let std::collections::btree_map::Entry::Vacant(slot) = distance.entry(next) {
                    slot.insert(d + 1);
                    queue.push_back(next);
                }
            }
        }
        if !pending && distance.len() != towers.len() + pipes.len() {
            return Err("存在无法从任一供热塔抵达的热管".into());
        }

        let mut groups = BTreeMap::new();
        let mut counts = Vec::new();
        for &p in towers.keys().chain(pipes.iter().filter(|_| pending)) {
            if groups.contains_key(&p) {
                continue;
            }
            let i = counts.len();
            counts.push(0usize);
            queue.push_back(p);
            groups.insert(p, i);
            while let Some(q) = queue.pop_front() {
                counts[i] += usize::from(towers.contains_key(&q));
                for &n in neighbors.get(&q).into_iter().flatten() {
                    if groups.insert(n, i).is_none() {
                        queue.push_back(n);
                    }
                }
            }
        }

        Ok(Self {
            towers,
            pipes,
            neighbors,
            groups,
            counts,
            distance,
        })
    }

    // Grow from the existing network, charging one pipe per step. Break
    // ties by the number of belt cuts, then by distance to a heat source.
    fn path(
        &self,
        b: &Board,
        options: &Crossings,
        blocked: &BTreeSet<P>,
        goal: Goal,
        flexible: Option<&Board>,
    ) -> Option<BTreeSet<P>> {
        let (lo, hi) = b.bounds();
        let mut from = BTreeMap::new();
        let mut wave = BinaryHeap::new();
        for (&p, &group) in &self.groups {
            let start = Visit {
                group,
                pipes: 0,
                cuts: 0,
                distance: self.distance.get(&p).copied().unwrap_or_default(),
                prev: p,
            };
            wave.push(start.event(p));
            from.insert(p, start);
        }
        let mut best: Option<Bridge> = None;
        while let Some(Reverse((cost, _, _, p))) = wave.pop() {
            if best.is_some_and(|r| cost > r.pipes) {
                break;
            }
            let visit = from[&p];
            if goal == Goal::Stack
                && (p.1 == lo.1 || p.1 == hi.1 - 1)
                && p.0 > lo.0
                && p.0 < hi.0 - 1
            {
                let q = P(p.0, lo.1 + hi.1 - 1 - p.1);
                if !self.towers.contains_key(&p) && !self.towers.contains_key(&q) {
                    if let Some(&other) = from.get(&q) {
                        visit.meet(p, q, other, (2 * p.0 - lo.0 - hi.0 + 1).abs(), &mut best);
                    }
                }
            }
            let mut step = |q: P| {
                if let Some(&other) = from.get(&q) {
                    if goal == Goal::Join && visit.group != other.group {
                        visit.meet(p, q, other, 0, &mut best);
                    }
                    return;
                }
                if q.0 <= lo.0
                    || q.0 >= hi.0 - 1
                    || q.1 < lo.1
                    || q.1 >= hi.1
                    || blocked.contains(&q)
                {
                    return;
                }
                let occupied = b.get(q).is_some();
                let displace = occupied && !options.allows(q);
                if displace
                    && !flexible.is_some_and(|base| {
                        base.get(q).is_none()
                            && b.get(q).is_some_and(|e| {
                                matches!(e.name.as_str(), "pipe" | "pipe-to-ground")
                            })
                    })
                {
                    return;
                }
                // All incoming edges to a tile have the same cost.
                let next = Visit {
                    prev: p,
                    group: visit.group,
                    pipes: cost
                        + 1
                        + if displace {
                            (hi - lo).area() as usize
                        } else {
                            0
                        },
                    cuts: visit.cuts + usize::from(occupied),
                    distance: visit.distance + 1,
                };
                wave.push(next.event(q));
                from.insert(q, next);
            };
            if self.towers.contains_key(&p) {
                for (dx, dy, _) in heating_sockets() {
                    step(p + P(dx, dy));
                }
            } else {
                for q in p.neighbors() {
                    step(q);
                }
            }
        }
        let Bridge { a, z, .. } = best?;
        let mut path = BTreeSet::new();
        for mut p in [a, z] {
            while from[&p].prev != p {
                path.insert(p);
                p = from[&p].prev;
            }
        }
        Some(path)
    }

    fn extend(&self, b: &mut Board, goal: Goal) -> Answer<bool> {
        let options = Crossings::new(b, &BTreeSet::new());
        let mut blocked = super::terminals(b, &[]);
        while let Some(path) = self.path(b, &options, &blocked, goal, None) {
            let conflicts = options.conflicts(&path);
            if conflicts.is_empty() {
                super::install(b, &path, &options)?;
                return Ok(true);
            }
            blocked.extend(conflicts);
        }
        Ok(false)
    }
}

#[derive(Clone, Copy)]
struct Visit {
    prev: P,
    group: usize,
    pipes: usize,
    cuts: usize,
    distance: usize,
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Bridge {
    pipes: usize,
    cuts: usize,
    distance: usize,
    offset: i32,
    a: P,
    z: P,
}
impl Visit {
    fn meet(self, p: P, q: P, other: Self, offset: i32, best: &mut Option<Bridge>) {
        let path = Bridge {
            pipes: self.pipes + other.pipes,
            cuts: self.cuts + other.cuts,
            distance: self.distance.max(other.distance),
            offset,
            a: p,
            z: q,
        };
        if best.is_none_or(|score| path < score) {
            *best = Some(path);
        }
    }

    fn event(&self, p: P) -> Reverse<(usize, usize, usize, P)> {
        Reverse((self.pipes, self.cuts, self.distance, p))
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goal {
    Join,
    Stack,
}

// The fuel circuit can release its initial isolation once all burners
// hold a startup charge. Signal readers and pickups stay exposed.
pub(super) fn join(b: &mut Board, mode: Option<&str>) -> Answer<()> {
    let pending = mode == Some("perimeter");
    let mut graph = Network::components(b, pending)?;
    while graph.counts.len() > 1 {
        if !graph.extend(b, Goal::Join)? {
            if mode.is_some() {
                return Err("供热塔无法接入同一热网".into());
            }
            return Ok(());
        }
        let next = Network::components(b, pending)?;
        if next.counts.len() >= graph.counts.len() {
            return Err("热管未接通相邻热网".into());
        }
        graph = next;
    }
    if mode == Some("stackable") && !graph.extend(b, Goal::Stack)? {
        return Err("上下边缘没有可对接的热管位置".into());
    }
    Ok(())
}

/// A routing conflict between two disconnected heat components can be
/// resolved by moving the surface mouths of a material route. Fixed pins
/// and machine sockets are never negotiated away.
pub(super) fn reopen(b: &Board, base: &Board, guard: &BTreeSet<P>) -> Option<BTreeSet<P>> {
    let graph = Network::components(b, true).ok()?;
    let options = Crossings::new(b, &BTreeSet::new());
    let mut blocked = guard.clone();
    while let Some(path) = graph.path(b, &options, &blocked, Goal::Join, Some(base)) {
        let conflicts = options.conflicts(&path);
        if conflicts.is_empty() {
            let sites = path
                .into_iter()
                .filter(|&p| {
                    b.get(p)
                        .is_some_and(|e| matches!(e.name.as_str(), "pipe" | "pipe-to-ground"))
                })
                .collect::<BTreeSet<_>>();
            return (!sites.is_empty()).then_some(sites);
        }
        blocked.extend(conflicts);
    }
    None
}

pub(crate) fn columns(b: &Board) -> Vec<i32> {
    let (lo, hi) = b.bounds();
    (lo.0 + 1..hi.0 - 1)
        .filter(|&x| {
            [(lo.1, crate::board::N), (hi.1 - 1, crate::board::S)]
                .into_iter()
                .all(|(y, d)| {
                    let p = P(x, y);
                    b.get(p).is_some_and(|e| {
                        e.name == HEAT
                            || e.name == TOWER
                                && heating_sockets()
                                    .any(|(i, j, dir)| dir == d && e.pos + P(i, j) == p.step(d, 1))
                    })
                })
        })
        .map(|x| x - lo.0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, N, TURBO};
    use serde_json::json;

    #[test]
    fn neighboring_sockets_can_reuse_the_ignition_clearance() -> Answer<()> {
        let mut b = Board::default();
        for x in [3, 7, 12] {
            b.add(TOWER, P(x, 2), N, json!({}))?;
        }
        b.heat_clearance.insert(P(5, 2));
        join(&mut b, None)?;
        let graph = Network::trace(&b)?;
        assert_eq!(graph.counts, [3]);
        assert_eq!(graph.pipes, BTreeSet::from([P(5, 2), P(9, 2), P(10, 2)]));
        join(&mut b, None)?;
        assert_eq!(b.entities.len(), 6);
        Ok(())
    }

    #[test]
    fn a_crossing_needs_a_pair_of_mouths_and_keeps_wired_belts() -> Answer<()> {
        let mut b = Board::default();
        for y in [2, 6] {
            b.add(TOWER, P(3, y), N, json!({}))?;
        }
        for x in 1..=5 {
            b.belt(P(x, 4), E)?;
        }
        let p = P(3, 4);
        let mut wired = b.clone();
        let id = wired.occ[&p];
        wired.entities[id].attrs["control_behavior"] = json!({"circuit_read_hand_contents":true});
        join(&mut wired, None)?;
        assert_eq!(Network::trace(&wired)?.counts, [1, 1]);
        assert_eq!(wired.get(p).unwrap().name, TURBO);
        assert!(wired.tunnels.is_empty());
        assert!(join(&mut wired, Some("connected")).is_err());
        join(&mut b, None)?;
        let graph = Network::trace(&b)?;
        assert_eq!(graph.counts, [2]);
        assert_eq!(graph.pipes, BTreeSet::from([p]));
        assert_eq!(b.tunnels.len(), 1);
        assert!(b.tunnels[0].inside().any(|q| q == p));
        Ok(())
    }

    #[test]
    fn two_stacked_copies_share_a_thermal_connection() -> Answer<()> {
        let mut b = Board::default();
        b.add(TOWER, P(4, 4), N, json!({}))?;
        for y in [1, 2, 6, 7] {
            b.add(HEAT, P(4, y), N, json!({}))?;
        }
        for y in [0, 8] {
            b.belt(P(1, y), E)?;
        }
        let bounds = b.bounds();
        join(&mut b, Some("stackable"))?;
        assert_eq!(b.bounds(), bounds);
        assert_eq!(columns(&b), [3]);
        let mut combined = b.clone();
        combined.append(&b, P(0, 9))?;
        assert_eq!(Network::trace(&combined)?.counts, [2]);
        Ok(())
    }
}
