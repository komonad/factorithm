//! Choose the orientation and position of each junction together. Every
//! candidate owns its transport stubs before a later node can use the site.

use super::ports::estimate;
use super::{pin, Answer, Board, Cell, Endpoint, Pin, Settings, Topology, P};
use crate::board::{E, N, S, W};
use crate::heat::Clearance;
use serde_json::json;
use std::collections::BTreeSet;

#[derive(Clone)]
struct Shape {
    body: Vec<P>,
    inputs: Vec<Pin>,
    outputs: Vec<Pin>,
    blocked: Option<P>,
    d: u8,
}

fn shapes(fork: bool, pivot: bool) -> Vec<Shape> {
    let mut choices = Vec::new();
    for d in if pivot { [N, E, S, W] } else { [E, S, W, N] } {
        for face in [(d + 1) % 4, (d + 3) % 4] {
            let origin = P::default();
            let start = Pin::new(origin, d);
            if fork {
                let other = Pin::new(origin.step(face, 1), d);
                for (feed, free) in [(start, other), (other, start)] {
                    choices.push(Shape {
                        body: vec![origin, other.p],
                        inputs: vec![feed],
                        outputs: vec![start, other],
                        blocked: Some(free.before()),
                        d,
                    });
                }
            } else {
                choices.push(Shape {
                    body: vec![origin],
                    inputs: vec![Pin::new(origin, face), Pin::new(origin, (face + 2) % 4)],
                    outputs: vec![start],
                    blocked: None,
                    d,
                });
            }
        }
    }
    if !pivot {
        choices.truncate(1);
    }
    choices
}

fn input_side(shape: &Shape, first: usize) -> &'static str {
    let to_first = shape.inputs[first].p - shape.inputs[1 - first].p;
    if P::default().step((shape.d + 1) % 4, 1) == to_first {
        "right"
    } else {
        "left"
    }
}

fn mergers(pivot: bool) -> Vec<Shape> {
    shapes(true, pivot)
        .into_iter()
        .map(|mut s| {
            std::mem::swap(&mut s.inputs, &mut s.outputs);
            let outlet = s.outputs[0];
            s.blocked = s
                .inputs
                .iter()
                .find(|pin| pin.p != outlet.p)
                .map(|pin| pin.next());
            s
        })
        .collect()
}

fn median(pts: &[Pin]) -> P {
    let mid = |mut values: Vec<i32>| {
        values.sort_unstable();
        (values[values.len() / 2] + values[(values.len() - 1) / 2]) / 2
    };
    if pts.is_empty() {
        return P::default();
    }
    P(
        mid(pts.iter().map(|v| v.p.0).collect()),
        mid(pts.iter().map(|v| v.p.1).collect()),
    )
}

struct Neighbors {
    input: Vec<Option<Endpoint>>,
    output: Vec<Option<Endpoint>>,
}

impl Neighbors {
    fn targets(&self, cells: &[Cell], offsets: &[P], pending: &[bool]) -> Vec<Pin> {
        let lookup = |e: Endpoint, source| {
            if pending[e.owner] {
                Pin::new(offsets[e.owner], E)
            } else {
                pin(cells, offsets, e, source)
            }
        };
        let mut targets = self
            .input
            .iter()
            .map(|v| v.map(|e| lookup(e, true)))
            .chain(self.output.iter().map(|v| v.map(|e| lookup(e, false))))
            .collect::<Vec<_>>();
        let mut ys = targets.iter().flatten().map(|p| p.p.1).collect::<Vec<_>>();
        ys.sort_unstable();
        let y = if ys.is_empty() {
            0
        } else {
            (f64::from(ys[ys.len() / 2] + ys[(ys.len() - 1) / 2]) * 0.5).round_ties_even() as i32
        };
        for p in targets.iter_mut().take(self.input.len()) {
            p.get_or_insert(Pin::new(P(0, y), E));
        }
        targets.into_iter().flatten().collect()
    }
}

/// For a boundary fork there is no fixed producer row. Within the
/// interval between the two consumers all positions have equal total
/// vertical wire length. Prefer an aligned end outside other intakes.
fn approach(target:&mut [Pin],busy:&BTreeSet<P>,height:i32,phase:usize)->Option<i32>{
    let [source,a,b]=target else{return None};
    if source.p.0!=0 || a.p.1==b.p.1{return None}
    let lo=a.p.1.min(b.p.1);
    let hi=a.p.1.max(b.p.1);
    let width=a.p.0.min(b.p.0).max(2);
    let mut prices=vec![0;height as usize];
    for &P(x,y) in busy{
        if x>width{continue}
        for row in (y-1).max(0)..=(y+1).min(height-1){
            prices[row as usize]+=width-x+1;
        }
    }
    let y=(lo.max(0)..=hi.min(height-1)).min_by_key(|&y|{
        let turn=(y-lo).min(hi-y);
        let tie=if phase%2==0 {y}else{-y};
        (prices[y as usize]+turn,tie)
    })?;
    source.p.1=y;
    Some(y)
}

struct Space<'a> {
    size: P,
    busy: &'a BTreeSet<P>,
    board: &'a Board,
    thermal: Clearance,
    escape: f64,
    edge:bool,
}

impl Space<'_> {
    fn free(&self, p: P) -> bool {
        p.0 > 1
            && p.0 < self.size.0 - 5
            && p.inside(self.size)
            && !self.board.occ.contains_key(&p)
            && !self.board.reserved.contains(&p)
            && !self.busy.contains(&p)
    }

    fn cost(&self, p: P, shape: &Shape, target: &[Pin]) -> Option<i64> {
        if shape.body.iter().skip(1).any(|&v| !self.free(p + v))
            || shape.blocked.is_some_and(|v| !self.free(p + v))
        {
            return None;
        }
        let mut contacts = [P::default(); 3];
        let mut axis = [0; 3];
        let mut distance = 0;
        for (j, (v, &end)) in shape
            .inputs
            .iter()
            .chain(&shape.outputs)
            .zip(target)
            .enumerate()
        {
            let here = v.shift(p);
            if j < shape.inputs.len() {
                contacts[j] = here.before();
                axis[j] = (v.d + 2) % 4;
                distance += estimate(end, here);
            } else {
                contacts[j] = here.next();
                axis[j] = v.d;
                distance += estimate(here, end);
            }
            let at=contacts[j];
            let entry=self.edge && at.0==1 && at.inside(self.size)
                && !self.board.occ.contains_key(&at) && !self.board.reserved.contains(&at)
                && !self.busy.contains(&at);
            if !entry && !self.free(at) {
                return None;
            }
        }
        let mut tiles = [p, p];
        if shape.body.len() > 1 {
            tiles[1] = p + shape.body[1];
        }
        let penalty = self.thermal.score(&tiles[..shape.body.len()], &contacts);
        let mut score = (distance + penalty) as f64;
        if self.escape > 0. {
            let clear = |q: P| {
                q.0 > 0
                    && q.inside(self.size)
                    && !tiles.contains(&q)
                    && !contacts.contains(&q)
                    && shape.blocked.is_none_or(|v| q != v + p)
                    && !self.busy.contains(&q)
                    && !self.board.reserved.contains(&q)
                    && !self.board.occ.contains_key(&q)
            };
            for (origin, d) in contacts.into_iter().zip(axis) {
                let choices = [d, (d + 1) % 4, (d + 3) % 4]
                    .iter()
                    .filter(|&&heading| clear(origin.step(heading, 1)))
                    .count();
                if choices == 0 {
                    let reach = [("turbo", 1), ("express", 7)]
                        .into_iter()
                        .any(|(tier, layer)| {
                            let Some(spec) = crate::catalog::data().belts.get(tier) else {
                                return false;
                            };
                            for n in 0..=spec.reach {
                                let q = origin.step(d, n);
                                if self.board.tunnels.iter().any(|t| {
                                    t.layer == layer
                                        && t.d % 2 == d % 2
                                        && q.distance(t.a) + q.distance(t.b) == t.a.distance(t.b)
                                }) {
                                    break;
                                }
                                if n >= 2 && clear(q) && clear(q.step(d, 1)) {
                                    return true;
                                }
                            }
                            false
                        });
                    if !reach {
                        return None;
                    }
                    score += self.escape * 2.5;
                } else {
                    score += self.escape * (3. - choices as f64).powi(2) / 4.;
                }
            }
        }
        Some((100. * score).round() as i64)
    }

    fn choose(
        &self,
        center: P,
        target: &[Pin],
        shapes: &[Shape],
        fixed: &[bool],
        probe: Option<&mut crate::router::Probe>,
    ) -> Option<(P, usize)> {
        let mid = median(target);
        let mut best = None;
        let mut shortlist = Vec::new();
        for r in [5, 11, 24, 50, self.size.0 + self.size.1] {
            for anchor in [center, mid] {
                let low = 2.max(anchor.0 - r);
                let high = (self.size.0 - 6).min(anchor.0 + r);
                for x in low..=high {
                    let delta = r - (x - anchor.0).abs();
                    for y in 0.max(anchor.1 - delta)..=(self.size.1 - 1).min(anchor.1 + delta) {
                        let p = P(x, y);
                        if !self.free(p) {
                            continue;
                        }
                        for (id, shape) in shapes.iter().enumerate() {
                            let Some(cost) = self.cost(p, shape, target) else {
                                continue;
                            };
                            let key = (cost + 12 * i64::from(p.distance(center)), p, id);
                            best = Some(best.map_or(key, |prev: (i64, P, usize)| prev.min(key)));
                            if probe.is_some() {
                                shortlist.push(key);
                            }
                        }
                    }
                }
                if center == mid {
                    break;
                }
            }
            if let Some((_, p, id)) = best {
                if let Some(probe) = probe {
                    shortlist.sort_unstable();
                    shortlist.dedup();
                    let mut pins = Vec::with_capacity(3);
                    let mut winner = None;
                    for &(cost, p, id) in shortlist.iter().take(28) {
                        if winner.is_some_and(|(v, _, _)| v <= cost) {
                            break;
                        }
                        let s = &shapes[id];
                        pins.clear();
                        for (i, (&here, &end)) in
                            s.inputs.iter().chain(&s.outputs).zip(target).enumerate()
                        {
                            if !fixed[i] {
                                continue;
                            }
                            let port = here.shift(p);
                            pins.push(if i < s.inputs.len() {
                                (end, port)
                            } else {
                                (port, end)
                            });
                        }
                        let closed = s.body.iter().copied().chain(s.blocked).map(|v| v + p);
                        let extra = probe.price(closed, &mut pins);
                        let score = (cost + i64::from(extra) * 100, p, id);
                        winner =
                            Some(winner.map_or(score, |prior: (i64, P, usize)| prior.min(score)));
                    }
                    return winner.map(|(_, p, id)| (p, id));
                }
                return Some((p, id));
            }
            if r >= self.size.0 + self.size.1 {
                break;
            }
        }
        None
    }
}

fn isolate(guard: &mut BTreeSet<P>, c: &Cell, offset: P) {
    guard.extend(c.inputs.iter().map(|v| offset + v.pin.before()));
    guard.extend(c.outputs.iter().map(|v| offset + v.pin.next()));
    for &p in c.board.terminals.values().flatten() {
        guard.extend((p + offset).neighbors());
    }
}

pub(super) fn place(
    t: &Topology,
    f: &Settings,
    b: &mut Board,
    size: P,
    cells: &mut [Cell],
    offsets: &mut [P],
    edges: &[(Endpoint, Endpoint)],
) -> Answer<()> {
    if t.nodes.is_empty() {
        return Ok(());
    }
    let mut neighbors = cells
        .iter()
        .map(|c| Neighbors {
            input: vec![None; c.inputs.len()],
            output: vec![None; c.outputs.len()],
        })
        .collect::<Vec<_>>();
    for &(a, z) in edges {
        neighbors[a.owner].output[a.port] = Some(z);
        neighbors[z.owner].input[z.port] = Some(a);
    }
    let mut guard = BTreeSet::new();
    for &id in t.shelves.iter().chain(&t.goals) {
        isolate(&mut guard, &cells[id], offsets[id]);
    }
    let mut pending = vec![false; cells.len()];
    for &id in &t.nodes {
        pending[id] = true;
        offsets[id] = P(size.0 / 2, size.1 / 2);
    }
    for _ in 0..12 {
        for &id in &t.nodes {
            let pins = neighbors[id].targets(cells, offsets, &pending);
            if pins.len() != 3 {
                return Err(format!("分合流单元 {id} 缺少端口"));
            }
            let mid = median(&pins);
            let sum = pins.iter().fold(P::default(), |v, p| v + p.p);
            let center = |m: i32, total: i32| {
                (f64::from(m) * 0.7 + f64::from(total) * 0.3 / pins.len() as f64).round_ties_even()
                    as i32
            };
            offsets[id] = P(center(mid.0, sum.0), center(mid.1, sum.1));
        }
    }
    let mut order = t.nodes.clone();
    order.sort_by_key(|&id| t.g.blocks[id].kind != "join");
    let choices = [
        shapes(false, f.pivot),
        shapes(true, f.pivot),
        mergers(f.pivot),
    ];
    let mut probe = (f.reverse
        && f.contour
        && !crate::inserters::allowed(crate::board::STACK)
        && size.area() <= 30000)
        .then(|| crate::router::Probe::new(b, size));
    for id in order {
        let block = &t.g.blocks[id];
        let fork = block.kind == "fork";
        let mut targets = neighbors[id].targets(cells, offsets, &pending);
        let entry=fork && neighbors[id].input.iter().all(Option::is_none)
            && neighbors[id].output.iter().all(|dest|dest.is_some_and(|p|!pending[p.owner]));
        if let Some(phase)=f.inlet_phase.filter(|_|entry) {
            if let Some(y)=approach(&mut targets,&guard,size.1,phase){
                offsets[id].1=y;
            }
        }
        let priority = block.details["provider"].as_u64();
        let patterns = &choices[if priority.is_some() {
            2
        } else {
            usize::from(fork)
        }];
        let space = Space {
            size,
            busy: &guard,
            board: b,
            thermal: Clearance::new(b, size, &guard),
            escape: f.escape,
            edge: entry && f.inlet_phase.is_some(),
        };
        let ns = &neighbors[id];
        let fixed = ns
            .input
            .iter()
            .chain(&ns.output)
            .map(|e| e.is_some_and(|p| !pending[p.owner]))
            .collect::<Vec<_>>();
        let (offset, choice) = space
            .choose(offsets[id], &targets, patterns, &fixed, probe.as_mut())
            .ok_or_else(|| format!("没有可用的分合流位置 {id}"))?;
        let shape = &patterns[choice];
        let c = &mut cells[id];
        if shape.inputs.len() != c.inputs.len() || shape.outputs.len() != c.outputs.len() {
            return Err(format!("分合流单元 {id} 的端口数量无效"));
        }
        c.board = Board::default();
        if fork || priority.is_some() {
            let P(u, v) = shape.body[1];
            let mut attrs = json!({});
            if let Some(first) = priority.filter(|_| block.details["alternate_inputs"] != true) {
                attrs["input_priority"] = json!(input_side(shape, first as usize));
            }
            if let Some(filter) = block.details["filter"].as_str() {
                attrs["output_priority"] = json!(if P::default().step((shape.d + 1) % 4, 1)
                    == shape.body[1]
                {
                    "left"
                } else {
                    "right"
                });
                attrs["filter"] = json!({"name":filter,"quality":"normal","comparator":"="});
            }
            c.board
                .add("turbo-splitter", P(u.max(0), v.max(0)), shape.d, attrs)?;
        } else {
            c.board.belt(P::default(), shape.d)?;
        }
        if let Some(p) = shape.blocked {
            c.board.reserved.insert(p);
        }
        for (port, &pin) in c
            .inputs
            .iter_mut()
            .zip(&shape.inputs)
            .chain(c.outputs.iter_mut().zip(&shape.outputs))
        {
            port.pin = pin;
            c.board.tag(pin.p, &port.name);
        }
        let (lo, hi) = c.board.bounds();
        c.origin = lo;
        c.size = hi - lo;
        b.append(&c.board, offset)?;
        if let Some(q) = probe.as_mut() {
            for &p in c.board.occ.keys().chain(&c.board.reserved) {
                q.commit(p + offset);
            }
        }
        isolate(&mut guard, c, offset);
        offsets[id] = offset;
        pending[id] = false;
    }
    Ok(())
}

#[test]
fn rotated_mergers_reserve_the_unused_exit_and_keep_provider_order() {
    for merger in mergers(true) {
        let open = merger.outputs[0].next();
        let blocked = merger.blocked.unwrap();
        assert_ne!(open, blocked);
        for (i, pin) in merger.inputs.iter().enumerate() {
            assert!([open, blocked].contains(&pin.next()));
            let right = pin.p.step((merger.d + 1) % 4, 1) == merger.inputs[1 - i].p;
            assert_eq!(input_side(&merger, i), if right { "left" } else { "right" });
        }
    }
}

#[cfg(test)]
#[test]
fn a_boundary_fork_can_follow_a_free_consumer_row() {
    let target=[Pin::new(P(0,10),E),Pin::new(P(10,2),E),Pin::new(P(5,18),E)];
    let mut pins=target;
    let busy=BTreeSet::from([P(3,2),P(4,10)]);
    assert_eq!(approach(&mut pins,&busy,20,0),Some(18));
    assert_eq!(pins[0],Pin::new(P(0,18),E));
    assert_eq!(&pins[1..],&target[1..]);
}
