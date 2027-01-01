//! Route the fixed recipe demand for one item on its physical lane graph.
//! Each machine can contribute up to its installed rate. Disjoint items do
//! not compete in this relaxation. A saturated cut is a throughput bound.
use super::{data,BeltTier,Board,Machine,Material,Paths,Plan,LOAD};
use crate::solver::throughput::Network;
use std::collections::BTreeMap;

#[derive(serde::Serialize)]
pub(super) struct Bound {
    item:String,
    demand_s:f64,
    delivered_s:f64,
    pub(super) fraction:f64,
    constrained:Vec<(i32,i32,usize,f64)>,
}

pub(super) fn estimate(
    b:&Board,plan:&Plan,paths:&Paths<'_>,item:&str,ports:&Material,machines:&[Machine],limit:f64
)->Option<(Bound, Option<Transfer>)>{
    let db=data();
    let mut consumers=BTreeMap::new();
    for (index,_) in &ports.feed{
        let key=machines[*index].op;
        let (inputs,_,rate)=machines[*index].material(plan);
        consumers.insert(key,(rate*inputs[item],0usize));
    }
    let target=if ports.sinks.is_empty(){0.}else{*plan.outputs_s.get(item)?};
    let demand_s=target+consumers.values().map(|v|v.0).sum::<f64>();
    if demand_s<=crate::plan::EPS{return None;}
    let coupled = !plan.nodes.is_empty();
    let total = if coupled {
        // A single recipe may supply more than its nominal production rate
        // while another supplies less. Avoid restricting that redistribution.
        ports.feed.iter().map(|(i,_)| {
            let m=&machines[*i];
            m.capacity * m.material(plan).0[item]
        }).sum::<f64>() + target * limit
    } else {demand_s * limit}.max(demand_s * limit);
    let heights=paths.layers(item,&ports.raw,ports.drop.iter().flat_map(|(_,ids)|ids.iter().copied()),
        plan.belts.input.layers(db,item));
    let mut network=Network::default();
    let source=network.node();
    let mut needs=vec![];
    let mut nodes=vec![None;2*b.entities.len()];
    let mut spans=vec![];
    for (id,pair) in heights.iter().enumerate(){
        for (lane,&height) in pair.iter().enumerate(){
            if height==0{continue;}
            let e=&b.entities[id];
            let limit=if e.name==LOAD {
                let side=if e.attrs["type"]=="input"{plan.belts.output}else{plan.belts.input};
                side.speed(db)*0.5*usize::from(height).min(side.layers(db,item))as f64
            }else if let Some(tier)=BeltTier::component(&e.name){
                // Both parallel paths of a splitter share a logical lane.
                let width=if tier.splitter==e.name{2.}else{1.};
                db.belts.get(tier.key)?.speed*240.*f64::from(height)*width
            }else{total};
            let a=network.node();
            let z=if limit+crate::plan::EPS<total {
                let z=network.node();
                network.connect(a,z,limit);
                spans.push((a,z,e.pos,lane,limit));
                z
            }else{a};
            nodes[2*id+lane]=Some((a,z));
        }
    }
    paths.connections(item,&heights,|a,b|{
        if let (Some((_,from)),Some((to,_)))=(nodes[a],nodes[b]){
            network.connect(from,to,total);
        }
    });
    for &id in &ports.raw{
        for lane in 0..2{
            if let Some((v,_))=nodes[2*id+lane]{network.connect(source,v,total);}
        }
    }
    let mut available=Vec::new();
    let mut requested=Vec::new();
    for (index,hands) in &ports.drop {
        let unit=&machines[*index];
        let v=network.node();
        available.push((v,*index,unit.material(plan).1[item]));
        for &id in hands {
            if let Some((to,_))=nodes[2*id]{network.connect(v,to,total);}
        }
    }
    for (need,id) in consumers.values_mut(){
        *id=network.node();
        needs.push((*id,*need));
    }
    for (index,hands) in &ports.feed{
        let unit=&machines[*index];
        let v=network.node();
        requested.push((v,Some(*index),unit.material(plan).0[item]));
        for &id in hands {
            if let Some((_,from))=nodes[2*id]{network.connect(from,v,total);}
        }
    }
    for &id in &ports.sinks {
        let outlet=network.node();
        needs.push((outlet,target/ports.sinks.len()as f64));
        requested.push((outlet,None,target/ports.sinks.len()as f64));
        for lane in 0..2 {
            if let Some((_,from))=nodes[2*id+lane]{network.connect(from,outlet,total);}
        }
    }
    let transfer=coupled.then(|| Transfer {
        #[cfg(not(target_arch="wasm32"))]
        item:item.into(),
        network:network.clone(),source,available:available.clone(),requested:requested.clone(),
    });
    for &(v,id,q) in &available {
        network.connect(source,v,(machines[id].capacity*q).min(total));
    }
    for &(v,id,q) in &requested {
        let Some(id)=id else{continue};
        let m=&machines[id];
        network.connect(v,consumers[&m.op].1,(m.capacity*q).min(total));
    }
    let (fraction,cut)=network.simultaneous(source,&needs,limit);
    let delivered_s=demand_s*fraction.min(1.);
    let mut constrained=vec![];
    if !cut.is_empty(){
        for (from,to,p,lane,rate) in spans{
            if cut[from] && !cut[to] {constrained.push((p.0,p.1,lane,rate));}
        }
    }
    Some((Bound{item:item.to_owned(),demand_s,delivered_s,fraction,constrained},transfer))
}

/// Lane capacities are fixed. Source and consumer capacities depend on the
/// *same* machine rates for every material. A violated flow yields one
/// linear inequality, avoiding a simplex variable per physical belt tile.
pub(super) struct Transfer {
    #[cfg(not(target_arch="wasm32"))]
    pub item:String,
    network:Network,
    source:usize,
    available:Vec<(usize,usize,f64)>,
    requested:Vec<(usize,Option<usize>,f64)>,
}

impl Transfer {
    pub fn separate(&self, machines:&[Machine], x:&[f64])->Option<(Vec<f64>,f64)> {
        let mut graph=self.network.clone();
        let sink=graph.node();
        for &(v,i,q) in &self.available {
            graph.connect(self.source,v,q*x[machines[i].column].max(0.));
        }
        let mut total=0.;
        for &(v,i,q) in &self.requested {
            let rate=q*x[i.map_or(0,|j|machines[j].column)].max(0.);
            graph.connect(v,sink,rate);
            total+=rate;
        }
        let (flow,side)=graph.deliver(self.source,sink,total);
        if side.is_empty() || total-flow <= 1e-8 * total.max(1.) {return None}
        // Only demand on the far side of the cut needs to cross it.
        // Subtract the variable source capacities from the measured cut.
        let mut row=vec![0.;x.len()];
        let mut fixed=flow;
        for &(v,i,q) in &self.requested {
            let j=i.map_or(0,|m|machines[m].column);
            if side[v] {fixed-=q*x[j]} else {row[j]+=q}
        }
        for &(v,i,q) in &self.available {
            if !side[v] {
                let j=machines[i].column;
                row[j]-=q;
                fixed-=q*x[j];
            }
        }
        Some((row,fixed.max(0.)))
    }
}
