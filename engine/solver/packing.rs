//! Construct layouts without a preselected row or a separate supply zone.
//! Each partial layout owns its occupied cells and the approaches to its ports.
use super::domain::Stats;
use super::floor::{wire, Floor, Footprint, Placement, Port, Prices, Proposal, Shape, Target};
use crate::{board::P, plan::Job};
use std::collections::BTreeSet;

mod revisit;
mod banks;

struct Connection {
    port: Port,
    peer: Target,
    weight: i32,
    reversed: bool,
}

#[derive(Clone)]
struct Partial {
    placements: Vec<Option<Placement>>,
    occupied: Vec<u8>,
    cost: i64,
    pads: Vec<u8>,
    protected: Vec<P>,
    beacons: Vec<P>,
}

struct Extension {
    state: usize,
    place: Placement,
    cost: i64,
}

fn clear(s: &Shape) -> Vec<P> {
    let mut points = s.clear.clone();
    points.sort_unstable();
    points.dedup();
    points
}

struct Cell {
    mask: Footprint,
    clear: Vec<P>,
    ports: Vec<P>,
    wet: bool,
    clients: Vec<(usize, Vec<P>)>,
    edge: Vec<P>,
}

impl Cell {
    fn new(s: &Shape) -> Self {
        let solid = s
            .body
            .iter()
            .chain(&s.clear)
            .copied()
            .collect::<BTreeSet<_>>();
        let edge = solid
            .iter()
            .flat_map(|p| p.neighbors())
            .filter(|q| !solid.contains(q))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let clients = s
            .beacon_load
            .iter()
            .map(|&(pos, side, count)| {
                let corner = pos - P(side / 2 + 4, side / 2 + 4);
                let mut sites = crate::board::rect(corner, corner + P(side + 8, side + 8))
                    .filter(|&p| {
                        s.beacons.contains(&p)
                            || crate::board::square(p, 3).all(|q| !solid.contains(&q))
                    })
                    .collect::<Vec<_>>();
                sites.sort_by_key(|p| p.distance(pos));
                (count, sites)
            })
            .collect();
        Self {
            clients,
            edge,
            mask: Footprint::new(s),
            clear: clear(s),
            ports: s
                .inputs
                .iter()
                .map(|p| p.before())
                .chain(s.outputs.iter().map(|p| p.next()))
                .collect(),
            wet: !(s.wet.is_empty() && s.openings.is_empty()),
        }
    }
}

struct Plane<'a> {
    floor: &'a Floor,
    cells: Vec<Vec<Cell>>,
    incident: Vec<Vec<Connection>>,
}

impl<'a> Plane<'a> {
    fn new(floor: &'a Floor) -> Self {
        let mut incident = (0..floor.units.len())
            .map(|_| Vec::new())
            .collect::<Vec<_>>();
        for n in &floor.nets {
            incident[n.start.0].push(Connection {
                port: n.start.1,
                peer: n.to,
                weight: n.weight,
                reversed: false,
            });
            if let Target::Peer(end) = n.to {
                incident[end.0].push(Connection {
                    port: end.1,
                    peer: Target::Peer(n.start),
                    weight: n.weight,
                    reversed: true,
                });
            }
        }
        let cells = floor
            .units
            .iter()
            .map(|u| u.shapes.iter().map(Cell::new).collect())
            .collect();
        Self {
            floor,
            cells,
            incident,
        }
    }

    fn order(&self, seed: usize) -> Vec<usize> {
        let mut picked = BTreeSet::new();
        let mut order = Vec::new();
        while order.len() < self.cells.len() {
            let rank = |i: usize| {
                let s = &self.floor.units[i].shapes[0];
                let mut connected = 0;
                for n in &self.incident[i] {
                    if matches!(n.peer,Target::Peer(j) if picked.contains(&j.0)) {
                        connected += n.weight;
                    }
                }
                let area = s.body.len() as i32 + self.cells[i][0].clear.len() as i32;
                let ties = (i + seed) % self.cells.len();
                (
                    area + connected * (4 + 4 * (seed % 5) as i32)
                        + self.incident[i].len() as i32 * 3,
                    ties,
                )
            };
            let id = (0..self.cells.len())
                .filter(|i| !picked.contains(i))
                .max_by_key(|&i| rank(i))
                .unwrap();
            order.push(id);
            picked.insert(id);
        }
        order
    }

    fn fits(&self, state: &Partial, size: P, i: usize, place: Placement) -> bool {
        let cell = &self.cells[i][place.shape];
        let at = place.at;
        if !cell.mask.fits(at, size) {
            return false;
        }
        let s = &self.floor.units[i].shapes[place.shape];
        let taken = |p: P| state.occupied[(p + at).index(size.0)] != 0;
        if s.body.iter().any(|&p| taken(p)) || cell.clear.iter().any(|&p| taken(p)) {
            return false;
        }
        if cell.wet {
            for (j, v) in state.placements.iter().enumerate() {
                if let Some(q) = v {
                    let other = &self.cells[j][q.shape];
                    if other.wet && cell.mask.overlaps(&other.mask, q.at - at) {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn extend(&self, state: &Partial, size: P, i: usize, place: Placement, cost: i64) -> Partial {
        let mut next = state.clone();
        next.cost = cost;
        next.placements[i] = Some(place);
        let s = &self.floor.units[i].shapes[place.shape];
        let cell = &self.cells[i][place.shape];
        for &p in s.body.iter().chain(&cell.clear) {
            next.occupied[(p + place.at).index(size.0)] = 1;
        }
        for &p in &s.beacons {
            next.beacons.push(p + place.at);
        }
        for &p in s.body.iter().chain(&cell.clear) {
            for q in crate::board::square(p + place.at, 3) {
                if q.inside(size) {
                    next.pads[q.index(size.0)] = 1;
                }
            }
        }
        for (count, pads) in &cell.clients {
            let mut selected = Vec::<P>::new();
            for &q in pads {
                let p = place.at + q;
                if next.beacons.contains(&p) {
                    selected.push(p);
                }
            }
            for &q in pads {
                if selected.len() >= *count {
                    break;
                }
                let p = place.at + q;
                if !p.inside(size) || next.pads[p.index(size.0)] != 0 {
                    continue;
                }
                if selected
                    .iter()
                    .any(|r| (r.0 - p.0).abs() < 3 && (r.1 - p.1).abs() < 3)
                {
                    continue;
                }
                selected.push(p);
                next.protected.push(p);
            }
        }
        next
    }

    fn estimate(&self, state: &Partial, size: P, i: usize, place: Placement) -> i64 {
        let cell = &self.cells[i][place.shape];
        let s = &self.floor.units[i].shapes[place.shape];
        let mut cost = i64::from(s.local_cost);
        for n in &self.incident[i] {
            let p = s.at(n.port, place.at);
            let pipe = matches!(n.port, Port::Pipe(_));
            let distance = match n.peer {
                Target::Input => p.p.0 + if pipe || p.d == 1 { 0 } else { 6 },
                Target::Output => size.0 - p.p.0 + if pipe || p.d == 1 { 0 } else { 6 },
                Target::Source(q) => p.p.distance(q),
                Target::Peer(other) => {
                    if let Some(choice) = state.placements[other.0] {
                        let q = self.floor.pin(other.0, choice, other.1);
                        if pipe {
                            p.p.distance(q.p)
                        } else if n.reversed {
                            wire(q, p)
                        } else {
                            wire(p, q)
                        }
                    } else {
                        // Price a future connection by how much of its forward
                        // reach is already consumed by the boundary.
                        let launch = if n.reversed { p.before() } else { p.next() };
                        let d = launch
                            .0
                            .min(launch.1)
                            .min(size.0 - 1 - launch.0)
                            .min(size.1 - 1 - launch.1);
                        (4 - d).max(0)
                    }
                }
            };
            cost += i64::from(n.weight) * i64::from(distance) * if pipe { 3 } else { 2 };
        }
        let occ = |p: P| {
            p.0 <= 0 || p.0 >= size.0 - 1 || !p.inside(size) || state.occupied[p.index(size.0)] != 0
        };
        for &q in &cell.ports {
            let p = q + place.at;
            let exits = p.neighbors().into_iter().filter(|&q| !occ(q)).count();
            cost += match exits {
                0 | 1 => 80,
                2 => 16,
                3 => 3,
                _ => 0,
            };
        }
        for &q in &cell.edge {
            if occ(q + place.at) {
                cost += 2;
            }
        }
        for &(count, ref pads) in &cell.clients {
            let mut available = 0;
            for &q in pads {
                let p = q + place.at;
                if p.inside(size)
                    && (state.pads[p.index(size.0)] == 0
                        || state.beacons.contains(&p)
                        || s.beacons.contains(&q))
                {
                    available += 1;
                }
            }
            cost += 100 * (count.saturating_sub(available)) as i64
                + 5 * ((count * 5).saturating_sub(available)) as i64;
        }
        for &q in &state.protected {
            let p = q - place.at;
            if p.0 < -1 || p.1 < -1 || p.0 > s.size.0 || p.1 > s.size.1 {
                continue;
            }
            if s.body
                .iter()
                .chain(&cell.clear)
                .any(|r| (r.0 - p.0).abs() < 2 && (r.1 - p.1).abs() < 2)
            {
                cost += 80;
            }
        }
        for &q in &s.pipes {
            let n = (q + place.at)
                .neighbors()
                .into_iter()
                .filter(|&r| !occ(r) && !s.body.contains(&(r - place.at)))
                .count();
            if n == 0 {
                cost += 120;
            } else if n == 1 {
                cost += 12;
            }
        }
        let P(x, y) = place.at;
        let P(w, h) = s.size;
        let edge = (x - 1).min(size.0 - x - w - 1) + (y.min(size.1 - y - h));
        cost + i64::from(edge)
    }

    fn empty(&self,size:P)->Partial{
        Partial {
            placements: vec![None; self.cells.len()],
            protected: Vec::new(),
            beacons: Vec::new(),
            pads: (0..size.area())
                .map(|k| {
                    let p = P(k % size.0, k / size.0);
                    u8::from(p.0 < 2 || p.1 < 1 || p.0 >= size.0 - 2 || p.1 >= size.1 - 1)
                })
                .collect(),
            occupied: vec![0; size.area() as usize],
            cost: 0,
        }
    }

    fn beam(&self, size: P, seed: usize, width: usize) -> Vec<Partial> {
        let order = self.order(seed);
        let mut beam = vec![self.empty(size)];
        for i in order {
            let mut choices = Vec::new();
            for (k, state) in beam.iter().enumerate() {
                for (shape, s) in self.floor.units[i].shapes.iter().enumerate() {
                    let mut best = Vec::new();
                    for y in 0..=size.1 - s.size.1 {
                        for x in 1..size.0 - s.size.0 {
                            let place = Placement { shape, at: P(x, y) };
                            if !self.fits(state, size, i, place) {
                                continue;
                            }
                            let cost = state.cost + self.estimate(state, size, i, place);
                            best.push((cost, place));
                        }
                    }
                    best.sort_unstable();
                    let mut selected = Vec::<P>::new();
                    for (cost, place) in best {
                        if selected.iter().any(|p| p.distance(place.at) < 3) {
                            continue;
                        }
                        choices.push(Extension {
                            state: k,
                            place,
                            cost,
                        });
                        selected.push(place.at);
                        if selected.len() == 4 {
                            break;
                        }
                    }
                }
            }
            choices.sort_by_key(|e| (e.cost, e.state, e.place));
            let mut next = Vec::new();
            let mut seen = BTreeSet::new();
            let mut counts = vec![0; beam.len()];
            let quota = width.div_ceil(beam.len()).max(2);
            let mut taken = BTreeSet::new();
            for pass in 0..3 {
                for (n, e) in choices.iter().enumerate() {
                    if next.len() >= width {
                        break;
                    }
                    if taken.contains(&n)
                        || pass == 0 && (counts[e.state] >= quota || !seen.insert(e.place))
                    {
                        continue;
                    }
                    if pass == 1 && counts[e.state] >= quota {
                        continue;
                    }
                    taken.insert(n);
                    counts[e.state] += 1;
                    next.push(self.extend(&beam[e.state], size, i, e.place, e.cost));
                }
            }
            if next.is_empty() {
                return Vec::new();
            }
            beam = next;
        }
        beam
    }
}

impl Floor {
    pub fn global_window(&self) -> bool {
        self.units.len() <= 24
            && self
                .units
                .iter()
                .map(|u| u.shapes[0].body.len())
                .sum::<usize>()
                <= 1650
    }

    fn free_boxes(&self, job: &Job, round: usize) -> Vec<P> {
        let mass = self
            .units
            .iter()
            .map(|u| u.shapes[0].body.len() + clear(&u.shapes[0]).len())
            .sum::<usize>() as i32;
        let max_side = self
            .units
            .iter()
            .map(|u| {
                u.shapes
                    .iter()
                    .map(|s| s.size.0.min(s.size.1))
                    .min()
                    .unwrap()
            })
            .max()
            .unwrap_or(1);
        let base = if job.beacons { 195 } else { 150 };
        let mut boxes = Vec::new();
        for (n, delta) in [0, 18, -15, 36, -27].into_iter().enumerate() {
            let area = mass * (base + delta) / 100;
            let target = ((area as f64 / 1.65).sqrt().ceil() as i32).max(max_side);
            let offset = [0, 3, 2, 0, 4][(n + round) % 5];
            let (w, h) = match (job.max_depth, job.max_interface) {
                (Some(w), Some(h)) => (w.min((area + h - 1) / h), h),
                (_, Some(h)) => {
                    let h = (h - offset).max(max_side.min(h));
                    ((area + h - 1) / h, h)
                }
                (Some(w), _) => {
                    let w = (w - offset).max(max_side.min(w));
                    (w, (area + w - 1) / w)
                }
                _ => {
                    let h = target
                        + if (round + n).is_multiple_of(2) {
                            offset
                        } else {
                            -offset
                        };
                    let h = h.max(max_side);
                    ((area + h - 1) / h, h)
                }
            };
            let size = P(w + 2, h);
            if crate::fabric::check_grid(size).is_ok() && !boxes.contains(&size) {
                boxes.push(size);
            }
        }
        boxes
    }

    pub fn pack(&self, job: &Job, round: usize, stats: &mut Stats) -> Vec<Proposal> {
        let plane = Plane::new(self);
        let mut results = Vec::new();
        for (n, size) in self.free_boxes(job, round).into_iter().enumerate() {
            let states = plane.beam(size, round * 7 + n, 10);
            if states.is_empty() {
                continue;
            }
            let domains = (0..self.units.len())
                .map(|i| states.iter().map(|s| s.placements[i].unwrap()).collect())
                .collect();
            if let Some(region) = self.compile(size, domains, Prices::new(job), &[]) {
                results.extend(self.solve_region(job, &region, stats));
                for s in states.into_iter().take(3) {
                    let choices = region
                        .domains
                        .iter()
                        .enumerate()
                        .map(|(i, v)| v.iter().position(|&p| s.placements[i] == Some(p)).unwrap())
                        .collect::<Vec<_>>();
                    let p = self.decode(&region, &choices, s.cost);
                    if !results
                        .iter()
                        .any(|q| q.size == p.size && q.changes == p.changes)
                    {
                        results.push(p);
                    }
                }
            }
        }
        results
    }
}
