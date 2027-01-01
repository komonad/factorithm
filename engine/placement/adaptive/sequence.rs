//! A sequence pair encodes one separating axis for every pair of blocks.
//! Equal order means left of, opposite order means above. Both precedence
//! graphs share the first topological order, including after a rotation.
use super::super::{
    jitter::Twister, orientation, ports, topology::Origin, Outline, Settings, Topology,
};
use super::{pose, Answer, Graph, Job};
use crate::board::{Pin, E, P};
use crate::synthesis::Block;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

mod banks;
mod shelves;
pub(in crate::placement) use shelves::{beside, turns};
mod proximity;
pub(crate) use banks::grouped;

const LIMIT: usize = 96;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    forward: Vec<usize>,
    reverse: Vec<usize>,
    // Horizontal and vertical slack fractions in thirds.
    align: Vec<u8>,
}

struct Workspace {
    rank: Vec<usize>,
    pos: Vec<P>,
    size: Vec<P>,
}

#[derive(Clone, Copy)]
struct Space {
    gap: P,
    margin: P,
    minimum: i32,
}

impl Space {
    fn new(t: &Topology, gap: P, border: i32) -> Self {
        let minimum = (t.goals.len() as i32 * 4 + 4)
            .max(t.g.external.len() as i32 + 1)
            .max(5);
        Self {
            gap,
            margin: P((border + 1).max(3), border),
            minimum,
        }
    }
}

impl Order {
    fn valid(&self, n: usize) -> bool {
        let permutation = |ids: &[usize]| {
            let mut seen = vec![false; n];
            ids.len() == n
                && ids
                    .iter()
                    .all(|&i| i < n && !std::mem::replace(&mut seen[i], true))
        };
        self.align.len() == n
            && self.align.iter().all(|&a| a < 16)
            && permutation(&self.forward)
            && permutation(&self.reverse)
    }
}

impl Workspace {
    fn new(size: Vec<P>) -> Self {
        let n = size.len();
        Self {
            rank: vec![0; n],
            pos: vec![P::default(); n],
            size,
        }
    }

    fn place(&mut self, order: &Order, space: Space) -> P {
        for (rank, &i) in order.reverse.iter().enumerate() {
            self.rank[i] = rank;
        }
        let mut span = P(0, (space.minimum - 2 * space.margin.1).max(0));
        for (k, &i) in order.forward.iter().enumerate() {
            let mut low = P::default();
            for &j in &order.forward[..k] {
                if self.rank[j] < self.rank[i] {
                    low.0 = low.0.max(self.pos[j].0 + self.size[j].0 + space.gap.0);
                } else {
                    low.1 = low.1.max(self.pos[j].1 + self.size[j].1 + space.gap.1);
                }
            }
            self.pos[i] = low;
            span.0 = span.0.max(low.0 + self.size[i].0);
            span.1 = span.1.max(low.1 + self.size[i].1);
        }
        // A successor can move inside its slack before its predecessors pick a position.
        for (k, &i) in order.forward.iter().enumerate().rev() {
            let mut high = span - self.size[i];
            for &j in &order.forward[k + 1..] {
                if self.rank[i] < self.rank[j] {
                    high.0 = high.0.min(self.pos[j].0 - self.size[i].0 - space.gap.0);
                } else {
                    high.1 = high.1.min(self.pos[j].1 - self.size[i].1 - space.gap.1);
                }
            }
            let p = &mut self.pos[i];
            let slack = high - *p;
            debug_assert!(slack.0 >= 0 && slack.1 >= 0);
            let a = i32::from(order.align[i]);
            p.0 += slack.0 * (a % 4) / 3;
            p.1 += slack.1 * (a / 4) / 3;
        }
        for p in &mut self.pos {
            *p = *p + space.margin;
        }
        span + space.margin + space.margin
    }
}

fn bbox(b: &Block) -> (P, P) {
    let c = &b.cell;
    let mut lo = c.origin;
    let mut hi = lo + c.size;
    for &p in &c.board.reserved {
        lo = P(lo.0.min(p.0), lo.1.min(p.1));
        hi = P(hi.0.max(p.0 + 1), hi.1.max(p.1 + 1));
    }
    (lo, hi - lo)
}

/// Solid suppliers precede consumers along the direction of transport.
/// The secondary row may overhang when stacking is cheaper than placing
/// the supporting cells beside the main production bank.
pub(in crate::placement) fn stack(g:&Graph,f:&Settings,trial:usize,overhang:bool)->Option<serde_json::Value>{
    let t=Topology::new(g).ok()?;
    let n=t.shelves.len();
    if !(2..=LIMIT).contains(&n) || !t.goals.is_empty(){return None}
    let sizes=t.shelves.iter().map(|&id|bbox(&g.blocks[id]).1).collect::<Vec<_>>();
    let main=(0..n).max_by_key(|&i|sizes[i].area())?;
    let mut row=(0..n).filter(|&i|i!=main).collect::<Vec<_>>();
    let span=row.iter().map(|&i|sizes[i].0).sum::<i32>()+f.gap*(n as i32-2);
    let height=row.iter().map(|&i|sizes[i].1).max()?;
    let anchor=sizes[main];
    let contained=span<=anchor.0 && height<anchor.1 && anchor.0>anchor.1;
    if contained == overhang {return None}
    if overhang {
        let stack=P(span.max(anchor.0),anchor.1+height+f.aisle);
        let widest=row.iter().map(|&i|sizes[i].0).max()?;
        let depth=row.iter().map(|&i|sizes[i].1).sum::<i32>()+f.aisle*(n as i32-2);
        let beside=P(anchor.0+widest+f.gap,depth.max(anchor.1));
        let area=|P(x,y):P|i64::from(x)*i64::from(y);
        if area(stack)>=area(beside) {return None}
    }
    row.sort_by_key(|&i|{
        let cell=&g.blocks[t.shelves[i]].cell;
        (cell.outputs.is_empty(),std::cmp::Reverse(cell.size.0))
    });
    let above=trial%2==1;
    let mut forward=row.clone();
    let mut reverse=row;
    forward.insert(if above{n-1}else{0},main);
    reverse.insert(if above{0}else{n-1},main);
    let align=vec![3-trial%2;n];
    Some(json!({"forward":forward,"reverse":reverse,"align":align}))
}

pub(in crate::placement) fn frame(
    g: &mut Graph,
    f: &Settings,
    value: &serde_json::Value,
) -> Answer<Outline> {
    let t = Topology::new(g)?;
    let seq: Order = serde_json::from_value(value.clone()).map_err(|_| "二维布局的相对顺序无效")?;
    if t.shelves.len() > LIMIT || !seq.valid(t.shelves.len()) {
        return Err("二维布局的单元编号与生产图不相容".into());
    }
    let space = Space::new(&t, P(f.gap, f.aisle), f.border);
    let boxes = t
        .shelves
        .iter()
        .map(|&id| bbox(&g.blocks[id]))
        .collect::<Vec<_>>();
    let mut work = Workspace::new(boxes.iter().map(|&(_, s)| s).collect());
    let size = work.place(&seq, space);
    crate::fabric::check_grid(size)?;
    let mut offsets = vec![P::default(); g.blocks.len()];
    for (i, &id) in t.shelves.iter().enumerate() {
        offsets[id] = work.pos[i] - boxes[i].0;
    }
    let order = t.shelves;
    if f.reverse {
        orientation::choose(g, &order, &mut offsets, size.0)?;
    }
    Ok(Outline {
        size,
        offsets,
        order,
        minimum: space.minimum,
    })
}

#[derive(Clone, Copy)]
struct Port {
    owner: usize,
    poses: [Pin; 4],
}

impl Port {
    fn new(owner: usize, pin: Pin, (lo, mut size): (P, P)) -> Self {
        let mut pin = pin.shift(P(0, 0) - lo);
        let poses = std::array::from_fn(|_| {
            let current = pin;
            pin = pin.rotate_cw().shift(P(size.1, 0));
            size = P(size.1, size.0);
            current
        });
        Self { owner, poses }
    }
    fn at(self, work: &Workspace, angles: &[u8]) -> Pin {
        self.poses[angles[self.owner] as usize].shift(work.pos[self.owner])
    }
}

struct Network {
    boxes: Vec<(P, P)>,
    rotatable: Vec<usize>,
    connections: Vec<(Option<Port>, Option<Port>, f64)>,
    fluids: Vec<(bool, Vec<Port>)>,
    proximity: proximity::Proximity,
}

impl Network {
    fn new(t: &Topology, plan: Option<&crate::plan::Plan>) -> Self {
        let mut index = vec![None; t.g.blocks.len()];
        let mut boxes = Vec::new();
        let mut rotatable = Vec::new();
        let mut pipes = BTreeMap::<&str, Vec<Port>>::new();
        for (i, &id) in t.shelves.iter().enumerate() {
            index[id] = Some(i);
            let block = &t.g.blocks[id];
            let footprint = bbox(block);
            boxes.push(footprint);
            if pose::turnable(block) {
                rotatable.push(i);
            }
            for (name, pts) in &block.cell.board.terminals {
                for &p in pts {
                    pipes
                        .entry(name)
                        .or_default()
                        .push(Port::new(i, Pin::new(p, E), footprint));
                }
            }
        }
        let mut connections = Vec::new();
        for path in &t.paths {
            let start = match path.start {
                Origin::Local(a) => {
                    index[a.owner].map(|i| Port::new(i, t.g.source(a).pin, boxes[i]))
                }
                Origin::External(e) => {
                    // Repeated suppliers are interchangeable and priced by
                    // their closest receiving endpoint in Proximity.
                    if t.g.supply.iter().any(|&a|t.g.source(a).name==t.g.sink(e).name){continue}
                    None
                },
            };
            let z = path.end;
            let end = index[z.owner].map(|i| Port::new(i, t.g.sink(z).pin, boxes[i]));
            connections.push((start, end, path.weight));
        }
        let fluids = pipes
            .into_iter()
            .map(|(name, points)| {
                let external = t
                    .goals
                    .iter()
                    .any(|&id| t.g.blocks[id].cell.board.terminals.contains_key(name));
                (external, points)
            })
            .collect();
        let proximity=plan.map(|p|proximity::Proximity::new(t,p,&boxes)).unwrap_or_default();
        Self {
            boxes,
            rotatable,
            connections,
            fluids,
            proximity,
        }
    }

    fn length(&self, work: &Workspace, angles: &[u8], size: P) -> f64 {
        let mut sum = 0.;
        for &(a, z, w) in &self.connections {
            let pin = |p: Port| p.at(work, angles);
            let distance = match (a.map(pin), z.map(pin)) {
                (Some(s), Some(t)) => ports::estimate(s, t),
                (None, Some(t)) => ports::estimate(Pin::new(P(0, t.p.1), E), t),
                (Some(s), None) => ports::estimate(s, Pin::new(P(size.0 - 1, s.p.1), E)),
                (None, None) => size.0 - 1,
            };
            sum += w * f64::from(distance);
        }
        for (export, net) in &self.fluids {
            let mut lo = size;
            let mut hi = P::default();
            for p in net {
                let q = p.at(work, angles).p;
                lo = P(lo.0.min(q.0), lo.1.min(q.1));
                hi = P(hi.0.max(q.0), hi.1.max(q.1));
            }
            if *export {
                hi.0 = size.0 - 1;
            }
            sum += f64::from(lo.distance(hi));
        }
        sum
    }
}

#[derive(Clone)]
struct State {
    order: Order,
    angles: Vec<u8>,
}

fn index(r: &mut Twister, n: usize) -> usize {
    ((u64::from(r.next()) * n as u64) >> 32) as usize
}

impl State {
    fn mutate(&mut self, r: &mut Twister, net: &Network) {
        let n = self.angles.len();
        let a = index(r, n);
        let b = if n == 1 {
            0
        } else {
            (a + 1 + index(r, n - 1)) % n
        };
        match index(r, 10) {
            0 | 1 => self.order.forward.swap(a, b),
            2 | 3 => self.order.reverse.swap(a, b),
            4 => {
                let (x, y) = (self.order.forward[a], self.order.forward[b]);
                self.order.forward.swap(a, b);
                for j in &mut self.order.reverse {
                    if *j == x {
                        *j = y;
                    } else if *j == y {
                        *j = x;
                    }
                }
            }
            5 | 6 if !net.rotatable.is_empty() => {
                let i = net.rotatable[index(r, net.rotatable.len())];
                self.angles[i] = (self.angles[i] + 1 + index(r, 3) as u8) % 4;
            }
            7 if net.rotatable.len() >= 2 => {
                let phase = 1 + index(r, 3) as u8;
                let i = net.rotatable[index(r, net.rotatable.len())];
                let s = net.boxes[i].1;
                let threshold = s.0.max(s.1) / 2;
                for &j in &net.rotatable {
                    let p = net.boxes[j].1;
                    if p.0.max(p.1) >= threshold {
                        self.angles[j] = (self.angles[j] + phase) % 4;
                    }
                }
            }
            _ => self.order.align[a] = index(r, 16) as u8,
        }
    }

    fn score(
        &self,
        work: &mut Workspace,
        net: &Network,
        space: Space,
        job: &Job,
        wire: f64,
    ) -> f64 {
        for (i, &angle) in self.angles.iter().enumerate() {
            let s = net.boxes[i].1;
            work.size[i] = if angle % 2 == 0 { s } else { P(s.1, s.0) };
        }
        let size = work.place(&self.order, space);
        let dx = size.0 - 2;
        let dy = size.1;
        let area = f64::from(dx) * f64::from(dy);
        let mut overflow = 0.;
        if let Some(limit) = job.max_depth {
            overflow += f64::from((dx - limit).max(0)) * f64::from(dy);
        }
        if let Some(limit) = job.max_interface {
            overflow += f64::from((dy - limit).max(0)) * f64::from(dx);
        }
        if let Some(limit) = job.constraints.get("max_area").and_then(|v| v.as_f64()) {
            overflow += (area - limit).max(0.);
        }
        if let Some(limit) = job
            .constraints
            .get("max_aspect_ratio")
            .and_then(|v| v.as_f64())
        {
            let short = f64::from(dx.min(dy));
            overflow += (area - limit * short * short).max(0.);
        }
        area + 6. * overflow + wire * net.length(work, &self.angles, size)
            + net.proximity.score(work,&self.angles)
    }
}

/// Store only the relative order and poses. Replay derives the coordinates
/// from the same local footprints and checks the permutation before indexing.
pub(super) fn optimize(
    job: &mut Job,
    g: &Graph,
    trial: usize,
    rotations: &[(usize, u8)],
    coupled: Option<&crate::plan::Plan>,
) -> Answer<Option<P>> {
    let t = Topology::new(g)?;
    let n = t.shelves.len();
    if !(1..=LIMIT).contains(&n) {
        return Ok(None);
    }
    let seed = job.floor["seed"].as_u64().unwrap() as u32;
    let mut rng = Twister::new(seed);
    let mut angles = vec![0; n];
    for &(id, turns) in rotations {
        if let Some(i) = t.shelves.iter().position(|&j| j == id) {
            angles[i] = turns;
        }
    }
    let towers = job.beacons;
    let mut border = if towers { 3 } else { (trial % 3) as i32 };
    let mut gap = if towers { 3 } else { 1 };
    if let (None, Some(limit)) = (job.max_depth, job.max_interface) {
        let tallest = t
            .shelves
            .iter()
            .map(|&id| bbox(&g.blocks[id]).1 .1)
            .max()
            .unwrap_or(0);
        if limit < 2 * tallest + gap {
            border = border.min(((limit - tallest) / 2).max(0));
            gap += (trial / 2 % 4) as i32;
        }
    }
    let aisle=if coupled.is_some(){
        border=job.floor["border"].as_i64().unwrap() as i32;
        gap=job.floor["gap"].as_i64().unwrap() as i32;
        job.floor["aisle"].as_i64().unwrap() as i32
    }else{gap+((trial/2)%2)as i32};
    let space = Space::new(&t, P(gap, aisle), border);
    let net = Network::new(&t,coupled);
    let mut work = Workspace::new(net.boxes.iter().map(|&(_, s)| s).collect());
    let mut forward = (0..n).collect::<Vec<_>>();
    let mut reverse = forward.clone();
    for k in 1..n {
        forward.swap(k, index(&mut rng, k + 1));
        reverse.swap(k, index(&mut rng, k + 1));
    }
    let mut state = State {
        order: Order {
            forward,
            reverse,
            align: vec![5; n],
        },
        angles,
    };
    let wire = if job.route_targets().contains(&true) {
        3.5
    } else {
        1.5
    };
    let mut score = state.score(&mut work, &net, space, job, wire);
    let mut best = state.clone();
    let mut cost = score;
    let mut next = state.clone();
    let area = work
        .size
        .iter()
        .map(|s| f64::from(s.0) * f64::from(s.1))
        .sum::<f64>();
    let steps = if n == 1 {
        64
    } else {
        (n * 700).clamp(4000, 18000)
    };
    for k in 0..steps {
        next.clone_from(&state);
        next.mutate(&mut rng, &net);
        let val = next.score(&mut work, &net, space, job, wire);
        let remaining = (steps - k) as f64 / steps as f64;
        let temp = area / (n as f64) * remaining * remaining + 0.1;
        if val <= score || rng.draw() < ((score - val) / temp).exp() {
            std::mem::swap(&mut state, &mut next);
            score = val;
            if val < cost {
                cost = val;
                best.clone_from(&state);
            }
        }
    }
    for (i,&angle) in best.angles.iter().enumerate(){
        let size=net.boxes[i].1;
        work.size[i]=if angle%2==0 {size}else{P(size.1,size.0)};
    }
    let extent=work.place(&best.order,space)-P(2,0);
    let turns = t
        .shelves
        .iter()
        .copied()
        .zip(best.angles)
        .filter(|&(_, q)| q != 0)
        .collect::<Vec<_>>();
    job.floor.insert("rotations".into(), json!(turns));
    job.floor.insert("sequence".into(), json!(best.order));
    job.floor.insert("gap".into(), json!(space.gap.0));
    job.floor.insert("aisle".into(), json!(space.gap.1));
    job.floor.insert("border".into(), json!(border));
    job.floor.insert("crop".into(), json!([0, 0, 0, 0]));
    job.floor.insert("trim".into(), json!(0));
    Ok(Some(extent))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_slack_keeps_every_separator() {
        let mut rng = Twister::new(19);
        for n in 2..=20 {
            let space = Space {
                gap: P(2, 4),
                margin: P(4, 3),
                minimum: 22,
            };
            let mut order = Order {
                forward: (0..n).collect(),
                reverse: (0..n).collect(),
                align: vec![0; n],
            };
            let mut work = Workspace::new(
                (0..n)
                    .map(|i| P((i % 3 + 1) as i32, (i % 8 + 4) as i32))
                    .collect(),
            );
            for _ in 0..100 {
                order.forward.swap(index(&mut rng, n), index(&mut rng, n));
                order.reverse.swap(index(&mut rng, n), index(&mut rng, n));
                order.align[index(&mut rng, n)] = index(&mut rng, 16) as u8;
                let size = work.place(&order, space);
                for i in 0..n {
                    let a = work.pos[i];
                    let z = a + work.size[i];
                    assert!(a.0 >= 4 && a.1 >= 3 && z.0 <= size.0 - 4 && z.1 <= size.1 - 3);
                    for j in 0..i {
                        let b = work.pos[j];
                        let q = b + work.size[j];
                        assert!(
                            z.0 + 2 <= b.0 || q.0 + 2 <= a.0 || z.1 + 4 <= b.1 || q.1 + 4 <= a.1
                        );
                    }
                }
            }
        }
    }
}
