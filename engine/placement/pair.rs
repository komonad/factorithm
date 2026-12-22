//! Sequence-pair placement for mixed-height production blocks. Two
//! permutations encode one separation inequality for every pair. Longest
//! paths give legal coordinates and the slack available at each interface.
use super::{
    anneal::Cell, fluids::Connections, jitter::Twister, orientation::lanes, topology::Origin,
    Settings, Topology,
};
use crate::{
    board::{Pin, P},
    plan::{Job, Plan},
};
use std::collections::BTreeMap;
mod bands;
mod front;
mod slicing;

#[derive(Clone)]
struct State {
    order: Vec<usize>,
    rank: Vec<usize>,
}
#[derive(Clone, Copy)]
struct Contact {
    block: usize,
    pins: [Pin; 5],
    n: usize,
    demand: f64,
}
impl Contact {
    fn new(t: &Topology, owner: usize, port: usize, input: bool) -> Self {
        let b = &t.g.blocks[owner];
        let p = if input {
            b.cell.inputs[port].pin
        } else {
            b.cell.outputs[port].pin
        };
        let alt = lanes::available(b, input, port);
        Self {
            block: owner,
            pins: [
                p,
                alt.unwrap_or(p),
                p.rotate_cw(),
                p.rotate_cw().rotate_cw(),
                p.rotate_cw().rotate_cw().rotate_cw(),
            ],
            n: 1 + usize::from(alt.is_some()),
            demand: if input {
                let flow = &b.cell.inputs[port];
                (flow.rate / crate::catalog::data().belt_rate(&flow.name)).clamp(0., 1.)
            } else {
                0.
            },
        }
    }
    fn choices(&self, turns: &[u8]) -> &[Pin] {
        let n = turns[self.block] as usize;
        if n == 0 {
            &self.pins[..self.n]
        } else {
            &self.pins[n + 1..n + 2]
        }
    }
}
struct Connection {
    from: Contact,
    to: Contact,
    weight: f64,
    proximity: f64,
}
#[derive(Clone, Copy)]
struct Header {
    block: usize,
    min: P,
    max: P,
}

struct PipeNet {
    taps: Vec<Header>,
    external: bool,
}

impl PipeNet {
    fn collect(plan: &Plan, t: &Topology) -> Vec<Self> {
        let mut by_name = BTreeMap::<&str, Vec<Header>>::new();
        for &block in &t.shelves {
            let b = &t.g.blocks[block].cell.board;
            for (key, row) in &b.terminals {
                let Some(&first) = row.first() else {
                    continue;
                };
                let mut min = first;
                let mut max = first;
                for &P(x, y) in row {
                    min = P(min.0.min(x), min.1.min(y));
                    max = P(max.0.max(x), max.1.max(y));
                }
                by_name
                    .entry(key)
                    .or_default()
                    .push(Header { block, min, max });
            }
        }
        by_name
            .into_iter()
            .filter_map(|(key, taps)| {
                let external = plan.inputs_s.contains_key(key);
                (external || taps.len() > 1).then_some(Self { taps, external })
            })
            .collect()
    }
    fn price(&self, pos: &[(i32, i32)]) -> f64 {
        let mut length = 0.;
        for axis in 0..2 {
            let mut high = i32::MIN;
            let mut low = i32::MAX;
            for h in &self.taps {
                let (x, y) = pos[h.block];
                let (a, b) = if axis == 0 {
                    (h.min.0 + x, h.max.0 + x)
                } else {
                    (h.min.1 + y, h.max.1 + y)
                };
                high = high.max(a);
                low = low.min(b);
            }
            if axis == 0 && self.external {
                low = 0;
            }
            length += f64::from((high - low).max(0));
        }
        length * (1. + 0.012 * length)
    }
}
struct Nets {
    edges: Vec<Connection>,
    inputs: Vec<Vec<Contact>>,
    sinks: Vec<Contact>,
    fluid: Connections,
    pipes: Vec<PipeNet>,
    anchors: Vec<i32>,
    barriers: Vec<usize>,
}
impl Nets {
    fn collect(job: &Job, plan: &Plan, t: &Topology, cells: &[Cell], f: &Settings) -> Self {
        let mut inputs = BTreeMap::<&str, Vec<Contact>>::new();
        let mut edges = Vec::new();
        let mut sinks = Vec::new();
        let mut anchors = vec![0; cells.len()];
        for link in &t.paths {
            let dest = link.end;
            match link.start {
                Origin::External(src) => {
                    let k = &t.g.sink(src).name;
                    inputs
                        .entry(k)
                        .or_default()
                        .push(Contact::new(t, dest.owner, dest.port, true));
                    anchors[dest.owner] -= 1;
                }
                Origin::Local(src) => {
                    let from = Contact::new(t, src.owner, src.port, false);
                    if t.g.blocks[dest.owner].kind == "goal" {
                        anchors[src.owner] += 3;
                        sinks.push(from);
                    } else {
                        let to = Contact::new(t, dest.owner, dest.port, true);
                        let terminal = t.g.sink(dest);
                        let penalty = job
                            .floor
                            .get("route_pressure")
                            .and_then(|m| m.get(&terminal.name))
                            .and_then(|v| v.as_u64())
                            .unwrap_or_default()
                            .min(100) as f64
                            / 50.;
                        edges.push(Connection {
                            from,
                            to,
                            weight: link.weight * (1. + penalty),
                            proximity: link.weight
                                * (1. + terminal.rate.clamp(0., 10.).sqrt())
                                * (1. + 0.6 * penalty),
                        });
                    }
                }
            }
        }
        let barriers = t
            .shelves
            .iter()
            .copied()
            .filter(|&i| {
                cells[i].width >= 16
                    && cells[i].height >= crate::inserters::tiers().primary().reach()
            })
            .collect();
        let fluid = Connections::build(plan, t.g, 0.75 + f.spines * 0.6);
        Self {
            edges,
            sinks,
            inputs: inputs.into_values().collect(),
            anchors,
            fluid,
            pipes: PipeNet::collect(plan, t),
            barriers,
        }
    }
}

struct Search<'a> {
    cells: Vec<Cell>,
    turns: Vec<u8>,
    settings: &'a Settings,
    nets: Nets,
    paths: Vec<P>,
    suffix: Vec<P>,
    pos: Vec<(i32, i32)>,
    padding: P,
    demand: P,
    widths: Vec<P>,
    rows: Vec<i32>,
    skylines: [Vec<i32>; 2],
    across: Vec<usize>,
}
impl Search<'_> {
    fn project(&mut self, state: &State) -> P {
        let mut end = P(0, 0);
        for (k, &i) in state.order.iter().enumerate() {
            let mut lo = P(0, 0);
            for &j in &state.order[..k] {
                let far = self.paths[j] + self.widths[j];
                if state.rank[j] < state.rank[i] {
                    lo.0 = lo.0.max(far.0)
                } else {
                    lo.1 = lo.1.max(far.1)
                }
            }
            self.paths[i] = lo;
            let stop = lo + self.widths[i];
            end.0 = end.0.max(stop.0);
            end.1 = end.1.max(stop.1);
        }
        for (k, &i) in state.order.iter().enumerate().rev() {
            let mut hi = end;
            for &j in &state.order[k + 1..] {
                let near = self.suffix[j];
                if state.rank[j] > state.rank[i] {
                    hi.0 = hi.0.min(near.0)
                } else {
                    hi.1 = hi.1.min(near.1)
                }
            }
            self.suffix[i] = hi - self.widths[i];
        }
        // Propagate the weighted choice through the same inequalities.
        for (k, &i) in state.order.iter().enumerate() {
            let slack = self.suffix[i] - self.paths[i];
            let mut p = self.paths[i]
                + P(
                    slack.0 * (self.nets.anchors[i] + 2).clamp(0, 4) / 4,
                    slack.1 / 2,
                );
            for &j in &state.order[..k] {
                let far = self.paths[j] + self.widths[j];
                if state.rank[j] < state.rank[i] {
                    p.0 = p.0.max(far.0)
                } else {
                    p.1 = p.1.max(far.1)
                }
            }
            self.paths[i] = p;
            self.pos[i] = (p.0 - self.cells[i].left, p.1 - self.cells[i].top);
        }
        let mut size = end - self.padding;
        for &i in &state.order {
            size.1 = size.1.max(self.paths[i].1 + self.cells[i].height);
        }
        size
    }
    fn wire(&self, edge: &Connection) -> f64 {
        let (a, b) = (edge.from, edge.to);
        let shift = |i: usize| P(self.pos[i].0, self.pos[i].1);
        let mut cost = f64::INFINITY;
        for &src in a.choices(&self.turns) {
            let u = src.shift(shift(a.block));
            for &dest in b.choices(&self.turns) {
                let z = dest.shift(shift(b.block));
                let p = u.next();
                let q = z.before();
                let mut length = p.distance(q);
                if length > 3 {
                    let (x, y) = (p.0.min(q.0), p.1.min(q.1));
                    let (r, s) = (p.0.max(q.0), p.1.max(q.1));
                    let mut detour = 0;
                    for &other in &self.nets.barriers {
                        if other == a.block || other == b.block {
                            continue;
                        }
                        let lo = self.paths[other];
                        let d = self.cells[other];
                        if y < lo.1 && s >= lo.1 + d.height && x >= lo.0 && r < lo.0 + d.width {
                            let to_side = (x - lo.0 + 1).min(lo.0 + d.width - r);
                            detour = detour.max(to_side * 2);
                        }
                        if x < lo.0 && r >= lo.0 + d.width && y >= lo.1 && s < lo.1 + d.height {
                            let to_end = (y - lo.1 + 1).min(lo.1 + d.height - s);
                            detour = detour.max(to_end * 2);
                        }
                    }
                    length += detour;
                }
                let distance = length as f64;
                let bend = if p.0 == q.0 || p.1 == q.1 { 0. } else { 2. };
                let backwards = (u.p.distance(z.p) - p.distance(q)).min(2);
                let value = distance
                    + bend
                    + 2. * f64::from(2 - backwards)
                    + 0.012 * (distance - 24.).max(0.).powi(2);
                cost = cost.min(value);
            }
        }
        edge.weight * cost
    }
    // Each ordering is topological along both axes for any fixed scanline.
    // Charge continuous gaps before wiring, when a detour cannot mask a hole.
    fn clearance(&mut self, order: &[usize], size: P) -> f64 {
        if size.0 > 1024 || size.1 > 1024 {
            return 0.;
        }
        let [columns, rows] = &mut self.skylines;
        columns.clear();
        rows.clear();
        columns.resize(size.0 as usize, 0);
        rows.resize(size.1 as usize, 0);
        let mut sum = 0i64;
        let mut add = |gap: i32| {
            let open = i64::from((gap - 3).max(0));
            sum += open * open;
        };
        for &i in order {
            let P(x, y) = self.paths[i];
            let c = self.cells[i];
            let (r, b) = (x + c.width, y + c.height);
            for bottom in &mut columns[x as usize..r as usize] {
                add(y - *bottom);
                *bottom = b;
            }
        }
        let across = if self.across.is_empty() {
            order
        } else {
            &self.across
        };
        for &i in across {
            let P(x, y) = self.paths[i];
            let c = self.cells[i];
            let (r, b) = (x + c.width, y + c.height);
            for right in &mut rows[y as usize..b as usize] {
                add(x - *right);
                *right = r;
            }
        }
        for &y in &*columns {
            add(size.1 - y);
        }
        for &x in &*rows {
            add(size.0 - x);
        }
        sum as f64
    }
    fn score(&mut self, state: &State) -> (f64, P) {
        let p = self.project(state);
        self.cost(&state.order, p)
    }
    fn frontage(&self, e: &Connection) -> f64 {
        let (a, z) = (e.from.block, e.to.block);
        let (p, q) = (self.paths[a], self.paths[z]);
        let (x, y) = (self.cells[a], self.cells[z]);
        let dx = (q.0 - p.0 - x.width).max(p.0 - q.0 - y.width);
        let dy = (q.1 - p.1 - x.height).max(p.1 - q.1 - y.height);
        let span = (dx.max(0) + dy.max(0) - 3).max(0);
        let dist = f64::from(span);
        let corner = if dx >= 0 && dy >= 0 { 17. } else { 0. };
        e.proximity * (3.25 * dist + 0.018 * dist * dist + corner)
    }
    fn cost(&mut self, order: &[usize], p: P) -> (f64, P) {
        let width = f64::from(p.0);
        let height = f64::from(p.1);
        let aspect = self.settings.aspect.sqrt();
        let mut score = width * height * 0.33 + (width / aspect - height * aspect).abs() * 3.;
        let spread = if self.across.is_empty() { 0.011 } else { 0.018 };
        score += self.clearance(order, p) * spread;
        score += f64::from((p.0 - self.demand.0).max(0) + (p.1 - self.demand.1).max(0)) * 90.;
        for e in &self.nets.edges {
            score += self.wire(e) * 2.15 + self.frontage(e);
        }
        for row in &self.nets.inputs {
            self.rows.clear();
            let mut far = 0;
            for c in row {
                let (x, y) = self.pos[c.block];
                let pins = c.choices(&self.turns);
                let x = x + pins.iter().map(|pin| pin.p.0).min().unwrap();
                far = far.max(x);
                score += f64::from(x) * (0.52 + c.demand);
                self.rows.push(y + pins[0].p.1);
            }
            score += f64::from(far) * 0.9;
            self.rows.sort_unstable();
            for j in 0..self.rows.len() / 2 {
                score += f64::from(self.rows[self.rows.len() - 1 - j] - self.rows[j]) * 1.1;
            }
        }
        for c in &self.nets.sinks {
            let right =
                c.choices(&self.turns).iter().map(|p| p.p.0).max().unwrap() + self.pos[c.block].0;
            let reach = f64::from(p.0 - right);
            score += reach * 5. + 0.065 * reach * reach;
        }
        score += self.nets.fluid.price(&self.cells, &self.pos);
        for net in &self.nets.pipes {
            score += net.price(&self.pos) * 1.6;
        }
        (score, p)
    }
}

pub(super) fn place(
    job: &Job,
    plan: &Plan,
    t: &Topology,
    f: &Settings,
    cells: &[Cell],
    minimum: i32,
    turns: Option<&mut Vec<(usize, u8)>>,
) -> Option<(P, Vec<P>, Vec<usize>, i32)> {
    let n = t.shelves.len();
    if !(4..=64).contains(&n) || f.anneal == 0 || job.beacons || !f.supplies.ports.is_empty() {
        return None;
    }
    let mut random = Twister::new(f.seed);
    let margin = P(f.border + 2, f.border);
    let boundary = P(2 * f.border + 8, 2 * f.border);
    let padding = P(f.gap.clamp(2, 4), (f.aisle - 1).clamp(3, 4));
    let demand = P(
        job.max_depth.unwrap_or(50000),
        job.max_interface.unwrap_or(50000),
    ) - boundary;
    let nets = Nets::collect(job, plan, t, cells, f);
    let mut search = Search {
        cells: cells.to_vec(),
        turns: vec![0; cells.len()],
        settings: f,
        nets,
        paths: vec![P::default(); cells.len()],
        suffix: vec![P::default(); cells.len()],
        pos: vec![(0, 0); cells.len()],
        padding,
        demand,
        widths: cells
            .iter()
            .map(|c| {
                let wide = c.width >= 25;
                let y = if wide { padding.1 - 1 } else { padding.1 };
                P(c.width + padding.0, c.height + y.max(1))
            })
            .collect(),
        rows: Vec::new(),
        skylines: Default::default(),
        across: Vec::new(),
    };
    let packing = job
        .floor
        .get("packing")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| {
            if job.floor.get("banded").is_some_and(|v| v == true) {
                "bands"
            } else if job.floor.get("slicing").is_some_and(|v| v == true) {
                "slicing"
            } else {
                "pair"
            }
        });
    let result = match packing {
        "front" | "dense_front" => {
            front::solve(t, &mut search, &mut random, packing == "dense_front")
        }
        "bands" => Some(bands::solve(t, &mut search, &mut random)),
        "slicing" => Some(slicing::solve(
            t,
            &mut search,
            &mut random,
            turns.is_some() && !job.floor.contains_key("rotations"),
        )),
        _ => None,
    };
    if let Some((span, order)) = result {
        let mut size = span + boundary;
        size.1 = size.1.max(minimum);
        crate::fabric::check_grid(size).ok()?;
        let mut offsets = vec![P::default(); cells.len()];
        if let Some(angles) = turns {
            angles.extend(
                order
                    .iter()
                    .filter_map(|&i| (search.turns[i] != 0).then_some((i, search.turns[i]))),
            );
        }
        for &i in &order {
            offsets[i] = P(search.pos[i].0, search.pos[i].1) + margin;
        }
        return Some((size, offsets, order, minimum));
    }
    let mut state = State {
        order: t.shelves.clone(),
        rank: vec![0; cells.len()],
    };
    let index = |r: &mut Twister| ((u64::from(r.next()) * n as u64) >> 32) as usize;
    for (k, &id) in t.shelves.iter().enumerate() {
        state.rank[id] = k;
    }
    for &id in &t.shelves {
        let j = index(&mut random);
        state.rank.swap(id, t.shelves[j]);
    }
    let mut test = state.clone();
    let mut current = search.score(&state).0;
    let mut best = current;
    let mut winner = state.clone();
    let iters = (f.anneal / 3).clamp(4000, 21000);
    for it in 0..iters {
        test.order.clone_from(&state.order);
        test.rank.clone_from(&state.rank);
        let a = index(&mut random);
        let z = if random.next().is_multiple_of(4) {
            (a + 1) % n
        } else {
            index(&mut random)
        };
        if a == z {
            continue;
        }
        let (u, v) = (test.order[a], test.order[z]);
        match random.next() % 6 {
            0 | 1 => test.rank.swap(u, v),
            2 | 3 => test.order.swap(a, z),
            4 => {
                test.rank.swap(u, v);
                test.order.swap(a, z);
            }
            _ => {
                test.order.remove(a);
                test.order.insert(z, u);
            }
        }
        let score = search.score(&test).0;
        let temperature = 245. * (-6.2 * it as f64 / iters as f64).exp();
        if score <= current || random.draw() < ((current - score) / temperature).exp() {
            std::mem::swap(&mut state, &mut test);
            current = score;
            if score < best {
                winner.clone_from(&state);
                best = score;
            }
        }
    }
    // Keep the selected separations while releasing one tile of the
    // tentative clearance. A lane and its turn still fit side by side.
    for &i in &winner.order {
        let dim = &mut search.widths[i];
        if dim.0 - search.cells[i].width > 2 {
            dim.0 -= 1;
        }
        if dim.1 - search.cells[i].height > 2 || (f.align && search.cells[i].width >= 25) {
            dim.1 -= 1;
        }
    }
    search.padding.0 = (search.padding.0 - 1).max(2);
    search.padding.1 = (search.padding.1 - 1).max(2);
    let mut size = search.project(&winner) + boundary;
    size.1 -= (f.border - 2).clamp(0, 1);
    size.1 = size.1.max(minimum);
    crate::fabric::check_grid(size).ok()?;
    let mut offsets = vec![P::default(); cells.len()];
    for &id in &winner.order {
        offsets[id] = P(search.pos[id].0, search.pos[id].1) + margin;
    }
    winner
        .order
        .sort_by_key(|&i| (search.paths[i].1, search.paths[i].0));
    Some((size, offsets, winner.order, minimum))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gaps_respect_both_precedences_and_repeat_across_trials() {
        let job = Job::parse(include_str!("../../research/lowtech/plates.json")).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        job.inserters
            .scope(|| {
                job.quality.build(job.modules, || {
                    crate::inserters::supply(&plan, || {
                        let graph = crate::synthesis::lower(&job, &plan, 0)?;
                        let mut f = Settings::new(&job, &plan, &graph, 0)?;
                        f.anneal = 6000;
                        let t = Topology::new(&graph)?;
                        let cells = graph
                            .blocks
                            .iter()
                            .map(crate::placement::strips::core)
                            .collect::<Vec<_>>();
                        for packing in ["pair", "front", "dense_front", "slicing", "bands"] {
                            let mut cfg = job.clone();
                            cfg.floor
                                .insert("packing".into(), serde_json::json!(packing));
                            let solve = || {
                                let mut turns = Vec::new();
                                let result =
                                    place(&cfg, &plan, &t, &f, &cells, 30, Some(&mut turns))
                                        .unwrap();
                                (result, turns)
                            };
                            let solution = solve();
                            assert_eq!(solution, solve());
                            let ((size, offsets, order, _), turns) = solution;
                            assert_eq!(order.len(), t.shelves.len());
                            let mut rotated = graph.clone();
                            crate::placement::adaptive::pose::apply(&mut rotated, &turns)?;
                            let dims = rotated
                                .blocks
                                .iter()
                                .map(crate::placement::strips::core)
                                .collect::<Vec<_>>();
                            let start = |i: usize| offsets[i] + P(dims[i].left, dims[i].top);
                            let end = |i| start(i) + P(dims[i].width, dims[i].height);
                            for (n, &i) in order.iter().enumerate() {
                                assert!(
                                    start(i).inside(size) && (end(i) - P(1, 1)).inside(size),
                                    "{packing}: {i}"
                                );
                                for &j in &order[..n] {
                                    assert!(
                                        end(i).0 <= start(j).0
                                            || end(j).0 <= start(i).0
                                            || end(i).1 <= start(j).1
                                            || end(j).1 <= start(i).1,
                                        "{packing}: {i} and {j}"
                                    );
                                }
                            }
                            if matches!(packing, "front" | "dense_front") {
                                let nets = Nets::collect(&cfg, &plan, &t, &cells, &f);
                                let far = order.iter().map(|&i| end(i).0).max().unwrap();
                                assert_eq!(nets.sinks.len(), 6);
                                assert!(nets.sinks.iter().all(|c| end(c.block).0 == far));
                            }
                        }
                        Ok(())
                    })
                })
            })
            .unwrap();
    }
}
