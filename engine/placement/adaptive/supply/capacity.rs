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
)->Option<Bound>{
    let db=data();
    let mut consumers=BTreeMap::new();
    for (index,_) in &ports.feed{
        let key=machines[*index].op;
        let op=&plan.processes[key];
        consumers.insert(key,(op.runs_s*op.inputs[item],0usize));
    }
    let target=if ports.sinks.is_empty(){0.}else{*plan.outputs_s.get(item)?};
    let demand_s=target+consumers.values().map(|v|v.0).sum::<f64>();
    if demand_s<=crate::plan::EPS{return None;}
    let total=demand_s*limit;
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
    for (index,hands) in &ports.drop {
        let unit=&machines[*index];
        let rate=plan.processes[unit.op].outputs[item]*unit.capacity;
        let v=network.node();
        network.connect(source,v,rate.min(total));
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
        let rate=plan.processes[unit.op].inputs[item]*unit.capacity;
        let v=network.node();
        network.connect(v,consumers[&unit.op].1,rate.min(total));
        for &id in hands {
            if let Some((_,from))=nodes[2*id]{network.connect(from,v,total);}
        }
    }
    for &id in &ports.sinks {
        let outlet=network.node();
        needs.push((outlet,target/ports.sinks.len()as f64));
        for lane in 0..2 {
            if let Some((_,from))=nodes[2*id+lane]{network.connect(from,outlet,total);}
        }
    }
    let (fraction,cut)=network.simultaneous(source,&needs,limit);
    let delivered_s=demand_s*fraction.min(1.);
    let mut constrained=vec![];
    if !cut.is_empty(){
        for (from,to,p,lane,rate) in spans{
            if cut[from] && !cut[to] {constrained.push((p.0,p.1,lane,rate));}
        }
    }
    Some(Bound{item:item.to_owned(),demand_s,delivered_s,fraction,constrained})
}
