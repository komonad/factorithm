//! Rewrite a placed transport graph before assigning physical splitter sites.
//! Endpoints are indexed by block and by their side of the block.

use super::{ports::estimate, topology::junction, Answer, Board, Endpoint, Graph, Pin, P};
use crate::board::{Flow, E, N, S};
use crate::catalog::data;
use crate::plan::EPS;
use crate::synthesis::Block;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
pub(super) mod forest;
mod outlets;
mod pairing;
mod residual;
mod pickups;
mod tandem;
pub(super) use tandem::pair_rows;
pub(super) use outlets::separate;
pub(super) use pairing::{bundle, pair_sources};
pub(super) use residual::apply;

fn at(owner: usize, port: usize) -> Endpoint {
    Endpoint { owner, port }
}

fn real(g: &Graph, p: Endpoint, source: bool, offsets: &[P]) -> Pin {
    let f = if source { g.source(p) } else { g.sink(p) };
    f.pin.shift(offsets[p.owner])
}

fn merge(g: &mut Graph, item: &str, inputs: [(&str, f64); 2], details: Value) -> Answer<usize> {
    let mut c = Block::new("join", usize::MAX);
    c.cell.board.belt(P(0, 0), E)?;
    for ((name, rate), d) in inputs.into_iter().zip([S, N]) {
        c.inlet(name, rate, Pin::new(P(0, 0), d), false);
    }
    c.outlet(item, inputs[0].1 + inputs[1].1, Pin::new(P(0, 0), E));
    c.details = details;
    let id = g.blocks.len();
    g.blocks.push(c.finish()?);
    Ok(id)
}

fn split(g: &mut Graph, item: &str, outputs: [(&str, f64); 2], external: bool) -> Answer<usize> {
    let mut c = Block::new("fork", usize::MAX);
    c.cell.board.add("turbo-splitter", P(0, 1), E, json!({}))?;
    c.cell.board.reserved.insert(P(-1, 1));
    c.inlet(
        item,
        outputs[0].1 + outputs[1].1,
        Pin::new(P(0, 0), E),
        external,
    );
    for ((name, q), y) in outputs.into_iter().zip([0, 1]) {
        c.outlet(name, q, Pin::new(P(0, y), E));
    }
    if outputs[0].0 != outputs[1].0 {
        c.details["filter"] = json!(outputs[0].0);
    }
    if external {
        c.details["external"] = json!(item);
    }
    let id = g.blocks.len();
    g.blocks.push(c.finish()?);
    Ok(id)
}

/// A floor may have been computed with one or more abstract external
/// splitter trees. Keep its block indices through mounting, then expose the
/// consumer pins to the same supply planner as an ungrouped graph.
pub(super) fn consumers(g:&mut Graph,offsets:&mut Vec<P>,inlets:&BTreeMap<String,usize>){
    let children=g.edges.iter().copied().collect::<BTreeMap<_,_>>();
    let mut removed=BTreeMap::new();
    let mut inputs=Vec::new();
    for &root in &g.external{
        let item=&g.sink(root).name;
        if !inlets.contains_key(item) || g.blocks[root.owner].kind!="fork" {
            inputs.push(root);
            continue;
        }
        let mut queue=vec![root];
        let mut stations=Vec::new();
        let mut forks=BTreeSet::new();
        let mut valid=true;
        while let Some(z)=queue.pop(){
            let c=&g.blocks[z.owner];
            if c.kind!="fork"{stations.push(z);continue;}
            if c.cell.inputs.len()!=1 || c.cell.outputs.len()!=2 || !forks.insert(z.owner)
                || c.details.get("filter").is_some() || c.details.get("provider").is_some()
                || !c.cell.board.wires.is_empty()
                || c.cell.board.entities.iter().any(|e|["control_behavior","input_priority","output_priority","filter"]
                    .iter().any(|key|e.attrs.get(*key).is_some()))
                || c.cell.outputs.iter().any(|v|&v.name!=item) {valid=false;break;}
            for j in (0..2).rev(){
                if let Some(&into)=children.get(&at(z.owner,j)){queue.push(into);}
                else{valid=false;break;}
            }
        }
        if !valid || stations.len()<2{
            inputs.push(root);
            continue;
        }
        removed.extend(forks.into_iter().map(|i|(i,stations[0])));
        inputs.extend(stations);
    }
    if !removed.is_empty(){
        g.external=inputs;
        g.edges.retain(|(a,_)|!removed.contains_key(&a.owner));
        discard(g,offsets,&removed);
    }
}

fn pickup_tail(c: &Block, input: usize, dual: bool) -> Option<(Pin, f64)> {
    let track = &c.cell.inputs[input];
    let start = track.pin.p;
    if (!dual && c.full.contains(&input))
        || track.name.contains('|')
        || c.cell.inputs.iter().filter(|t| t.pin.p == start).count() != 1
        || c.cell.outputs.iter().any(|t| t.pin.p == start)
    {
        return None;
    }
    trace(c,track,dual,track.pin.d)
}

fn trace(c:&Block,track:&Flow,dual:bool,mut d:u8)->Option<(Pin,f64)>{
    let b=&c.cell.board;
    let mut p=track.pin.p;
    let mut visited = BTreeSet::new();
    let mut touched = false;
    let lanes = if dual { 1. } else { 2. };
    let mut cap = data().belt_rate(&track.name) / lanes;
    let stack = crate::inserters::belt(&track.name).layers(data(),&track.name);
    let mut deliveries=BTreeSet::new();
    let mut pickups=BTreeSet::new();
    for entity in &b.entities {
        if let Some(stroke)=entity.stroke(){
            deliveries.insert(stroke.drop.tile);
            pickups.insert(stroke.pickup.tile);
        }
        if let Some(drop)=entity.ejection(){deliveries.insert(drop.tile);}
    }
    for &[a,_,z,_] in &b.wires{
        for index in [a,z]{deliveries.extend(b.entities[index-1].tiles());}
    }
    while visited.insert(p) {
        let e = b.get(p)?;
        if !(e.name.ends_with("transport-belt") || e.name.ends_with("underground-belt"))
            || (e.d + 2) % 4 == d
            || (!dual && e.d != d)
        {
            return None;
        }
        for side in [(d + 1) % 4, (d + 3) % 4] {
            if let Some(up) = b.get(p.step(side, -1)) {
                if up.d == side
                    && up.attrs["type"] != "input"
                    && (up.name.ends_with("belt")
                        || up.name.ends_with("splitter")
                        || up.name.ends_with("loader"))
                {
                    return None;
                }
            }
        }
        if deliveries.contains(&p) || e.attrs.get("control_behavior").is_some(){return None;}
        let face=crate::board::BeltTier::by_name(&e.name)?;
        let tier=crate::inserters::tiers().physical(face);
        cap=cap.min(data().belts.get(tier.key)?.speed*480.*stack as f64/lanes);
        touched|=pickups.contains(&p);
        if e.attrs["type"] == "input" {
            p = b.tunnels.iter().find(|t| t.a == p && t.d == d)?.b;
            continue;
        }
        if e.attrs["type"] == "output" && e.d != d {
            return None;
        }
        d = e.d;
        let end = p.step(d, 1);
        match b.get(end) {
            None => {
                return (touched && !c.cell.outputs.iter().any(|v| v.pin.p == p))
                    .then_some((Pin::new(p, d), cap))
            }
            Some(other) if other.attrs["type"] == "output" => return None,
            _ => p = end,
        }
    }
    None
}

fn reservations(g: &Graph, offsets: &[P]) -> BTreeMap<P, usize> {
    let mut result = BTreeMap::new();
    for (i, c) in g.blocks.iter().enumerate() {
        if !junction(c.kind) {
            for p in &c.cell.board.reserved {
                *result.entry(*p + offsets[i]).or_default() += 1;
            }
        }
    }
    result
}

#[derive(Clone, Copy)]
struct Tail {
    local: Pin,
    world: Pin,
    capacity: f64,
}
struct Space<'a> {
    board: &'a Board,
    size: P,
    reserved: BTreeMap<P, usize>,
    offsets: &'a [P],
}
impl Space<'_> {
    fn tail(&self, g: &Graph, z: Endpoint, dual: bool) -> Option<Tail> {
        let cell = &g.blocks[z.owner];
        let (local, capacity) = pickup_tail(cell, z.port, dual)?;
        self.available(cell,z.owner,local,capacity)
    }
    fn available(&self,cell:&Block,owner:usize,local:Pin,capacity:f64)->Option<Tail>{
        let world = local.shift(self.offsets[owner]);
        let p = world.next();
        if p.0 <= 0
            || p.0 >= self.size.0 - 1
            || !p.inside(self.size)
            || self.board.occ.contains_key(&p)
        {
            return None;
        }
        if self.board.reserved.contains(&p)
            && (self.reserved.get(&p) != Some(&1)
                || !cell.cell.board.reserved.contains(&local.next()))
        {
            return None;
        }
        Some(Tail {
            local,
            world,
            capacity,
        })
    }
}

fn span(pins: impl IntoIterator<Item = Pin>) -> i32 {
    let mut lo = P(i32::MAX, i32::MAX);
    let mut hi = P(i32::MIN, i32::MIN);
    for pin in pins {
        lo.0 = lo.0.min(pin.p.0);
        lo.1 = lo.1.min(pin.p.1);
        hi.0 = hi.0.max(pin.p.0);
        hi.1 = hi.1.max(pin.p.1);
    }
    hi.0 - lo.0 + hi.1 - lo.1
}

/// Eliminate a splitter if the first pickup line can forward the remainder.
/// The first consumer inherits the splitter's input and its full-width flag.
pub(super) fn cascade(
    g: &mut Graph,
    b: &mut Board,
    size: P,
    offsets: &mut Vec<P>,
    sources: bool,
    spans: &BTreeMap<String, i32>,
) -> Answer<()> {
    let mut targets = vec![Vec::new(); g.blocks.len()];
    let mut parents = vec![None; g.blocks.len()];
    for &(a, z) in &g.edges {
        targets[a.owner].push(z);
        parents[z.owner] = Some(a);
    }
    let mut choices = Vec::new();
    let space = Space {
        board: b,
        size,
        reserved: reservations(g, offsets),
        offsets,
    };
    for (i, fork) in g.blocks.iter().enumerate() {
        if fork.kind != "fork" || targets[i].len() != 2 || fork.cell.inputs.len() != 1 {
            continue;
        }
        let (l, r) = (targets[i][0], targets[i][1]);
        let incoming = &fork.cell.inputs[0];
        if g.sink(l).name != g.sink(r).name
            || g.sink(l).name != incoming.name
            || (g.sink(l).rate + g.sink(r).rate - incoming.rate).abs() > EPS
        {
            continue;
        }
        if [l, r]
            .iter()
            .any(|z| matches!(g.blocks[z.owner].kind, "fork" | "join" | "goal"))
        {
            continue;
        }
        let nested = parents[i].is_some_and(|a| {
            sources
                && g.blocks[a.owner].kind == "fork"
                && spans.contains_key(&incoming.name)
                && incoming.rate * 2. <= data().belt_rate(&incoming.name) + EPS
        });
        if !nested && parents[i].is_some_and(|a| sources || junction(g.blocks[a.owner].kind)) {
            continue;
        }
        for (first, second) in [(l, r), (r, l)] {
            let Some(tail) = space.tail(g, first, sources) else {
                continue;
            };
            if incoming.rate > tail.capacity + EPS {
                continue;
            }
            let u = real(g, first, false, offsets);
            let v = real(g, second, false, offsets);
            let a = parents[i]
                .filter(|_| !nested)
                .map(|p| real(g, p, true, offsets))
                .unwrap_or(Pin::new(P(0, u.p.1), E));
            let dist = f64::from(span([a, u, v]));
            let serial = estimate(a, u) + estimate(tail.world, v);
            let bonus = if sources {
                (8. + dist * 0.12).min(20.)
            } else {
                6.
            };
            let gain = dist + bonus - f64::from(serial);
            if gain > 0. {
                choices.push((gain, i, first, second, tail));
            }
        }
    }
    choices.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut removed = BTreeMap::new();
    let mut escapes = BTreeSet::new();
    let mut additions = Vec::new();
    for (gain, i, first, second, tail) in choices {
        let escape = tail.world.next();
        if removed.contains_key(&i) || !escapes.insert(escape) {
            continue;
        }
        removed.insert(i, first);
        b.reserved.remove(&escape);
        let target = g.sink(second).clone();
        let full = g.blocks[i].full.contains(&0);
        let qty = g.blocks[i].cell.inputs[0].rate;
        let parent = &mut g.blocks[first.owner];
        let inlet = &mut parent.cell.inputs[first.port];
        let used = inlet.rate;
        inlet.rate = qty;
        if full {
            parent.full.insert(first.port);
        } else {
            parent.full.remove(&first.port);
        }
        let port = parent.cell.outputs.len();
        parent.cell.outputs.push(Flow {
            pin: tail.local,
            ..target.clone()
        });
        additions.push((at(first.owner, port), second));
        let taps = parent
            .details
            .as_object_mut()
            .ok_or("生产单元缺少属性")?
            .entry("through")
            .or_insert(json!([]))
            .as_array_mut()
            .ok_or("取料记录应为列表")?;
        taps.push(json!({"item":target.name,"used":used,"forwarded":target.rate,"inlet":[inlet.pin.p.0,inlet.pin.p.1],"outlet":[tail.local.p.0,tail.local.p.1],"estimated_saving":gain}));
    }
    if removed.is_empty() {
        return Ok(());
    }
    g.edges.retain(|(a, _)| !removed.contains_key(&a.owner));
    g.edges.extend(additions);
    discard(g, offsets, &removed);
    Ok(())
}

fn discard(g: &mut Graph, offsets: &mut Vec<P>, removed: &BTreeMap<usize, Endpoint>) {
    let mut map = vec![0; g.blocks.len()];
    let mut next = 0;
    for (i, v) in map.iter_mut().enumerate() {
        *v = next;
        if !removed.contains_key(&i) {
            next += 1;
        }
    }
    let update = |p: &mut Endpoint| {
        if let Some(&replacement) = removed.get(&p.owner) {
            *p = replacement;
        }
        p.owner = map[p.owner];
    };
    for (a, z) in &mut g.edges {
        update(a);
        update(z);
    }
    for p in g.external.iter_mut().chain(&mut g.supply) {
        update(p);
    }
    g.blocks = std::mem::take(&mut g.blocks)
        .into_iter()
        .enumerate()
        .filter_map(|(i, mut c)| {
            if removed.contains_key(&i) {
                return None;
            }
            if let Some(old) = c.details["sink"].as_u64() {
                if let Some(&id) = map.get(old as usize) {
                    c.details["sink"] = json!(id);
                }
            }
            Some(c)
        })
        .collect();
    *offsets = std::mem::take(offsets)
        .into_iter()
        .enumerate()
        .filter_map(|(i, x)| (!removed.contains_key(&i)).then_some(x))
        .collect();
}

fn origins(g: &Graph, offsets: &[P]) -> Vec<Option<(f64, f64)>> {
    let mut from = vec![Vec::new(); g.blocks.len()];
    for &(a, z) in &g.edges {
        from[z.owner].push(a);
    }
    let mut origins = vec![None; g.blocks.len()];
    for _ in 0..g.blocks.len() {
        let mut progress = false;
        for (i, c) in g.blocks.iter().enumerate() {
            if !junction(c.kind) || from[i].is_empty() || origins[i].is_some() {
                continue;
            }
            let mut sum = (0., 0.);
            let mut ready = true;
            for &p in &from[i] {
                if junction(g.blocks[p.owner].kind) {
                    let Some((x, y)) = origins[p.owner] else {
                        ready = false;
                        break;
                    };
                    sum.0 += x;
                    sum.1 += y;
                } else {
                    let pos = real(g, p, true, offsets).p;
                    sum.0 += f64::from(pos.0);
                    sum.1 += f64::from(pos.1);
                }
            }
            if ready {
                let n = from[i].len() as f64;
                origins[i] = Some((sum.0 / n, sum.1 / n));
                progress = true;
            }
        }
        if !progress {
            break;
        }
    }
    origins
}

fn discard_inlet(g: &mut Graph, p: Endpoint) {
    let c = &mut g.blocks[p.owner];
    c.cell.inputs.remove(p.port);
    c.full = c
        .full
        .iter()
        .copied()
        .filter(|i| *i != p.port)
        .map(|i| i - usize::from(i > p.port))
        .collect();
    for z in g.edges.iter_mut().map(|v| &mut v.1).chain(&mut g.external) {
        if z.owner == p.owner && z.port > p.port {
            z.port -= 1;
        }
    }
}

/// Move side-loading upstream when a common trunk shortens both routes.
pub(super) fn combine(g: &mut Graph, offsets: &mut Vec<P>, threshold: f64) -> Answer<()> {
    let mut groups = BTreeMap::<(usize, P), Vec<usize>>::new();
    for (i, &(_, z)) in g.edges.iter().enumerate() {
        let c = &g.blocks[z.owner];
        let t = g.sink(z);
        if c.kind == "row"
            && !c.full.contains(&z.port)
            && t.rate * 2. <= data().belt_rate(&t.name) + EPS
        {
            groups.entry((z.owner, t.pin.p)).or_default().push(i);
        }
    }
    let mut groups = groups
        .into_values()
        .filter(|v| v.len() == 2)
        .collect::<Vec<_>>();
    groups.sort_by_key(|v| v[0]);
    let origin = origins(g, offsets);
    let dist = |a: (f64, f64), z: (f64, f64)| (a.0 - z.0).abs() + (a.1 - z.1).abs();
    for group in groups {
        let (i, j) = (group[0], group[1]);
        let (a, z) = g.edges[i];
        let (b, t) = g.edges[j];
        let pin = g.sink(z).pin;
        if (pin.d + 2) % 4 != g.sink(t).pin.d {
            continue;
        }
        let Some(tile) = g.blocks[z.owner].cell.board.get(pin.p) else {
            continue;
        };
        if !tile.name.ends_with("transport-belt") {
            continue;
        }
        let d = tile.d;
        let start = |p: Endpoint| {
            if junction(g.blocks[p.owner].kind) {
                origin[p.owner]
            } else {
                let pt = real(g, p, true, offsets).p;
                Some((f64::from(pt.0), f64::from(pt.1)))
            }
        };
        let (Some(u), Some(v)) = (start(a), start(b)) else {
            continue;
        };
        let end = real(g, z, false, offsets).p;
        let r = (f64::from(end.0), f64::from(end.1));
        let gain = (dist(u, r) + dist(v, r) - dist(u, v)) / 2.;
        if gain < threshold {
            continue;
        }
        let (x, y) = (g.source(a).clone(), g.source(b).clone());
        let item = format!("{}|{}", x.name, y.name);
        let id = merge(
            g,
            &item,
            [(&x.name, x.rate), (&y.name, y.rate)],
            json!({"lanes":[x.name,y.name],"saving":gain}),
        )?;
        offsets.push(P::default());
        g.edges[i].1 = at(id, 0);
        g.edges[j].1 = at(id, 1);
        let c = &mut g.blocks[z.owner];
        c.full.insert(z.port);
        c.cell.inputs[z.port] = Flow::new(&item, x.rate + y.rate, pin.p, d);
        g.edges.push((at(id, 0), z));
        discard_inlet(g, t);
    }
    Ok(())
}
