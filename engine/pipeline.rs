//! Split pressure domains on a routed supply tree. Factorio measures the
//! occupied rectangle, including the distance between underground mouths.
use crate::{
    board::*,
    plan::{Answer, Job, Plan},
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const LIMIT: i32 = 300;
pub(crate) const GAME_LIMIT: i32 = 320;
const _: () = assert!(LIMIT <= GAME_LIMIT);

mod bank;
mod taps;
pub(crate) use taps::dock;
mod release;
pub(crate) use release::{disconnect,parallel};
mod route;
mod shorten;
pub(crate) use shorten::{bypasses,economical,shorten};
#[cfg(test)]
mod tests;

pub(crate) const PUMP_RATE: f64 = 1200.;
const END: &str = "pipe-to-ground";
type Points = BTreeSet<P>;

#[derive(Clone, Copy, Debug)]
struct Bounds {
    lo: P,
    hi: P,
}
impl Bounds {
    fn of(nodes: &Points) -> Self {
        let p = nodes.first().copied().unwrap_or_default();
        nodes.iter().fold(Self { lo: p, hi: p }, |r, &q| r.with(q))
    }
    fn with(self, p: P) -> Self {
        Self {
            lo: P(self.lo.0.min(p.0), self.lo.1.min(p.1)),
            hi: P(self.hi.0.max(p.0), self.hi.1.max(p.1)),
        }
    }
    fn extent(self) -> i32 {
        let delta = self.hi - self.lo;
        1 + delta.0.max(delta.1)
    }
}

pub(crate) fn faces(e: &Entity, d: u8) -> bool {
    matches!(e.name.as_str(), "pipe" | FLUID) || (e.name == END && e.d == d)
}

pub(crate) fn connections(b: &Board) -> Answer<BTreeMap<P, Vec<P>>> {
    Graph::read(b).map(|g| g.edges)
}

struct Graph {
    edges: BTreeMap<P, Vec<P>>,
    bridges: Points,
    ports: Vec<Port>,
    bodies: Vec<(P, Bounds)>,
}

#[derive(Clone)]
pub(crate) struct Port {
    tap: P,
    pub inside: P,
    pub direction: u8,
    pub fluid: String,
}

pub(crate) struct Header {
    pub taps: Vec<P>,
    pub ports: Vec<Port>,
}

fn has_shared_box(e: &Entity) -> bool {
    if e.recipe.is_empty() { return false; }
    let db = crate::catalog::data();
    db.machines.get(&e.name).is_some_and(|m| m.bidirectional_ports.len() >= 2)
        && db.recipes.get(&e.recipe)
            .is_some_and(|r| r.shared_sockets.contains_key(&e.name))
}

fn contacts(b: &Board, c: &crate::geometry::Circuit) -> Points {
    c.mouths.iter().filter_map(|m| {
        b.get(m.tile).filter(|e| faces(e, m.direction ^ 2)).map(|_| m.tile)
    }).collect()
}

impl Graph {
    fn read(b: &Board) -> Answer<Self> {
        let mut edges = BTreeMap::new();
        for e in &b.entities {
            if !matches!(e.name.as_str(), "pipe" | FLUID | END) {
                continue;
            }
            let p = e.pos;
            let mut next = Vec::new();
            for d in [N, E, S, W] {
                let q = p.step(d, 1);
                if faces(e, d) && b.get(q).is_some_and(|z| faces(z, (d + 2) % 4)) {
                    next.push(q);
                }
            }
            edges.insert(p, next);
        }
        let mut paired = Points::new();
        let reach = crate::catalog::data().pipe_reach;
        for t in b.tunnels.iter().filter(|t| t.layer == 3) {
            if !(1..=reach).contains(&t.a.distance(t.b))
                || t.a.step(t.d, t.a.distance(t.b)) != t.b
                || t.inside().any(|q| {
                    b.get(q)
                        .is_some_and(|e| e.name == END && e.d % 2 == t.d % 2)
                })
                || ![(t.a, (t.d + 2) % 4), (t.b, t.d)].iter().all(|&(p, d)| {
                    b.get(p).is_some_and(|e| e.name == END && e.d == d) && paired.insert(p)
                })
            {
                return Err(format!("地下管道配对错误 {:?} {:?}", t.a, t.b));
            }
            edges.get_mut(&t.a).unwrap().push(t.b);
            edges.get_mut(&t.b).unwrap().push(t.a);
        }
        if let Some(e) = b
            .entities
            .iter()
            .find(|e| e.name == END && !paired.contains(&e.pos))
        {
            return Err(format!("地下管道缺少配对 {:?}", e.pos));
        }
        // Bidirectional contacts of one box share a fluid segment. A
        // buried mouth only connects through its exposed surface face.
        let mut bridges = Points::new();
        let mut bodies = Vec::new();
        let mut ports = Vec::new();
        let mut unique = BTreeMap::new();
        let multi = b.entities.iter().filter(|e| has_shared_box(e));
        for circuit in crate::geometry::circuits(multi)? {
            for m in &circuit.mouths {
                *unique.entry(m.tile).or_insert(0) += 1;
            }
            if !circuit.relays() { continue; }
            let mut circuit = circuit;
            circuit.mouths.retain(|m| m.bidirectional);
            let taps = contacts(b, &circuit);
            if let Some(&first) = taps.first() {
                if circuit.machines.len()>1 {
                    let extent=circuit.machines.iter().fold(Bounds{lo:first,hi:first},|bounds,&p|bounds.with(p));
                    bodies.push((first,extent));
                }
                for m in &circuit.mouths {
                    if b.get(m.tile).is_none() && !b.reserved.contains(&m.tile)
                        && !b.heat_clearance.contains(&m.tile)
                        && b.openings.get(&m.tile).is_some_and(|k| k == &circuit.fluid) {
                        ports.push(Port {
                            tap: first,
                            inside: m.inside(),
                            direction: m.direction,
                            fluid: circuit.fluid.clone(),
                        });
                    }
                }
                for &other in taps.iter().skip(1) {
                    bridges.extend([first, other]);
                    if !edges[&first].contains(&other) {
                        edges.get_mut(&first).unwrap().push(other);
                        edges.get_mut(&other).unwrap().push(first);
                    }
                }
            }
        }
        ports.retain(|p| unique[&p.inside.step(p.direction, 1)] == 1);
        Ok(Self { edges, bridges, ports, bodies })
    }

    fn flood(&self, root: P, skip: &[P]) -> Points {
        let mut visited = Points::new();
        let mut stack = vec![root];
        while let Some(p) = stack.pop() {
            if !skip.contains(&p) && visited.insert(p) {
                stack.extend(self.edges[&p].iter().copied());
            }
        }
        visited
    }

    // An end-fed chain can extend beyond its only external pipe.
    fn bounds(&self,nodes:&Points)->Bounds {
        let mut result=Bounds::of(nodes);
        for &(tap,span) in &self.bodies {
            if nodes.contains(&tap) {result=result.with(span.lo).with(span.hi);}
        }
        result
    }

    fn over(&self, limit: i32) -> Vec<Points> {
        let mut visited = Points::new();
        let mut result = Vec::new();
        for &p in self.edges.keys() {
            if visited.contains(&p) {
                continue;
            }
            let group = self.flood(p, &[]);
            visited.extend(&group);
            if self.bounds(&group).extent() > limit {
                result.push(group);
            }
        }
        result
    }
}

/// Ordinary pipes connected by a fixed header are interchangeable taps.
/// An underground mouth exposes one face and cannot serve as a junction.
pub(crate) fn headers(b: &Board) -> Answer<Vec<Header>> {
    let mut groups = vec![];
    if b.tunnels.iter().any(|t| t.layer == 3) || b.entities.iter().any(has_shared_box) {
        let graph = Graph::read(b)?;
        for nodes in graph.over(0) {
            let ports = graph.ports.iter().filter(|p| nodes.contains(&p.tap))
                .cloned().collect::<Vec<_>>();
            if ports.is_empty() && nodes.is_disjoint(&graph.bridges)
                && !nodes.iter().any(|&p| b.get(p).is_some_and(|e| e.name == END)) {
                continue;
            }
            let taps = nodes.into_iter().filter(|&p| b.get(p).is_some_and(|e| e.name != END)).collect::<Vec<_>>();
            if !taps.is_empty() && taps.len() + ports.len() > 1 {
                groups.push(Header { taps, ports });
            }
        }
    }
    Ok(groups)
}

pub(crate) fn check(b: &Board, limit: i32) -> Answer<()> {
    let graph=Graph::read(b)?;
    if let Some(nodes) = graph.over(limit).first() {
        let Bounds { lo, hi } = graph.bounds(nodes);
        return Err(format!("流体管网超出 {limit} 格范围 {lo:?} 至 {hi:?}"));
    }
    Ok(())
}

/// Independent pressure zones can meet along a production seam. Check
/// the joined network, including underground mouths and shared boxes.
pub(crate) fn check_assembly(b:&Board,limit:i32)->Answer<()> {
    let graph=Graph::read(b)?;
    let mut fluids=BTreeMap::new();
    for (name,points) in &b.pipes {
        for &p in points{
            if fluids.insert(p,name).is_some_and(|old|old!=name){return Err(format!("流体管口重叠 {p:?}"))}
        }
    }
    for points in graph.over(0){
        if graph.bounds(&points).extent()>limit{return Err(format!("组合管网超出 {limit} 格范围"))}
        let mut names=points.iter().filter_map(|p|fluids.get(p));
        if let Some(first)=names.next(){
            if let Some(other)=names.find(|&k|k!=first){
                return Err(format!("相邻分区流体混接 {first} / {other}"))
            }
        }
    }
    Ok(())
}

struct Supply {
    name: String,
    feeds: Points,
    protected: Points,
    loads: BTreeMap<P, Vec<(P, f64)>>,
}

impl Supply {
    fn read(b: &Board, plan: &Plan, nodes: &Points) -> Answer<Self> {
        let mut feeds = Points::new();
        let mut fluids = BTreeSet::new();
        for &p in nodes {
            let e = b.get(p).unwrap();
            if e.name == FLUID {
                let settings = &e.attrs["infinity_settings"];
                if settings["mode"] != "at-least" {
                    return Err(format!("排液管网超出 {LIMIT} 格范围"));
                }
                feeds.insert(p);
                fluids.insert(settings["name"].as_str().ok_or("流体入口缺少设置")?);
            }
        }
        if fluids.len() != 1 {
            return Err(format!("超出 {LIMIT} 格的管网缺少单一流体供给"));
        }
        let name = fluids.pop_first().unwrap().to_owned();
        let mut protected = feeds.clone();
        protected.extend(b.openings.keys());
        protected.extend(&b.heat_clearance);
        protected.extend(b.faces.iter().map(|(p, _, _)| *p));
        for w in &b.wires {
            protected.extend([w[0], w[2]].map(|n| b.entities[n - 1].pos));
        }
        let mut loads = BTreeMap::<P, Vec<(P, f64)>>::new();
        for e in &b.entities {
            if e.name == "pump" || e.name.ends_with("-valve") || e.name == "storage-tank" {
                protected.extend(e.contact());
            }
        }
        for c in crate::geometry::circuits(&b.entities)? {
            protected.extend(c.mouths.iter().map(|m| m.tile));
            let Some(&p) = contacts(b, &c).intersection(nodes).next() else { continue };
            if !c.inlet || c.fluid != name {
                return Err(format!("管网 {name} 中存在反向或异种流体接口 {p:?}"));
            }
            // A series of directly touching boxes may have a single external tap.
            for center in c.machines {
                let e = b.get(center).ok_or("管网缺少用液设备")?;
                let op = plan
                    .processes
                    .iter()
                    .find(|op| op.recipe == e.recipe)
                    .ok_or("未识别的用液工序")?;
                let tower_count = crate::towers::coverage_at(b, e.pos, e.size.0);
                let rate =
                    op.capacity(tower_count) * op.inputs.get(&name).ok_or("工序未使用该流体")?;
                loads.entry(p).or_default().push((e.pos, rate));
            }
        }
        Ok(Self {
            name,
            feeds,
            protected,
            loads,
        })
    }

    fn flow(&self, nodes: &Points) -> f64 {
        // Shared fluid boxes can expose several sockets on a single machine.
        let mut machines = Points::new();
        self.loads
            .iter()
            .filter(|(p, _)| nodes.contains(p))
            .flat_map(|(_, v)| v)
            .filter_map(|&(p, q)| machines.insert(p).then_some(q))
            .sum()
    }
}

struct Cut {
    pair: [P; 2],
    d: u8,
    flow: f64,
}

fn cuts(b: &Board, g: &Graph, nodes: &Points, supply: &Supply) -> Vec<Cut> {
    cutsets(b, g, nodes, supply, false)
}

fn cutsets(b: &Board, g: &Graph, nodes: &Points, supply: &Supply, bank: bool) -> Vec<Cut> {
    let mut choices = Vec::new();
    let root = *supply.feeds.first().unwrap();
    for &a in nodes {
        let free = |p: &P| !supply.protected.contains(p) && g.edges[p].len() == 2;
        if !free(&a) {
            continue;
        }
        for &z in &g.edges[&a] {
            if a >= z || !free(&z) {
                continue;
            }
            let e = b.get(a).unwrap();
            let q = b.get(z).unwrap();
            if e.name != q.name
                || (e.name != "pipe"
                    && !(bank && e.name == END && e.pos.step(e.d, -a.distance(z)) == z))
            {
                continue;
            }
            let Some(d) = [N, E, S, W].into_iter().find(|&d| {
                a.step(d, a.distance(z)) == z
                    && (bank
                        || g.edges[&a].contains(&a.step(d, -1))
                            && g.edges[&z].contains(&z.step(d, 1)))
            }) else {
                continue;
            };
            let head = g.flood(root, &[a, z]);
            if g.bounds(&head).extent() > LIMIT || !supply.feeds.is_subset(&head) {
                continue;
            }
            let mut downstream = nodes.difference(&head).copied().collect::<Points>();
            downstream.remove(&a);
            downstream.remove(&z);
            if downstream.is_empty() || g.bounds(&downstream).extent() > LIMIT {
                continue;
            }
            let flow = supply.flow(&downstream);
            if (!bank && flow > PUMP_RATE) || flow <= 0. {
                continue;
            }
            let d = if head.contains(&a.step(d, -1)) {
                d
            } else {
                (d + 2) % 4
            };
            choices.push(Cut {
                pair: [a, z],
                d,
                flow,
            });
        }
    }
    choices.sort_by(|a, b| a.flow.total_cmp(&b.flow));
    choices
}

fn remove(b: &mut Board, pair: [P; 2]) {
    b.remove_unwired(&Points::from(pair));
    for ps in b.pipes.values_mut().chain(b.terminals.values_mut()) {
        ps.retain(|p| !pair.contains(p));
    }
    b.tunnels
        .retain(|t| t.layer != 3 || (!pair.contains(&t.a) && !pair.contains(&t.b)));
}

fn pump(b: &mut Board, at: P, d: u8, name: &str) -> Answer<()> {
    b.add("pump", at, d, json!({}))?;
    b.tag(at, name);
    Ok(())
}

pub(crate) fn stage(b: &mut Board, size: P, plan: &Plan, job: &Job) -> Answer<(P, P)> {
    if size.0.max(size.1) <= LIMIT {
        return Ok((size, P(0, 0)));
    }
    let graph = Graph::read(b)?;
    let over = graph.over(LIMIT);
    if over.is_empty() {
        return Ok((size, P(0, 0)));
    }
    for nodes in over {
        let supply = Supply::read(b, plan, &nodes)?;
        let candidates = cuts(b, &graph, &nodes, &supply);
        let Some(cut) = candidates.first() else {
            bank::install(b, &graph, size, job, &supply, &nodes)?;
            continue;
        };
        remove(b, cut.pair);
        pump(b, cut.pair[1], cut.d, &supply.name)?;
    }
    let (lo, hi) = b.bounds();
    let shift = P(0, (-lo.1).max(0));
    if shift.1 != 0 {
        let mut moved = Board::default();
        moved.append(b, shift)?;
        moved.power_reserve = b.power_reserve.iter().map(|&p| p + shift).collect();
        *b = moved;
    }
    Ok((P(size.0, size.1.max(hi.1) + shift.1), shift))
}
