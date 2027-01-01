//! Allocate equal-rate collector lanes to downstream demand intervals.
use super::*;
use std::collections::BTreeMap;

impl Supply<'_>{
    pub(super) fn banked(&self, b:&mut Builder, mut requests:Vec<Endpoint>,
            choice:plane::banks::Choice)->Answer<()>{
        let copies=choice.copies;
        if !(1..=256).contains(&copies) {
            return Err("直插排的重复次数超出范围".into());
        }
        let amount=b.sum(&requests)/copies as f64;
        let block=plane::banks::build(self.plan,self.policy,self.item,amount,choice)
            .ok_or_else(||format!("{} 缺少可连接的直插生产排",self.item))?;
        let mut sources=VecDeque::new();
        for _ in 0..copies {
            let owner=b.add(block.clone(),true);
            sources.extend([Endpoint{owner,port:0},Endpoint{owner,port:1}]);
        }
        let lane=amount/2.;
        let mut offers=Vec::new();
        let mut free=lane;
        requests.sort_by(|&a,&z|b.g.sink(z).rate.total_cmp(&b.g.sink(a).rate));
        let mut pending:VecDeque<_>=requests.into_iter().collect();
        while !pending.is_empty(){
            let slot=pending.iter().position(|&p|(b.g.sink(p).rate-free).abs()<=EPS)
                .or_else(||pending.iter().position(|&p|b.g.sink(p).rate<=free+EPS)).unwrap_or(0);
            let target=pending.remove(slot).unwrap();
            let q=b.g.sink(target).rate;
            if q>free+EPS {
                let join=b.add(junction(self.item,&[free,q-free],false)?,false);
                b.g.edges.push((Endpoint{owner:join,port:0},target));
                pending.push_front(Endpoint{owner:join,port:1});
                offers.push(Endpoint{owner:join,port:0});
                free=0.;
            }else{
                offers.push(target);
                free-=q;
            }
            if free<=EPS {
                let src=sources.pop_front().ok_or("直插排供需不匹配")?;
                b.split_to(src,&offers)?;
                offers.clear();
                free=lane;
            }
        }
        if !sources.is_empty() || !offers.is_empty(){return Err("直插排存在未接入的出口".into())}
        Ok(())
    }
}

#[derive(Debug,Clone,Copy,serde::Serialize)]
pub(crate) struct Estimate {
    pub work: usize,
    pub contacts: usize,
    pub direct: usize,
    pub intermediates: usize,
    pub connections: usize,
    pub area: usize,
}

impl Estimate {
    pub(crate) fn from_graph(g:&Graph)->Self {
        let mut v=Self {work:0, contacts:0,direct:0,intermediates:0,connections:g.edges.len(),area:0};
        for b in &g.blocks {
            let board=&b.cell.board;
            let (devices,contacts)=crate::report::update_counts(board);
            v.work+=devices+contacts;
            v.contacts+=contacts;
            v.area+=b.cell.size.area() as usize;
            let mut incoming=BTreeSet::new();
            let mut outgoing=BTreeSet::new();
            for h in board.entities.iter().filter_map(|e|e.stroke()){
                let Some(from)=board.get(h.pickup.tile).filter(|e|e.production_site()) else{continue};
                let Some(to)=board.get(h.drop.tile).filter(|e|e.production_site()) else{continue};
                outgoing.insert(from.pos);
                incoming.insert(to.pos);
                v.direct+=1;
            }
            v.intermediates+=incoming.intersection(&outgoing).count();
        }
        v
    }

    fn key(self,axis:usize)->(usize,usize,usize,usize){
        let first=match axis {
            0=>self.work,
            1=>self.contacts,
            _=>self.connections,
        };
        (first,self.work,self.area,self.contacts)
    }
}

#[derive(Clone,serde::Serialize)]
pub(crate) struct Variant {
    pub edits: Vec<Value>,
    pub estimate: Estimate,
    pub sources: Vec<Value>,
}

fn rates(plan:&Plan,g:&Graph)->BTreeMap<String,f64>{
    let mut rates=BTreeMap::<String,f64>::new();
    for b in &g.blocks {
        if b.cell.services.is_empty(){continue}
        for f in &b.cell.outputs {
            if !plan.outputs_s.contains_key(&f.name) && provider(plan,&f.name).is_some(){
                *rates.entry(f.name.clone()).or_default()+=f.rate;
            }
        }
    }
    for (name,&q) in &plan.outputs_s {
        if !data().is_fluid(name) { rates.insert(name.clone(),q); }
    }
    rates
}

/// Keep each distinct upstream choice. Two contact graphs of equal depth can
/// replace different shared suppliers elsewhere on the floor.
pub(crate) fn bank_sets(job:&Job,plan:&Plan,trial:usize)->Answer<Vec<Variant>> {
    let mut policy=Policy::new(job,trial)?;
    if !policy.direct || !policy.shared || !policy.grouped {return Ok(vec![])}
    let base=lower(job,plan,trial)?;
    let baseline=Estimate::from_graph(&base);
    let fixed=job.design.get("choices").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut rated=vec![];
    let evaluate=|edits:Vec<Value>|{
        let mut cfg=job.clone();
        cfg.design.insert("choices".into(),json!(edits));
        let graph=lower(&cfg,plan,trial).ok()?;
        let applied=graph.blocks.iter().filter(|b|b.kind=="banks").map(|b|b.details["item"].as_str()).collect::<BTreeSet<_>>();
        if !edits.iter().filter(|c|c[1]=="banks").all(|c|applied.contains(&c[0].as_str())) {
            return None;
        }
        let mut sources=Vec::new();
        for b in graph.blocks.iter().filter(|b|b.kind=="banks"){
            let path=&b.details["recipes"];
            if !sources.contains(path){sources.push(path.clone());}
        }
        Some(Variant{edits,estimate:Estimate::from_graph(&graph),sources})
    };
    policy.towers=job.towers;
    for (item,volume) in rates(plan,&base) {
        if fixed.iter().any(|edit|edit[0]==item && matches!(edit[1].as_str(),Some("banks"|"contact"|"island_depth"|"compose"|"duplex"|"series"|"row_limit"))){continue}
        let local=policy.for_item(job,&item)?;
        let (count,_,_)=output_load(&item,volume);
        let extra=usize::from(!plan.outputs_s.contains_key(&item));
        for copies in count..=count+extra {
            if copies>256 {continue}
            let q=volume/copies as f64;
            let mut tried=BTreeSet::new();
            let options=plane::banks::search(plan,&local,&item,q);
            for (mut choice,_) in options {
                if !tried.insert(choice.kind()){continue}
                choice.copies=copies;
                let mut edits=fixed.clone();
                edits.push(json!([item,"banks",choice]));
                if let Some(candidate)=evaluate(edits) {
                    rated.push(candidate);
                }
            }
        }
    }
    let mut families=Vec::<Variant>::new();
    let mut keep=|candidate:Variant|{
        if !families.iter().any(|v|v.edits==candidate.edits){families.push(candidate)}
    };
    // A substitution changes residual demand. Rebuild the supply graph before
    // accepting another edit, including changes in its split and merge points.
    for axis in 0..=2 {
        rated.sort_by_key(|v|v.estimate.key(axis));
        let mut current=Variant{edits:fixed.clone(),estimate:baseline,sources:vec![]};
        let mut visited=BTreeSet::new();
        for candidate in &rated {
            let edit=candidate.edits.last().unwrap();
            if candidate.estimate.key(axis)>=baseline.key(axis){break}
            if !visited.insert(edit[0].as_str()){continue}
            let next=if current.edits.len()==fixed.len(){
                candidate.clone()
            }else{
                let mut combined=current.edits.clone();
                combined.push(edit.clone());
                let Some(v)=evaluate(combined)else{continue};
                v
            };
            if next.estimate.key(axis)<current.estimate.key(axis) {
                current=next;
                keep(current.clone());
            }
        }
    }
    rated.sort_by_key(|v|v.estimate.key(0));
    for v in rated {keep(v);}
    Ok(families)
}
