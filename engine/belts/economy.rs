//! Select a surface speed from the machine contacts reachable along
//! each branch. A splitter carries every compatible downstream demand.
use super::*;
use crate::board::{Entity, P};
use std::collections::{BTreeMap, BTreeSet};

fn conveyor(e: &Entity) -> bool {
    e.name == LOAD || BeltTier::component(&e.name).is_some()
}

pub(crate) fn tracks(b: &Board) -> (Vec<Vec<usize>>, Vec<Vec<usize>>) {
    let mut out = vec![Vec::new(); b.entities.len()];
    let mut incoming = out.clone();
    let pairs = b
        .tunnels
        .iter()
        .filter(|t| t.layer != 3)
        .map(|t| (t.a, t.b))
        .collect::<BTreeMap<_, _>>();
    for (i, e) in b.entities.iter().enumerate() {
        if !conveyor(e) {
            continue;
        }
        for p in e.tiles() {
            let j = if let Some(peer) = pairs.get(&p) {
                let Some(&j) = b.occ.get(peer) else {continue};
                j
            } else {
                if !e.emits_belt() {continue}
                let Some(&j) = b.occ.get(&p.step(e.d, 1)) else {continue};
                let target = &b.entities[j];
                use crate::contacts::Lane;
                if [Lane::Left,Lane::Right].iter().all(|&lane| b.entrance(target,e.d,lane).is_none()) {
                    continue;
                }
                j
            };
            if !out[i].contains(&j) {
                out[i].push(j);
                incoming[j].push(i);
            }
        }
    }
    (out, incoming)
}

// Each machine contributes once along a path, including across split
// and rejoin points. Both directions use full-speed work per machine.
fn bounds(b: &Board, plan: &Plan, graph: &[Vec<usize>], upstream: bool, streams: &[[Vec<&str>;2]]) -> Vec<f64> {
    let mut starts = BTreeMap::<usize, Vec<usize>>::new();
    let mut total = vec![0.; b.entities.len()];
    let mut lanes = vec![[0.0_f64; 2]; b.entities.len()];
    for arm in &b.entities {
        if !arm.name.ends_with("inserter") {
            continue;
        }
        let Some(stroke)=arm.stroke() else {continue};
        let (source,destination)=if upstream {(stroke.pickup.tile,stroke.drop.tile)}
            else {(stroke.drop.tile,stroke.pickup.tile)};
        if let (Some(&i), Some(&j)) = (b.occ.get(&source), b.occ.get(&destination)) {
            if conveyor(&b.entities[i]) {
                starts.entry(j).or_default().push(i);
            }
        }
    }
    for (i, e) in b.entities.iter().enumerate() {
        if !upstream {
            if let Some(target)=e.ejection().and_then(|p|b.occ.get(&p.tile)).filter(|&&t|conveyor(&b.entities[t])) {
                starts.entry(i).or_default().push(*target);
            }
        }
        if e.name == LOAD && (e.attrs["type"] == "input") == upstream {
            starts.insert(i, vec![i]);
        }
    }
    let mut seen = vec![usize::MAX; total.len()];
    for (i, mut queue) in starts {
        let machine = &b.entities[i];
        let mut rates = vec![];
        if let Some(op) = plan.processes.iter().find(|o| o.recipe == machine.recipe) {
            let loads = if upstream { &op.inputs } else { &op.outputs };
            let towers=if op.beacons {crate::towers::coverage_on(b,machine.pos,machine.size)} else {0};
            for (name, &amount) in loads {
                if !crate::catalog::data().is_fluid(name) {
                    rates.push((name.as_str(), amount * op.capacity(towers)));
                }
            }
        } else if let Some(node)=machine.attrs["tags"]["factorithm_node"].as_str()
            .and_then(|id|plan.nodes.iter().find(|n|n.id==id)) {
            let loads=if upstream{&node.inputs_s}else{&node.outputs_s};
            for (k,&rate) in loads{
                if !crate::catalog::data().is_fluid(k) && !crate::plan::nodes::utility(k) {
                    rates.push((k.as_str(),rate*node.capacity_s/node.rate_s));
                }
            }
        } else if machine.name == LOAD && upstream {
            if let Some((_, k, _)) = b.ports.iter().find(|p| p.0 == machine.pos) {
                if let Some(&q) = plan.outputs_s.get(k) {
                    rates.push((k.as_str(), q * 1.15));
                }
            }
        }
        while let Some(j) = queue.pop() {
            if seen[j] == i {
                continue;
            }
            seen[j] = i;
            let names = &b.entities[j].cargo;
            let q: f64 = rates
                .iter()
                .filter(|(item, _)| {
                    names.is_empty() || names.iter().any(|s| s.split('|').any(|part| part == *item))
                })
                .map(|t| t.1)
                .sum();
            let rate=if rates.is_empty() { f64::INFINITY } else { q };
            total[j]+=rate;
            if let Some((left,right))=dedicated(&streams[j]) {
                for (k,item) in [left,right].into_iter().enumerate() {
                    if rates.is_empty() {
                        lanes[j][k]=f64::INFINITY;
                    } else {
                        lanes[j][k]+=rates.iter().filter(|(v,_)|*v==item).map(|(_,v)|v).sum::<f64>();
                    }
                }
            }
            queue.extend(&graph[j]);
        }
    }
    for (i,&[left,right]) in lanes.iter().enumerate(){
        if left>0. && right>0. {
            let (a,z)=dedicated(&streams[i]).unwrap();
            // Direct insertion can overprovision individual producers.
            // The total scheduled draw bounds every acyclic raw feed.
            let load=|item:&str,rate:f64| {
                if upstream && !plan.processes.iter().any(|p|p.outputs.contains_key(item)) {
                    plan.inputs_s.get(item).map_or(rate,|&q|q.min(rate))
                }else{rate}
            };
            total[i]=load(a,left).max(load(z,right));
        }
    }
    total
}

// Distinct physical sources and filters identify a dedicated lane. A single
// product appearing on both sides gives no guarantee of a balanced split.
fn dedicated<'a>(s:&[Vec<&'a str>;2])->Option<(&'a str,&'a str)> {
    match (s[0].as_slice(),s[1].as_slice()) {
        ([a],[b]) if a!=b=>Some((*a,*b)),
        _=>None,
    }
}

// Slow segments can queue both lanes behind intermittent pickups. A full
// incoming lane cannot recover the lost slots upstream of the last tap.
fn keep_mixed_runs(
    b: &Board,
    out: &[Vec<usize>],
    back: &[Vec<usize>],
    demand: &[f64],
    lane: f64,
    change: &mut [bool],
) {
    let mut protected = BTreeSet::new();
    for (i, e) in b.entities.iter().take(demand.len()).enumerate() {
        if demand[i] + EPS < lane
            || change[i]
            || !conveyor(e)
            || (e.cargo.len() < 2 && !e.cargo.iter().any(|s| s.contains('|')))
        {
            continue;
        }
        let mut prev = i;
        while let [j] = out[prev][..] {
            let next = &b.entities[j];
            if back[j].len() != 1
                || next.cargo != e.cargo
                || next.name.ends_with("splitter")
                || !protected.insert(j)
            {
                break;
            }
            change[j] = false;
            prev = j;
        }
    }
}

pub(super) fn size(b: &mut Board, plan: &Plan) {
    let _=select(b,plan,false);
}

pub(crate) fn shorten_spans(b:&Board,plan:&Plan)->Option<Board> {
    let db=crate::catalog::data();
    if !supported(plan) || db.heating.contains(&plan.surface)
        || db.lightning.contains_key(&plan.surface) || b.tunnels.is_empty(){
        return None;
    }
    let mut draft=b.clone();
    if select(&mut draft,plan,true) && draft.check_belt_spans().is_ok(){
        return Some(draft);
    }
    None
}

fn supported(plan: &Plan) -> bool {
    let db = crate::catalog::data();
    let heating_fuel = db.heating.contains(&plan.surface)
        && plan.recycle_s.keys().all(|k| db.thermal.fuels.contains_key(k));
    plan.belts.allowed.secondary().is_some()
        && !plan.belts.input.stacked
        && !plan.belts.output.stacked
        && (plan.recycle_s.is_empty() || heating_fuel)
        && plan.fluid_void_s.is_empty()
}


pub(super) fn monitored(b:&Board,out:&[Vec<usize>],back:&[Vec<usize>])->BTreeSet<P>{
    let mut locked=BTreeSet::new();
    let mut visited=BTreeSet::new();
    let mut pending=Vec::new();
    for &[a, _, z, _] in &b.wires {
        pending.extend([a-1,z-1]);
    }
    pending.extend(b.entities.iter().enumerate().filter_map(|(i,e)|
        e.attrs.get("control_behavior").is_some().then_some(i)));
    // Circuit readers may sample a whole belt. Changing a tile upstream
    // of the sensor also changes its slot count and propagation delay.
    while let Some(i)=pending.pop(){
        if !visited.insert(i){continue;}
        let e=&b.entities[i];
        locked.extend(e.tiles());
        if conveyor(e){
            pending.extend(&out[i]);
            pending.extend(&back[i]);
        }
    }
    locked
}

/// A non-merging path from one input cannot carry more than that
/// input. A splitter can divide each lane but cannot increase its rate.
/// Stop at an independent supply, including direct machine discharges.
fn inlet_paths(b:&Board,out:&[Vec<usize>],back:&[Vec<usize>])->Vec<bool>{
    let mut fed=vec![false;out.len()];
    let mut added=BTreeSet::new();
    for e in &b.entities {
        if let Some(point)=e.stroke().map(|s|s.drop).or_else(||e.ejection()) {
            if let Some(&id)=b.occ.get(&point.tile){added.insert(id);}
        }
    }
    let mut stack=b.ports.iter().filter_map(|&(p,_,output)| {
        (!output && b.get(p).is_some_and(|e|e.name==LOAD)).then(||b.occ[&p])
    }).collect::<Vec<_>>();
    while let Some(i)=stack.pop(){
        for &j in &out[i] {
            if !fed[j] && back[j].len()==1 && !added.contains(&j){
                fed[j]=true;
                stack.push(j);
            }
        }
    }
    fed
}

impl<'a> Loads<'a> {
    fn read(b:&Board,plan:&'a Plan)->Self{
    let (out, back) = tracks(b);
    let streams=crate::contacts::paths::Paths::new(b).streams();
    let incoming = bounds(b, plan, &out, false, &streams);
    let demand = bounds(b, plan, &back, true, &streams);
    let mut fixed = monitored(b, &out, &back);
    // A heat network can consume its own surplus. Protect its complete fuel
    // line, including the segment between the last burner and the recycler.
    if !plan.recycle_s.is_empty() {
        for (i, e) in b.entities.iter().enumerate().filter(|(_, e)| conveyor(e)) {
            if e.cargo.iter().any(|k| plan.recycle_s.contains_key(k))
                || streams[i].iter().flatten().any(|&k| plan.recycle_s.contains_key(k))
            {
                fixed.extend(e.tiles());
            }
        }
    }
    let mut boundary=BTreeSet::new();
    for (p, _, output) in &b.ports {
        if let Some(e) = b.get(*p).filter(|e| e.name == LOAD) {
            boundary.insert(p.step(e.d, if *output { -1 } else { 1 }));
        }
    }
    let raw=|name:&str|plan.inputs_s.contains_key(name) &&
        !plan.processes.iter().any(|op|op.outputs.contains_key(name));
    let dedicated_inputs=streams.iter().map(|lanes|dedicated(lanes)
        .is_some_and(|(a,z)|raw(a)&&raw(z))).collect();
    let branches=inlet_paths(b,&out,&back);
    Self {plan,out,back,incoming,demand,fixed,boundary,dedicated_inputs,branches}
    }
}

/// Index by the preview link so both mouths refer to the same decision.
/// The rate is the model's per-lane bound at the current contacts.
pub(crate) fn grades(b:&Board, plan:&Plan)->Option<Value> {
    if !supported(plan) || !b.tunnels.iter().any(|t|t.layer!=3){return None;}
    let load=Loads::read(b,plan);
    let tiers=plan.belts.allowed.iter().collect::<Vec<_>>();
    let mut reasons=Vec::new();
    for pair in tiers.windows(2){
        let fast=pair[0];
        let slow=pair[1];
        let changes=load.changes(b,slow);
        let axis=b.tunnels.iter().filter(|t|t.layer==slow.layer)
            .flat_map(|t|(0..=t.a.distance(t.b)).map(move|n|(t.a.step(t.d,n),t.d%2))).collect::<BTreeSet<_>>();
        let budget=crate::catalog::data().belts[slow.key].speed*240.*0.95;
        for (i,t) in b.tunnels.iter().enumerate().filter(|(_,t)|t.layer==fast.layer){
            let ends=[t.a,t.b];
            let rate=ends.map(|p|load.rate(b.occ[&p])).into_iter().fold(0.,f64::max);
            let span=t.a.distance(t.b);
            let mut why=Vec::new();
            if span>slow.reach(){why.push("reach");}
            if ends.iter().any(|p|load.boundary.contains(p)){why.push("port");}
            if ends.iter().any(|p|load.fixed.contains(p)){why.push("circuit");}
            if (0..=span).any(|n|axis.contains(&(t.a.step(t.d,n),t.d%2))){why.push("pair");}
            if ends.iter().any(|p|!changes[b.occ[p]]){
                why.push(if !rate.is_finite() || rate<=0. {"unknown"}else if rate>budget+EPS{"flow"}else{"mixed"});
            }
            if why.is_empty(){why.push("open");}
            let rounded=rate.is_finite().then(||(rate*1000.).round()/1000.);
            reasons.push(json!([i,slow.key,why,rounded]));
        }
    }
    Some(Value::Array(reasons))
}

fn select(b:&mut Board, plan:&Plan, shrink:bool)->bool {
    if !supported(plan) {return false;}
    let rates=Loads::read(b,plan);
    let mut changed=false;
    let mut tiers=plan.belts.allowed.iter().skip(1).collect::<Vec<_>>();
    if shrink {tiers.reverse();}
    for tier in tiers {
        if shrink {
            let mask=rates.changes(b,tier);
            changed|=bores::resize(b,tier, &mask, &rates.fixed,&rates.boundary);
        } else {
            rates.select(b,tier);
        }
    }
    changed
}

mod bores;

struct Loads<'a> {
    plan: &'a Plan,
    out: Vec<Vec<usize>>,
    back: Vec<Vec<usize>>,
    incoming: Vec<f64>,
    demand: Vec<f64>,
    dedicated_inputs: Vec<bool>,
    branches: Vec<bool>,
    fixed: BTreeSet<P>,
    boundary: BTreeSet<P>,
}

impl Loads<'_> {
  fn rate(&self,i:usize)->f64{
    let (a,z)=(self.incoming[i],self.demand[i]);
    if a>0. && z>0. {a.min(z)}else{a.max(z)}
  }

  fn changes(&self,b:&Board,slow:BeltTier)->Vec<bool>{
    let (out,back,demand) = (&self.out,&self.back,&self.demand);
    let db=crate::catalog::data();
    let lane = db.belts[slow.key].speed * 240.;
    let faster = |grade:BeltTier| db.belts[grade.key].speed > db.belts[slow.key].speed;
    let mut change = (0..self.incoming.len())
        .map(|i| {
            let rate = self.rate(i);
            rate > 0. && rate <= lane * 0.95 + EPS
        })
        .collect::<Vec<_>>();
    if !faster(self.plan.belts.input.belt()) {
        for (i,change) in change.iter_mut().enumerate(){
            // Pure external lanes can arrive fully compressed. A crafted
            // output still needs space to absorb gaps between hand swings.
            let rate=self.rate(i);
            if self.branches[i] || self.dedicated_inputs[i] && rate>0. && rate<=lane+EPS {
                *change=true;
            }
        }
    }
    // A slower prefix is only safe when every loaded lane upstream can
    // drain at this grade. Keep continuous mixed runs at their feed speed.
    let peak = db.belts[self.plan.belts.input.tier].speed * 240.;
    keep_mixed_runs(b, out, back, demand, peak, &mut change);
    change
  }
  fn select(&self, b:&mut Board, slow:BeltTier){
    let change=self.changes(b, slow);
    let db=crate::catalog::data();
    let faster = |grade:BeltTier| db.belts[grade.key].speed > db.belts[slow.key].speed;
    for (i, e) in b.entities.iter_mut().enumerate() {
        if !change[i] || self.fixed.contains(&e.pos) || self.boundary.contains(&e.pos) || e.attrs.get("control_behavior").is_some() {
            continue;
        }
        let Some(fast) = BeltTier::component(&e.name).filter(|&v| faster(v)) else {continue;};
        if e.name == fast.ground {
            e.name = slow.ground.into();
        }
        if e.name == fast.splitter {
            e.name = slow.splitter.into();
        }
    }
    // Parallel underground mouths of equal grade block pairing, even
    // when their travel directions are opposite.
    let mut occupied = BTreeSet::<(P, u8)>::new();
    for t in b.tunnels.iter().filter(|t| t.layer == slow.layer) {
        let axis = t.d % 2;
        occupied.extend((0..=t.a.distance(t.b)).map(|n| (t.a.step(t.d, n), axis)));
    }
    for t in &mut b.tunnels {
        if !BeltTier::by_layer(t.layer).is_some_and(faster)
            || t.a.distance(t.b) > slow.reach()
            || self.fixed.contains(&t.a) || self.fixed.contains(&t.b)
            || self.boundary.contains(&t.a) || self.boundary.contains(&t.b) {
            continue;
        }
        let ids = [b.occ[&t.a], b.occ[&t.b]];
        if !ids
            .iter()
            .all(|&i| change[i] && b.entities[i].attrs.get("control_behavior").is_none())
        {
            continue;
        }
        let slots = (0..=t.a.distance(t.b)).map(|n| (t.a.step(t.d, n), t.d % 2));
        if slots.clone().any(|k| occupied.contains(&k)) {
            continue;
        }
        occupied.extend(slots);
        t.layer = slow.layer;
        for i in ids {
            b.entities[i].name = slow.underground.into();
        }
    }
  }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::E;

    #[test]
    fn full_mixed_feed_holds_its_speed_until_the_lane_assignment_changes() -> Answer<()> {
        let mut b = Board::default();
        for x in 0..5 {
            let p = P(x, 0);
            b.belt(p, E)?;
            b.tag(p, "iron-plate");
            if x < 4 {
                b.tag(p, "copper-plate");
            }
        }
        let (out, back) = tracks(&b);
        let size = |head| {
            let mut change = vec![false, false, true, true, true];
            keep_mixed_runs(&b, &out, &back, &[head, 8., 6., 2., 1.], 15., &mut change);
            change
        };
        assert_eq!(size(15.), [false, false, false, false, true]);
        assert_eq!(size(14.), [false, false, true, true, true]);
        Ok(())
    }
}
