//! Enumerate machine contacts from a material allocation. Only entities
//! and transfer pivots occupy space. Unserved ingredients remain external
//! ports, so different allocations may expose different netlists.
use super::*;
mod pivots;
use crate::contacts::{joins::{alternatives, hand_links, overlap, Link, Pose},storage::Buffer};
use crate::catalog::Machine;
use crate::contacts::storage::bottleneck;
use std::collections::BTreeMap;

#[derive(Clone)]
struct State {
    poses: Vec<Option<Pose>>,
    hands: Vec<(P, u8, &'static str, usize)>,
    lo: P,
    hi: P,
}

impl State {
    fn score(&self) -> i32 {
        let size = self.hi - self.lo;
        size.area() + size.0 + size.1 + self.hands.len() as i32
    }

    fn place(&self, i: usize, pose: Pose, devices: &[Device]) -> Option<Self> {
        let size = devices[i].size_at(pose.direction);
        for (j, other) in self.poses.iter().enumerate() {
            if let Some(other) = other {
                if overlap(
                    pose.center,
                    size,
                    other.center,
                    devices[j].size_at(other.direction),
                ) {
                    return None;
                }
            }
        }
        let lo = pose.center - P(size.0 / 2, size.1 / 2);
        let hi = lo + size;
        let mut next = self.clone();
        // Pivots can be reassigned as soon as a machine claims a tile.
        next.hands.clear();
        next.lo = P(self.lo.0.min(lo.0), self.lo.1.min(lo.1));
        next.hi = P(self.hi.0.max(hi.0), self.hi.1.max(hi.1));
        next.poses[i] = Some(pose);
        Some(next)
    }
}

#[derive(Clone, Copy)]
enum Device<'a> {
    Craft(&'static Machine),
    Bin(Buffer<'a>),
}

impl Device<'_> {
    fn size_at(self,d:u8)->P {
        match self {
            Self::Craft(db)=>db.size_at(d),
            Self::Bin(_)=>P(1,1)
        }
    }
}

#[derive(Clone, Copy)]
struct Transfer<'a> {
    src:usize,
    dst:usize,
    item:&'a str,
    rate:f64
}

struct Problem<'a> {
    devices: Vec<Device<'a>>,
    edges: Vec<Transfer<'a>>,
    links: Vec<Vec<Link>>,
}

impl<'a> Problem<'a> {
    /// Factor a material's transfers through a shared inventory. A producer
    /// with several consumers makes one deposit per batch. Each distinct
    /// consumer still needs its own withdrawal service.
    fn network(plan:&Plan,work:&'a Allocation,buffered:Option<&'a str>,duty:f64)->Option<Self>{
        let mut devices=work.units.iter()
            .map(|u|Device::Craft(&data().machines[&plan.processes[u.step].machine])).collect::<Vec<_>>();
        let mut edges=vec![];
        let mut incoming=BTreeMap::<usize,f64>::new();
        let mut outgoing=BTreeMap::<usize,f64>::new();
        for &upstream::Edge{src,dst,rate} in &work.edges {
            let item=work.units[src].item.as_str();
            if buffered==Some(item) {
                *incoming.entry(src).or_default()+=rate;
                *outgoing.entry(dst).or_default()+=rate;
            }else{
                edges.push(Transfer{src,dst,item,rate});
            }
        }
        if let Some(item)=buffered {
            if incoming.is_empty() || outgoing.is_empty(){return None}
            let peak=incoming.values().chain(outgoing.values()).copied().fold(0.,f64::max);
            let total=incoming.values().sum::<f64>();
            if !bottleneck(item,duty,peak,total){return None}
            let burst=incoming.keys().map(|&i| {
                let op=&plan.processes[work.units[i].step];
                op.outputs[item].ceil() as usize
            }).sum();
            let bin=Buffer::new(item,&plan.surface,burst)?;
            let id=devices.len();
            devices.push(Device::Bin(bin));
            edges.extend(incoming.into_iter().map(|(src,rate)|Transfer{src,dst:id,item,rate}));
            edges.extend(outgoing.into_iter().map(|(dst,rate)|Transfer{src:id,dst,item,rate}));
        }
        Some(Self{devices,edges,links:vec![]})
    }

    fn new(plan:&Plan,policy:&Policy,work:&'a Allocation,buffered:Option<&'a str>)->Option<Self>{
        let mut problem=Self::network(plan,work,buffered,policy.hand_use)?;
        let mut chutes=BTreeSet::new();
        for e in &problem.edges {
            let receiver=problem.devices[e.dst].size_at(0);
            let options=match problem.devices[e.src] {
                Device::Craft(source)=>{
                    if source.vector_to_place_result.is_some() &&
                        ((work.units[e.src].rate-e.rate).abs()>EPS ||
                            (matches!(problem.devices[e.dst],Device::Bin(_)) &&
                            (!chutes.insert(e.dst) || problem.edges.iter().any(|other|other.dst==e.dst && other.src!=e.src)))) {
                        return None;
                    }
                    alternatives(source,receiver,e.item,e.rate,policy.hand_use)
                }
                Device::Bin(_)=>hand_links(P(1,1),receiver,e.item,e.rate,policy.hand_use)
            };
            if options.is_empty() {return None}
            problem.links.push(options);
        }
        Some(problem)
    }

    fn connect(&self,state:&mut State,phase:usize)->Option<()> {
        let clear=|&p:&P| !state.poses.iter().enumerate().any(|(i,pose)| {
            pose.is_some_and(|q|overlap(q.center,self.devices[i].size_at(q.direction),p,P(1,1)))
        });
        let mut groups=vec![];
        for (edge,e) in self.edges.iter().enumerate() {
            let (Some(a),Some(b))=(state.poses[e.src],state.poses[e.dst]) else {continue};
            let mut choices=vec![];
            let mut automatic=false;
            for link in &self.links[edge] {
                if link.source.translated(b.center)!=a {continue;}
                let Some(name)=link.arm else {automatic=true;break};
                let mut slots=link.pivots.iter().map(|&p|p+b.center).filter(clear).collect::<Vec<_>>();
                if slots.len()<link.count {continue;}
                slots.sort_by_key(|p|(p.square(a.center)+p.square(b.center),*p));
                if phase%2==1 {slots.reverse();}
                choices.push(pivots::Choice{edge,slots,name,d:link.direction,need:link.count});
            }
            if automatic {continue;}
            if choices.is_empty() {return None;}
            choices.sort_by_key(|c|(c.need,Reverse(c.slots.len())));
            groups.push(choices);
        }
        state.hands=pivots::assign(&groups)?;
        Some(())
    }

    fn search(&self, width: usize, phase: usize) -> Vec<State> {
        let mut bound = vec![false; self.devices.len()];
        let empty = State {
            poses: vec![None; bound.len()],
            hands: vec![],
            lo: P::default(),
            hi: P::default(),
        };
        let mut beam = vec![empty.place(0, Pose::default(), &self.devices).unwrap()];
        bound[0] = true;
        for _ in 1..bound.len() {
            // Attach the most constrained remaining machine first. Inverting
            // a contact is legitimate even when the producer is already fixed.
            let mut incident = vec![vec![]; bound.len()];
            for (j, e) in self.edges.iter().enumerate() {
                if bound[e.src] != bound[e.dst] {
                    incident[if bound[e.dst] { e.src } else { e.dst }].push(j);
                }
            }
            let Some((i, edges)) = incident
                .iter_mut()
                .enumerate()
                .filter(|(_, v)| !v.is_empty())
                .min_by_key(|(_, v)| {
                    (
                        Reverse(v.len()),
                        v.iter().map(|&id| self.links[id].len()).min(),
                    )
                })
            else {
                // Each independent component has its own embedding.
                return vec![];
            };
            edges.sort_by_key(|&j| self.links[j].len());
            let lead = edges[0];
            let e = self.edges[lead];
            let mut options = vec![];
            for parent in &beam {
                let mut seen = BTreeSet::new();
                for link in &self.links[lead] {
                    let pose = if e.src == i {
                        link.source.translated(parent.poses[e.dst].unwrap().center)
                    } else {
                        Pose {
                            center: parent.poses[e.src].unwrap().center - link.source.center,
                            ..Pose::default()
                        }
                    };
                    if !seen.insert(pose) {
                        continue;
                    }
                    let Some(mut state) = parent.place(i, pose, &self.devices) else {
                        continue;
                    };
                    if self.connect(&mut state,phase).is_some() {
                        let family = (link.direction, link.source.mirror, link.arm);
                        options.push((state.score(), family, state));
                    }
                }
            }
            if options.is_empty() {
                return vec![];
            }
            options.sort_by_key(|(score, _, _)| *score);
            let mut counts = BTreeMap::<_, usize>::new();
            let mut ranked = options
                .into_iter()
                .map(|(cost, family, state)| {
                    let n = counts.entry(family).or_default();
                    *n += 1;
                    ((*n, cost), state)
                })
                .collect::<Vec<_>>();
            ranked.sort_by_key(|v| v.0);
            beam = ranked.into_iter().take(width).map(|v| v.1).collect();
            bound[i] = true;
        }
        beam
    }
}

fn build(
    plan: &Plan,
    policy: &Policy,
    a: &Allocation,
    state: &State,
    graph: &Problem,
    variant: usize,
) -> Option<Block> {
    let mut block = Block::new("plane", a.units[0].step);
    let mut pose = pose::Pose {
        centers: vec![],
        transfers: vec![],
    };
    for (u, m) in a.units.iter().zip(&state.poses) {
        let m = (*m)?;
        let id = block
            .machine(plan, u.step, m.center, m.direction, u.work)
            .ok()?;
        if m.mirror {
            block.cell.board.entities[id].attrs["mirror"] = json!(true);
        }
        pose.centers.push(m.center);
    }
    for (d,q) in graph.devices.iter().zip(&state.poses) {
        if let Device::Bin(buffer)=d {
            buffer.install(&mut block.cell.board,(*q)?.center).ok()?;
        }
    }
    for &(p, d, name, j) in &state.hands {
        let item = graph.edges[j].item;
        block.cell.board.add(name, p, d, json!({})).ok()?;
        block.cell.board.tag(p, item);
    }
    ports::fluids(&mut block.cell.board, plan, a, &pose, variant)?;
    let runs = ports::place(&mut block, plan, policy, a, &pose, variant)?;
    let (mut block, towers) = route::connect(block, plan, runs, variant, 2. * policy.lane)?;
    let u = &a.units[0];
    block.details = json!({"recipe":plan.processes[u.step].recipe,"item":u.item,"count":a.outputs,
        "rate":block.cell.outputs[0].rate,"towers":towers,"depth":depth(a),"direct":a.edges.len(),
        "shared":shared(a),"pivots":state.hands.len(),"buffers":graph.devices.len()-a.units.len()});
    Some(block)
}

pub(in crate::synthesis) fn catalog(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    item: &str,
    rate: f64,
    depth: usize,
    limit: usize,
) -> Vec<Block> {
    if !(rate > EPS && rate <= data().belt_rate(item) + EPS && policy.direct) {
        return vec![];
    }
    let mut graphs = upstream::candidates(plan, policy, step, item, rate, depth);
    let eager = |a: &Allocation| {
        a.units
            .iter()
            .filter(|u| {
                data().machines[&plan.processes[u.step].machine]
                    .vector_to_place_result
                    .is_some()
            })
            .count()
    };
    graphs.sort_by_key(|a| (Reverse(eager(a)), a.units.len(), Reverse(a.edges.len())));
    let mut topologies=vec![];
    for a in &graphs {
        topologies.push((a,None));
        let materials=a.edges.iter().map(|e|a.units[e.src].item.as_str()).collect::<BTreeSet<_>>();
        for item in materials {
            topologies.push((a,Some(item)));
        }
    }
    let mut streams = vec![];
    let mut budget = limit;
    for (a,bin) in topologies {
        if budget == 0 {break}
        let price=(a.units.len().saturating_sub(1)+usize::from(bin.is_some())).max(1);
        if price>budget {continue}
        if let Some(p)=Problem::new(plan,policy,a,bin) {
            budget-=price;
            let states=p.search(limit.clamp(4,20),policy.variant);
            if !states.is_empty() {streams.push((a,p,states));}
        }
    }
    let mut candidates = vec![];
    let mut seen = BTreeSet::new();
    let mut budget = limit;
    for pass in 0..limit {
        let mut pending = false;
        for (a, graph, states) in &streams {
            let Some(state) = states.get(pass) else {
                continue;
            };
            pending = true;
            let phase = policy.variant.wrapping_add(pass);
            if let Some(block) = build(plan, policy, a, state, graph, phase) {
                let c = &block.cell;
                let mouths = c
                    .inputs
                    .iter()
                    .chain(&c.outputs)
                    .map(|f| (&f.name, f.pin.p - c.origin, f.pin.d))
                    .collect::<Vec<_>>();
                let shape = serde_json::to_string(&(
                    mouths
                        .iter()
                        .map(|(name, p, d)| (name, p.0, p.1, d))
                        .collect::<Vec<_>>(),
                    c.board
                        .entities
                        .iter()
                        .map(|e| (&e.name, &e.recipe, e.pos.0, e.pos.1, e.d, &e.attrs))
                        .collect::<Vec<_>>(),
                ))
                .unwrap();
                if seen.insert(shape) {
                    let internal = c
                        .board
                        .entities
                        .iter()
                        .filter(|e| e.name.ends_with("belt") || e.name.starts_with("pipe"))
                        .count();
                    let key = (
                        Reverse(eager(a)),
                        c.size.area() as usize
                            + internal
                            + 9 * block.details["towers"].as_u64().unwrap_or_default() as usize,
                        c.inputs.len(),
                        c.board.entities.len(),
                    );
                    candidates.push((key, block));
                }
            }
            budget -= 1;
            if budget == 0 {
                break;
            }
        }
        if !pending || budget == 0 {
            break;
        }
    }
    candidates.sort_by_key(|v| v.0);
    candidates.into_iter().map(|v| v.1).collect()
}
