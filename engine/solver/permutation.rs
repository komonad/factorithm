//! Reassign all production units to occupied sites. The assignment relaxation
//! holds remote ports fixed. A cycle is accepted only after moving both ends
//! of every incident net and checking the resulting physical footprints.
use super::assignment::assign;
use super::floor::{wire, End, Floor, Footprint, Move, Net, Placement, Port, Proposal, Target};
use crate::board::{square, P};
use std::collections::BTreeSet;

const UNAVAILABLE: i64 = 1 << 45;

#[derive(Clone, Copy)]
struct Price {
    return_run: i32,
    pipe: i32,
    turn: i32,
    relocation: i32,
}

impl Price {
    fn edge(self, floor: &Floor, state: &[Placement], link: &Net) -> i64 {
        let End(i, port) = link.start;
        let a = floor.pin(i, state[i], port);
        let price = match link.to {
            Target::Input => {
                a.p.0
                    * if matches!(port, Port::Pipe(_)) {
                        self.pipe
                    } else {
                        4
                    }
            }
            Target::Output => (floor.size.0 - a.p.0 - 1) * 4,
            Target::Source(p) => a.p.distance(p) * 4,
            Target::Peer(End(j, target)) => {
                let z = floor.pin(j, state[j], target);
                let distance = a.p.distance(z.p);
                if matches!(port, Port::Pipe(_)) {
                    distance * self.pipe
                } else {
                    4 * distance
                        + self.turn * (wire(a, z) - distance)
                        + self.return_run * (a.p.0 - z.p.0).max(0)
                }
            }
        };
        i64::from(price) * i64::from(link.weight)
    }

    fn unit(self, floor: &Floor, i: usize, p: Placement) -> i64 {
        let u = &floor.units[i];
        let s = &u.shapes[p.shape];
        i64::from(
            2 * self.return_run * s.west
                + self.relocation * i32::from(u.at != p.at || p.shape != 0),
        )
    }
}

struct Slots<'a> {
    floor: &'a Floor,
    masks: Vec<Vec<Footprint>>,
    incident: Vec<Vec<usize>>,
    alternatives: Vec<Vec<Vec<Placement>>>,
}

impl<'a> Slots<'a> {
    fn new(floor: &'a Floor, locked: &BTreeSet<usize>, pads: &[P]) -> Self {
        let blocked = pads
            .iter()
            .flat_map(|&p| square(p, 3))
            .collect::<BTreeSet<_>>();
        let mut coverage = std::collections::BTreeMap::<(P, i32), usize>::new();
        let mut count = |center: P, side: i32| {
            *coverage.entry((center, side)).or_insert_with(|| {
                let lo = center - P(side / 2 + 4, side / 2 + 4);
                pads.iter()
                    .filter(|&p| (*p - lo).inside(P(side + 8, side + 8)))
                    .count()
            })
        };
        let mut incident = vec![vec![]; floor.units.len()];
        for (k, net) in floor.nets.iter().enumerate() {
            incident[net.start.0].push(k);
            if let Target::Peer(End(j, _)) = net.to {
                if j != net.start.0 {
                    incident[j].push(k)
                }
            }
        }
        let masks = floor
            .units
            .iter()
            .map(|u| u.shapes.iter().map(Footprint::new).collect())
            .collect();
        let mut slots = Self {
            floor,
            masks,
            incident,
            alternatives: Vec::new(),
        };
        for (i, u) in floor.units.iter().enumerate() {
            let mut destinations = Vec::new();
            for site in &floor.units {
                let mut options = Vec::new();
                let extent = site.shapes[0].size;
                for (k, pose) in u.shapes.iter().enumerate() {
                    // A rotated implementation is relative to the original
                    // graph. Replay stores a single transformation per ID.
                    if k > 0
                        && (pose.code >= crate::synthesis::forms::STRIDE || locked.contains(&u.id))
                    {
                        continue;
                    }
                    let P(dx, dy) = extent - pose.size;
                    if dx.abs() > 6 || dy.abs() > 4 {
                        continue;
                    }
                    let mask = &slots.masks[i][k];
                    let offsets = |d: i32| [0, d, d / 2];
                    for x in offsets(dx) {
                        for y in offsets(dy) {
                            let p = Placement {
                                shape: k,
                                at: site.at + P(x, y),
                            };
                            if options.contains(&p) || !mask.fits_boundary(p.at, pose, floor.size) {
                                continue;
                            }
                            if !pads.is_empty() {
                                if pose
                                    .body
                                    .iter()
                                    .chain(&pose.clear)
                                    .any(|&q| blocked.contains(&(p.at + q)))
                                {
                                    continue;
                                }
                                if pose
                                    .beacon_load
                                    .iter()
                                    .any(|&(q, side, need)| count(p.at + q, side) < need)
                                {
                                    continue;
                                }
                            }
                            options.push(p);
                        }
                    }
                }
                if site.id == u.id {
                    let home = Placement { shape: 0, at: u.at };
                    if !options.contains(&home) {
                        options.push(home)
                    }
                }
                destinations.push(options);
            }
            slots.alternatives.push(destinations);
        }
        slots
    }

    fn clash(&self, i: usize, a: Placement, j: usize, b: Placement) -> bool {
        let d = b.at - a.at;
        let mask = &self.masks[i][a.shape];
        let other = &self.masks[j][b.shape];
        let (lo, x, _) = mask.raster();
        let (start, y, _) = other.raster();
        let shift = d + start - lo;
        if shift.0 > x.0 || shift.1 > x.1 || -shift.0 > y.0 || -shift.1 > y.1 {
            return false;
        }
        mask.overlaps(other, d)
    }

    fn legal(&self, i: usize, p: Placement, lift: usize, state: &[Placement]) -> bool {
        state
            .iter()
            .enumerate()
            .all(|(j, &v)| i == j || j == lift || !self.clash(i, p, j, v))
    }

    fn home(&self) -> Vec<Placement> {
        self.floor
            .units
            .iter()
            .map(|v| Placement { shape: 0, at: v.at })
            .collect()
    }

    fn score(&self, state: &[Placement], price: Price) -> i64 {
        self.floor
            .nets
            .iter()
            .map(|l| price.edge(self.floor, state, l))
            .sum::<i64>()
            + state
                .iter()
                .enumerate()
                .map(|(i, &p)| price.unit(self.floor, i, p))
                .sum::<i64>()
    }

    fn offer(
        &self,
        state: &mut [Placement],
        sites: &mut [usize],
        price: Price,
        step: usize,
        cycles: &mut Vec<Proposal>,
    ) -> bool {
        let n = sites.len();
        let mut costs = vec![vec![UNAVAILABLE; n]; n];
        let mut picks = vec![state.to_vec(); n];
        for i in 0..n {
            let initial = state[i];
            let eval = |state: &[Placement]| {
                price.unit(self.floor, i, state[i])
                    + self.incident[i]
                        .iter()
                        .map(|&k| price.edge(self.floor, state, &self.floor.nets[k]))
                        .sum::<i64>()
            };
            costs[i][i] = eval(state);
            for j in 0..n {
                if i != j && step % 3 == 1 && i.wrapping_add(step).is_multiple_of(3) {
                    continue;
                }
                for &p in &self.alternatives[i][sites[j]] {
                    if p == initial || !self.legal(i, p, j, state) {
                        continue;
                    }
                    state[i] = p;
                    let value = eval(state);
                    if value < costs[i][j] {
                        costs[i][j] = value;
                        picks[i][j] = p;
                    }
                }
            }
            state[i] = initial;
        }
        let Some(order) = assign(&costs) else {
            return false;
        };
        let mut seen = vec![false; n];
        let mut changed = false;
        let mut total = self.score(state, price);
        let mut proposal = state.to_vec();
        let old = sites.to_vec();
        for i in 0..n {
            if seen[i] || order[i] == i && picks[i][i] == state[i] {
                continue;
            }
            let mut cycle = vec![];
            let mut j = i;
            while !seen[j] {
                seen[j] = true;
                cycle.push(j);
                proposal[j] = picks[j][order[j]];
                j = order[j];
            }
            let score = self.score(&proposal, price);
            if score < total
                && cycle.iter().all(|&j| {
                    costs[j][order[j]] < UNAVAILABLE && self.legal(j, proposal[j], j, &proposal)
                })
            {
                // Price an isolated cycle against the seed as well. Other
                // cycles may have freed clearances or moved the far ends.
                if cycle.iter().all(|&k| sites[k] == k && state[k].shape == 0) {
                    let mut single = self.home();
                    let before = self.score(&single, price);
                    for &k in &cycle {
                        single[k] = proposal[k];
                    }
                    let cost = self.score(&single, price) - before;
                    if cost < 0 && cycle.iter().all(|&k| self.legal(k, single[k], k, &single)) {
                        let mut changes = cycle
                            .iter()
                            .map(|&k| {
                                let u = &self.floor.units[k];
                                Move {
                                    id: u.id,
                                    at: single[k].at,
                                    code: u.shapes[single[k].shape].code,
                                }
                            })
                            .collect::<Vec<_>>();
                        changes.sort_unstable();
                        cycles.push(Proposal {
                            changes,
                            size: self.floor.size,
                            cost,
                            pads: vec![],
                        });
                    }
                }
                for &j in &cycle {
                    sites[j] = old[order[j]];
                    state[j] = proposal[j];
                }
                total = score;
                changed = true;
            } else {
                for j in cycle {
                    proposal[j] = state[j];
                }
            }
        }
        changed
    }

    fn explore(&self, price: Price, phase: usize, cycles: &mut Vec<Proposal>) -> Vec<Proposal> {
        let mut state = self.home();
        let mut sites = (0..state.len()).collect::<Vec<_>>();
        let starting = self.score(&state, price);
        let mut found = Vec::new();
        for step in 0..6 {
            if !self.offer(
                &mut state,
                &mut sites,
                price,
                phase.wrapping_add(step),
                cycles,
            ) {
                if step % 3 == 2 {
                    break;
                }
                continue;
            }
            let changes = state
                .iter()
                .enumerate()
                .filter_map(|(i, p)| {
                    let u = &self.floor.units[i];
                    (u.at != p.at || p.shape != 0).then_some(Move {
                        id: u.id,
                        at: p.at,
                        code: u.shapes[p.shape].code,
                    })
                })
                .collect::<Vec<_>>();
            found.push(Proposal {
                size: self.floor.size,
                cost: self.score(&state, price) - starting,
                changes,
                pads: vec![],
            });
        }
        found
    }
}

impl Floor {
    pub(crate) fn permutations(
        &self,
        locked: &BTreeSet<usize>,
        pads: &[P],
        round: usize,
    ) -> Vec<Proposal> {
        if self.size == P::default() || !(2..=192).contains(&self.units.len()) {
            return vec![];
        }
        let slots = Slots::new(self, locked, pads);
        let mut cycles = Vec::new();
        let mut result = vec![];
        let mut seen = BTreeSet::new();
        for (k, (return_run, pipe, turn, relocation)) in
            [(1, 6, 2, 12), (7, 3, 3, 36), (1, 12, 1, 22), (3, 5, 6, 74)]
                .into_iter()
                .enumerate()
        {
            let mut moves = slots.explore(
                Price {
                    return_run,
                    pipe,
                    turn,
                    relocation,
                },
                round.wrapping_add(k),
                &mut cycles,
            );
            if let Some(last) = moves.pop() {
                if seen.insert(last.changes.clone()) {
                    result.push(last)
                }
            }
            if let Some(first) = moves.into_iter().next() {
                if seen.insert(first.changes.clone()) {
                    result.push(first)
                }
            }
        }
        cycles.sort_by_key(|v| v.cost);
        for p in cycles {
            if seen.insert(p.changes.clone()) {
                result.push(p);
                if result.len() >= 16 {
                    break;
                }
            }
        }
        for v in &mut result {
            v.pads = pads.to_vec();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Pin, E};
    use crate::solver::floor::{Net, Shape, Unit};
    fn trio() -> Floor {
        let sites = [P(4, 2), P(24, 2), P(12, 13)];
        let units = sites
            .iter()
            .enumerate()
            .map(|(i, &at)| Unit {
                id: 11 + 2 * i,
                at,
                shapes: vec![Shape {
                    size: P(3, 3),
                    body: crate::board::rect(P(0, 0), P(3, 3)).collect(),
                    inputs: vec![Pin::new(P(0, 1), E)],
                    clear: vec![P(-1, 1)],
                    ..Shape::default()
                }],
            })
            .collect();
        let nets = (0..sites.len())
            .map(|i| Net {
                start: End(i, Port::In(0)),
                to: Target::Source(sites[(i + 1) % 3] + P(-1, 1)),
                weight: 2,
            })
            .collect();
        Floor {
            size: P(32, 20),
            units,
            nets,
        }
    }
    #[test]
    fn prices_and_replays_a_complete_three_way_cycle() {
        let f = trio();
        let original = f.permutations(&BTreeSet::new(), &[], 0);
        let best = original.first().unwrap();
        assert_eq!(best.changes.len(), 3);
        let state = f.installed(best).unwrap();
        let slot = Slots::new(&f, &BTreeSet::new(), &[]);
        for (i, &p) in state.iter().enumerate() {
            assert_eq!(p.at, f.units[(i + 1) % 3].at);
            assert!(slot.legal(i, p, i, &state));
        }
        let again = f.permutations(&BTreeSet::new(), &[], 0);
        assert_eq!(best.changes, again[0].changes);
        assert_eq!(best.cost, again[0].cost);
        assert!(best.cost < 0);
    }

    #[test]
    fn preserves_beacon_reach_and_open_pipe_contacts() {
        let mut f = trio();
        f.units[0].shapes[0].beacon_load.push((P(1, 1), 3, 1));
        let s = Slots::new(&f, &BTreeSet::new(), &[P(5, 7)]);
        assert!(s.alternatives[0][1].is_empty());
        assert!(s.alternatives[0][2].is_empty());
        assert!(!s.alternatives[1][0].is_empty());
        f.units[1].shapes[0].clear.clear();
        f.units[0].shapes[0].openings.push((P(3, 1), 2));
        f.units[1].shapes[0].wet.push((P(0, 1), 1));
        let s = Slots::new(&f, &BTreeSet::new(), &[]);
        let state = s.home();
        assert!(s.clash(
            0,
            state[0],
            1,
            Placement {
                at: f.units[0].at + P(3, 0),
                shape: 0
            }
        ));
        f.units[1].shapes[0].wet[0].1 = 2;
        let s = Slots::new(&f, &BTreeSet::new(), &[]);
        assert!(!s.clash(
            0,
            state[0],
            1,
            Placement {
                at: f.units[0].at + P(3, 0),
                shape: 0
            }
        ));
    }
}
