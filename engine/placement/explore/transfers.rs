//! Compare material substitutions at a fixed search seed. Any previously
//! solved equipment floor remains an independent candidate.
use super::*;
use crate::synthesis;
use std::cmp::Reverse;

fn prepare(cfg:&mut Job) {
    // Block indices and the crop depend on the old graph.
    for field in ["assignment","rotations","repair","compaction","crop","resolved",
        "route_pressure","perimeter_taps","headers","parallel_rows"] {
        cfg.floor.remove(field);
    }
    cfg.design.remove("machine_counts");
    cfg.service_allocation=None;
}

pub(crate) fn alternatives(job:&Job,plan:&Plan,round:usize)->Answer<(Vec<Job>,Value)>{
    let mut cfg=job.clone();
    prepare(&mut cfg);
    let trial=cfg.floor.get("variant").and_then(Value::as_u64).unwrap_or(0) as usize;
    let demand=crate::search::design_plan(&cfg,plan);
    let base=synthesis::lower(&cfg,&demand,trial)?;
    let initial=synthesis::Estimate::from_graph(&base);
    let mut offers=synthesis::bank_sets(&cfg,&demand,trial)?;
    let count=offers.len();
    let edge=|v:synthesis::Estimate| {
        let primary=match round%3 {
            0=>v.work,
            1=>v.contacts,
            _=>v.connections
        };
        (primary,v.work,v.area,Reverse(v.intermediates))
    };
    offers.sort_by_key(|p|edge(p.estimate));
    let mut order=Vec::new();
    let mut classes=std::collections::BTreeSet::new();
    // Scan several independent cuts of the graph before trying additional
    // geometric realizations of a single process.
    for (id,variant) in offers.iter().enumerate(){
        let items=variant.edits.iter().filter(|c|c[1]=="banks")
            .map(|c|c[0].as_str().unwrap_or_default()).collect::<Vec<_>>();
        order.push((!classes.insert(items),id));
    }
    order.sort();
    let mut trials=Vec::new();
    let mut candidates=vec![];
    for (_,i) in order.into_iter().take(12) {
        let offer=&offers[i];
        let mut candidate=cfg.clone();
        candidate.design.insert("choices".into(),json!(offer.edits));
        let mut row=json!({"estimate":offer.estimate,"choices":offer.edits,"sources":offer.sources});
        let check=||->Answer<()> {
            let mut g=sample::graph(&candidate,&demand,trial)?;
            let p=layout(&candidate,&demand,&mut g,trial)?;
            if !screen::feasible(job,&p){return Err("占地或设备数量超限".into())}
            let (_,headroom)=screen::headroom(&candidate,&demand,&g,&p);
            row["headroom"]=json!(headroom);
            if headroom+EPS<1.{return Err("排布后插件塔覆盖不足".into())}
            if p.links.iter().any(|l|l.from.next()!=l.to.p &&
                (p.b.get(l.from.next()).is_some() || p.b.get(l.to.before()).is_some())){
                return Err("连接端点被占用".into());
            }
            let size=p.size.area();
            let length=p.links.iter().map(|l|(l.from.p.distance(l.to.p)-1).max(0)).sum::<i32>();
            row["projected_area"]=json!(size);
            row["wire"]=json!(length);
            candidates.push(((edge(offer.estimate),size,length),candidate));
            Ok(())
        };
        if let Err(e)=check(){row["reason"]=json!(e);}
        trials.push(row);
        if candidates.len()>=3 {break}
    }
    candidates.sort_by_key(|p|p.0);
    let settings=candidates.into_iter().map(|(_,cfg)|cfg).collect();
    Ok((settings,json!({"baseline":initial,"graphs":count,"placements":trials})))
}
