//! Generate complete bands from the production graph. Parallel faces share
//! a visible span and a beacon pitch. Their pipe and hand contacts remain
//! part of the cell geometry checked by the router.
use super::*;
use crate::board::{dimensions,BEACON,N,P};
use crate::placement::{self,joint::Assignment};
use crate::solver::floor::{Move,Proposal};
use crate::synthesis::Graph;
use std::collections::BTreeSet;

mod packing;
#[cfg(test)]
mod tests;
use packing::Face;

struct Model {
    settings:Job,
    graph:Graph,
    faces:Vec<Face>,
}

fn prepare(mut settings:Job,plan:&Plan,trial:usize)->Option<Model>{
    let mut graph=synthesis::lower(&settings,plan,trial).ok()?;
    let mut faces=graph.blocks.iter().enumerate().filter(|(_,b)|!b.cell.services.is_empty())
        .map(|(id,b)|Face::read(id,b,0)).collect::<Option<Vec<_>>>()?;
    if !(2..=9).contains(&faces.len()) {return None;}
    // A continuous collector may have rounded a pair of half-belts to an
    // odd number of machines. Try the count of a parallel producer.
    let mut counts=Vec::new();
    for i in 0..faces.len(){
        let f=faces[i];
        if graph.blocks[f.id].kind!="duplex"
            || !faces.iter().any(|g|g.side==f.side && g.count==f.count+1 && g.slack()==0){continue;}
        let Some(other)=synthesis::resized(&settings,plan,trial,&graph.blocks[f.id],f.count+1)else{continue;};
        let updated=Face::read(f.id,&other,0)?;
        if updated.slack()!=0 {continue;}
        graph.blocks[f.id]=other;
        faces[i]=updated;
        counts.push((f.id,f.count+1));
    }
    if !counts.is_empty(){
        settings.design.insert("machine_counts".into(),json!(counts));
        graph.audit(plan).ok()?;
    }
    crate::discharge::stage(&mut graph,&settings,plan).ok()?;
    placement::adaptive::apply(&settings,&mut graph).ok()?;
    for face in &mut faces{
        *face=Face::read(face.id,&graph.blocks[face.id],0)?;
    }
    let repeated=faces.iter().any(|a|a.count>=2 && a.slack()==0 &&
        faces.iter().any(|b|b.id!=a.id && (b.side,b.count,b.slack())==(a.side,a.count,0)));
    repeated.then_some(Model{settings,graph,faces})
}

fn design(job:&Job,plan:&Plan,trial:usize)->Option<Model>{
    let mut base=job.for_surface(&plan.surface).into_owned();
    base.design.insert("shared".into(),json!(true));
    base.design.insert("feed_mode".into(),json!("forward"));
    base.floor.insert("variant".into(),json!(trial));
    base.floor.insert("spatial_inputs".into(),json!(true));
    base.allocation.insert("movable_inputs".into(),json!(true));
    let demand=design_plan(&base,plan);
    let wet=demand.outputs_s.iter().filter_map(|(item,&rate)|{
        if data().is_fluid(item){return None;}
        let capacity=data().belt_rate(item);
        let load=rate/(rate/capacity-crate::plan::EPS).ceil().max(1.);
        if load<=capacity*0.5+crate::plan::EPS{return None;}
        demand.processes.iter().find(|p|p.outputs.contains_key(item)
            && p.inputs.keys().any(|k|data().is_fluid(k))).map(|_|item)
    }).collect::<Vec<_>>();
    let mut best=None;
    let mut cost=(i32::MAX,i32::MAX,i32::MAX);
    for item in wet {
        // Four rotations and their mirrored faces give a bounded set of
        // starting phases. Each row builder retains its other legal poses.
        for seed in 0..8 {
            let mut settings=base.clone();
            settings.design.insert("choices".into(),json!([[item,"duplex",true],[item,"seed",seed]]));
            let Some(model)=prepare(settings,&demand,trial) else {continue;};
            let isolated=model.faces.iter().filter(|a|!model.faces.iter().any(|b|
                a.id!=b.id && a.side==b.side && a.count==b.count && a.slack()==0 && b.slack()==0))
                .map(|a|a.width).sum::<i32>();
            let gaps=model.faces.iter().map(|f|f.slack()).sum::<i32>();
            let span=model.faces.iter().map(|f|f.size.0).sum::<i32>();
            if (isolated,gaps,span)<cost {
                cost=(isolated,gaps,span);
                best=Some(model);
            }
        }
    }
    if best.is_none() && (job.objective=="pattern_score" || job.optimize.iter().any(|s|
        s=="pattern_score" || s.get("pattern_score").is_some())) {
        best=prepare(base,&demand,trial);
    }
    best
}

impl Model{
    fn arrangements(&self,round:usize,budget:usize)->(Vec<Job>,usize){
        let pitch=dimensions(BEACON,N).0;
        let mut shapes=vec![self.faces.clone()];
        for (i,f) in self.faces.iter().enumerate(){
            let b=&self.graph.blocks[f.id];
            if !b.cell.outputs.iter().any(|out|self.settings.per_min.contains_key(&out.name)){continue;}
            if let Some(rotated)=placement::joint::variant(b,4).and_then(|b|Face::read(f.id,&b,4)){
                let mut next=self.faces.clone();
                next[i]=rotated;
                shapes.push(next);
            }
        }
        let mut seen=BTreeSet::new();
        let mut out=Vec::new();
        let mut count=0;
        for faces in &shapes{
            let mut layouts=packing::layouts(faces,&self.graph,pitch);
            if !layouts.is_empty(){
                let n=layouts.len();
                layouts.rotate_left(round*budget%n);
            }
            for p in layouts {
                if !seen.insert((p.size,p.changes.clone())){continue;}
                if self.settings.max_depth.is_some_and(|n|p.size.0-2>n+2*pitch)
                    || self.settings.max_interface.is_some_and(|n|p.size.1>n+2*pitch){continue;}
                count+=1;
                if out.len()<budget{
                    let mut j=self.settings.clone();
                    j.floor.insert("assignment".into(),json!(Assignment::encode(P::default(),&p)));
                    out.push(j);
                }
            }
        }
        (out,count)
    }
}

pub(in crate::search) fn offers(job:&Job,plan:&Plan,round:usize)->Option<(Vec<Job>,usize)>{
    if !super::super::population::active(job) || !job.beacons || job.recycle_overflow
        || !plan.recycle_s.is_empty() || data().heating.contains(&plan.surface)
        || plan.processes.len()<2 || plan.processes.len()>9 || job.discharge=="straight" {return None;}
    let solve=||->Answer<_>{
        Ok(design(job,plan,round).map(|m|m.arrangements(round,job.joint_search_steps.unwrap_or(12))))
    };
    job.inserters.scope(||job.quality.build(job.modules,||crate::inserters::dispatch(job,plan,solve))).ok().flatten()
}
