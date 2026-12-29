//! Jointly size a serial production chain and its external belt faces.
//! Every column carries one share of the product. An intermediate traverses
//! one inserter per stage without a common belt or a balancing junction.
use super::*;
use crate::cell::Service;
use crate::fabric::lanes::collector::{Filter,Shared};
use crate::inserters;
use std::collections::BTreeSet;
mod groups;

struct Stages<'a> {
    indices: Vec<usize>,
    start: &'a str,
    finish: &'a str,
    shared: &'a str,
    size: i32,
    columns: i32,
}

impl<'a> Stages<'a> {
    fn read(plan:&'a Plan)->Option<Self> {
        let db=data();
        if plan.inputs_s.len()!=2 || plan.outputs_s.len()!=1 || plan.processes.len()<2
            || !plan.recycle_s.is_empty() || !plan.fluid_void_s.is_empty()
            || plan.belts.input.stacked || plan.belts.output.stacked
            || db.heating.contains(&plan.surface) {return None;}
        let mut need=0.;
        let mut order=Vec::new();
        let mut seen=BTreeSet::new();
        let mut side=None;
        let mut raw=None;
        let finish=plan.outputs_s.keys().next()?.as_str();
        let mut item=finish;
        while !plan.inputs_s.contains_key(item) {
            let (i,op)=plan.processes.iter().enumerate().find(|(_,p)|p.outputs.contains_key(item))?;
            if !seen.insert(i) || op.beacons || op.outputs.len()!=1 ||
                op.inputs.len()!=if order.is_empty(){2}else{1} ||
                op.inputs.keys().chain(op.outputs.keys()).any(|k|db.is_fluid(k)||db.spoil_ticks.contains_key(k)) {
                return None;
            }
            let m=&db.machines[&op.machine];
            if m.burner.is_some() || !matches!(m.size,3|5) || side.replace(m.size).is_some_and(|v|v!=m.size) {
                return None;
            }
            need=f64::max(need,op.runs_s/op.capacity(0));
            if order.is_empty() {
                raw=Some(op.inputs.keys().find(|k|plan.inputs_s.contains_key(*k))?.as_str());
            }
            item=op.inputs.keys().find(|k|Some(k.as_str())!=raw)?.as_str();
            order.push(i);
        }
        if order.len()!=plan.processes.len() {return None;}
        order.reverse();
        let columns=(need-EPS).ceil() as i32;
        let shared=raw?;
        if !(2..=512).contains(&columns) || plan.inputs_s[item]>plan.belts.input.rate(db,item)+EPS ||
            plan.inputs_s[shared]>plan.belts.input.rate(db,shared)+EPS ||
            plan.outputs_s[finish]>plan.belts.output.rate(db,finish)+EPS {return None;}
        Some(Self{indices:order,start:item,finish,shared,size:side?,columns})
    }

    fn mount(&self,plan:&Plan,variant:usize)->Option<(Cell,Draft)> {
        let n=self.columns;
        let side=self.size;
        let rows=self.indices.len() as i32;
        let h=rows*(side+1)+3;
        let pad=1+i32::from(variant%2==1);
        let w=pad+n*side;
        let size=P(w+2,h);
        if size.area()>crate::fabric::GRID_TILES as i32 {return None;}
        let mut b=Board::default();
        let mut services=Vec::new();
        let top=plan.inputs_s[self.start];
        let bottom=plan.inputs_s[self.shared];
        let output=plan.outputs_s[self.finish];
        let lane=Shared::side_feed(E,(self.shared,S,bottom),(self.finish,S,output))?;
        let offer=|b:&mut Board,pos:P,dir:u8,k:&str,rate:f64,mode:&str|->Option<()> {
            let name=["inserter","fast-inserter",BULK].into_iter().find(|&a| {
                if !inserters::allowed(a) || !data().allowed(a,&plan.surface){return false;}
                let hand=inserters::hand_capacity(a);
                let cap=match mode {
                    "feed"=>inserters::belt_service(a,k,true,hand),
                    "extract"=>inserters::belt_service(a,k,false,hand),
                    _ => inserters::throughput(a,"direct")*hand.min(data().stack(k)) as f64 /hand as f64,
                };
                rate/n as f64<=cap*0.93+EPS
            })?;
            b.add(name,pos,dir,json!({})).ok()?;
            b.tag(pos,k);
            Some(())
        };
        let center=|x:i32| 1+pad+side*x+side/2;
        b.port(P(0,0),self.start,false).ok()?;
        let last=center(n-1)-side/2;
        for x in 1..=last {
            b.belt(P(x,0),E).ok()?;
            b.tag(P(x,0),self.start);
        }
        for (row,&i) in self.indices.iter().enumerate() {
            let op=&plan.processes[i];
            let y=2+side/2+row as i32*(side+1);
            let (k,q,mode)=if row==0 {(self.start,top,"feed")}else{
                let (k,r)=op.inputs.iter().find(|(k,_)|k.as_str()!=self.shared)?;
                (k.as_str(),op.runs_s*r,"direct")
            };
            let mut centers=Vec::new();
            for j in 0..n {
                let p=P(center(j),y);
                b.machine(op,p,N).ok()?;
                centers.push(p);
                offer(&mut b,P(p.0-side/2,y-side/2-1),N,k,q,mode)?;
            }
            services.push(Service{step:i,centers,required:op.runs_s});
        }
        let arm=h-2;
        b.port(P(0,arm),self.shared,false).ok()?;
        for (x,d) in [(1,E),(2,S)] {
            b.belt(P(x,arm),d).ok()?;
            b.tag(P(x,arm),self.shared);
        }
        for x in 1..w-1 {
            b.belt(P(x,h-1),E).ok()?;
            b.tag(P(x,h-1),self.shared);
            b.tag(P(x,h-1),self.finish);
        }
        let meter=lane.separate(&mut b,P(w-1,h-1),Filter::Splitter)?;
        b.port(meter.step(E,1),self.finish,true).ok()?;
        for j in 0..n {
            // The first arm clears the side load. At the other end the
            // discharge can use the dedicated belt after the splitter.
            let first=center(j)-side/2;
            let x=if j==0 {first.max(3)} else {first};
            let z=if j==n-1 {w} else {x+1};
            offer(&mut b,P(x,arm),S,self.shared,bottom,"feed")?;
            offer(&mut b,P(z,arm),N,self.finish,output,"extract")?;
        }
        let cell=Cell{board:Board::default(),inputs:vec![],outputs:vec![],origin:P::default(),size,step:*self.indices.last()?,
            count:rows as usize*n as usize,required:0.,services};
        Some((cell,Draft{b,size,links:vec![],offsets:vec![P::default()]}))
    }
}

pub(crate) fn propose(job:&Job,plan:&Plan,trial:usize)->Option<Candidate>{
    if trial>1 || !job.design.is_empty() || !job.allocation.is_empty()
        || job.floor.keys().any(|k|k!="variant") || plan.outputs_s.len()!=1 || plan.inputs_s.len()!=2 {
        return None;
    }
    let demand=crate::search::design_plan(job,plan);
    let stages=Stages::read(&demand)?;
    let mut options=groups::mount(&stages,&demand,trial);
    options.extend(stages.mount(&demand,trial));
    let mut results=options.into_iter().filter_map(|(cell,draft)| {
        let mut c=crate::search::finish(job,plan,trial,vec![cell],draft,false).ok()?;
        crate::power::refine(&mut c,job,plan);
        Some(c)
    });
    let mut c=results.next()?;
    for other in results {
        c=crate::search::choose(job,plan,Ok(c),Ok(other)).ok()?;
    }
    c.replay=crate::search::replay_settings(job,plan,trial,false).ok()?;
    c.replay["design"]=json!(job.design);
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_face_column_uses_the_outlet_after_the_filter() {
        let mut job=Job::parse(include_str!("../../../tests/fixtures/green-pair.json")).unwrap();
        job.power.insert("alignment".into(), json!("adaptive"));
        let plan=crate::plan::for_layout(&job).unwrap();
        job.inserters.scope(||job.quality.build(job.modules,||inserters::supply(&plan,||{
            let rows=Stages::read(&plan).unwrap();
            assert_eq!(rows.columns,10);
            let (cell,draft)=rows.mount(&plan,0).expect("matched columns");
            assert_eq!(draft.size,P(33,11));
            let c=crate::search::finish(&job,&plan,0,vec![cell],draft,false)?;
            let mut c=crate::search::finalize(&job,&plan,c)?;
            crate::power::refine(&mut c,&job,&plan);
            c.check(&job,&plan)?;
            assert_eq!(c.metrics["area"],341);
            assert_eq!(c.metrics["direct"],10);
            assert_eq!(c.metrics["diagonal_wires"],0);
            Ok(())
        }))).unwrap();
    }
}
