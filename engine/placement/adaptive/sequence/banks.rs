//! Repeated production cells share an axis and pitch. A sequence pair
//! separates entire banks. The member positions remain explicit so the
//! transport graph can assign individual feeds and product collectors.
use super::{index, Graph, Job, Order, Space, Twister, Workspace, P};
use crate::solver::floor::{wire, End, Floor, Move, Port, Proposal, Target};
use std::collections::{BTreeMap, BTreeSet};

struct Bank {
    members: Vec<usize>,
    pitch: P,
    size: P,
}

struct Network<'a> {
    field: &'a Floor,
    banks: Vec<Bank>,
    entries: Vec<Vec<End>>,
    exits: Vec<Vec<End>>,
    area: f64,
}

impl<'a> Network<'a> {
    fn new(job: &Job, g: &Graph, field: &'a Floor, gap: P, limit: usize) -> Self {
        let mut same = BTreeMap::new();
        for (i, u) in field.units.iter().enumerate() {
            let b = &g.blocks[u.id];
            let layers = b
                .cell
                .services
                .iter()
                .map(|s| (s.step, s.centers.len()))
                .collect::<Vec<_>>();
            let key = (b.kind, b.details["item"].as_str(), u.shapes[0].size, layers);
            same.entry(key).or_insert_with(Vec::new).push(i);
        }
        let mut banks = vec![];
        for ((_, _, s, _), items) in same {
            let (pitch, span) = if s.0 >= s.1 {
                (
                    P(0, s.1 + gap.1),
                    job.max_interface.map(|v| (v + gap.1) / (s.1 + gap.1)),
                )
            } else {
                (
                    P(s.0 + gap.0, 0),
                    job.max_depth.map(|v| (v + gap.0) / (s.0 + gap.0)),
                )
            };
            let n = limit.min(span.unwrap_or(i32::MAX).max(1) as usize);
            for group in items.chunks(n) {
                let count = group.len() as i32 - 1;
                let size = s + P(count * pitch.0, count * pitch.1);
                banks.push(Bank {
                    size,
                    pitch,
                    members: group.to_vec(),
                })
            }
        }
        let mut incoming = BTreeMap::new();
        let mut outgoing = BTreeMap::new();
        for net in &field.nets {
            let End(i, p) = net.start;
            let cell = &g.blocks[field.units[i].id].cell;
            match (p, net.to) {
                (Port::In(k), Target::Input) => incoming
                    .entry(&cell.inputs[k].name)
                    .or_insert_with(Vec::new)
                    .push(net.start),
                (Port::Out(k), Target::Output) => outgoing
                    .entry(&cell.outputs[k].name)
                    .or_insert_with(Vec::new)
                    .push(net.start),
                _ => {}
            }
        }
        let area = banks
            .iter()
            .map(|b| f64::from(b.size.0) * f64::from(b.size.1))
            .sum();
        let entries = incoming.into_values().filter(|v| v.len() > 1).collect();
        let exits = outgoing.into_values().filter(|v| v.len() > 1).collect();
        Self {
            field,
            banks,
            entries,
            exits,
            area,
        }
    }

    fn expand(&self, work: &Workspace, state: &State, positions: &mut [P]) {
        for (i, bank) in self.banks.iter().enumerate() {
            let mut cursor = work.pos[i];
            for k in 0..bank.members.len() {
                let j = if state.reverse[i] {
                    bank.members.len() - k - 1
                } else {
                    k
                };
                positions[bank.members[j]] = cursor;
                cursor = cursor + bank.pitch;
            }
        }
    }

    fn cost(&self, job: &Job, positions: &[P], size: P, weight: f64) -> f64 {
        let pin = |End(i, k): End| self.field.units[i].shapes[0].at(k, positions[i]);
        let mut length = 0i64;
        for n in &self.field.nets {
            let a = pin(n.start);
            let run = match n.to {
                Target::Peer(end) => {
                    let b = pin(end);
                    if matches!(end.1, Port::Pipe(_)) {
                        2 * a.p.distance(b.p)
                    } else {
                        wire(a, b) + (a.p.0 - b.p.0).max(0) / 2
                    }
                }
                Target::Input => a.p.0 * 2,
                Target::Output => size.0 - 1 - a.p.0,
                Target::Source(p) => a.p.distance(p),
            };
            length += i64::from(run) * i64::from(n.weight);
        }
        // Same-item raw ports occupy a contiguous interval. A wider fan
        // forces extra vertical travel even if every entrance is nearby.
        for bank in self.entries.iter().chain(&self.exits) {
            let mut low = size.1;
            let mut high = 0;
            for &end in bank {
                let y = pin(end).p.1;
                low = low.min(y);
                high = high.max(y);
            }
            length += i64::from((high - low + 1 - bank.len() as i32).max(0)) * 4;
        }
        let w = size.0 - 2;
        let h = size.1;
        let area = f64::from(w) * f64::from(h);
        let mut over = job
            .max_depth
            .map_or(0., |x| f64::from((w - x).max(0)) * f64::from(h))
            + job
                .max_interface
                .map_or(0., |v| f64::from((h - v).max(0)) * f64::from(w));
        if let Some(limit) = job.constraints.get("max_area").and_then(|x| x.as_f64()) {
            over += (area - limit).max(0.);
        }
        area + 8. * over + weight * length as f64
    }

    fn candidate(
        &self,
        job: &Job,
        space: Space,
        variant: usize,
        rng: &mut Twister,
    ) -> Option<Proposal> {
        let count = self.banks.len();
        if count < 2 || count > super::LIMIT || count == self.field.units.len() {
            return None;
        }
        let mut work = Workspace::new(self.banks.iter().map(|b| b.size).collect());
        let mut positions = vec![P::default(); self.field.units.len()];
        let mut permutation = || {
            let mut p = (0..count).collect::<Vec<_>>();
            for i in 1..count {
                p.swap(i, index(rng, i + 1));
            }
            p
        };
        let mut state = State {
            order: Order {
                forward: permutation(),
                reverse: permutation(),
                align: vec![0; count],
            },
            reverse: vec![false; count],
        };
        let weight = [0.6, 1.2, 2., 0.35][variant % 4];
        let mut calc = |s: &State| {
            let size = work.place(&s.order, space);
            self.expand(&work, s, &mut positions);
            self.cost(job, &positions, size, weight)
        };
        let mut score = calc(&state);
        let mut cost = score;
        let mut best = state.clone();
        let mut next = state.clone();
        let steps = (1_200_000 / (count * count)).clamp(1800, 15000);
        let scale = self.area / count as f64;
        for k in 0..steps {
            next.clone_from(&state);
            next.mutate(rng);
            let proposed = calc(&next);
            let left = (steps - k) as f64 / steps as f64;
            let heat = scale * left * left + 0.2;
            if proposed <= score || rng.draw() < ((score - proposed) / heat).exp() {
                std::mem::swap(&mut state, &mut next);
                score = proposed;
                if score < cost {
                    cost = score;
                    best.clone_from(&state);
                }
            }
        }
        let size = work.place(&best.order, space);
        crate::fabric::check_grid(size).ok()?;
        self.expand(&work, &best, &mut positions);
        let rank = self.cost(job, &positions, size, 1.);
        let changes = self
            .field
            .units
            .iter()
            .zip(positions)
            .map(|(u, at)| Move {
                id: u.id,
                at,
                code: 0,
            })
            .collect();
        Some(Proposal {
            size,
            changes,
            cost: rank.round() as i64,
            pads: vec![],
        })
    }
}

#[derive(Clone)]
struct State {
    order: Order,
    reverse: Vec<bool>,
}

impl State {
    fn mutate(&mut self, r: &mut Twister) {
        let n = self.reverse.len();
        let a = index(r, n);
        let b = (a + 1 + index(r, n - 1)) % n;
        match index(r, 12) {
            0 | 1 => self.order.forward.swap(a, b),
            2 | 3 => self.order.reverse.swap(a, b),
            4 | 5 => {
                let (x, y) = (self.order.forward[a], self.order.forward[b]);
                self.order.forward.swap(a, b);
                for p in &mut self.order.reverse {
                    if *p == x {
                        *p = y
                    } else if *p == y {
                        *p = x
                    }
                }
            }
            6 | 7 => {
                let v = if r.next() % 2 == 0 {
                    &mut self.order.forward
                } else {
                    &mut self.order.reverse
                };
                let x = v.remove(a);
                v.insert(b, x);
            }
            8 => self.reverse[a] = !self.reverse[a],
            _ => self.order.align[a] = index(r, 16) as u8,
        }
    }
}

pub(crate) fn grouped(
    job: &Job,
    g: &Graph,
    field: &Floor,
    round: usize,
    budget: usize,
) -> Vec<Proposal> {
    if field.units.len() < 3 || field.size == P::default() {
        return Vec::new();
    }
    let mut rng = Twister::new(job.seed.wrapping_add(17331u32.wrapping_mul(round as u32)));
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    let depth = if job.beacons { 3 } else { 1 };
    for i in 0..budget {
        let variant = i + round;
        let gap = P(
            depth + ((variant / 3) % 2) as i32,
            depth + (variant % 3 != 1) as i32,
        );
        let network = Network::new(
            job,
            g,
            field,
            gap,
            if variant % 7 == 6 { 2 } else { usize::MAX },
        );
        let margin = P(3 + (variant % 3) as i32, depth + (variant % 2) as i32);
        let minimum = (g.external.len() as i32 + 2).max(5);
        let space = Space {
            gap,
            margin,
            minimum,
        };
        if let Some(p) = network.candidate(job, space, variant, &mut rng) {
            if seen.insert((p.size, p.changes.clone())) {
                out.push(p)
            }
        }
    }
    out.sort_by_key(|p| p.cost);
    out
}
